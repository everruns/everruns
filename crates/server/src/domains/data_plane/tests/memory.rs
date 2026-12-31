//! A v2 session's Memory (`memory/mod.rs`), on a real database: the create
//! names the session's mounts, and a shard's `memory_file` call reads and
//! writes the shared Memory only inside them.

use super::*;
use crate::domains::data_plane::memory;
use crate::storage::CreateMemoryRow;

/// The org's internal caller, as the route builds it: no file service.
fn internal_ctx(cp: &ControlPlane, org_id: i64) -> crate::domains::common::Ctx {
    crate::domains::common::Ctx::new(
        everruns_core::Caller::internal(org_id),
        cp.db.clone(),
        Arc::new(crate::services::CapabilityService::new(cp.db.clone(), None)),
        cp.encryption.clone(),
        Arc::new(everruns_core::DefaultPermissionResolver),
    )
}

/// A session owned by a person with a Memory of their own.
async fn session_with_user_memory(cp: &ControlPlane) -> everruns_contracts::typed_id::SessionId {
    let person = cp.db.create_test_user(uuid::Uuid::new_v4()).await;
    cp.db
        .create_memory(
            ORG,
            CreateMemoryRow {
                public_id: everruns_contracts::typed_id::MemoryId::new().to_string(),
                name: format!("user-memory-{}", person.simple()),
                description: None,
                scope: "user".into(),
                owner_agent_id: None,
                owner_user_id: Some(person),
                source_type: "manual".into(),
                source_config: json!({}),
                is_readonly: false,
                sync_status: "idle".into(),
                owner_principal_id: None,
                resolved_owner_user_id: Some(person),
            },
        )
        .await
        .unwrap();
    let mut row = crate::storage::test_database::test_session_row(ORG);
    row.resolved_owner_user_id = Some(person);
    cp.db.create_session(row).await.unwrap().id
}

#[tokio::test]
async fn a_shard_reaches_only_its_sessions_own_memory() {
    let (cp, _, _) = control_plane().await;
    let session = session_with_user_memory(&cp).await;
    assert_eq!(
        memory::mounts(&cp, session).await.unwrap(),
        vec![
            "/memory/user".to_string(),
            "/application/memory".to_string()
        ]
    );
    let ctx = internal_ctx(&cp, ORG);
    let call = |op: &str, path: &str, extra: Value| {
        let mut params = json!({ "session_id": session.to_string(), "op": op, "path": path });
        params
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        params
    };

    let written = memory::answer(
        &ctx,
        &call(
            "write",
            "/memory/user/notes.md",
            json!({ "content": "likes tea" }),
        ),
    )
    .await;
    assert_eq!(
        written["ok"]["path"],
        json!("/memory/user/notes.md"),
        "{written}"
    );

    // Another session of the same person reads it: Memory is shared.
    let mut again = crate::storage::test_database::test_session_row(ORG);
    again.resolved_owner_user_id = cp
        .db
        .get_session(ORG, session)
        .await
        .unwrap()
        .unwrap()
        .resolved_owner_user_id;
    let other = cp.db.create_session(again).await.unwrap().id;
    let read = memory::answer(
        &ctx,
        &json!({ "session_id": other.to_string(), "op": "read", "path": "/memory/user/notes.md" }),
    )
    .await;
    assert_eq!(read["ok"]["content"], json!("likes tea"), "{read}");

    let listed = memory::answer(&ctx, &call("list", "/memory/user", json!({}))).await;
    assert_eq!(
        listed["ok"][0]["path"],
        json!("/memory/user/notes.md"),
        "{listed}"
    );
    let missing = memory::answer(&ctx, &call("read", "/memory/user/nothing.md", json!({}))).await;
    assert_eq!(missing, json!({ "ok": null }));

    // THREAT[TM-TENANT]: nothing outside the session's own mounts, whatever
    // the shard names: not its workspace, not a Memory it has none of.
    for path in [
        "/workspace/notes.md",
        "/memory/agent/x.md",
        "/memory/userx/y.md",
    ] {
        let refused = memory::answer(&ctx, &call("read", path, json!({}))).await;
        assert!(
            refused["error"]
                .as_str()
                .unwrap()
                .contains("not in this session's Memory"),
            "{path}: {refused}"
        );
    }
    // Another org's caller does not find the session.
    let stranger = memory::answer(
        &internal_ctx(&cp, everruns_core::DEFAULT_ORG_ID),
        &call("read", "/memory/user/notes.md", json!({})),
    )
    .await;
    assert_eq!(stranger["error"], json!("session not found"));
    let unknown = memory::answer(&ctx, &call("chmod", "/memory/user/notes.md", json!({}))).await;
    assert!(
        unknown["error"].as_str().unwrap().contains("unknown"),
        "{unknown}"
    );

    // The reserved routing mount alone confers no access.
    let plain = cp
        .db
        .create_session(crate::storage::test_database::test_session_row(ORG))
        .await
        .unwrap()
        .id;
    assert_eq!(
        memory::mounts(&cp, plain).await.unwrap(),
        vec!["/application/memory"]
    );
    let refused = memory::answer(
        &ctx,
        &json!({"session_id":plain,"op":"read","path":"/application/memory/handbook/notes.md"}),
    )
    .await;
    assert!(
        refused["error"]
            .as_str()
            .unwrap()
            .contains("not in this session's Memory")
    );
}

#[tokio::test]
async fn room_routes_exist_before_the_wake_binds_its_session() {
    let (cp, _, _) = control_plane().await;
    let mut row = crate::storage::test_database::test_session_row(ORG);
    row.source = "room".into();
    let session = cp.db.create_session(row).await.unwrap().id;
    assert_eq!(
        memory::mounts(&cp, session).await.unwrap(),
        vec!["/application/memory", "/room"]
    );
    let ctx = internal_ctx(&cp, ORG);
    let refused = memory::answer(
        &ctx,
        &json!({"session_id":session,"op":"read","path":"/room/notes.md"}),
    )
    .await;
    assert!(
        refused["error"]
            .as_str()
            .unwrap()
            .contains("not in this session's Memory")
    );
}

#[tokio::test]
async fn knowledge_reaches_a_shard_read_only_and_only_with_the_capability() {
    let (cp, _, _) = control_plane().await;
    let with = cp
        .db
        .create_session(crate::storage::CreateSessionRow {
            capabilities: json!([{ "ref": "knowledge", "config": {} }]),
            ..crate::storage::test_database::test_session_row(ORG)
        })
        .await
        .unwrap()
        .id;
    let mounts = memory::mounts(&cp, with).await.unwrap();
    for root in memory::KNOWLEDGE_MOUNTS {
        assert!(mounts.iter().any(|m| m == root), "{mounts:?}");
    }
    let ctx = internal_ctx(&cp, ORG);
    let read = memory::answer(
        &ctx,
        &json!({"session_id": with, "op": "list", "path": "/knowledge"}),
    )
    .await;
    assert!(read.get("ok").is_some(), "{read}");
    // THREAT[TM-FS-023]: read-only, whatever the shard asks.
    for op in ["write", "delete", "mkdir", "create_if_absent"] {
        let refused = memory::answer(
            &ctx,
            &json!({"session_id": with, "op": op, "path": "/knowledge/x.md", "content": "x"}),
        )
        .await;
        assert!(
            refused["error"].as_str().unwrap().contains("read only"),
            "{op}: {refused}"
        );
    }

    // A session without Knowledge gets no roots and no reads.
    let without = cp
        .db
        .create_session(crate::storage::test_database::test_session_row(ORG))
        .await
        .unwrap()
        .id;
    let mounts = memory::mounts(&cp, without).await.unwrap();
    assert!(
        !mounts.iter().any(|m| m.starts_with("/knowledge")),
        "{mounts:?}"
    );
    let refused = memory::answer(
        &ctx,
        &json!({"session_id": without, "op": "read", "path": "/knowledge/index.md"}),
    )
    .await;
    assert!(
        refused["error"].as_str().unwrap().contains("no Knowledge"),
        "{refused}"
    );
}

#[tokio::test]
async fn memory_card_projection_matches_portable_card_and_reauthorizes_revision() {
    use crate::domains::session_files::WorkspaceFileService;
    use everruns_contracts::runtime::memory::{
        AgentMemoryConfig, MemoryAccess, MemoryCardProjection, MemoryEntryKind, MemoryStoreKey,
        MemoryStoreScope, NewMemoryEntry,
    };
    use everruns_core::builtins::agent_memory::{AvailableStore, MemoryEngine};

    let (cp, _, _) = control_plane().await;
    let session = session_with_user_memory(&cp).await;
    let ctx = internal_ctx(&cp, ORG);
    let fs = WorkspaceFileService::new(cp.db.clone());
    let config = AgentMemoryConfig::default();
    let engine = MemoryEngine::new(&fs, session, &config);
    let key = MemoryStoreKey::scope(MemoryStoreScope::User);
    let store = AvailableStore {
        key: key.clone(),
        access: MemoryAccess::ReadWrite,
    };
    let when = chrono::DateTime::parse_from_rfc3339("2026-12-06T00:00:00Z")
        .unwrap()
        .to_utc();
    let entry = |kind, name: String, statement: String| NewMemoryEntry {
        kind,
        subject: Some(name),
        statement,
        quote: None,
        source: None,
        occurred_at: Some(when),
    };
    for i in 0..24 {
        engine
            .remember(
                &key,
                entry(
                    MemoryEntryKind::Decision,
                    format!("decision-{i:02}"),
                    format!("decision {i}"),
                ),
                false,
            )
            .await
            .unwrap();
        let result = memory::answer(
            &ctx,
            &json!({"session_id":session, "op":"write",
            "path":format!("/memory/user/file-{i:02}.md"), "content":format!("# File {i}")}),
        )
        .await;
        assert!(result["error"].is_null(), "{result}");
    }
    let blocked = engine
        .remember(
            &key,
            entry(
                MemoryEntryKind::Blocked,
                "older-open".into(),
                "waiting".into(),
            ),
            false,
        )
        .await
        .unwrap();
    let mut newer = entry(
        MemoryEntryKind::Blocked,
        "newer-closed".into(),
        "already finished".into(),
    );
    newer.occurred_at = Some(when + chrono::Duration::days(1));
    let closed = engine.remember(&key, newer, false).await.unwrap();
    engine
        .resolve(&closed.entry.session_path(), Some("done".into()))
        .await
        .unwrap();
    engine
        .remember(
            &key,
            entry(
                MemoryEntryKind::Rule,
                "proposal".into(),
                "not accepted".into(),
            ),
            true,
        )
        .await
        .unwrap();
    let card = |id, revision: Option<&str>| {
        json!({
            "session_id": id, "op":"memory_card", "path":"/memory/user", "revision":revision,
        })
    };
    let decode = |answer: Value| -> MemoryCardProjection {
        assert!(answer["error"].is_null(), "{answer}");
        serde_json::from_value(answer["ok"].clone()).unwrap()
    };
    let first = decode(memory::answer(&ctx, &card(session, None)).await);
    let summary = first.summary.as_ref().unwrap();
    assert_eq!(*summary, engine.card_store_from_files(&store).await);
    assert_eq!(summary.entries[0].subject.as_deref(), Some("older-open"));
    assert_eq!(summary.entries[1].subject.as_deref(), Some("decision-00"));
    assert_eq!(summary.entries.len(), 20);
    assert_eq!(summary.more_entries, 5);
    assert_eq!(summary.files.len(), 20);
    assert_eq!(summary.more_files, 4);
    assert_eq!(summary.files[0].title.as_deref(), Some("File 0"));

    let unchanged = decode(memory::answer(&ctx, &card(session, Some(&first.revision))).await);
    assert_eq!(unchanged.revision, first.revision);
    assert!(unchanged.summary.is_none());
    engine
        .resolve(&blocked.entry.session_path(), Some("done".into()))
        .await
        .unwrap();
    let changed = decode(memory::answer(&ctx, &card(session, Some(&first.revision))).await);
    assert_ne!(changed.revision, first.revision);
    assert_eq!(
        changed.summary.as_ref().unwrap(),
        &engine.card_store_from_files(&store).await
    );
    assert_eq!(
        changed.summary.as_ref().unwrap().entries[0]
            .subject
            .as_deref(),
        Some("decision-00")
    );

    // Undated manually written entries use the current time on every parse.
    let undated = memory::answer(
        &ctx,
        &json!({
            "session_id": session, "op":"write", "path":"/memory/user/rules/undated.md",
            "content":"---\nkind: rule\nsubject: undated\n---\nA hand-written rule",
        }),
    )
    .await;
    assert!(undated["error"].is_null(), "{undated}");
    let dynamic = decode(memory::answer(&ctx, &card(session, Some(&changed.revision))).await);
    let again = decode(memory::answer(&ctx, &card(session, Some(&dynamic.revision))).await);
    assert_ne!(again.revision, dynamic.revision);
    assert!(again.summary.is_some());
    let forgotten = memory::answer(
        &ctx,
        &json!({
            "session_id":session, "op":"delete", "path":"/memory/user/rules/undated.md",
        }),
    )
    .await;
    assert_eq!(forgotten["ok"], json!(true));
    let after_delete = decode(memory::answer(&ctx, &card(session, Some(&again.revision))).await);
    assert_eq!(after_delete.revision, changed.revision);

    // The old conditional token may not expose one person's card after a
    // private session is rebound. The target has no files, even if a caller
    // supplies the previous person's revision.
    let other = session_with_user_memory(&cp).await;
    let person = cp
        .db
        .get_session(ORG, other)
        .await
        .unwrap()
        .unwrap()
        .resolved_owner_user_id;
    sqlx::query("UPDATE sessions SET resolved_owner_user_id=$1 WHERE id=$2")
        .bind(person)
        .bind(session.uuid())
        .execute(cp.db.pool())
        .await
        .unwrap();
    let rebound = decode(memory::answer(&ctx, &card(session, Some(&changed.revision))).await);
    assert_ne!(rebound.revision, changed.revision);
    assert!(rebound.summary.unwrap().entries.is_empty());
    let wrong_org = memory::answer(
        &internal_ctx(&cp, everruns_core::DEFAULT_ORG_ID),
        &card(session, Some(&changed.revision)),
    )
    .await;
    assert_eq!(wrong_org["error"], json!("session not found"));
}
