//! Real migration entrypoints, captured store-only history and normal GC.
use super::*;
use crate::storage::custody::{NativeBackupReader, profile::legacy_migration::StagedLegacy};
use crate::{
    packs::{PackBuilder, PackId},
    state::{Command, SessionState, ShardState},
    types::Entry,
};
use bytes::Bytes;
use everruns_contracts::typed_id::SessionId;
use object_store::ObjectStoreExt;
use openraft::RaftSnapshotBuilder;
use std::time::Duration;

fn row(index: u64, command: Command) -> Entry {
    Entry {
        log_id: openraft::LogId::new(openraft::CommittedLeaderId::new(1, 1), index),
        payload: openraft::EntryPayload::Normal(command),
    }
}
async fn pack(store: &Store, session: SessionId) -> crate::store::SegRef {
    use everruns_core::events::{Event, EventContext, SessionActivatedData};
    let mut event = Event::new(
        session,
        EventContext::default(),
        SessionActivatedData {
            turn_id: everruns_contracts::typed_id::TurnId::new(),
            input_message_id: everruns_contracts::typed_id::MessageId::new(),
        },
    );
    event.sequence = Some(1);
    let mut builder = PackBuilder::new(PackId::new(0, 3, 1));
    let seg = builder.add(&[event], 0).unwrap();
    store.put_pack(builder).await.unwrap();
    seg
}
async fn archive(store: &Store, state: &ShardState, label: &str) {
    let meta = crate::sm::Meta {
        last_log_id: state.last_applied,
        last_membership: state.membership.clone(),
        snapshot_id: label.into(),
    };
    store
        .put_snapshot(
            0,
            label,
            state.incarnation,
            state.last_applied.unwrap().index,
            state.clock_ms,
            crate::sm::archived_parts(&meta, Bytes::from(serde_json::to_vec(state).unwrap()))
                .unwrap(),
        )
        .await
        .unwrap();
}
pub(crate) async fn fixture() -> (
    tempfile::TempDir,
    NodeConfig,
    SessionId,
    crate::store::SegRef,
    crate::store::SegRef,
    crate::store::SegRef,
    i64,
) {
    let data = tempfile::tempdir().unwrap();
    std::fs::set_permissions(data.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::write(data.path().join("everruns.lock"), b"").unwrap();
    let cache = data.path().join("agentd/node");
    std::fs::create_dir_all(&cache).unwrap();
    let root = data.path().join("store");
    std::fs::create_dir(&root).unwrap();
    let store = Store::open(url::Url::from_directory_path(&root).unwrap().as_str()).unwrap();
    let members = BTreeMap::from([(1, "127.0.0.1:1".to_owned())]);
    let topology = crate::cluster::Topology {
        directory_shard: 0,
        shards: BTreeMap::from([(0, members.clone())]),
    };
    std::fs::write(
        data.path().join("agentd/topology.json"),
        serde_json::to_vec(&topology).unwrap(),
    )
    .unwrap();
    std::fs::set_permissions(
        data.path().join("agentd/topology.json"),
        std::fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    let session = SessionId::new();
    let other = SessionId::new();
    let needed = pack(&store, session).await;
    let current = pack(&store, session).await;
    let orphan = pack(&store, other).await;
    let start = crate::node::now_ms() - 2 * 86_400_000;
    let mut state = ShardState {
        last_applied: Some(row(0, Command::FeedAcked { through: (0, 0) }).log_id),
        incarnation: 3,
        active_protocol_version: 5,
        clock_ms: start,
        membership: openraft::StoredMembership::new(
            Some(row(0, Command::FeedAcked { through: (0, 0) }).log_id),
            openraft::Membership::new(
                vec![std::collections::BTreeSet::from([1])],
                BTreeMap::from([(
                    1,
                    openraft::BasicNode {
                        addr: members[&1].clone(),
                    },
                )]),
            ),
        ),
        sessions: std::collections::HashMap::from([(session, SessionState::default())]),
        ..Default::default()
    };
    archive(&store, &state, "old-base").await;
    let rows = vec![
        row(
            1,
            Command::Stored {
                session,
                seg: needed,
            },
        ),
        row(
            2,
            Command::Reserve {
                session: other,
                now_ms: start + 3_600_000,
            },
        ),
        row(
            3,
            Command::Import {
                session,
                image: Box::new(SessionState {
                    generation: 1,
                    segments: vec![current],
                    ..Default::default()
                }),
            },
        ),
        row(
            4,
            Command::Reserve {
                session: other,
                now_ms: start + 6 * 3_600_000,
            },
        ),
        row(
            5,
            Command::BumpProtocol {
                version: 6,
                members: vec![1],
            },
        ),
    ];
    for entry in &rows {
        state.last_applied = Some(entry.log_id);
        let result = state.apply(
            match &entry.payload {
                openraft::EntryPayload::Normal(command) => command.clone(),
                _ => unreachable!(),
            },
            &mut Vec::new(),
        );
        assert!(!matches!(
            result,
            crate::state::Response::Rejected { .. } | crate::state::Response::Frozen
        ));
    }
    assert_eq!(state.sessions[&session].segments, [current]);
    store
        .put_log(0, 3, 1, 5, serde_json::to_vec(&rows).unwrap())
        .await
        .unwrap();
    archive(&store, &state, "stopped-base").await;
    let shared = crate::sm::Shared::new(store.clone(), 0);
    let mut machine =
        crate::sm::StateMachine::open(cache.join("snapshots"), shared.clone()).unwrap();
    *shared.state.write() = state;
    shared.applied.send_replace(5);
    machine.build_snapshot().await.unwrap();
    drop(machine);
    drop(shared);
    let cfg = NodeConfig {
        shard: 0,
        node_id: 1,
        members,
        data_dir: cache,
        store,
        memory_budget: 1 << 30,
        memory_limit: 0,
        raft_port_offset: 0,
        unload_idle: None,
        max_turns_per_node: 64,
        pressure_turns: 1024,
        snapshot_every: 100_000,
        keep_log: 256,
        executors: Default::default(),
        control_plane: None,
        services: Default::default(),
    };
    (data, cfg, session, needed, current, orphan, start)
}

/// A real initial preparation, deliberately not seeded or registered. The CLI
/// layer owns operator-entrypoint tests; storage never calls back into it.
pub(crate) async fn unstarted_fixture()
-> (tempfile::TempDir, NodeConfig, SessionId, uuid::Uuid, u64) {
    let (data, cfg, session, _, _, _, _) = fixture().await;
    let previous = uuid::Uuid::new_v4();
    let target = data.path().join(format!("store/.native-v2-{previous}"));
    let inspection = data.path().join("inspection");
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&inspection)
        .unwrap();
    let source = LegacySource::inspect(data.path(), &inspection, 1 << 30)
        .await
        .unwrap();
    let old_tip = source.committed().index;
    let uri = format!(
        "native-v2+{}",
        url::Url::from_directory_path(&target).unwrap()
    );
    let stage = StagedLegacy::prepare(source, &uri, 1 << 20).await.unwrap();
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(data.path().join(format!("agentd/.native-node-{previous}")))
        .unwrap();
    drop(stage);
    (data, cfg, session, previous, old_tip)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn imported_history_survives_cold_capture_and_expires_only_after_real_replacement() {
    let (data, mut cfg, session, needed, current, orphan, start) = fixture().await;
    let source_store = cfg.store.clone();
    let inspection = data.path().join("inspection");
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&inspection)
        .unwrap();
    let source = LegacySource::inspect(data.path(), &inspection, 1 << 30)
        .await
        .unwrap();
    let operation = uuid::Uuid::new_v4();
    let root = data.path().join(format!("store/.native-v2-{operation}"));
    let uri = format!(
        "native-v2+{}",
        url::Url::from_directory_path(&root).unwrap()
    );
    let stage = StagedLegacy::prepare(source, &uri, 1 << 20).await.unwrap();
    let cache = data.path().join(format!("agentd/.native-node-{operation}"));
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&cache)
        .unwrap();
    let seeded = stage.seed(&cache).await.unwrap();
    seeded.map_cache(data.path(), operation, false).unwrap();
    let primary = seeded
        .finish_stock(
            data.path(),
            operation,
            &format!("native-v2+file:///data/store/.native-v2-{operation}"),
        )
        .unwrap();
    let capture = tempfile::tempdir().unwrap();
    std::fs::set_permissions(capture.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let lease = primary
        .capture_backup(capture.path(), 32 << 20)
        .await
        .unwrap();
    let cold = tempfile::tempdir().unwrap();
    std::fs::set_permissions(cold.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    crate::storage::custody::migration_clone::cow_tree_into(
        &root,
        cold.path(),
        &[".custody"],
        200_000,
        200 << 30,
    )
    .unwrap();
    let cold_capture = cold.path().join(".custody/backup-current");
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&cold_capture)
        .unwrap();
    crate::storage::custody::migration_clone::cow_tree_into(
        capture.path(),
        &cold_capture,
        &[],
        100,
        32 << 20,
    )
    .unwrap();
    drop((lease, capture));
    assert!(!cold.path().join("agentd").exists());
    let reader = NativeBackupReader::open(cold.path(), &cold_capture).unwrap();
    let old = reader.restore_at(0, start + 3 * 3_600_000).await.unwrap();
    assert_eq!(old.last, 2);
    assert_eq!(old.state.sessions[&session].segments, [needed]);
    assert_eq!(
        Store::open(url::Url::from_directory_path(cold.path()).unwrap().as_str())
            .unwrap()
            .load(session, &[needed], 1, 1)
            .await
            .unwrap()
            .len(),
        1
    );
    // Both a valid resealed replacement and unchanged-header body corruption
    // must fail before a recovered state is returned. Only this cold fixture
    // is modified; the preserved parent and live migration target are intact.
    let selected = old.from.clone().unwrap();
    let cold_raw = Store::native_local(cold.path()).unwrap();
    let original = cold_raw.get(selected.key.clone()).await.unwrap();
    let meta = crate::sm::Meta {
        last_log_id: Some(row(selected.index, Command::FeedAcked { through: (0, 0) }).log_id),
        last_membership: old.state.membership.clone(),
        snapshot_id: "old-base".into(),
    };
    let mut changed = cold_raw.read_snapshot_state(&selected).await.unwrap();
    changed.clock_ms += 1;
    let parts =
        crate::sm::archived_parts(&meta, Bytes::from(serde_json::to_vec(&changed).unwrap()))
            .unwrap();
    let mut resealed = Vec::new();
    for part in parts {
        resealed.extend_from_slice(&part);
    }
    cold_raw
        .inner
        .put(&selected.key, resealed.into())
        .await
        .unwrap();
    assert!(reader.restore_at(0, start + 3 * 3_600_000).await.is_err());
    let split = original.iter().position(|b| *b == b'\n').unwrap() + 1;
    let mut corrupt = original[..split].to_vec();
    corrupt.extend_from_slice(&serde_json::to_vec(&changed).unwrap());
    cold_raw
        .inner
        .put(&selected.key, corrupt.into())
        .await
        .unwrap();
    assert!(reader.restore_at(0, start + 3 * 3_600_000).await.is_err());
    drop((old, reader));
    let window = Duration::from_secs(7 * 24 * 3600);
    let collection_now = crate::node::now_ms()
        + i64::try_from(
            (window + crate::packs::PACK_GRACE + Duration::from_secs(24 * 3600)).as_millis(),
        )
        .unwrap();
    // No fresh archive: collect a real orphan, preserving the old WAL pack.
    let catalog = crate::storage::custody::catalog::Catalog::open(&root.join(".custody"))
        .unwrap()
        .scoped(0, 3);
    let raw = Store::native_local(&root).unwrap();
    let first = crate::storage::custody::collector::packs(&catalog, &raw, window, collection_now)
        .await
        .unwrap();
    assert!(
        first.skipped.is_none(),
        "qualified import must not defer all reclamation"
    );
    assert_eq!(first.deleted, 1);
    assert!(
        raw.inner
            .head(&raw.pack_key(orphan.pack.unwrap()))
            .await
            .is_err()
    );
    assert!(
        raw.inner
            .head(&raw.pack_key(needed.pack.unwrap()))
            .await
            .is_ok()
    );
    cfg.data_dir = data.path().join("agentd/node");
    cfg.store = primary.view().unwrap();
    let node = Node::start(cfg, Arc::new(StandardHost::new()))
        .await
        .unwrap();
    node.raft
        .wait(Some(Duration::from_secs(5)))
        .current_leader(1, "native history writer")
        .await
        .unwrap();
    let response = crate::api::router(node.clone())
        .oneshot(
            Request::post("/shard/propose")
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::to_vec(&Command::Reserve {
                        session: SessionId::new(),
                        now_ms: 0,
                    })
                    .unwrap(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), axum::http::StatusCode::OK);
    let body = axum::body::to_bytes(response.into_body(), 4096)
        .await
        .unwrap();
    let index = serde_json::from_slice::<crate::node::Proposed>(&body)
        .unwrap()
        .index;
    node.shipper
        .flush(index, 3, || *node.shared.applied.borrow())
        .await
        .unwrap();
    let state = node.shared.state.read().clone();
    assert!(index > 4);
    assert!(
        state.clock_ms > start + 6 * 3_600_000,
        "the real RPC must advance the observed clock, not trust the caller timestamp"
    );
    for _ in 0..4 {
        crate::storage::custody::migration_stage::stage_initial_base(
            &catalog,
            &raw,
            &state,
            uuid::Uuid::new_v4(),
            1 << 20,
        )
        .await
        .unwrap();
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    let collected = node
        .custody
        .as_ref()
        .unwrap()
        .collect(window, collection_now, true)
        .await
        .unwrap();
    assert!(collected.snapshots > 0);
    assert!(
        raw.inner
            .head(&raw.pack_key(needed.pack.unwrap()))
            .await
            .is_err(),
        "expired legacy-only pack must be reclaimed"
    );
    assert!(
        raw.inner
            .head(&raw.pack_key(current.pack.unwrap()))
            .await
            .is_ok()
    );
    assert!(
        source_store
            .inner
            .head(&source_store.pack_key(needed.pack.unwrap()))
            .await
            .is_ok(),
        "the preserved original must remain unchanged"
    );
    let captured = tempfile::tempdir().unwrap();
    std::fs::set_permissions(captured.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let lease = primary
        .capture_backup(captured.path(), 32 << 20)
        .await
        .unwrap();
    let reader = NativeBackupReader::open(&root, captured.path()).unwrap();
    assert_eq!(
        reader.restore_prefix(0).await.unwrap().state.sessions[&session].segments,
        [current]
    );
    assert!(reader.restore_at(0, start + 3 * 3_600_000).await.is_err());
    drop((reader, lease));
    let repeated = node
        .custody
        .as_ref()
        .unwrap()
        .collect(window, collection_now, true)
        .await
        .unwrap();
    assert_eq!(repeated.packs, 0);
    drop(node);
}
