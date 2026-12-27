//! Sessions follow their agent's harness and sandbox (`follow.rs`), on a
//! real database: Housekeeping's main session kept the Coding harness and a
//! Daytona box for weeks after its agent dropped both (2026-12-18).

use everruns_contracts::typed_id::{AgentId, HarnessId};

use super::*;
use crate::domains::data_plane::follow;
use crate::domains::sandbox_templates::record::SandboxTargetKind;

/// An agent of `ORG` on `harness`, with a Daytona sandbox or none.
async fn agent(cp: &ControlPlane, harness: HarnessId, daytona: bool) -> AgentId {
    let id = AgentId::new();
    cp.db
        .create_agent_with_id(
            ORG,
            id,
            crate::storage::CreateAgentRow {
                completion_check: Default::default(),
                localizations: Default::default(),
                public_id: id.to_string(),
                name: format!("housekeeping-{}", uuid::Uuid::new_v4().simple()),
                display_name: None,
                description: None,
                intro_markdown: None,
                short_description: None,
                starters: json!([]),
                system_prompt: "Keep main green.".into(),
                default_model_id: None,
                harness_id: harness,
                tags: vec![],
                initial_files: json!([]),
                tools: json!([]),
                mcp_servers: json!({}),
                network_access: None,
                max_iterations: None,
                parallel_tool_calls: None,
                max_output_tokens: None,
                communication: Default::default(),
                environments: daytona.then(|| {
                    json!({
                        "default": "main",
                        "templates": {"main": {"target": {"kind": "managed", "provider": "daytona"}}}
                    })
                }),
                is_built_in: false,
            },
        )
        .await
        .unwrap();
    id
}

/// A v2 session of `agent` on `harness` with a Daytona box pinned, as one
/// created while its agent still had one.
async fn session_with_box(
    cp: &ControlPlane,
    harness: HarnessId,
    agent: AgentId,
) -> everruns_contracts::typed_id::SessionId {
    let mut row = crate::storage::test_database::test_session_row(ORG);
    row.harness_id = Some(harness);
    row.agent_id = Some(agent);
    let id = cp.db.create_session(row).await.unwrap().id;
    let template: crate::domains::sandbox_templates::record::SandboxTemplateSpec =
        serde_json::from_value(json!({"target": {"kind": "managed", "provider": "daytona"}}))
            .unwrap();
    let spec = crate::domains::sandbox_templates::resolution::resolve_spec(&template).unwrap();
    cp.db.pin_primary_sandbox(id, "main", &spec).await.unwrap();
    sessions::created(cp, ORG, id, harness, Some(agent), &[], None)
        .await
        .unwrap();
    id
}

#[tokio::test]
async fn a_session_releases_the_sandbox_its_agent_dropped() {
    let (cp, seen, _) = control_plane().await;
    let harness = harness(&cp.db, ORG).await;
    let agent = agent(&cp, harness, false).await;
    let session = session_with_box(&cp, harness, agent).await;
    assert!(cp.db.get_primary_sandbox(session).await.unwrap().is_some());

    sessions::redefine(&cp, ORG, session).await.unwrap();

    assert!(
        cp.db.get_primary_sandbox(session).await.unwrap().is_none(),
        "the box the agent dropped is released"
    );
    let seen = seen.lock();
    let (_, _, body) = seen
        .commands
        .iter()
        .rev()
        .find(|(s, c, _)| s == &session.to_string() && c == "definition")
        .expect("sent its definition");
    assert!(body.get("sandbox").is_none(), "runs without one: {body}");
}

#[tokio::test]
async fn a_session_the_feed_has_not_reported_still_releases_the_dropped_sandbox() {
    // Prod 2026-12-18: the feed stalled after the agentd switch, so the
    // plane check found no session summary and `follow-agents` skipped the
    // sandbox. The pin is the control plane's own record.
    let (cp, _, _) = control_plane().await;
    let harness = harness(&cp.db, ORG).await;
    let agent = agent(&cp, harness, false).await;
    let mut row = crate::storage::test_database::test_session_row(ORG);
    row.harness_id = Some(harness);
    row.agent_id = Some(agent);
    let session = cp.db.create_session(row).await.unwrap().id;
    let template: crate::domains::sandbox_templates::record::SandboxTemplateSpec =
        serde_json::from_value(json!({"target": {"kind": "managed", "provider": "daytona"}}))
            .unwrap();
    let spec = crate::domains::sandbox_templates::resolution::resolve_spec(&template).unwrap();
    cp.db
        .pin_primary_sandbox(session, "main", &spec)
        .await
        .unwrap();

    assert!(!sessions::redefine(&cp, ORG, session).await.unwrap());

    assert!(
        cp.db.get_primary_sandbox(session).await.unwrap().is_none(),
        "the box the agent dropped is released without the plane"
    );
}

#[tokio::test]
async fn a_session_that_chose_its_own_sandbox_keeps_it() {
    let (cp, _, _) = control_plane().await;
    let harness = harness(&cp.db, ORG).await;
    let agent = agent(&cp, harness, false).await;
    let session = session_with_box(&cp, harness, agent).await;
    cp.db
        .set_session_own_setup(ORG, session, true)
        .await
        .unwrap();

    sessions::redefine(&cp, ORG, session).await.unwrap();

    assert!(cp.db.get_primary_sandbox(session).await.unwrap().is_some());
    // follow-agents says which sessions kept a box, and why.
    let followed = follow::follow_org(&cp, ORG).await.unwrap();
    assert!(
        followed
            .kept_sandbox
            .contains(&(session, follow::SandboxFollow::OwnSetup)),
        "{:?}",
        followed.kept_sandbox
    );
}

#[tokio::test]
async fn sessions_follow_their_agent_to_its_new_harness_unless_they_chose_one() {
    let (cp, _, _) = control_plane().await;
    let old = harness(&cp.db, ORG).await;
    let new = harness(&cp.db, ORG).await;
    // Both sessions start on `old` while the agent runs it, then the agent
    // moves to `new`. Moving the agent only after the sessions exist
    // matters: creating a session publishes the agent, and a publish
    // starts this same follow in the background, which would move the
    // sessions before the call under test.
    let agent = agent(&cp, old, false).await;
    let follows = session_with_box(&cp, old, agent).await;
    let chose = session_with_box(&cp, old, agent).await;
    cp.db.set_session_own_setup(ORG, chose, true).await.unwrap();
    // Let those background follows finish while the agent still runs `old`.
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    sqlx::query("UPDATE agents SET harness_id = $2 WHERE id = $1")
        .bind(agent)
        .bind(new)
        .execute(cp.db.pool())
        .await
        .unwrap();

    let moved = follow::agent_harness_changed(cp.clone(), ORG, agent)
        .await
        .unwrap();

    assert_eq!(moved, 1);
    let row = |id| {
        let cp = cp.clone();
        async move { cp.db.get_session(ORG, id).await.unwrap().unwrap() }
    };
    assert_eq!(row(follows).await.harness_id, Some(new));
    assert!(cp.db.get_primary_sandbox(follows).await.unwrap().is_none());
    assert_eq!(row(chose).await.harness_id, Some(old));
    assert!(cp.db.get_primary_sandbox(chose).await.unwrap().is_some());
    // Again: nothing left to move.
    assert_eq!(
        follow::agent_harness_changed(cp.clone(), ORG, agent)
            .await
            .unwrap(),
        0
    );
}

#[tokio::test]
async fn a_session_takes_the_sandbox_its_agent_set_again() {
    let (cp, _, _) = control_plane().await;
    let harness = harness(&cp.db, ORG).await;
    // The org's Daytona account pays for the agent's sandbox.
    cp.db
        .create_organization_connection(crate::storage::CreateOrganizationConnectionRow {
            org_id: ORG,
            name: "Sandboxes".into(),
            provider: "daytona".into(),
            connection_type: None,
            access_token_encrypted: Some(test_encryption().encrypt_string("dtn-key").unwrap()),
            provider_user_id: None,
            provider_username: None,
            scopes: None,
            installation_id: None,
            provider_metadata: None,
        })
        .await
        .unwrap();
    let agent = agent(&cp, harness, true).await;
    let session = session_with_box(&cp, harness, agent).await;
    cp.db.release_primary_sandbox(session).await.unwrap();
    assert!(cp.db.get_primary_sandbox(session).await.unwrap().is_none());

    sessions::redefine(&cp, ORG, session).await.unwrap();

    let pin = cp.db.get_primary_sandbox(session).await.unwrap();
    assert_eq!(pin.map(|pin| pin.desired_state).as_deref(), Some("ready"));
}

#[test]
fn an_older_session_is_judged_by_the_agent_revision_it_started_on() {
    let coding = HarnessId::new();
    let worker = HarnessId::new();
    let daytona = json!({"harness_id": coding.to_string(), "sandbox_policy": {"default": "d"}});
    let bare = json!({"harness_id": coding.to_string(), "sandbox_policy": null});
    let managed = Some(SandboxTargetKind::Managed);
    // Housekeeping's: the agent's harness and box at the time.
    assert!(!follow::chose_own(&daytona, Some(coding), managed));
    // Another harness than the agent ran then.
    assert!(follow::chose_own(&daytona, Some(worker), managed));
    // A managed box the agent did not ask for.
    assert!(follow::chose_own(&bare, Some(coding), managed));
    // No box, or a revision that names no harness: follows.
    assert!(!follow::chose_own(&bare, Some(coding), None));
    assert!(!follow::chose_own(&json!({}), Some(worker), None));
}

#[tokio::test]
async fn a_session_swaps_its_box_when_the_agent_runs_another_kind() {
    // Prod 2026-12-19: Housekeeping moved to Worker, whose shell resolves to
    // managed Bashkit, and its main session kept the Daytona box ("in line":
    // both had a sandbox). A box of another kind than the agent's is
    // replaced, and the Daytona instance is retired so the orphan scan
    // reclaims it.
    let (cp, _, _) = control_plane().await;
    let harness = harness(&cp.db, ORG).await;
    cp.db
        .set_harness_capabilities(
            harness.uuid(),
            vec![("bashkit_shell".to_string(), 0, json!({}))],
        )
        .await
        .unwrap();
    let agent = agent(&cp, harness, false).await;
    let session = session_with_box(&cp, harness, agent).await;
    let daytona = cp.db.get_primary_sandbox(session).await.unwrap().unwrap();
    sqlx::query(
        "INSERT INTO sandbox_instances (sandbox_id, generation, external_id, status)
         SELECT s.id, GREATEST(s.generation, 1), 'dtn-box', 'paused'
         FROM sandboxes s WHERE s.id = $1",
    )
    .bind(daytona.id)
    .execute(cp.db.pool())
    .await
    .unwrap();

    sessions::redefine(&cp, ORG, session).await.unwrap();

    let pin = cp.db.get_primary_sandbox(session).await.unwrap().unwrap();
    assert_eq!(pin.spec.target.kind, SandboxTargetKind::Vfs, "{pin:?}");
    let live: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM sandbox_instances WHERE sandbox_id = $1 AND retired_at IS NULL",
    )
    .bind(daytona.id)
    .fetch_one(cp.db.pool())
    .await
    .unwrap();
    assert_eq!(live, 0, "the Daytona instance is retired");
    // Following again keeps the new box: same kind now.
    assert_eq!(
        follow::follow_sandbox(
            &cp,
            ORG,
            &cp.db.get_session(ORG, session).await.unwrap().unwrap()
        )
        .await
        .unwrap(),
        follow::SandboxFollow::InLine { has_sandbox: true }
    );
}
