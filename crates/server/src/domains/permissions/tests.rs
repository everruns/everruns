use crate::domains::common::{Ctx, dispatch, *};
use crate::storage::{CreateActorRow, CreateSessionRow, CreateUserRow, StorageBackend};
use everruns_contracts::typed_id::{ActorId, AgentId, PrincipalId, SessionId};
use everruns_core::organization::OrgRole;
use everruns_core::{Caller, DEFAULT_ORG_ID};
use serde_json::{Value, json};
use std::sync::Arc;
use uuid::Uuid;

struct Org {
    db: Arc<StorageBackend>,
    worker: Ctx,
}

struct Member {
    user: Uuid,
    actor: ActorId,
    ctx: Ctx,
}

impl Org {
    fn new() -> Self {
        let db = Arc::new(StorageBackend::test_database());
        let worker = Ctx::minimal_for_test(Caller::internal(DEFAULT_ORG_ID), db.clone(), None);
        Self { db, worker }
    }

    async fn member(&self, name: &str, role: OrgRole) -> Member {
        let user = Uuid::now_v7();
        self.db
            .create_user_with_id(
                user,
                CreateUserRow {
                    email: format!("{user}@example.com"),
                    name: name.into(),
                    avatar_url: None,
                    roles: vec![],
                    password_hash: None,
                    email_verified: true,
                    auth_provider: None,
                    auth_provider_id: None,
                    external_id: None,
                },
            )
            .await
            .unwrap();
        self.db
            .add_organization_member(DEFAULT_ORG_ID, user, &role.to_string())
            .await
            .unwrap();
        let caller = Caller {
            is_internal: false,
            user_id: Some(user),
            role,
            ..Caller::internal(DEFAULT_ORG_ID)
        };
        Member {
            user,
            actor: self
                .db
                .default_actor(DEFAULT_ORG_ID, user)
                .await
                .unwrap()
                .id,
            ctx: Ctx::minimal_for_test(caller, self.db.clone(), None),
        }
    }

    /// Someone who writes from outside, with no Everruns account.
    async fn visitor(&self) -> ActorId {
        let id = ActorId::new();
        self.db
            .create_actor(CreateActorRow {
                usage: "end_user".into(),
                org_id: DEFAULT_ORG_ID,
                id,
                name: "Visitor".into(),
                description: None,
                avatar_url: None,
                locale: None,
                timezone: None,
            })
            .await
            .unwrap();
        id
    }

    async fn agent(&self, roles: Option<Value>) -> AgentId {
        let pool = self.db.pool();
        let harness: Uuid = sqlx::query_scalar(
            "INSERT INTO harnesses (org_id,name,system_prompt) VALUES (1,$1,'') RETURNING id",
        )
        .bind(format!("permissions-{}", Uuid::now_v7()))
        .fetch_one(pool)
        .await
        .unwrap();
        let agent = AgentId::new();
        sqlx::query(
            "INSERT INTO agents (id,org_id,public_id,name,system_prompt,harness_id) VALUES ($1,1,$2,$4,'',$3)",
        )
        .bind(agent.uuid())
        .bind(agent.to_string())
        .bind(harness)
        .bind(format!("permissions-{agent}"))
        .execute(pool)
        .await
        .unwrap();
        if let Some(config) = roles {
            sqlx::query(
                "INSERT INTO agent_capabilities (agent_id, capability_id, config) VALUES ($1, 'roles', $2)",
            )
            .bind(agent.uuid())
            .bind(config)
            .execute(pool)
            .await
            .unwrap();
        }
        agent
    }

    async fn chat(&self, agent: Option<AgentId>) -> SessionId {
        self.db
            .create_session(CreateSessionRow {
                org_id: DEFAULT_ORG_ID,
                owner_principal_id: PrincipalId::from_seed(1),
                agent_id: agent,
                title: Some("permissions".to_string()),
                ..Default::default()
            })
            .await
            .unwrap()
            .id
    }

    async fn says(&self, session: SessionId, speaker: ActorId) -> Turn {
        let message = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO runtime_invocations (input_message_id, org_id, session_id, actor_id) \
             VALUES ($1, $2, $3, $4)",
        )
        .bind(message)
        .bind(DEFAULT_ORG_ID)
        .bind(session.uuid())
        .bind(speaker.uuid())
        .execute(self.db.pool())
        .await
        .unwrap();
        Turn {
            session,
            message: Some(message),
        }
    }

    async fn ask(&self, turn: Turn, mut query: Value, request: Value) -> Value {
        query["request"] = request;
        run(
            &self.worker,
            "worker_permissions",
            json!({
                "session_id": turn.session.to_string(),
                "input_message_id": turn.message,
                "query": query,
            }),
        )
        .await
        .unwrap()
    }

    async fn check(&self, turn: Turn, query: &Value) -> Value {
        self.ask(turn, query.clone(), json!({"op": "check"})).await
    }

    /// `user` answers `query` with a yes for `scope`.
    async fn yes(&self, turn: Turn, query: &Value, user: Uuid, scope: &str) -> Value {
        let option = json!({
            "permission": query["permission"],
            "title": "Do it",
            "includes": [query["permission"]],
            "target": query["target"],
            "scopes": [scope],
        });
        self.answer(
            turn,
            query,
            user,
            option,
            scope,
            &Uuid::new_v4().to_string(),
        )
        .await
    }

    async fn answer(
        &self,
        turn: Turn,
        query: &Value,
        user: Uuid,
        option: Value,
        scope: &str,
        request_id: &str,
    ) -> Value {
        self.ask(
            turn,
            query.clone(),
            json!({
                "op": "authorize",
                "approver": user.to_string(),
                "option": option,
                "scope": scope,
                "fingerprint": "sha256:ab",
                "request_id": request_id,
                "reason": "to finish the release",
            }),
        )
        .await
    }
}

#[derive(Clone, Copy)]
struct Turn {
    session: SessionId,
    message: Option<Uuid>,
}

fn schedule(session: SessionId) -> Turn {
    Turn {
        session,
        message: None,
    }
}

async fn run(ctx: &Ctx, name: &str, params: Value) -> Result<Value, CommandError> {
    dispatch(name, params, ctx)
        .await
        .map(|json| serde_json::from_str(&json).unwrap())
}

fn merge(repository: &str) -> Value {
    json!({
        "permission": "github.pull_request.merge",
        "tool": "github_merge",
        "target": {"type": "github_repository", "id": repository},
    })
}

fn add_server() -> Value {
    json!({
        "permission": "mcp.server.add",
        "groups": ["mcp.manage"],
        "tool": "mcp_add",
        "target": {"type": "mcp_server", "id": "linear"},
        "acts_as": "person",
    })
}

fn allowed(answer: &Value) -> bool {
    assert_eq!(answer["kind"], "standing", "{answer}");
    !answer["grant"].is_null()
}

#[tokio::test]
async fn a_yes_for_the_chat_covers_the_person_who_asked_there_and_nothing_more() {
    let org = Org::new();
    let ann = org.member("Ann", OrgRole::Member).await;
    let bob = org.member("Bob", OrgRole::Member).await;
    let agent = org.agent(None).await;
    let chat = org.chat(Some(agent)).await;
    let ann_turn = org.says(chat, ann.actor).await;
    let bob_turn = org.says(chat, bob.actor).await;

    let standing = org.check(ann_turn, &merge("a/b")).await;
    assert!(!allowed(&standing));
    assert_eq!(standing["requested_for"], "Ann");
    assert_eq!(standing["longest"], "always");
    assert_eq!(standing["approvers"], json!({}));

    // Anyone in the organization may answer when the agent has no roles.
    let given = org.yes(ann_turn, &merge("a/b"), bob.user, "chat").await;
    assert_eq!(given["kind"], "granted", "{given}");
    assert_eq!(given["grant"]["granted_for"], "Ann");
    assert!(allowed(&org.check(ann_turn, &merge("a/b")).await));
    assert!(!allowed(&org.check(ann_turn, &merge("a/c")).await));
    assert!(!allowed(&org.check(bob_turn, &merge("a/b")).await));
    assert!(!allowed(&org.check(schedule(chat), &merge("a/b")).await));
    let elsewhere = org.chat(Some(agent)).await;
    let elsewhere = org.says(elsewhere, ann.actor).await;
    assert!(!allowed(&org.check(elsewhere, &merge("a/b")).await));

    // Taken back, it stops counting at once and stays on record.
    let id = given["grant"]["id"].as_str().unwrap();
    let outcome = run(&ann.ctx, "revoke_permission_grant", json!({"id": id}))
        .await
        .unwrap();
    assert_eq!(outcome["changed"], true);
    assert!(!allowed(&org.check(ann_turn, &merge("a/b")).await));
    let agent_grants = json!({"agent_id": agent.to_string()});
    let listed = run(&ann.ctx, "list_permission_grants", agent_grants)
        .await
        .unwrap();
    assert_eq!(listed, json!([]));
    let all = json!({"agent_id": agent.to_string(), "include_revoked": true});
    let listed = run(&ann.ctx, "list_permission_grants", all).await.unwrap();
    assert_eq!(listed[0]["id"], id);
    assert_eq!(listed[0]["approved_by_name"], "Bob");
    assert_eq!(listed[0]["reason"], "to finish the release");
    assert!(!listed[0]["revoked_at"].is_null());
    let logged: Vec<String> = sqlx::query_scalar(
        "SELECT action FROM audit_logs WHERE target_id = $1 ORDER BY created_at",
    )
    .bind(id)
    .fetch_all(org.db.pool())
    .await
    .unwrap();
    assert_eq!(
        logged,
        ["agent.permission.granted", "agent.permission.revoked"]
    );
}

#[tokio::test]
async fn a_yes_from_now_on_covers_the_agent_everywhere() {
    let org = Org::new();
    let ann = org.member("Ann", OrgRole::Member).await;
    let bob = org.member("Bob", OrgRole::Member).await;
    let agent = org.agent(None).await;
    let chat = org.chat(Some(agent)).await;
    let turn = org.says(chat, ann.actor).await;
    let given = org.yes(turn, &merge("a/b"), ann.user, "always").await;
    assert_eq!(given["kind"], "granted", "{given}");
    assert!(given["grant"]["granted_for"].is_null());
    let other = org.chat(Some(agent)).await;
    assert!(allowed(&org.check(schedule(other), &merge("a/b")).await));
    let other = org.says(other, bob.actor).await;
    assert!(allowed(&org.check(other, &merge("a/b")).await));
    let stranger = org.agent(None).await;
    let stranger = org.chat(Some(stranger)).await;
    assert!(!allowed(
        &org.check(schedule(stranger), &merge("a/b")).await
    ));

    // Without an agent there is nothing to keep it for.
    let bare = org.chat(None).await;
    let bare = org.says(bare, ann.actor).await;
    let standing = org.check(bare, &merge("a/b")).await;
    assert_eq!(standing["longest"], "chat");
    let refused = org.yes(bare, &merge("a/b"), ann.user, "always").await;
    assert_eq!(refused["kind"], "refused");
}

#[tokio::test]
async fn an_answer_counts_once_and_only_from_a_member() {
    let org = Org::new();
    let ann = org.member("Ann", OrgRole::Member).await;
    let chat = org.chat(Some(org.agent(None).await)).await;
    let turn = org.says(chat, ann.actor).await;
    let query = merge("a/b");
    let option = json!({
        "permission": query["permission"], "title": "Merge", "target": query["target"],
        "includes": [query["permission"]], "scopes": ["chat"],
    });
    let answer = |user, option: &Value, id: &'static str| {
        org.answer(turn, &query, user, option.clone(), "chat", id)
    };
    let refused = answer(Uuid::new_v4(), &option, "r0").await;
    assert_eq!(refused["kind"], "refused");
    // An answer about another repository does not stretch to this one.
    let mut other = option.clone();
    other["target"]["id"] = json!("x/y");
    assert_eq!(answer(ann.user, &other, "r0").await["kind"], "refused");

    let first = answer(ann.user, &option, "r1").await;
    let again = answer(ann.user, &option, "r1").await;
    assert_eq!(first["grant"]["id"], again["grant"]["id"]);
    run(
        &ann.ctx,
        "revoke_permission_grant",
        json!({"id": first["grant"]["id"]}),
    )
    .await
    .unwrap();
    // The same answer, replayed after it was taken back, gives nothing.
    assert_eq!(answer(ann.user, &option, "r1").await["kind"], "refused");

    // A yes for one call is on record but opens nothing by itself.
    assert_eq!(
        org.yes(turn, &query, ann.user, "once").await["kind"],
        "granted"
    );
    assert!(!allowed(&org.check(turn, &query).await));
}

#[tokio::test]
async fn a_persons_own_account_is_theirs_alone() {
    let org = Org::new();
    let ann = org.member("Ann", OrgRole::Member).await;
    let bob = org.member("Bob", OrgRole::Member).await;
    let boss = org.member("Boss", OrgRole::Owner).await;
    let agent = org.agent(Some(json!({"role_set": "None"}))).await;
    let chat = org.chat(Some(agent)).await;
    let turn = org.says(chat, ann.actor).await;

    // The role set has no say over someone's own account.
    let standing = org.check(turn, &add_server()).await;
    assert_eq!(
        standing["approvers"]["people"],
        json!([ann.user.to_string()])
    );
    for other in [bob.user, boss.user] {
        let refused = org.yes(turn, &add_server(), other, "once").await;
        assert_eq!(refused["kind"], "refused");
    }
    let given = org.yes(turn, &add_server(), ann.user, "always").await;
    assert_eq!(given["grant"]["granted_for"], "Ann");
    let elsewhere = org.chat(Some(agent)).await;
    let ann_there = org.says(elsewhere, ann.actor).await;
    let bob_there = org.says(elsewhere, bob.actor).await;
    assert!(allowed(&org.check(ann_there, &add_server()).await));
    assert!(!allowed(&org.check(bob_there, &add_server()).await));

    // Only she and admins see it, and Bob cannot take it back.
    let id = given["grant"]["id"].clone();
    for (who, sees) in [(&ann, 1), (&bob, 0), (&boss, 1)] {
        let listed = run(&who.ctx, "list_permission_grants", json!({}))
            .await
            .unwrap();
        assert_eq!(listed.as_array().unwrap().len(), sees);
    }
    let error = run(&bob.ctx, "revoke_permission_grant", json!({"id": id}))
        .await
        .unwrap_err();
    assert!(matches!(error.kind, CommandErrorKind::NotFound(_)));

    // Nobody asked, or somebody without an account: nobody can answer.
    let visitor = org.says(chat, org.visitor().await).await;
    for turn in [schedule(chat), visitor] {
        assert_eq!(org.check(turn, &add_server()).await["kind"], "refused");
    }
}

async fn roles(org: &Org, boss: &Member) -> (AgentId, String) {
    let set = run(
        &boss.ctx,
        "create_role_set",
        json!({
            "name": "Repository",
            "roles": [
                {"name": "Owner", "can_assign": ["Maintainer"],
                 "can_approve": [{"permission": "github.*", "up_to": "always"}]},
                {"name": "Maintainer",
                 "can_approve": [{"permission": "github.*", "up_to": "chat"}]},
                {"name": "Contributor"}
            ]
        }),
    )
    .await
    .unwrap();
    let config = json!({
        "role_set": "Repository",
        "restrict": [{"tools": ["deploy"], "roles": ["Contributor"]}],
    });
    (
        org.agent(Some(config)).await,
        set["id"].as_str().unwrap().to_string(),
    )
}

async fn give(boss: &Member, set: &str, role: &str, to: ActorId) {
    run(
        &boss.ctx,
        "assign_role",
        json!({"id": set, "role": role, "holder": to.to_string()}),
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn with_roles_only_their_holders_answer_and_only_for_as_long_as_they_may() {
    let org = Org::new();
    let boss = org.member("Boss", OrgRole::Owner).await;
    let (ann, bob, cat) = (
        org.member("Ann", OrgRole::Member).await,
        org.member("Bob", OrgRole::Member).await,
        org.member("Cat", OrgRole::Member).await,
    );
    let (agent, set) = roles(&org, &boss).await;
    give(&boss, &set, "Maintainer", bob.actor).await;
    give(&boss, &set, "Contributor", cat.actor).await;
    let chat = org.chat(Some(agent)).await;
    let turn = org.says(chat, ann.actor).await;

    let standing = org.check(turn, &merge("a/b")).await;
    assert_eq!(
        standing["approvers"]["roles"],
        json!(["Maintainer", "Owner"])
    );
    assert_eq!(standing["longest"], "always");
    // Not the person asking, not an admin, not another role.
    for user in [ann.user, boss.user, cat.user] {
        let refused = org.yes(turn, &merge("a/b"), user, "once").await;
        assert_eq!(refused["kind"], "refused");
    }
    let too_long = org.yes(turn, &merge("a/b"), bob.user, "always").await;
    assert_eq!(too_long["kind"], "refused");
    let given = org.yes(turn, &merge("a/b"), bob.user, "chat").await;
    assert_eq!(given["kind"], "granted", "{given}");

    // Losing the role stops new answers; what was given stays until revoked.
    run(
        &boss.ctx,
        "remove_role",
        json!({"id": set, "role": "Maintainer", "holder": bob.actor.to_string()}),
    )
    .await
    .unwrap();
    assert!(allowed(&org.check(turn, &merge("a/b")).await));
    let refused = org.yes(turn, &merge("a/c"), bob.user, "once").await;
    assert_eq!(refused["kind"], "refused");

    // A role trusted with a tool may allow one call of it; what no role
    // names, nobody can allow.
    let deploy = json!({"permission": "tool.deploy", "tool": "deploy"});
    let standing = org.check(turn, &deploy).await;
    assert_eq!(standing["approvers"]["roles"], json!(["Contributor"]));
    assert_eq!(standing["longest"], "once");
    assert_eq!(
        org.yes(turn, &deploy, cat.user, "once").await["kind"],
        "granted"
    );
    let unnamed = json!({"permission": "capability.add", "tool": "x"});
    assert_eq!(org.check(turn, &unnamed).await["kind"], "refused");
}

#[tokio::test]
async fn a_group_needs_a_role_for_everything_in_it() {
    let org = Org::new();
    let boss = org.member("Boss", OrgRole::Owner).await;
    let bob = org.member("Bob", OrgRole::Member).await;
    let (agent, set) = roles(&org, &boss).await;
    give(&boss, &set, "Maintainer", bob.actor).await;
    let turn = org.says(org.chat(Some(agent)).await, bob.actor).await;
    let mut query = merge("a/b");
    query["permission"] = json!("github.pull_request.create");
    query["groups"] = json!(["github.pull_requests"]);
    let group = |member: &str| {
        json!({
            "permission": "github.pull_requests", "title": "Work on pull requests",
            "includes": ["github.pull_request.create", member], "scopes": ["chat"],
        })
    };
    let ready = group("github.pull_request.ready");
    let given = org
        .answer(turn, &query, bob.user, ready, "chat", "r1")
        .await;
    assert_eq!(given["kind"], "granted");
    let mut foreign = group("deploy.run");
    foreign["permission"] = json!("work");
    let refused = org
        .answer(turn, &query, bob.user, foreign, "chat", "r2")
        .await;
    assert_eq!(refused["kind"], "refused");
}

#[tokio::test]
async fn someone_who_may_give_a_role_can_allow_one_assignment_from_chat() {
    let org = Org::new();
    let boss = org.member("Boss", OrgRole::Owner).await;
    let ann = org.member("Ann", OrgRole::Member).await;
    let (agent, set) = roles(&org, &boss).await;
    give(&boss, &set, "Owner", boss.actor).await;
    let chat = org.chat(Some(agent)).await;
    let ann_turn = org.says(chat, ann.actor).await;
    let boss_turn = org.says(chat, boss.actor).await;
    let user = ann.actor.to_string();
    let query = json!({
        "permission": "roles.assign",
        "tool": "roles_assign",
        "target": {"type": "role", "id": format!("Maintainer for {user}")},
    });
    let assign = |turn: Turn| {
        run(
            &org.worker,
            "worker_roles",
            json!({
                "session_id": turn.session.to_string(),
                "input_message_id": turn.message,
                "request": {"role_set": "Repository",
                    "request": {"op": "assign", "role": "Maintainer", "user": user}},
            }),
        )
    };
    // Whoever may give the role is not asked.
    assert_eq!(org.check(boss_turn, &query).await["allowed"], true);
    let standing = org.check(ann_turn, &query).await;
    assert_eq!(standing["approvers"]["roles"], json!(["Owner"]));
    assert_eq!(standing["longest"], "once");
    assert_eq!(assign(ann_turn).await.unwrap()["kind"], "refused");

    let own = org.yes(ann_turn, &query, ann.user, "once").await;
    assert_eq!(own["kind"], "refused");
    let given = org.yes(ann_turn, &query, boss.user, "once").await;
    assert_eq!(given["kind"], "granted", "{given}");
    let changed = assign(ann_turn).await.unwrap();
    assert_eq!(changed["kind"], "changed", "{changed}");
    // Used up: a later try needs its own yes.
    assert_eq!(assign(ann_turn).await.unwrap()["kind"], "refused");
}
