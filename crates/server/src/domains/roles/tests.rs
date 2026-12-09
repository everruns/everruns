use crate::domains::common::{Ctx, dispatch, *};
use crate::storage::{CreateSessionRow, CreateVirtualUserRow, StorageBackend};
use everruns_contracts::typed_id::{AgentId, PrincipalId, SessionId, VirtualUserId};
use everruns_core::organization::OrgRole;
use everruns_core::{Caller, DEFAULT_ORG_ID};
use serde_json::{Value, json};
use std::sync::Arc;
use uuid::Uuid;

fn admin(db: &Arc<StorageBackend>, user: Uuid) -> Ctx {
    let caller = Caller {
        is_internal: false,
        user_id: Some(user),
        role: OrgRole::Owner,
        ..Caller::internal(DEFAULT_ORG_ID)
    };
    Ctx::minimal_for_test(caller, db.clone(), None)
}

fn member(db: &Arc<StorageBackend>) -> Ctx {
    let caller = Caller {
        is_internal: false,
        user_id: Some(Uuid::new_v4()),
        role: OrgRole::Member,
        ..Caller::internal(DEFAULT_ORG_ID)
    };
    Ctx::minimal_for_test(caller, db.clone(), None)
}

fn worker(db: &Arc<StorageBackend>) -> Ctx {
    Ctx::minimal_for_test(Caller::internal(DEFAULT_ORG_ID), db.clone(), None)
}

async fn run(ctx: &Ctx, name: &str, params: Value) -> Result<Value, CommandError> {
    dispatch(name, params, ctx)
        .await
        .map(|json| serde_json::from_str(&json).unwrap())
}

async fn actor(db: &Arc<StorageBackend>, name: &str) -> VirtualUserId {
    let id = VirtualUserId::new();
    db.create_virtual_user(CreateVirtualUserRow {
        usage: "end_user".to_string(),
        org_id: DEFAULT_ORG_ID,
        id,
        name: name.to_string(),
        description: None,
        avatar_url: None,
        locale: None,
        timezone: None,
    })
    .await
    .unwrap();
    id
}

async fn bind(
    db: &Arc<StorageBackend>,
    actor: VirtualUserId,
    provider: &str,
    realm: &str,
    subject: &str,
) {
    sqlx::query(
        "INSERT INTO virtual_user_bindings (org_id, virtual_user_id, provider, realm, subject) \
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(DEFAULT_ORG_ID)
    .bind(actor.uuid())
    .bind(provider)
    .bind(realm)
    .bind(subject)
    .execute(db.pool())
    .await
    .unwrap();
}

async fn agent_with_roles(db: &Arc<StorageBackend>, role_set: &str) -> AgentId {
    let pool = db.pool();
    let harness: Uuid = sqlx::query_scalar(
        "INSERT INTO harnesses (org_id,name,system_prompt) VALUES (1,'roles-test','') RETURNING id",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    let agent = AgentId::new();
    sqlx::query(
        "INSERT INTO agents (id,org_id,public_id,name,system_prompt,harness_id) VALUES ($1,1,$2,'Housekeeping','',$3)",
    )
    .bind(agent.uuid())
    .bind(agent.to_string())
    .bind(harness)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO agent_capabilities (agent_id, capability_id, config) VALUES ($1, 'roles', $2)",
    )
    .bind(agent.uuid())
    .bind(json!({"role_set": role_set}))
    .execute(pool)
    .await
    .unwrap();
    agent
}

async fn session(db: &Arc<StorageBackend>, agent: Option<AgentId>) -> SessionId {
    db.create_session(CreateSessionRow {
        org_id: DEFAULT_ORG_ID,
        owner_principal_id: PrincipalId::from_seed(1),
        agent_id: agent,
        title: Some("roles".to_string()),
        ..Default::default()
    })
    .await
    .unwrap()
    .id
}

async fn speak(db: &Arc<StorageBackend>, session: SessionId, speaker: VirtualUserId) -> Uuid {
    let message = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO runtime_invocations (input_message_id, org_id, session_id, virtual_user_id) \
         VALUES ($1, $2, $3, $4)",
    )
    .bind(message)
    .bind(DEFAULT_ORG_ID)
    .bind(session.uuid())
    .bind(speaker.uuid())
    .execute(db.pool())
    .await
    .unwrap();
    message
}

async fn ask(ctx: &Ctx, session: SessionId, message: Option<Uuid>, request: Value) -> Value {
    run(
        ctx,
        "worker_roles",
        json!({
            "session_id": session.to_string(),
            "input_message_id": message,
            "request": {"role_set": "Repository", "request": request},
        }),
    )
    .await
    .unwrap()
}

async fn repository_set(ctx: &Ctx) -> String {
    let set = run(
        ctx,
        "create_role_set",
        json!({
            "name": "Repository",
            "everyone_steers": false,
            "roles": [
                {"name": "Owner", "can_assign": ["Maintainer"]},
                {"name": "Maintainer", "rules": [{"provider": "slack", "realm": "T1"}]},
                {"name": "Watcher", "can_steer": false}
            ]
        }),
    )
    .await
    .unwrap();
    assert_eq!(set["roles"].as_array().unwrap().len(), 3);
    set["id"].as_str().unwrap().to_string()
}

#[tokio::test]
async fn a_turn_acts_with_its_speakers_roles_and_an_assignment_changes_them_live() {
    let db = Arc::new(StorageBackend::test_database());
    let ctx = admin(&db, Uuid::new_v4());
    let set = repository_set(&ctx).await;
    let ann = actor(&db, "Ann").await;
    let bob = actor(&db, "Bob").await;
    bind(&db, bob, "slack", "T1", "U_BOB").await;
    let session = session(&db, None).await;
    let worker = worker(&db);

    // Ann holds nothing yet and the set does not let everyone steer.
    let ann_turn = speak(&db, session, ann).await;
    let authority = ask(&worker, session, Some(ann_turn), json!({"op": "authority"})).await;
    assert_eq!(authority["kind"], "authority");
    assert_eq!(authority["roles"], json!([]));
    assert_eq!(authority["can_steer"], false);

    // Bob is a maintainer by the Slack workspace rule.
    let bob_turn = speak(&db, session, bob).await;
    let authority = ask(&worker, session, Some(bob_turn), json!({"op": "authority"})).await;
    assert_eq!(authority["roles"], json!(["Maintainer"]));
    assert_eq!(authority["can_steer"], true);

    // An admin makes Ann owner; her next check sees it.
    run(
        &ctx,
        "assign_role",
        json!({"id": set, "role": "owner", "holder": ann.to_string()}),
    )
    .await
    .unwrap();
    let authority = ask(&worker, session, Some(ann_turn), json!({"op": "authority"})).await;
    assert_eq!(authority["roles"], json!(["Owner"]));
    assert_eq!(authority["can_assign"], json!(["Maintainer"]));

    // In conversation, Ann gives Maintainer to someone named by binding, but
    // Bob cannot hand out Owner.
    let carol = actor(&db, "Carol").await;
    bind(&db, carol, "github", "everruns", "carol").await;
    let changed = ask(
        &worker,
        session,
        Some(ann_turn),
        json!({"op": "assign", "role": "Maintainer", "user": "github:carol"}),
    )
    .await;
    assert_eq!(changed["kind"], "changed");
    assert_eq!(changed["changed"], true);
    let refused = ask(
        &worker,
        session,
        Some(bob_turn),
        json!({"op": "assign", "role": "Owner", "user": bob.to_string()}),
    )
    .await;
    assert_eq!(refused["kind"], "refused");

    let list = ask(&worker, session, Some(ann_turn), json!({"op": "list"})).await;
    let maintainer = list["roles"]
        .as_array()
        .unwrap()
        .iter()
        .find(|role| role["name"] == "Maintainer")
        .unwrap();
    assert_eq!(maintainer["name"], "Maintainer");
    assert_eq!(maintainer["holders"][0]["name"], "Carol");
    assert_eq!(maintainer["rules"], json!(["slack/T1"]));

    // Removing it takes effect at once.
    run(
        &ctx,
        "remove_role",
        json!({"id": set, "role": "Owner", "holder": ann.to_string()}),
    )
    .await
    .unwrap();
    let authority = ask(&worker, session, Some(ann_turn), json!({"op": "authority"})).await;
    assert_eq!(authority["roles"], json!([]));

    let held = run(
        &ctx,
        "list_holder_roles",
        json!({"holder": carol.to_string()}),
    )
    .await
    .unwrap();
    assert_eq!(held[0]["role"], "Maintainer");
    assert_eq!(held[0]["source"], "assigned");
}

#[tokio::test]
async fn without_a_speaker_the_turn_acts_as_the_agent_itself() {
    let db = Arc::new(StorageBackend::test_database());
    let ctx = admin(&db, Uuid::new_v4());
    let set = repository_set(&ctx).await;
    let agent = agent_with_roles(&db, "Repository").await;
    let session = session(&db, Some(agent)).await;
    let worker = worker(&db);

    let authority = ask(&worker, session, None, json!({"op": "authority"})).await;
    assert_eq!(authority["roles"], json!([]));
    run(
        &ctx,
        "assign_role",
        json!({"id": set, "role": "Maintainer", "holder": agent.to_string()}),
    )
    .await
    .unwrap();
    let authority = ask(&worker, session, None, json!({"op": "authority"})).await;
    assert_eq!(authority["roles"], json!(["Maintainer"]));
    assert!(
        authority["actor"]
            .as_str()
            .unwrap()
            .contains("Housekeeping")
    );
}

#[tokio::test]
async fn the_steer_gate_follows_the_agents_role_set() {
    let db = Arc::new(StorageBackend::test_database());
    let ctx = admin(&db, Uuid::new_v4());
    let set = repository_set(&ctx).await;
    let agent = agent_with_roles(&db, "Repository").await;
    let ann = actor(&db, "Ann").await;
    let refusal = |speaker| super::steer::refusal(&db, DEFAULT_ORG_ID, agent.uuid(), speaker);
    assert!(refusal(Some(ann)).await.unwrap().is_some());
    assert!(refusal(None).await.unwrap().is_some());

    // A role that cannot steer does not help; one that can does.
    run(
        &ctx,
        "assign_role",
        json!({"id": set, "role": "Watcher", "holder": ann.to_string()}),
    )
    .await
    .unwrap();
    assert!(refusal(Some(ann)).await.unwrap().is_some());
    run(
        &ctx,
        "assign_role",
        json!({"id": set, "role": "Maintainer", "holder": ann.to_string()}),
    )
    .await
    .unwrap();
    assert!(refusal(Some(ann)).await.unwrap().is_none());

    // An agent without the capability is open to everyone.
    let session_agent = session(&db, None).await;
    let _ = session_agent;
    let open = AgentId::new();
    assert!(
        super::steer::refusal(&db, DEFAULT_ORG_ID, open.uuid(), Some(ann))
            .await
            .unwrap()
            .is_none()
    );

    // A set that no longer exists lets nobody steer: a typo must not mean "anyone".
    run(&ctx, "delete_role_set", json!({"id": set}))
        .await
        .unwrap();
    assert!(refusal(Some(ann)).await.unwrap().is_some());
}

#[tokio::test]
async fn role_sets_are_validated_and_managed_by_admins_only() {
    let db = Arc::new(StorageBackend::test_database());
    let ctx = admin(&db, Uuid::new_v4());
    let set = repository_set(&ctx).await;

    let duplicate = run(&ctx, "create_role_set", json!({"name": "repository"})).await;
    assert!(matches!(
        duplicate.unwrap_err().kind,
        CommandErrorKind::Conflict(_)
    ));
    let dangling = run(
        &ctx,
        "create_role_set",
        json!({"name": "Other", "roles": [{"name": "A", "can_assign": ["B"]}]}),
    )
    .await;
    assert!(matches!(
        dangling.unwrap_err().kind,
        CommandErrorKind::BadRequest(_)
    ));

    let error = run(&member(&db), "create_role_set", json!({"name": "Mine"}))
        .await
        .unwrap_err();
    assert!(
        matches!(error.kind, CommandErrorKind::Forbidden(_)),
        "{error:?}"
    );

    // An update that drops a role archives it with its assignments.
    let ann = actor(&db, "Ann").await;
    run(
        &ctx,
        "assign_role",
        json!({"id": set, "role": "Owner", "holder": ann.to_string()}),
    )
    .await
    .unwrap();
    let updated = run(
        &ctx,
        "update_role_set",
        json!({"id": set, "name": "Repository", "roles": [{"name": "Maintainer"}]}),
    )
    .await
    .unwrap();
    assert_eq!(updated["roles"].as_array().unwrap().len(), 1);
    let held = run(
        &ctx,
        "list_holder_roles",
        json!({"holder": ann.to_string()}),
    )
    .await
    .unwrap();
    assert_eq!(held, json!([]));

    // Another org's worker sees none of it.
    let session = session(&db, None).await;
    let other = Ctx::minimal_for_test(Caller::internal(DEFAULT_ORG_ID + 999), db.clone(), None);
    assert!(
        run(
            &other,
            "worker_roles",
            json!({"session_id": session.to_string(), "request": {"role_set": "Repository", "request": {"op": "list"}}}),
        )
        .await
        .is_err()
    );
}

#[tokio::test]
async fn a_sets_holders_list_assigned_actors_and_agents_per_role() {
    let db = Arc::new(StorageBackend::test_database());
    let ctx = admin(&db, Uuid::new_v4());
    let set = repository_set(&ctx).await;
    let ann = actor(&db, "Ann").await;
    let agent = agent_with_roles(&db, "Repository").await;
    for holder in [ann.to_string(), agent.to_string()] {
        run(
            &ctx,
            "assign_role",
            json!({"id": set, "role": "Maintainer", "holder": holder}),
        )
        .await
        .unwrap();
    }

    let holders = run(&member(&db), "list_role_holders", json!({"id": set}))
        .await
        .unwrap();
    let maintainer = holders
        .as_array()
        .unwrap()
        .iter()
        .find(|role| role["role"] == "Maintainer")
        .unwrap();
    let kinds: Vec<(&str, &str)> = maintainer["holders"]
        .as_array()
        .unwrap()
        .iter()
        .map(|h| (h["kind"].as_str().unwrap(), h["name"].as_str().unwrap()))
        .collect();
    assert!(kinds.contains(&("actor", "Ann")), "{kinds:?}");
    assert!(kinds.iter().any(|(kind, _)| *kind == "agent"), "{kinds:?}");
    assert_eq!(maintainer["holders"][0]["id"], ann.to_string());

    let missing = run(
        &ctx,
        "list_role_holders",
        json!({"id": "roleset_00000000000040008000000000000001"}),
    )
    .await
    .unwrap_err();
    assert!(
        missing.to_string().to_lowercase().contains("not found"),
        "{missing}"
    );
}
