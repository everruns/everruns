use super::*;
use crate::builtins::tool_types::{BuiltinTool, ToolApprovalRequired};
use crate::builtins::typed_id::SessionId;
use crate::connection_services::UserConnectionResolver;
use crate::host::InMemorySessionStorageStore;
use chrono::Utc;
use everruns_contracts::roles::roles_from_risk;
use everruns_contracts::runtime::session_services::SessionStorageStore;
use everruns_contracts::tool_approval_types::{
    StoredToolApproval, always_decision_storage_key, one_off_decision_storage_key,
};
use std::sync::Mutex;

/// A control plane that answers with fixed roles and records what it was asked.
struct Plane {
    roles: Option<Vec<&'static str>>,
    asked: Mutex<Vec<RolesQuery>>,
}

#[async_trait]
impl UserConnectionResolver for Plane {
    async fn get_connection_token(
        &self,
        _session: SessionId,
        _provider: &str,
    ) -> crate::builtins::Result<Option<String>> {
        Ok(None)
    }

    async fn roles(
        &self,
        _session: SessionId,
        query: RolesQuery,
    ) -> crate::builtins::Result<Option<RolesResponse>> {
        self.asked.lock().unwrap().push(query.clone());
        Ok(self.roles.as_ref().map(|roles| match query.request {
            RolesRequest::Authority => RolesResponse::Authority(TurnAuthority {
                role_set: Some(query.role_set.clone()),
                actor: Some("Ann (end_user)".into()),
                roles: roles.iter().map(|r| r.to_string()).collect(),
                can_steer: true,
                can_assign: Vec::new(),
            }),
            RolesRequest::Approver { user_id } => RolesResponse::Authority(TurnAuthority {
                role_set: Some(query.role_set.clone()),
                actor: Some(user_id.clone()),
                roles: if user_id == HOLDER {
                    vec!["Maintainer".to_string()]
                } else {
                    Vec::new()
                },
                can_steer: true,
                can_assign: Vec::new(),
            }),
            _ => RolesResponse::Refused {
                reason: "no".into(),
            },
        }))
    }
}

/// The console user who holds Maintainer in every test plane.
const HOLDER: &str = "00000000-0000-4000-8000-000000000001";

fn plane(roles: Option<Vec<&'static str>>) -> Arc<Plane> {
    Arc::new(Plane {
        roles,
        asked: Mutex::new(Vec::new()),
    })
}

fn config(on_miss: &str) -> RolesConfig {
    RolesConfig::from_value(&json!({
        "role_set": "Repository",
        "restrict": [{"tools": ["*merge*"], "roles": ["Maintainer", "Owner"], "on_miss": on_miss}]
    }))
    .unwrap()
}

fn context(plane: Arc<Plane>, store: &Arc<InMemorySessionStorageStore>) -> ToolContext {
    ToolContext::new(SessionId::new_random())
        .with_storage_store_arc(store.clone())
        .with_connection_resolver(plane)
}

fn call(name: &str) -> ToolCall {
    ToolCall {
        id: "c1".into(),
        name: name.into(),
        arguments: json!({"pull_number": 7}),
    }
}

fn tool(name: &str) -> ToolDefinition {
    ToolDefinition::Builtin(BuiltinTool {
        name: name.into(),
        display_name: None,
        description: String::new(),
        parameters: json!({}),
        policy: Default::default(),
        category: None,
        deferrable: Default::default(),
        hints: Default::default(),
        full_parameters: None,
    })
}

async fn gate(config: RolesConfig, name: &str, ctx: &ToolContext) -> PreToolUseDecision {
    RolesGate { config }
        .decide(call(name), &tool(name), ctx)
        .await
}

#[tokio::test]
async fn an_unrestricted_tool_runs_without_asking() {
    let plane = plane(Some(vec![]));
    let store = Arc::new(InMemorySessionStorageStore::new());
    let ctx = context(plane.clone(), &store);
    let decision = gate(config("hold"), "read_file", &ctx).await;
    assert!(matches!(decision, PreToolUseDecision::Continue(_)));
    assert!(plane.asked.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_holder_of_the_role_runs_the_restricted_tool() {
    let plane = plane(Some(vec!["maintainer"]));
    let store = Arc::new(InMemorySessionStorageStore::new());
    let ctx = context(plane.clone(), &store);
    let decision = gate(config("hold"), "merge_pull_request", &ctx).await;
    assert!(
        matches!(decision, PreToolUseDecision::Continue(_)),
        "{decision:?}"
    );
    assert_eq!(plane.asked.lock().unwrap()[0].role_set, "Repository");
}

#[tokio::test]
async fn someone_without_the_role_is_held_for_a_holder() {
    let asking = plane(Some(vec!["Contributor"]));
    let store = Arc::new(InMemorySessionStorageStore::new());
    let ctx = context(asking, &store);
    let request = match gate(config("hold"), "merge_pull_request", &ctx).await {
        PreToolUseDecision::Defer { result, .. } => {
            ToolApprovalRequired::from_tool_result(&result).expect("approval payload")
        }
        other => panic!("expected a hold, got {other:?}"),
    };
    assert_eq!(
        roles_from_risk(&request.risk),
        Some(vec!["Maintainer".to_string(), "Owner".to_string()])
    );
    assert!(request.review_note.unwrap().contains("Ann"));

    let approve = |by: Option<&str>| {
        let mut approval = StoredToolApproval::one_off(
            "merge_pull_request",
            &request.fingerprint,
            true,
            Utc::now(),
        );
        approval.authorizer_user_id = by.map(|id| id.parse().unwrap());
        serde_json::to_string(&approval).unwrap()
    };
    let key = one_off_decision_storage_key(&request.fingerprint);
    // Each answer goes to a fresh session: a consumed one-off is remembered.
    let answered = |by: Option<&'static str>| {
        let approval = approve(by);
        let key = key.clone();
        async move {
            let store = Arc::new(InMemorySessionStorageStore::new());
            let ctx = context(plane(Some(vec!["Contributor"])), &store);
            store
                .set_value(ctx.session_id, &key, &approval)
                .await
                .unwrap();
            gate(config("hold"), "merge_pull_request", &ctx).await
        }
    };

    // An approval that does not say who gave it does not count.
    let decision = answered(None).await;
    assert!(
        matches!(decision, PreToolUseDecision::Block { .. }),
        "{decision:?}"
    );

    // Nor does one from someone without the role.
    let decision = answered(Some("00000000-0000-4000-8000-000000000002")).await;
    assert!(
        matches!(decision, PreToolUseDecision::Block { .. }),
        "{decision:?}"
    );

    // A holder's approval for exactly this call lets it run.
    let decision = answered(Some(HOLDER)).await;
    assert!(
        matches!(decision, PreToolUseDecision::Continue(_)),
        "{decision:?}"
    );
}

#[tokio::test]
async fn a_standing_approval_of_the_tool_does_not_stand_in_for_the_role() {
    let plane = plane(Some(vec![]));
    let store = Arc::new(InMemorySessionStorageStore::new());
    let ctx = context(plane, &store);
    let always: StoredToolApproval = serde_json::from_value(json!({
        "tool": "merge_pull_request",
        "allow": true,
        "decided_at": Utc::now(),
    }))
    .unwrap();
    store
        .set_value(
            ctx.session_id,
            &always_decision_storage_key("merge_pull_request"),
            &serde_json::to_string(&always).unwrap(),
        )
        .await
        .unwrap();
    let decision = gate(config("hold"), "merge_pull_request", &ctx).await;
    assert!(
        matches!(decision, PreToolUseDecision::Defer { .. }),
        "{decision:?}"
    );
}

#[tokio::test]
async fn deny_refuses_and_unknown_roles_fail_closed() {
    let store = Arc::new(InMemorySessionStorageStore::new());
    let ctx = context(plane(Some(vec![])), &store);
    let decision = gate(config("deny"), "merge_pull_request", &ctx).await;
    assert!(
        matches!(decision, PreToolUseDecision::Block { .. }),
        "{decision:?}"
    );

    // The control plane cannot answer: the turn holds nothing.
    let ctx = context(plane(None), &store);
    let decision = gate(config("deny"), "merge_pull_request", &ctx).await;
    assert!(
        matches!(decision, PreToolUseDecision::Block { .. }),
        "{decision:?}"
    );
    // No resolver at all.
    let ctx = ToolContext::new(SessionId::new_random()).with_storage_store_arc(store.clone());
    let decision = gate(config("hold"), "merge_pull_request", &ctx).await;
    assert!(
        matches!(decision, PreToolUseDecision::Defer { .. }),
        "{decision:?}"
    );
}

#[test]
fn overlapping_restrictions_only_narrow() {
    let config = RolesConfig::from_value(&json!({
        "role_set": "Repository",
        "restrict": [
            {"tools": ["github_*"], "roles": ["Maintainer", "Contributor"]},
            {"tools": ["github_merge*"], "roles": ["Maintainer"], "on_miss": "deny"}
        ]
    }))
    .unwrap();
    assert_eq!(
        config.restriction_for("github_merge_pr"),
        Some((vec!["Maintainer".to_string()], OnMiss::Deny))
    );
    assert_eq!(
        config.restriction_for("github_comment"),
        Some((
            vec!["Maintainer".to_string(), "Contributor".to_string()],
            OnMiss::Hold
        ))
    );
    assert_eq!(config.restriction_for("read_file"), None);
}

#[test]
fn config_is_checked() {
    assert!(RolesConfig::from_value(&json!({})).is_err());
    assert!(RolesConfig::from_value(&json!({"role_set": " "})).is_err());
    assert!(
        RolesConfig::from_value(
            &json!({"role_set": "R", "restrict": [{"tools": [], "roles": ["A"]}]})
        )
        .is_err()
    );
    assert!(
        RolesConfig::from_value(
            &json!({"role_set": "R", "restrict": [{"tools": ["x"], "roles": ["A|B"]}]})
        )
        .is_err()
    );
    assert!(RolesConfig::from_value(&json!({"role_set": "R", "surprise": 1})).is_err());
    let ok = RolesConfig::from_value(&json!({"role_set": "R"})).unwrap();
    assert!(ok.manage_tools);
}

#[tokio::test]
async fn the_model_is_told_who_it_works_for_and_what_is_restricted() {
    let config = json!({
        "role_set": "Repository",
        "restrict": [{"tools": ["*merge*"], "roles": ["Maintainer"]}],
        "manage_tools": false
    });
    let ctx = SystemPromptContext::without_file_store(SessionId::new_random());
    let text = RolesCapability
        .system_prompt_contribution_with_config(&ctx, &config)
        .await
        .unwrap();
    assert!(text.contains("\"Repository\""));
    assert!(text.contains("*merge*: Maintainer"));
    let tools = RolesCapability.tools_with_config(&config);
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0].name(), "roles_current");
    assert_eq!(
        RolesCapability
            .pre_tool_use_hooks_with_config(&config)
            .len(),
        1
    );
    assert!(
        RolesCapability
            .pre_tool_use_hooks_with_config(&json!({"role_set": "R"}))
            .is_empty()
    );
}
