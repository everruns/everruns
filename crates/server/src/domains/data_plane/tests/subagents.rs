//! A subagent a shard starts (`subagents.rs`), on a real database: its
//! feed record gives it a record under its parent with the shard's id,
//! marked as the data plane's, and only for the org's own v2 sessions.

use super::*;
use crate::domains::data_plane::subagents;
use everruns_contracts::dataplane::SubagentOrigin;
use everruns_contracts::typed_id::{AgentId, SessionId};

#[tokio::test]
async fn a_shards_subagent_gets_a_record_under_its_parent() {
    let (cp, _, _) = control_plane().await;
    let harness = harness(&cp.db, ORG).await;
    let mut row = crate::storage::test_database::test_session_row(ORG);
    row.harness_id = Some(harness);
    let parent = cp.db.create_session(row).await.unwrap();
    let origin = SubagentOrigin {
        parent_session_id: parent.id.to_string(),
        detached: false,
        harness_id: harness.to_string(),
        agent_id: None,
        title: Some("Researcher".into()),
        locale: None,
        parent_ancestors: None,
    };
    let child = SessionId::new();

    let now = chrono::Utc::now().timestamp_millis();
    // Missing parent placement remains a durable dependency even when the
    // source record predates a long control-plane outage.
    assert!(
        subagents::record(&cp, ORG, &child.to_string(), &origin, now)
            .await
            .is_err()
    );
    assert!(
        subagents::record(
            &cp,
            ORG,
            &child.to_string(),
            &origin,
            now - 24 * 60 * 60 * 1000,
        )
        .await
        .is_err()
    );
    assert!(cp.db.get_session(ORG, child).await.unwrap().is_none());

    sessions::created(&cp, ORG, parent.id, harness, None, &[], None)
        .await
        .unwrap();
    // Another org cannot record children of this org's session.
    subagents::record(&cp, 3, &child.to_string(), &origin, now)
        .await
        .unwrap();
    assert!(cp.db.get_session(3, child).await.unwrap().is_none());

    subagents::record(&cp, ORG, &child.to_string(), &origin, now)
        .await
        .unwrap();
    let record = cp.db.get_session(ORG, child).await.unwrap().unwrap();
    assert_eq!(record.id, child, "the child keeps the id it runs under");
    assert_eq!(record.parent_session_id, Some(parent.id));
    assert_eq!(record.title.as_deref(), Some("Researcher"));
    assert_eq!(record.harness_id, Some(harness));
    assert!(
        sessions::runs_on_data_plane(&cp, ORG, child).await.unwrap(),
        "the child's messages never reach the platform's workers"
    );
    // The Memory its own record resolves to (here the org's team Memory).
    let mounts = crate::domains::data_plane::memory::mounts(&cp, child)
        .await
        .unwrap();
    assert_eq!(
        mounts,
        vec!["/shared".to_owned(), "/application/memory".to_owned()]
    );

    // A replayed record changes nothing.
    subagents::record(&cp, ORG, &child.to_string(), &origin, now)
        .await
        .unwrap();
}

#[tokio::test]
async fn a_grandchild_that_arrives_before_its_parent_waits_for_it() {
    // A grandchild started on one shard reaches the feed before its parent,
    // a child another shard started (codex review, 2026-11-24).
    let (cp, _, _) = control_plane().await;
    let harness = harness(&cp.db, ORG).await;
    let mut row = crate::storage::test_database::test_session_row(ORG);
    row.harness_id = Some(harness);
    let root = cp.db.create_session(row).await.unwrap();
    sessions::created(&cp, ORG, root.id, harness, None, &[], None)
        .await
        .unwrap();
    let origin = |parent: SessionId| SubagentOrigin {
        parent_session_id: parent.to_string(),
        detached: false,
        harness_id: harness.to_string(),
        agent_id: None,
        title: None,
        locale: None,
        parent_ancestors: None,
    };
    let (child, grandchild) = (SessionId::new(), SessionId::new());
    let now = chrono::Utc::now().timestamp_millis();

    let early = subagents::record(&cp, ORG, &grandchild.to_string(), &origin(child), now).await;
    assert!(early.is_err(), "held back, so the feed sends it again");
    assert!(cp.db.get_session(ORG, grandchild).await.unwrap().is_none());

    subagents::record(&cp, ORG, &child.to_string(), &origin(root.id), now)
        .await
        .unwrap();
    subagents::record(&cp, ORG, &grandchild.to_string(), &origin(child), now)
        .await
        .unwrap();
    let record = cp.db.get_session(ORG, grandchild).await.unwrap().unwrap();
    assert_eq!(record.parent_session_id, Some(child));
}

/// A child of its parent's own agent: the shard names the Engine's
/// session-local ids for that agent and its harness, which nothing here
/// has. The record takes the parent's rather than fail and stall the feed
/// (the v2 workflows suite's threads row).
#[tokio::test]
async fn a_child_of_its_parents_own_agent_runs_the_parents_agent() {
    let (cp, _, _) = control_plane().await;
    let harness = harness(&cp.db, ORG).await;
    let agent = everruns_contracts::typed_id::AgentId::new();
    let mut definition = crate::platform_chat_agent::definition(harness, agent);
    definition.name = format!("threads-{}", uuid::Uuid::new_v4().simple());
    definition.is_built_in = false;
    cp.db
        .create_agent_with_id(ORG, agent, definition)
        .await
        .unwrap()
        .expect("a new id");
    let mut row = crate::storage::test_database::test_session_row(ORG);
    row.harness_id = Some(harness);
    row.agent_id = Some(agent);
    let parent = cp.db.create_session(row).await.unwrap();
    sessions::created(&cp, ORG, parent.id, harness, Some(agent), &[], None)
        .await
        .unwrap();

    let origin = SubagentOrigin {
        parent_session_id: parent.id.to_string(),
        detached: false,
        harness_id: everruns_contracts::typed_id::HarnessId::new().to_string(),
        agent_id: Some(everruns_contracts::typed_id::AgentId::new().to_string()),
        title: Some("Color check".into()),
        locale: None,
        parent_ancestors: None,
    };
    let child = SessionId::new();
    let now = chrono::Utc::now().timestamp_millis();
    subagents::record(&cp, ORG, &child.to_string(), &origin, now)
        .await
        .unwrap();
    let record = cp.db.get_session(ORG, child).await.unwrap().unwrap();
    assert_eq!(record.agent_id, Some(agent));
    assert_eq!(record.harness_id, Some(harness));
    assert_eq!(record.parent_session_id, Some(parent.id));
}

/// A child of another agent a shard is about to start gets its record
/// first, its sandbox pinned as a v1 subagent's create pins it, and the
/// sandbox's entry with its key sealed: without it the child's repository
/// tools had no sandbox (the Developer housekeeping starts, 2026-12-03).
#[tokio::test]
async fn a_child_of_another_agent_gets_its_own_pinned_sandbox() {
    use crate::domains::data_plane::calls::Answer;
    let (cp, _, _) = control_plane().await;
    let harness = harness(&cp.db, ORG).await;
    let mut row = crate::storage::test_database::test_session_row(ORG);
    row.harness_id = Some(harness);
    let parent = cp.db.create_session(row).await.unwrap();
    sessions::created(&cp, ORG, parent.id, harness, None, &[], None)
        .await
        .unwrap();
    // The org's one Daytona account pays for the child's sandbox: the
    // child has no person of its own.
    let account = cp
        .db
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
    let developer = AgentId::new();
    cp.db
        .create_agent_with_id(
            ORG,
            developer,
            crate::storage::CreateAgentRow {
                completion_check: Default::default(),
                localizations: Default::default(),
                public_id: developer.to_string(),
                name: format!("developer-{}", uuid::Uuid::new_v4().simple()),
                display_name: None,
                description: None,
                intro_markdown: None,
                short_description: None,
                starters: json!([]),
                system_prompt: "Write code.".into(),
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
                environments: Some(json!({
                    "default": "main",
                    "templates": {"main": {"target": {"kind": "managed", "provider": "daytona"}}}
                })),
                is_built_in: false,
            },
        )
        .await
        .unwrap();
    let ctx = crate::domains::common::Ctx::new(
        everruns_core::Caller::internal(ORG),
        cp.db.clone(),
        Arc::new(crate::services::CapabilityService::new(cp.db.clone(), None)),
        cp.encryption.clone(),
        Arc::new(everruns_core::DefaultPermissionResolver),
    );
    let child = SessionId::new();
    let params = |child: SessionId| {
        json!({
            "session_id": parent.id.to_string(),
            "child_id": child.to_string(),
            "agent_id": developer.to_string(),
            "harness_id": harness.to_string(),
            "title": "Developer",
        })
    };

    let answer = subagents::sandbox(&cp, &ctx, &params(child)).await.unwrap();
    let Answer::Value(answer) = answer else {
        panic!("a sandbox, not {answer:?}");
    };
    let entry = &answer["sandbox"];
    assert_eq!(entry["ref"], "session_sandbox", "{answer}");
    let record = cp.db.get_session(ORG, child).await.unwrap().unwrap();
    assert_eq!(record.parent_session_id, Some(parent.id));
    assert_eq!(record.agent_id, Some(developer));
    let pinned = cp.db.get_primary_sandbox(child).await.unwrap().unwrap();
    assert_eq!(
        pinned.spec.target.credential.connection_id,
        Some(account.id)
    );
    let secret = everruns_contracts::dataplane::sandbox_key_secret(
        "daytona",
        pinned.spec.target.credential.actor_id,
        pinned.spec.target.credential.connection_id,
    );
    assert_eq!(
        crate::domains::data_plane::providers::sealed_key(&cp, ORG, &secret)
            .await
            .unwrap()
            .as_deref(),
        Some(b"dtn-key".as_slice()),
        "the key the child's sandbox calls with is sealed for the org"
    );
    // Asked again (a retried create), the same child gets the same answer.
    let again = subagents::sandbox(&cp, &ctx, &params(child)).await.unwrap();
    assert_eq!(again, Answer::Value(answer.clone()));
    // The feed's record of it later changes nothing.
    let origin = SubagentOrigin {
        parent_session_id: parent.id.to_string(),
        detached: false,
        harness_id: harness.to_string(),
        agent_id: Some(developer.to_string()),
        title: Some("Developer".into()),
        locale: None,
        parent_ancestors: None,
    };
    subagents::record(&cp, ORG, &child.to_string(), &origin, 0)
        .await
        .unwrap();

    // Another session's id is never answered as a child, nor is a parent
    // that is not one of the org's v2 sessions.
    let answer = subagents::sandbox(&cp, &ctx, &params(parent.id))
        .await
        .unwrap();
    assert!(
        matches!(answer, Answer::Error { kind: 3, .. }),
        "{answer:?}"
    );
    let stranger = cp
        .db
        .create_session(crate::storage::test_database::test_session_row(ORG))
        .await
        .unwrap();
    let mut asked = params(SessionId::new());
    asked["session_id"] = json!(stranger.id.to_string());
    let answer = subagents::sandbox(&cp, &ctx, &asked).await.unwrap();
    assert!(
        matches!(answer, Answer::Error { kind: 3, .. }),
        "{answer:?}"
    );
}

/// A detached peer a shard starts is recorded as a v1 detached spawn is:
/// no parent, `api` source, lineage to its spawner, and the spawner's root
/// as its own, so its spend still counts against that root.
#[tokio::test]
async fn a_detached_peer_is_recorded_without_a_parent_under_its_spawners_root() {
    let (cp, _, _) = control_plane().await;
    let harness = harness(&cp.db, ORG).await;
    let mut row = crate::storage::test_database::test_session_row(ORG);
    row.harness_id = Some(harness);
    let spawner = cp.db.create_session(row).await.unwrap();
    sessions::created(&cp, ORG, spawner.id, harness, None, &[], None)
        .await
        .unwrap();
    let origin = SubagentOrigin {
        parent_session_id: spawner.id.to_string(),
        detached: true,
        harness_id: harness.to_string(),
        agent_id: None,
        title: Some("Watcher".into()),
        locale: None,
        parent_ancestors: None,
    };
    let peer = SessionId::new();
    subagents::record(
        &cp,
        ORG,
        &peer.to_string(),
        &origin,
        chrono::Utc::now().timestamp_millis(),
    )
    .await
    .unwrap();

    let record = cp.db.get_session(ORG, peer).await.unwrap().unwrap();
    assert_eq!(record.parent_session_id, None, "a peer, not a child");
    assert_eq!(record.forked_from_session_id, Some(spawner.id));
    assert_eq!(
        record.root_session_id.unwrap_or(record.id),
        spawner.root_session_id.unwrap_or(spawner.id),
        "its spend counts against the spawner's root"
    );
    assert_eq!(record.source, "api");
    assert!(sessions::runs_on_data_plane(&cp, ORG, peer).await.unwrap());
}
