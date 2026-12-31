use super::*;
use crate::builtins::tool_approval::{ApprovalMode, DurableToolApprover, ToolApprovalCapability};
use crate::builtins::tool_hooks::BeforeToolDecision;
use crate::builtins::tool_review::{ReviewVerdict, ToolReviewRequest};
use crate::builtins::tool_types::{BuiltinTool, ToolApprovalRequired, ToolDefinition, ToolHints};
use crate::builtins::typed_id::{MessageId, TurnId};
use crate::connection_services::UserConnectionResolver;
use crate::host::InMemorySessionStorageStore;
use crate::session_commands::{
    CommandView, SessionCommand, permission_answer, permission_record, prepare,
    settle_permission_answer,
};
use crate::tool_context::ToolContext;
use chrono::Utc;
use everruns_contracts::execution_api::{ToolApprovalAnswer, ToolApprovalDecision};
use everruns_contracts::permissions::{
    PERMISSION_ANSWER_OPENS, PermissionApprovers, PermissionCatalog, PermissionGroup,
    PermissionsAnswer, PermissionsQuery, PermissionsRequest, ToolPermission,
};
use everruns_contracts::runtime::session_services::SessionStorageStore;
use std::sync::Mutex;

const MERGE: &str = "github.pull_request.merge";
const MANAGE: &str = "mcp.manage";

fn merge_permission() -> ToolPermission {
    ToolPermission::new(MERGE)
        .title("Merge pull requests")
        .target("github_repository", "{repo}")
        .ignore_target_case()
        .field("Pull request", "number")
}

fn mcp(name: &str) -> ToolPermission {
    ToolPermission::new(name).group(
        PermissionGroup::new(MANAGE)
            .title("Manage my MCP servers")
            .includes(["mcp.server.add", "mcp.server.enable"]),
    )
}

fn tool(name: &str, permission: Option<ToolPermission>) -> ToolDefinition {
    let mut hints = ToolHints::default().with_open_world(true);
    hints.permission = permission.map(Box::new);
    ToolDefinition::Builtin(BuiltinTool {
        name: name.into(),
        display_name: None,
        description: String::new(),
        parameters: json!({}),
        policy: Default::default(),
        category: None,
        deferrable: Default::default(),
        hints,
        full_parameters: None,
    })
}

fn call(name: &str, arguments: Value) -> ToolCall {
    ToolCall {
        id: format!("call_{}", uuid::Uuid::new_v4().simple()),
        name: name.into(),
        arguments,
    }
}

fn merge(repo: &str, number: u64) -> ToolCall {
    call("merge", json!({"repo": repo, "number": number}))
}

struct Chat {
    context: ToolContext,
    store: Arc<InMemorySessionStorageStore>,
    turn: TurnId,
}

impl Chat {
    fn new() -> Self {
        let store = Arc::new(InMemorySessionStorageStore::new());
        let context =
            ToolContext::new(SessionId::new_random()).with_storage_store_arc(store.clone());
        let mut chat = Self {
            context,
            store,
            turn: TurnId::new(),
        };
        chat.next_turn();
        chat
    }

    fn next_turn(&mut self) {
        self.turn = TurnId::new();
        self.context.event_context = Some(crate::events::EventContext::turn(
            self.turn,
            MessageId::new(),
        ));
    }

    fn offering(mut self, permissions: Vec<ToolPermission>) -> Self {
        self.context
            .extensions
            .insert(Arc::new(PermissionCatalog(permissions)));
        self
    }

    /// Answer as the API does.
    async fn answer(&self, held: &ToolApprovalRequired, answer: ToolApprovalAnswer) {
        let request = held.permission.as_deref().unwrap();
        let choice = permission_answer("req_1", request, &answer).unwrap();
        let (key, record) = permission_record(
            answer.decision,
            held,
            request,
            choice,
            self.turn,
            Utc::now(),
        );
        self.store
            .set_value(
                self.context.session_id,
                &key,
                &serde_json::to_string(&record).unwrap(),
            )
            .await
            .unwrap();
    }
}

fn allow(scope: PermissionScope) -> ToolApprovalAnswer {
    ToolApprovalAnswer {
        scope: Some(scope),
        ..ToolApprovalAnswer::new("r", ToolApprovalDecision::Allow)
    }
}

fn gate_of(capability: &PermissionsCapability, config: Value) -> Arc<dyn BeforeToolHook> {
    capability.before_tool_hooks(&config).remove(0)
}

fn gate(config: Value) -> Arc<dyn BeforeToolHook> {
    gate_of(&PermissionsCapability::new(), config)
}

fn runs(decision: BeforeToolDecision) {
    assert!(
        matches!(decision, BeforeToolDecision::Continue(_)),
        "{decision:?}"
    );
}

fn held(decision: BeforeToolDecision) -> ToolApprovalRequired {
    match decision {
        BeforeToolDecision::Defer { result, .. } => {
            ToolApprovalRequired::from_tool_result(&result).unwrap()
        }
        other => panic!("expected a request, got {other:?}"),
    }
}

fn refused(decision: BeforeToolDecision) -> String {
    match decision {
        BeforeToolDecision::Block { reason, .. } => reason,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

#[tokio::test]
async fn a_declared_permission_asks_and_one_yes_runs_one_call() {
    let (chat, gate) = (Chat::new(), gate(Value::Null));
    let def = tool("merge", Some(merge_permission()));
    let request = held(
        gate.before_exec(merge("Everruns/SDK", 7), &def, &chat.context)
            .await,
    );
    let permission = request.permission.as_deref().unwrap();
    assert_eq!(request.risk, PERMISSION_RISK);
    assert_eq!(permission.permission, MERGE);
    assert_eq!(permission.target.as_ref().unwrap().id, "everruns/sdk");
    // A session on its own cannot keep anything beyond the chat.
    assert_eq!(
        permission.options[0].scopes,
        [PermissionScope::Once, PermissionScope::Chat]
    );
    chat.answer(&request, allow(PermissionScope::Once)).await;
    // Another pull request is not what the person saw.
    held(
        gate.before_exec(merge("Everruns/SDK", 8), &def, &chat.context)
            .await,
    );
    runs(
        gate.before_exec(merge("Everruns/SDK", 7), &def, &chat.context)
            .await,
    );
    held(
        gate.before_exec(merge("Everruns/SDK", 7), &def, &chat.context)
            .await,
    );
}

#[tokio::test]
async fn an_answer_says_that_it_answers_the_request() {
    let (chat, gate) = (Chat::new(), gate(Value::Null));
    let def = tool("merge", Some(merge_permission()));
    let request = held(
        gate.before_exec(merge("a/app", 7), &def, &chat.context)
            .await,
    );
    for decision in [ToolApprovalDecision::Allow, ToolApprovalDecision::Reject] {
        let (_, _, said) = settle_permission_answer(
            "req_1",
            &request,
            &ToolApprovalAnswer::new("req_1", decision),
            None,
            chat.turn,
            Utc::now(),
        )
        .unwrap();
        assert!(said.starts_with(PERMISSION_ANSWER_OPENS), "{said}");
    }
}

#[tokio::test]
async fn a_yes_for_the_chat_covers_its_target_until_the_chat_ends() {
    let (mut chat, gate) = (Chat::new(), gate(Value::Null));
    let def = tool("merge", Some(merge_permission()));
    let request = held(gate.before_exec(merge("a/b", 1), &def, &chat.context).await);
    chat.answer(&request, allow(PermissionScope::Chat)).await;
    runs(gate.before_exec(merge("a/b", 1), &def, &chat.context).await);
    chat.next_turn();
    runs(gate.before_exec(merge("A/B", 2), &def, &chat.context).await);
    held(gate.before_exec(merge("a/c", 3), &def, &chat.context).await);
    // Taking it back counts from the next call.
    let (store, session) = (chat.store.as_ref(), chat.context.session_id);
    let kept = session_grants(store, session).await.unwrap();
    assert_eq!(kept.len(), 1);
    let mut view = CommandView::new(session, 1);
    view.binding = Some(json!({}));
    let revoke = SessionCommand::RevokeGrant {
        id: "r1".into(),
        grant: kept[0].id.clone(),
    };
    for object in prepare(revoke, view).unwrap().objects {
        let raw = object.value.as_str().unwrap();
        store.set_value(session, &object.key, raw).await.unwrap();
    }
    assert!(session_grants(store, session).await.unwrap().is_empty());
    held(gate.before_exec(merge("a/b", 4), &def, &chat.context).await);
}

#[tokio::test]
async fn an_unused_yes_does_not_reach_another_turn() {
    let (mut chat, gate) = (Chat::new(), gate(Value::Null));
    let def = tool("merge", Some(merge_permission()));
    let request = held(gate.before_exec(merge("a/b", 1), &def, &chat.context).await);
    chat.answer(&request, allow(PermissionScope::Chat)).await;
    chat.next_turn();
    held(gate.before_exec(merge("a/b", 1), &def, &chat.context).await);
}

#[tokio::test]
async fn a_no_with_a_note_stands_for_the_turn_whatever_the_arguments() {
    let (mut chat, gate) = (Chat::new(), gate(Value::Null));
    let def = tool("merge", Some(merge_permission()));
    let request = held(gate.before_exec(merge("a/b", 1), &def, &chat.context).await);
    chat.answer(
        &request,
        ToolApprovalAnswer {
            note: Some("use staging".into()),
            ..ToolApprovalAnswer::new("r", ToolApprovalDecision::Reject)
        },
    )
    .await;
    for number in [1, 2] {
        let reason = refused(
            gate.before_exec(merge("a/b", number), &def, &chat.context)
                .await,
        );
        assert!(reason.contains("use staging"), "{reason}");
    }
    // A person bringing it up starts a turn, and it may be asked again.
    chat.next_turn();
    held(gate.before_exec(merge("a/b", 1), &def, &chat.context).await);
}

#[tokio::test]
async fn settings_allow_refuse_and_reach_undeclared_tools() {
    let chat = Chat::new();
    let def = tool("merge", Some(merge_permission()));
    let with = |setting: Value| gate(json!({"permissions": setting}));
    runs(
        with(json!({MERGE: "allow"}))
            .before_exec(merge("a/b", 1), &def, &chat.context)
            .await,
    );
    let reason = refused(
        with(json!({"github.*": "never"}))
            .before_exec(merge("a/b", 1), &def, &chat.context)
            .await,
    );
    assert!(reason.contains("not allowed"));

    let search = tool("mcp_linear__search", None);
    let find = || call("mcp_linear__search", json!({}));
    runs(
        gate(Value::Null)
            .before_exec(find(), &search, &chat.context)
            .await,
    );
    let asked = with(json!({"mcp.linear.*": "ask", "mcp.linear.list": "allow"}));
    let request = held(asked.before_exec(find(), &search, &chat.context).await);
    assert_eq!(request.permission.unwrap().permission, "mcp.linear.search");
    let list = tool("mcp_linear__list", None);
    runs(
        asked
            .before_exec(call("mcp_linear__list", json!({})), &list, &chat.context)
            .await,
    );

    // GitHub's own server merges under the same name.
    let theirs = tool("mcp_github__merge_pull_request", None);
    let merge = || {
        call(
            "mcp_github__merge_pull_request",
            json!({"owner": "a", "repo": "b"}),
        )
    };
    runs(
        gate(Value::Null)
            .before_exec(merge(), &theirs, &chat.context)
            .await,
    );
    refused(
        with(json!({MERGE: "never"}))
            .before_exec(merge(), &theirs, &chat.context)
            .await,
    );
}

#[tokio::test]
async fn a_group_covers_its_members_and_is_asked_ahead_of_time() {
    let chat = Chat::new().offering(vec![mcp("mcp.server.add"), mcp("mcp.server.enable")]);
    let gate = gate(Value::Null);
    let ask = || {
        call(
            REQUEST_PERMISSION_TOOL,
            json!({"permission": MANAGE, "reason": "Set up Linear"}),
        )
    };
    let def = RequestPermissionTool.to_definition();
    let request = held(gate.before_exec(ask(), &def, &chat.context).await);
    let permission = request.permission.as_deref().unwrap();
    assert!(permission.ahead);
    assert_eq!(permission.reason.as_deref(), Some("Set up Linear"));
    assert_eq!(permission.options.len(), 1);
    assert_eq!(permission.options[0].scopes, [PermissionScope::Chat]);
    chat.answer(&request, allow(PermissionScope::Chat)).await;
    runs(gate.before_exec(ask(), &def, &chat.context).await);
    for name in ["mcp.server.add", "mcp.server.enable"] {
        runs(
            gate.before_exec(
                call("t", json!({})),
                &tool("t", Some(mcp(name))),
                &chat.context,
            )
            .await,
        );
    }
    // Something added to the group later was not on the card.
    held(
        gate.before_exec(
            call("t", json!({})),
            &tool("t", Some(mcp("mcp.server.remove"))),
            &chat.context,
        )
        .await,
    );
}

#[tokio::test]
async fn a_group_is_offered_only_when_every_member_allows_it() {
    let chat = Chat::new().offering(vec![mcp("mcp.server.add"), mcp("mcp.server.enable")]);
    let offered = async |setting: Value| {
        let request = held(
            gate(json!({"permissions": setting}))
                .before_exec(
                    call("add", json!({})),
                    &tool("add", Some(mcp("mcp.server.add"))),
                    &chat.context,
                )
                .await,
        );
        request.permission.unwrap().options.len()
    };
    assert_eq!(offered(json!({})).await, 2);
    assert_eq!(offered(json!({"mcp.server.enable": "never"})).await, 1);
    let once = json!({"mcp.server.enable": {"mode": "ask", "up_to": "once"}});
    assert_eq!(offered(once).await, 1);
}

#[tokio::test]
async fn asking_ahead_needs_a_known_permission_and_its_target() {
    let chat = Chat::new().offering(vec![merge_permission()]);
    let def = RequestPermissionTool.to_definition();
    let ask = async |setting: Value, arguments: Value| {
        gate(json!({"permissions": setting}))
            .before_exec(
                call(REQUEST_PERMISSION_TOOL, arguments),
                &def,
                &chat.context,
            )
            .await
    };
    let unknown = refused(ask(json!({}), json!({"permission": "x.y", "reason": "r"})).await);
    assert!(unknown.contains(MERGE), "{unknown}");
    let untargeted = refused(ask(json!({}), json!({"permission": MERGE, "reason": "r"})).await);
    assert!(untargeted.contains("github repository"), "{untargeted}");
    let full = json!({"permission": MERGE, "target": "A/B", "reason": "r"});
    let once = json!({MERGE: {"mode": "ask", "up_to": "once"}});
    assert!(refused(ask(once, full.clone()).await).contains("one call at a time"));
    refused(ask(json!({MERGE: "never"}), full.clone()).await);
    runs(ask(json!({MERGE: "allow"}), full.clone()).await);
    assert_eq!(
        held(ask(json!({}), full).await)
            .permission
            .unwrap()
            .target
            .unwrap()
            .id,
        "a/b"
    );
}

#[tokio::test]
async fn a_tool_that_needs_a_person_every_time_ignores_longer_answers() {
    let chat = Chat::new();
    let def = tool(
        "wire",
        Some(ToolPermission::new("mcp.bank.wire").every_call()),
    );
    let allowed = gate(json!({"permissions": {"mcp.bank.wire": "allow"}}));
    let request = held(
        allowed
            .before_exec(call("wire", json!({})), &def, &chat.context)
            .await,
    );
    let permission = request.permission.as_deref().unwrap();
    assert_eq!(permission.options[0].scopes, [PermissionScope::Once]);
}

#[tokio::test]
async fn one_yes_carries_a_call_through_tool_approval_too() {
    let (chat, gate) = (Chat::new(), gate(Value::Null));
    let def = tool("merge", Some(merge_permission()));
    let approval =
        ToolApprovalCapability::new(Arc::new(DurableToolApprover)).hook(ApprovalMode::Normal);
    let request = held(gate.before_exec(merge("a/b", 1), &def, &chat.context).await);
    chat.answer(&request, allow(PermissionScope::Chat)).await;
    let merging = merge("a/b", 1);
    runs(gate.before_exec(merging.clone(), &def, &chat.context).await);
    runs(approval.before_exec(merging, &def, &chat.context).await);
    // A plain setting is not a person's yes for this call.
    let allowed = super::PermissionsCapability::new()
        .before_tool_hooks(&json!({"permissions": {MERGE: "allow"}}))
        .remove(0);
    let other = merge("a/b", 2);
    runs(
        allowed
            .before_exec(other.clone(), &def, &chat.context)
            .await,
    );
    held(approval.before_exec(other, &def, &chat.context).await);
}

struct Plane {
    longest: PermissionScope,
    granted: Mutex<Vec<PermissionGrant>>,
    refuse: Option<&'static str>,
    down: bool,
}

#[async_trait]
impl UserConnectionResolver for Plane {
    async fn get_connection_token(
        &self,
        _: SessionId,
        _: &str,
    ) -> crate::builtins::Result<Option<String>> {
        Ok(None)
    }

    async fn permissions(
        &self,
        _: SessionId,
        query: PermissionsQuery,
    ) -> crate::builtins::Result<Option<PermissionsAnswer>> {
        if self.down {
            return Err(everruns_contracts::error::AgentLoopError::store("down"));
        }
        let mut granted = self.granted.lock().unwrap();
        Ok(Some(match query.request {
            PermissionsRequest::Check => PermissionsAnswer::Standing {
                allowed: false,
                grant: granted
                    .iter()
                    .find(|grant| grant.covers(&query.permission, query.target.as_ref()))
                    .cloned(),
                requested_for: Some("Ann".into()),
                approvers: PermissionApprovers {
                    roles: vec!["Maintainer".into()],
                    people: vec![],
                },
                longest: self.longest,
            },
            PermissionsRequest::Authorize(yes) => {
                if let Some(reason) = self.refuse {
                    return Ok(Some(PermissionsAnswer::Refused {
                        reason: reason.into(),
                    }));
                }
                let grant = PermissionGrant {
                    id: "grant_1".into(),
                    permission: yes.option.permission,
                    title: yes.option.title,
                    includes: yes.option.includes,
                    target: yes.option.target,
                    scope: yes.scope,
                    approved_by: yes.approver,
                    granted_for: None,
                    created_at: Utc::now(),
                };
                if yes.scope != PermissionScope::Once {
                    granted.push(grant.clone());
                }
                PermissionsAnswer::Granted { grant }
            }
        }))
    }
}

fn plane(longest: PermissionScope) -> Plane {
    Plane {
        longest,
        granted: Mutex::default(),
        refuse: None,
        down: false,
    }
}

#[tokio::test]
async fn the_control_plane_says_who_may_answer_and_keeps_what_they_allowed() {
    let mut chat = Chat::new();
    let plane = Arc::new(plane(PermissionScope::Always));
    chat.context.connection_resolver = Some(plane.clone());
    let gate = gate(Value::Null);
    let def = tool("merge", Some(merge_permission()));
    let request = held(gate.before_exec(merge("a/b", 1), &def, &chat.context).await);
    let permission = request.permission.as_deref().unwrap();
    assert_eq!(permission.requested_for.as_deref(), Some("Ann"));
    assert_eq!(permission.approvers.roles, ["Maintainer"]);
    assert_eq!(permission.options[0].scopes.len(), 3);
    chat.answer(&request, allow(PermissionScope::Always)).await;
    runs(gate.before_exec(merge("a/b", 1), &def, &chat.context).await);
    chat.next_turn();
    runs(gate.before_exec(merge("a/b", 2), &def, &chat.context).await);
    plane.granted.lock().unwrap().clear();
    held(gate.before_exec(merge("a/b", 3), &def, &chat.context).await);
}

#[tokio::test]
async fn a_yes_that_does_not_count_or_cannot_be_checked_runs_nothing() {
    let mut chat = Chat::new();
    let def = tool("merge", Some(merge_permission()));
    let gate = gate(Value::Null);
    chat.context.connection_resolver = Some(Arc::new(Plane {
        refuse: Some("they do not hold Maintainer"),
        ..plane(PermissionScope::Chat)
    }));
    for scope in [PermissionScope::Once, PermissionScope::Chat] {
        let request = held(gate.before_exec(merge("a/b", 1), &def, &chat.context).await);
        chat.answer(&request, allow(scope)).await;
        let reason = refused(gate.before_exec(merge("a/b", 1), &def, &chat.context).await);
        assert!(reason.contains("Maintainer"), "{reason}");
    }
    chat.context.connection_resolver = Some(Arc::new(Plane {
        down: true,
        ..plane(PermissionScope::Chat)
    }));
    refused(gate.before_exec(merge("a/b", 1), &def, &chat.context).await);
}

struct Says(Answer, Mutex<usize>);

#[async_trait]
impl Approver for Says {
    async fn ask(&self, _: SessionId, _: &PermissionRequest, _: &ToolCall) -> Answer {
        *self.1.lock().unwrap() += 1;
        self.0.clone()
    }
}

#[tokio::test]
async fn an_approver_in_the_process_is_asked_on_the_spot() {
    let chat = Chat::new();
    let def = tool("merge", Some(merge_permission()));
    let ask = |answer: Answer| {
        let says = Arc::new(Says(answer, Mutex::new(0)));
        let capability = PermissionsCapability::new().with_approver(says.clone());
        (gate_of(&capability, Value::Null), says)
    };
    let (gate, says) = ask(Answer::allow(PermissionScope::Chat));
    for number in [1, 2] {
        runs(
            gate.before_exec(merge("a/b", number), &def, &chat.context)
                .await,
        );
    }
    assert_eq!(*says.1.lock().unwrap(), 1);
    let (gate, _) = ask(Answer::deny_with("not on Friday"));
    assert!(
        refused(gate.before_exec(merge("a/c", 1), &def, &chat.context).await)
            .contains("not on Friday")
    );
    let (gate, _) = ask(Answer::Later);
    held(gate.before_exec(merge("a/c", 1), &def, &chat.context).await);
    // No store for longer ones: the request never offered it.
    let (gate, _) = ask(Answer::allow(PermissionScope::Always));
    refused(gate.before_exec(merge("a/c", 1), &def, &chat.context).await);
}

struct Reviewer(ReviewVerdict);

#[async_trait]
impl ToolReviewer for Reviewer {
    async fn review(&self, _: &ToolReviewRequest, _: &ToolContext) -> ReviewVerdict {
        self.0.clone()
    }
}

#[tokio::test]
async fn auto_lets_a_reviewer_run_a_call_but_never_hand_out_a_permission() {
    let chat = Chat::new().offering(vec![merge_permission()]);
    let def = tool("merge", Some(merge_permission()));
    let with = |verdict: ReviewVerdict| {
        gate_of(
            &PermissionsCapability::new().with_reviewer(Arc::new(Reviewer(verdict))),
            json!({"permissions": {MERGE: "auto"}}),
        )
    };
    let yes = || ReviewVerdict::Allow {
        stage: "fast",
        reason: "asked for".into(),
    };
    runs(
        with(yes())
            .before_exec(merge("a/b", 1), &def, &chat.context)
            .await,
    );
    let ahead = call(
        REQUEST_PERMISSION_TOOL,
        json!({"permission": MERGE, "target": "a/b", "reason": "r"}),
    );
    held(
        with(yes())
            .before_exec(ahead, &RequestPermissionTool.to_definition(), &chat.context)
            .await,
    );
    let unsure = with(ReviewVerdict::Unavailable {
        reason: "timeout".into(),
    });
    let request = held(
        unsure
            .before_exec(merge("a/b", 1), &def, &chat.context)
            .await,
    );
    assert!(request.review_note.is_some());
}

#[tokio::test]
async fn a_preview_reports_the_request_without_using_an_answer() {
    let (chat, gate) = (Chat::new(), gate(Value::Null));
    let def = tool("merge", Some(merge_permission()));
    let merging = merge("a/b", 1);
    let result = gate.preview(&merging, &def, &chat.context).await.unwrap();
    let request = ToolApprovalRequired::from_tool_result(&result).unwrap();
    chat.answer(&request, allow(PermissionScope::Once)).await;
    assert!(gate.preview(&merging, &def, &chat.context).await.is_none());
    runs(gate.before_exec(merging, &def, &chat.context).await);
}

#[test]
fn a_config_that_cannot_be_read_asks_for_everything() {
    assert!(PermissionsConfig::from_value(&json!({"permissions": {"a": "maybe"}})).is_err());
    assert!(PermissionsConfig::from_value(&json!({"permissions": {"*": "allow"}})).is_err());
    let config = config_or_ask(&json!({"permissions": {"a": "maybe"}}));
    let setting = config
        .permissions
        .effective(&PermissionSettings::new(), &ToolPermission::new("a.b"));
    assert_eq!(setting.mode, PermissionMode::Ask);
}

#[test]
fn a_card_says_when_it_shows_only_part_of_a_text() {
    use super::gate::shown;
    assert_eq!(shown(" short "), "short");
    let long = shown(&"ї".repeat(2_005));
    assert!(long.starts_with("її"), "{long}");
    assert!(
        long.ends_with("[5 more characters are not shown here]"),
        "{long}"
    );
}
