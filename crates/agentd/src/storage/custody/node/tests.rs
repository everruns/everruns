//! Actual Node/API and native network fixtures. Synthetic data only; no engine
//! execution, provider traffic, background maintenance or external services.
use super::*;
use crate::{node::Node, state::Command};
use axum::{body::Body, http::Request};
use std::{collections::BTreeMap, sync::Arc};
use tower::ServiceExt;

fn private_dir() -> tempfile::TempDir {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    dir
}

fn config(directory: &Path, store: Store, node: u64, members: BTreeMap<u64, String>) -> NodeConfig {
    NodeConfig {
        shard: 0,
        node_id: node,
        members,
        data_dir: directory.to_path_buf(),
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
    }
}
fn store(primary: &Path) -> Store {
    Store::open(url::Url::from_directory_path(primary).unwrap().as_str())
        .unwrap()
        .with_archive_encoding(crate::store::ArchiveEncoding::Zstd)
        .unwrap()
}
async fn start(catalog: Catalog, cfg: NodeConfig) -> Arc<Node> {
    let storage = NodeStorage::prepare(catalog, &cfg).await.unwrap();
    Node::start_guarded(cfg, Arc::new(crate::StandardHost::new()), storage)
        .await
        .unwrap()
}

#[test]
fn local_marker_is_exclusive_strict_and_cannot_adopt_a_legacy_cache() {
    let dir = private_dir();
    let identity = ([1; 16], 1, [2; 32], [0; 12], 1);
    let first = local(dir.path(), identity).unwrap();
    assert!(local(dir.path(), identity).is_err());
    drop(first);
    drop(local(dir.path(), identity).unwrap());
    for changed in [
        ([3; 16], 1, [2; 32], [0; 12], 1),
        ([1; 16], 1, [3; 32], [0; 12], 1),
        ([1; 16], 1, [2; 32], [0; 12], 2),
        ([1; 16], 2, [2; 32], [0; 12], 1),
    ] {
        assert!(local(dir.path(), changed).is_err());
    }
    std::fs::write(dir.path().join("native-node-v1.json"), b"{unfinished").unwrap();
    assert!(local(dir.path(), identity).is_err());
    let legacy = tempfile::tempdir().unwrap();
    std::fs::create_dir(legacy.path().join("wal")).unwrap();
    assert!(local(legacy.path(), identity).is_err());
    assert!(!legacy.path().join("native-node-v1.lock").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn actual_node_api_archives_and_restores_without_any_original_local_files() {
    let primary = tempfile::tempdir().unwrap();
    let data = private_dir();
    let catalog = Catalog::create(&primary.path().join(".custody"))
        .unwrap()
        .scoped(0, 0);
    let cfg = config(
        data.path(),
        store(primary.path()),
        1,
        BTreeMap::from([(1, "127.0.0.1:1".into())]),
    );
    let node = start(catalog.clone(), cfg.clone()).await;
    node.bootstrap().await.unwrap();
    node.raft
        .wait(Some(Duration::from_secs(5)))
        .current_leader(1, "native Node elected")
        .await
        .unwrap();
    assert!(node.wal.custody().unwrap().actor().is_some());
    assert!(node.shared.custody_checkpoints.get().is_some());
    let session = everruns_contracts::typed_id::SessionId::new();
    let mut event = everruns_core::events::Event::new(
        session,
        Default::default(),
        everruns_core::events::SessionActivatedData {
            turn_id: everruns_contracts::typed_id::TurnId::new(),
            input_message_id: everruns_contracts::typed_id::MessageId::new(),
        },
    );
    event.sequence = Some(1);
    let mut pack = crate::packs::PackBuilder::new(crate::packs::PackId::new(0, 0, 1));
    let segment = pack.add(&[event], 0).unwrap();
    node.shared.store.put_pack(pack).await.unwrap();
    let command = Command::Import {
        session,
        image: Box::new(crate::state::SessionState {
            generation: 1,
            segments: vec![segment],
            definition: Arc::new(serde_json::json!({"synthetic":"native Node"})),
            ..Default::default()
        }),
    };
    let response = crate::api::router(node.clone())
        .oneshot(
            Request::post("/shard/propose")
                .header("content-type", "application/json")
                .body(Body::from(serde_json::to_vec(&command).unwrap()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), axum::http::StatusCode::OK);
    let bytes = axum::body::to_bytes(response.into_body(), 4096)
        .await
        .unwrap();
    let proposed: crate::node::Proposed = serde_json::from_slice(&bytes).unwrap();
    assert!(proposed.index > 0);
    assert_eq!(
        node.shared.state.read().sessions[&session].segments,
        [segment]
    );
    node.shared.set_leading(true);
    node.raft.trigger().snapshot().await.unwrap();
    let checkpoints = node.shared.custody_checkpoints.get().unwrap();
    tokio::time::timeout(Duration::from_secs(8), async {
        while !checkpoints.covered(proposed.index).await.unwrap() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let (_, last) = node
        .propose(Command::FeedAcked { through: (73, 0) })
        .await
        .unwrap();
    node.shipper
        .flush(last, 0, || *node.shared.applied.borrow())
        .await
        .unwrap();
    node.shared.set_leading(false);
    node.raft.shutdown().await.unwrap();
    drop(node);
    assert!(
        Node::start(cfg.clone(), Arc::new(crate::StandardHost::new()))
            .await
            .is_err(),
        "the ordinary legacy path cannot silently open a native cache"
    );
    data.close().unwrap();
    let frozen = catalog.freeze().await.unwrap();
    let view = backend::guarded(
        &cfg.store,
        &Catalog::open(&primary.path().join(".custody")).unwrap(),
    )
    .unwrap();
    for _ in 0..2 {
        let restored = frozen.restore_prefix(&cfg.store).await.unwrap();
        assert_eq!(restored.last, last);
        assert_eq!(restored.state.feed.acked, (73, 0));
        assert_eq!(restored.state.sessions[&session].segments, [segment]);
        assert_eq!(view.load(session, &[segment], 1, 1).await.unwrap().len(), 1);
    }
    // A missing FINAL range is not a quiet shard: the independent catalogue
    // still witnesses its successful publication. Preserve and put back only
    // this disposable fixture's WAL, then prove repeat recovery.
    let log = primary.path().join("shards/0/log");
    let preserved = primary.path().join("fixture-preserved-log");
    std::fs::rename(&log, &preserved).unwrap();
    assert!(frozen.restore_prefix(&cfg.store).await.is_err());
    std::fs::rename(preserved, log).unwrap();
    assert_eq!(frozen.restore_prefix(&cfg.store).await.unwrap().last, last);
    assert!(catalog.actor(1).await.is_err());
    frozen.abort().await.unwrap();
    drop(view);
    let replacement = private_dir();
    let fresh_cfg = config(
        replacement.path(),
        store(primary.path()),
        1,
        cfg.members.clone(),
    );
    let prepared = NodeStorage::prepare(
        Catalog::open(&primary.path().join(".custody"))
            .unwrap()
            .scoped(0, 0),
        &fresh_cfg,
    )
    .await
    .unwrap();
    let fresh =
        Node::start_guarded(fresh_cfg, Arc::new(crate::StandardHost::new()), prepared).await;
    if let Ok(node) = &fresh {
        node.raft.shutdown().await.unwrap();
    }
    assert!(
        fresh.is_err(),
        "known voter with a lost cache must require verified seed before serving/voting"
    );
    assert!(
        NodeStorage::prepare(catalog.scoped(0, 1), &cfg)
            .await
            .is_err()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn guarded_rebuild_writer_renews_real_primary_state_and_reuses_durable_archive() {
    let primary = tempfile::tempdir().unwrap();
    let data = private_dir();
    let catalog = Catalog::create(&primary.path().join(".custody"))
        .unwrap()
        .scoped(0, 0);
    let cfg = config(
        data.path(),
        store(primary.path()),
        9,
        BTreeMap::from([(9, "127.0.0.1:1".into())]),
    );
    let members = BTreeMap::from([(1, "127.0.0.1:1".into())]);
    let node = start(catalog.clone(), cfg.clone()).await;
    node.bootstrap().await.unwrap();
    node.raft
        .wait(Some(Duration::from_secs(5)))
        .current_leader(9, "rebuild writer elected")
        .await
        .unwrap();
    let session = everruns_contracts::typed_id::SessionId::new();
    let mut event = everruns_core::events::Event::new(
        session,
        Default::default(),
        everruns_core::events::SessionActivatedData {
            turn_id: everruns_contracts::typed_id::TurnId::new(),
            input_message_id: everruns_contracts::typed_id::MessageId::new(),
        },
    );
    event.sequence = Some(1);
    let mut pack = crate::packs::PackBuilder::new(crate::packs::PackId::new(0, 0, 1));
    let segment = pack.add(&[event], 0).unwrap();
    node.shared.store.put_pack(pack).await.unwrap();
    let mut image = crate::state::SessionState {
        tenant: Some("synthetic".into()),
        generation: 1,
        branch: 7,
        segments: vec![segment],
        definition: Arc::new(serde_json::json!({"synthetic":"bounded rebuild"})),
        ..Default::default()
    };
    image.authority.fence = 100;
    let (_, imported) = node
        .propose(Command::Import {
            session,
            image: Box::new(image),
        })
        .await
        .unwrap();
    // A real interrupted multipart import owns a distinct durable pack even
    // though its first admitted frame cannot yet expose the session.
    let pending_session = everruns_contracts::typed_id::SessionId::new();
    let mut pending_pack = crate::packs::PackBuilder::new(crate::packs::PackId::new(0, 0, 2));
    let mut pending_event = everruns_core::events::Event::new(
        pending_session,
        Default::default(),
        everruns_core::events::SessionActivatedData {
            turn_id: everruns_contracts::typed_id::TurnId::new(),
            input_message_id: everruns_contracts::typed_id::MessageId::new(),
        },
    );
    pending_event.sequence = Some(1);
    let pending_segment = pending_pack.add(&[pending_event.clone()], 0).unwrap();
    node.shared.store.put_pack(pending_pack).await.unwrap();
    let producer = node.wal.custody().unwrap().producer(
        cfg.store.clone(),
        node.raft.clone(),
        node.raft_threads.handle(),
    );
    let frames: Vec<_> = producer
        .prepare(Command::Import {
            session: pending_session,
            image: Box::new(crate::state::SessionState {
                generation: 1,
                segments: vec![pending_segment],
                definition: Arc::new(serde_json::json!({"synthetic":"x".repeat(40_000)})),
                ..Default::default()
            }),
        })
        .await
        .unwrap()
        .collect();
    assert!(frames.len() > 1);
    let pending_id = match &frames[0] {
        Command::Part { id, .. } => *id,
        _ => panic!("expected multipart"),
    };
    let (_, prefix) = producer.write(frames[0].clone()).await.unwrap();
    drop(producer);
    assert!(prefix > imported);
    assert!(node.shared.state.read().parts.contains_key(&pending_id));
    assert!(
        !node
            .shared
            .state
            .read()
            .sessions
            .contains_key(&pending_session)
    );
    let mut orphan = crate::packs::PackBuilder::new(crate::packs::PackId::new(0, 0, 3));
    let orphan_segment = orphan.add(&[pending_event], 0).unwrap();
    cfg.store.put_pack(orphan).await.unwrap();
    let now = crate::node::now_ms();
    for reference in [segment, pending_segment, orphan_segment] {
        let path = cfg
            .store
            .local_archives
            .as_ref()
            .unwrap()
            .path_to_filesystem(&cfg.store.pack_key(reference.pack.unwrap()))
            .unwrap();
        std::fs::File::open(path)
            .unwrap()
            .set_modified(
                std::time::UNIX_EPOCH + Duration::from_millis((now - 8 * 86_400_000) as u64),
            )
            .unwrap();
    }
    node.shipper
        .flush(prefix, 0, || *node.shared.applied.borrow())
        .await
        .unwrap();
    let old_clock = node.shared.state.read().clock_ms;
    node.shared.set_leading(true);
    node.raft.trigger().snapshot().await.unwrap();
    tokio::time::timeout(Duration::from_secs(8), async {
        while !node
            .shared
            .custody_checkpoints
            .get()
            .unwrap()
            .covered(prefix)
            .await
            .unwrap()
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let (_, last) = node
        .propose(Command::Reserve {
            session: everruns_contracts::typed_id::SessionId::new(),
            now_ms: old_clock + 100,
        })
        .await
        .unwrap();
    node.shipper
        .flush(last, 0, || *node.shared.applied.borrow())
        .await
        .unwrap();
    node.shared.set_leading(false);
    let fence = node.shared.state.read().sessions[&session].authority.fence;
    let old_branch = node.shared.state.read().sessions[&session].branch;
    node.raft.shutdown().await.unwrap();
    drop(node);
    data.close().unwrap();
    let frozen = catalog.freeze().await.unwrap();
    assert!(
        frozen
            .prepare_rebuild(&cfg.store, &members, 128)
            .await
            .is_err(),
        "encoded source must obey its body byte budget"
    );
    assert!(catalog.actor(1).await.is_err());
    let prepared = catalog
        .resume_frozen()
        .await
        .unwrap()
        .prepare_rebuild(&cfg.store, &members, 1 << 20)
        .await
        .unwrap();
    assert_eq!(prepared.excluded_partial_assemblies, Some(1));
    let copy = prepared.copy.clone();
    let plan = prepared.plan.clone();
    let abandoned_name = prepared.unlinked_attempt_for_test().unwrap();
    {
        let preview = prepared.preview().await.unwrap();
        let restored = &preview.state.sessions[&session];
        assert_eq!(preview.state.incarnation, 2);
        assert_eq!(restored.authority.fence, fence + crate::restore::FENCE_GAP);
        assert_eq!(restored.branch, plan.branch);
        assert_ne!(restored.branch, old_branch);
        assert!(crate::state::mutable_recovery::blocked(restored));
        assert_eq!(restored.segments, [segment]);
        assert_eq!(
            cfg.store
                .load(session, &restored.segments, 1, 1)
                .await
                .unwrap()
                .len(),
            1
        );
    }
    let ordinary = backend::guarded(
        &cfg.store,
        &Catalog::open(&primary.path().join(".custody")).unwrap(),
    )
    .unwrap();
    assert_eq!(ordinary.snapshot_copies(0).await.unwrap().len(), 1);
    let old = crate::restore::state_at_known_tip(
        &ordinary,
        0,
        crate::restore::ShippedTip {
            incarnation: 0,
            last_index: last,
        },
    )
    .await
    .unwrap();
    assert_eq!(old.state.sessions[&session].authority.fence, fence);
    assert_eq!(old.state.sessions[&session].branch, old_branch);
    drop(prepared);
    let resumed = catalog
        .resume_frozen()
        .await
        .unwrap()
        .prepare_rebuild(&cfg.store, &members, 1 << 20)
        .await
        .unwrap();
    assert_eq!(
        resumed.copy, copy,
        "retry selects verified durable bytes, not another serialization"
    );
    assert!(resumed.plan == plan);
    assert_eq!(
        resumed.excluded_partial_assemblies, None,
        "unknown without replay is not reported as zero"
    );
    assert_eq!(cfg.store.snapshot_copies(0).await.unwrap().len(), 2);
    let cache = private_dir();
    let seeds = BTreeMap::from([(1, cache.path().to_path_buf())]);
    assert!(
        resumed
            .seed_interrupted_after_snapshot(&seeds)
            .await
            .is_err()
    );
    let current = cache.path().join("snapshots/current.snap");
    let before = std::fs::metadata(&current).unwrap();
    let retry = catalog
        .resume_frozen()
        .await
        .unwrap()
        .prepare_rebuild(&cfg.store, &members, 1 << 20)
        .await
        .unwrap();
    let seeded = retry.seed(&seeds).await.unwrap();
    assert_eq!(seeded.seeded_nodes(), 1);
    assert_eq!(seeded.preview().await.unwrap().state.incarnation, 2);
    let (meta, file) = crate::sm::open_snapshot_file(&cache.path().join("snapshots"))
        .unwrap()
        .unwrap();
    let local = crate::sm::decode_archived_reader(std::io::BufReader::new(file)).unwrap();
    assert_eq!(meta.last_log_id, Some(plan.log));
    assert_eq!(local.incarnation, 2);
    assert_eq!(
        local.sessions[&session].authority.fence,
        fence + crate::restore::FENCE_GAP
    );
    let cfg_seed = config(cache.path(), cfg.store.clone(), 1, members.clone());
    assert!(
        NodeStorage::prepare(catalog.clone().scoped(0, 2), &cfg_seed)
            .await
            .is_err(),
        "a seed is not activation"
    );
    drop(seeded);
    let retry = catalog
        .resume_frozen()
        .await
        .unwrap()
        .prepare_rebuild(&cfg.store, &members, 1 << 20)
        .await
        .unwrap();
    let seeded = retry.seed(&seeds).await.unwrap();
    use std::os::unix::fs::MetadataExt;
    assert_eq!(
        std::fs::metadata(&current).unwrap().ino(),
        before.ino(),
        "verified current seed is never overwritten on retry"
    );
    drop(seeded);
    // Unexpected WAL bytes are not an interrupted empty-vote seed. Refuse
    // before Wal::open can recover/truncate anything; preserve this fixture.
    let segment_file = cache.path().join("wal").join(format!("{:020}.seg", 0));
    use std::io::Write;
    std::fs::OpenOptions::new()
        .append(true)
        .open(&segment_file)
        .unwrap()
        .write_all(b"x")
        .unwrap();
    let retry = catalog
        .resume_frozen()
        .await
        .unwrap()
        .prepare_rebuild(&cfg.store, &members, 1 << 20)
        .await
        .unwrap();
    assert!(retry.seed(&seeds).await.is_err());
    assert_eq!(std::fs::read(&segment_file).unwrap(), b"x");
    let fresh = private_dir();
    let retry = catalog
        .resume_frozen()
        .await
        .unwrap()
        .prepare_rebuild(&cfg.store, &members, 1 << 20)
        .await
        .unwrap();
    let seeded = retry
        .seed(&BTreeMap::from([(1, fresh.path().to_path_buf())]))
        .await
        .unwrap();
    assert_eq!(seeded.seeded_nodes(), 1);
    let active = seeded.activate().await.unwrap();
    let ordinary_uncertain = active
        .catalog
        .unrelated_pending_for_test(&cfg.store, &copy)
        .unwrap();
    assert_eq!(active.seeded, 1);
    assert_eq!(active.plan.incarnation, 2);
    assert_eq!(active.copy, copy);
    assert!(
        catalog.actor(9).await.is_err(),
        "closed original scope cannot return as a writer"
    );
    assert!(
        catalog.resume_frozen().await.is_err(),
        "completed handoff must be read back, never blindly repeated"
    );
    let node = start(
        active.catalog.clone(),
        config(fresh.path(), cfg.store.clone(), 1, members),
    )
    .await;
    node.bootstrap().await.unwrap();
    node.raft
        .wait(Some(Duration::from_secs(5)))
        .current_leader(1, "rebuilt Node elected")
        .await
        .unwrap();
    assert_eq!(node.shared.state.read().incarnation, 2);
    assert!(node.shared.state.read().parts.is_empty());
    let producer = node.wal.custody().unwrap().producer(
        cfg.store.clone(),
        node.raft.clone(),
        node.raft_threads.handle(),
    );
    assert!(
        producer.write(frames[1].clone()).await.is_err(),
        "closed-scope multipart cannot return"
    );
    drop(producer);
    assert!(node.raft.metrics().borrow().current_term > plan.log.leader_id.term);
    let response = crate::api::router(node.clone())
        .oneshot(
            Request::post("/shard/propose")
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::to_vec(&Command::FeedAcked { through: (91, 0) }).unwrap(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), axum::http::StatusCode::OK);
    let bytes = axum::body::to_bytes(response.into_body(), 4096)
        .await
        .unwrap();
    let admitted: crate::node::Proposed = serde_json::from_slice(&bytes).unwrap();
    assert!(admitted.index > plan.log.index);
    assert_eq!(node.shared.state.read().feed.acked, (91, 0));
    node.shipper
        .flush(admitted.index, 2, || *node.shared.applied.borrow())
        .await
        .unwrap();
    node.raft.shutdown().await.unwrap();
    drop(node);
    let view = backend::guarded(
        &cfg.store,
        &Catalog::open(&primary.path().join(".custody")).unwrap(),
    )
    .unwrap();
    let replayed = crate::restore::state_at_known_tip(
        &view,
        0,
        crate::restore::ShippedTip {
            incarnation: 2,
            last_index: admitted.index,
        },
    )
    .await
    .unwrap();
    assert_eq!(replayed.state.feed.acked, (91, 0));
    assert_eq!(replayed.state.sessions[&session].segments, [segment]);
    assert!(replayed.state.parts.is_empty());
    let window = Duration::from_secs(7 * 86400);
    super::super::collector::bases(&active.catalog, &cfg.store, window, now + 6 * 86_400_000)
        .await
        .unwrap();
    let swept =
        super::super::collector::packs(&active.catalog, &cfg.store, window, now + 6 * 86_400_000)
            .await
            .unwrap();
    assert_eq!(
        swept.deleted, 1,
        "only actual orphan is reclaimable inside the closed restore window"
    );
    assert!(
        !Catalog::open(&primary.path().join(".custody"))
            .unwrap()
            .has_base_for_test(&abandoned_name)
            .unwrap(),
        "completed handoff must release its unlinked same-index attempt"
    );
    assert!(
        active
            .catalog
            .has_base_for_test(&ordinary_uncertain)
            .unwrap(),
        "handoff receipt must not discharge a live publisher's different-owner uncertainty"
    );
    let historical = crate::restore::state_at(&view, 0, Some(old_clock))
        .await
        .unwrap();
    assert!(historical.state.parts.contains_key(&pending_id));
    assert!(!historical.state.sessions.contains_key(&pending_session));
    super::super::collector::bases(&active.catalog, &cfg.store, window, now + 9 * 86_400_000)
        .await
        .unwrap();
    let swept =
        super::super::collector::packs(&active.catalog, &cfg.store, window, now + 9 * 86_400_000)
            .await
            .unwrap();
    assert_eq!(
        swept.deleted, 1,
        "closed multipart pack must eventually be physically reclaimed"
    );
    assert!(
        active
            .catalog
            .has_base_for_test(&ordinary_uncertain)
            .unwrap(),
        "age is not a failed live publication receipt"
    );
    let replayed = crate::restore::state_at_known_tip(
        &view,
        0,
        crate::restore::ShippedTip {
            incarnation: 2,
            last_index: admitted.index,
        },
    )
    .await
    .unwrap();
    assert!(replayed.state.parts.is_empty());
    assert_eq!(
        cfg.store
            .load(session, &replayed.state.sessions[&session].segments, 1, 1)
            .await
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_rebuild_intent_survives_retry_and_cannot_thaw_after_arming() {
    let primary = tempfile::tempdir().unwrap();
    let data = private_dir();
    let catalog = Catalog::create(&primary.path().join(".custody"))
        .unwrap()
        .scoped(0, 0);
    let cfg = config(
        data.path(),
        store(primary.path()),
        1,
        BTreeMap::from([(1, "127.0.0.1:1".into())]),
    );
    let node = start(catalog.clone(), cfg.clone()).await;
    node.bootstrap().await.unwrap();
    node.raft
        .wait(Some(Duration::from_secs(5)))
        .current_leader(1, "rebuild fixture elected")
        .await
        .unwrap();
    let (_, last) = node
        .propose(Command::FeedAcked { through: (30, 0) })
        .await
        .unwrap();
    node.shipper
        .flush(last, 0, || *node.shared.applied.borrow())
        .await
        .unwrap();
    node.raft.shutdown().await.unwrap();
    drop(node);
    data.close().unwrap();

    // A plan that has not armed any mutation can still be explicitly aborted.
    let frozen = catalog.freeze().await.unwrap();
    let plan = frozen.plan_rebuild(&cfg.members).await.unwrap();
    let retry = frozen.plan_rebuild(&cfg.members).await.unwrap();
    assert!(
        plan == retry,
        "retry must retain branch, cutoff and target incarnation"
    );
    assert_eq!(plan.incarnation, 2);
    assert_eq!(plan.log.index, last);
    assert!(
        frozen
            .plan_rebuild(&BTreeMap::from([(2, "127.0.0.1:2".into())]))
            .await
            .is_err()
    );
    drop(frozen);
    assert!(catalog.actor(1).await.is_err());
    let frozen = catalog.resume_frozen().await.unwrap();
    assert!(frozen.plan_rebuild(&cfg.members).await.unwrap() == plan);
    frozen.abort().await.unwrap();

    let frozen = catalog.freeze().await.unwrap();
    let plan = frozen.plan_rebuild(&cfg.members).await.unwrap();
    assert!(frozen.target_catalog(&plan).await.is_err());
    frozen.arm_rebuild(&plan).await.unwrap();
    frozen.arm_rebuild(&plan).await.unwrap(); // Idempotent, no fabricated dispatch.
    drop(frozen);
    let frozen = catalog.resume_frozen().await.unwrap();
    assert!(frozen.plan_rebuild(&cfg.members).await.unwrap() == plan);
    let target = frozen.target_catalog(&plan).await.unwrap();
    let mut staged = frozen.restore_prefix(&cfg.store).await.unwrap().state;
    staged.incarnation = plan.incarnation;
    let target_cache = private_dir();
    let captured = {
        let gate = target.gate().unwrap();
        let context =
            crate::storage::custody::snapshot::prepare(&gate, 0, &staged, 100, 10, 1024).unwrap();
        drop(gate);
        context
            .write(
                target_cache.path(),
                &crate::sm::Meta {
                    last_log_id: staged.last_applied,
                    last_membership: staged.membership.clone(),
                    snapshot_id: plan.owner.to_string(),
                },
            )
            .unwrap()
    };
    let copy = crate::storage::custody::publication::snapshot(&target, &cfg.store, captured)
        .await
        .unwrap();
    let mut invented = staged;
    invented.last_applied = Some(crate::types::LogId::new(
        plan.log.leader_id,
        plan.log.index + 1,
    ));
    let invalid = {
        let gate = target.gate().unwrap();
        let context =
            crate::storage::custody::snapshot::prepare(&gate, 0, &invented, 100, 10, 1024).unwrap();
        drop(gate);
        context
            .write(
                target_cache.path(),
                &crate::sm::Meta {
                    last_log_id: invented.last_applied,
                    last_membership: invented.membership.clone(),
                    snapshot_id: plan.owner.to_string(),
                },
            )
            .unwrap()
    };
    assert!(
        crate::storage::custody::publication::snapshot(&target, &cfg.store, invalid)
            .await
            .is_err(),
        "recovery base cannot invent progress beyond the planned source cutoff"
    );
    let ordinary = backend::guarded(
        &cfg.store,
        &Catalog::open(&primary.path().join(".custody")).unwrap(),
    )
    .unwrap();
    assert!(
        ordinary.snapshot_copies(0).await.unwrap().is_empty(),
        "physical target is not an active recovery input"
    );
    assert!(ordinary.read_snapshot_state(&copy).await.is_err());
    let owned_target = backend::guarded(&cfg.store, &target).unwrap();
    let preview = crate::restore::state_at_known_tip(
        &owned_target,
        0,
        crate::restore::ShippedTip {
            incarnation: plan.incarnation,
            last_index: plan.log.index,
        },
    )
    .await
    .unwrap();
    assert_eq!(preview.state.incarnation, 2);
    assert_eq!(preview.state.feed.acked, (30, 0));
    assert!(
        catalog
            .clone()
            .scoped(0, plan.incarnation)
            .actor(1)
            .await
            .is_err()
    );
    assert!(
        target.actor(1).await.is_err(),
        "owned target preview is not a live-writer capability"
    );
    let attempted = crate::types::Entry {
        log_id: crate::types::LogId::new(plan.log.leader_id, plan.log.index + 1),
        payload: openraft::EntryPayload::Blank,
    };
    let append = AppendCustody::new(target.clone());
    assert!(
        append.validate(std::slice::from_ref(&attempted)).is_err(),
        "recovery target capability must not authorize ordinary WAL appends"
    );
    assert!(
        append
            .publish(&cfg.store, 0, plan.incarnation, vec![attempted])
            .await
            .is_err()
    );
    assert!(
        target
            .gate()
            .unwrap()
            .fixture_prepare([0; 32], [], 1, 1)
            .is_err()
    );
    assert_eq!(
        crate::restore::state_at_known_tip(
            &owned_target,
            0,
            crate::restore::ShippedTip {
                incarnation: plan.incarnation,
                last_index: plan.log.index,
            }
        )
        .await
        .unwrap()
        .last,
        plan.log.index,
        "rejected target write leaves primary prefix unchanged"
    );
    assert_eq!(
        frozen
            .restore_prefix(&cfg.store)
            .await
            .unwrap()
            .state
            .feed
            .acked,
        (30, 0)
    );
    assert!(
        frozen.abort().await.is_err(),
        "an ambiguous target write cannot thaw the old generation"
    );
    assert!(catalog.actor(1).await.is_err());
    // This disposable fixture intentionally ends fenced. No activation API or
    // old-generation fallback is implemented by the intent ledger alone.
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_restart_accepts_current_cache_but_refuses_an_older_copy() {
    // Copy only this tiny synthetic fixture after shutdown. Neither production
    // storage nor an archive body is read by the startup validation itself.
    fn copy_fixture(from: &Path, to: &Path, entries: &mut usize, bytes: &mut u64) {
        for entry in std::fs::read_dir(from).unwrap() {
            let entry = entry.unwrap();
            *entries += 1;
            assert!(*entries <= 64);
            let meta = entry.metadata().unwrap();
            let target = to.join(entry.file_name());
            if meta.is_dir() {
                std::fs::create_dir(&target).unwrap();
                copy_fixture(&entry.path(), &target, entries, bytes);
            } else {
                assert!(meta.is_file());
                *bytes += meta.len();
                assert!(*bytes <= 1 << 20);
                std::fs::copy(entry.path(), &target).unwrap();
            }
        }
    }
    async fn elect(node: &Node) {
        node.bootstrap().await.unwrap();
        node.raft
            .wait(Some(Duration::from_secs(5)))
            .current_leader(1, "restarted native Node elected")
            .await
            .unwrap();
    }
    let primary = tempfile::tempdir().unwrap();
    let data = private_dir();
    let stale = private_dir();
    let catalog = Catalog::create(&primary.path().join(".custody"))
        .unwrap()
        .scoped(0, 0);
    let cfg = config(
        data.path(),
        store(primary.path()),
        1,
        BTreeMap::from([(1, "127.0.0.1:1".into())]),
    );
    let node = start(catalog.clone(), cfg.clone()).await;
    elect(&node).await;
    let (_, first) = node
        .propose(Command::FeedAcked { through: (10, 0) })
        .await
        .unwrap();
    node.shipper
        .flush(first, 0, || *node.shared.applied.borrow())
        .await
        .unwrap();
    node.shared.set_leading(true);
    node.raft.trigger().snapshot().await.unwrap();
    tokio::time::timeout(Duration::from_secs(8), async {
        while !node
            .shared
            .custody_checkpoints
            .get()
            .unwrap()
            .covered(first)
            .await
            .unwrap()
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    node.shared.set_leading(false);
    node.raft.shutdown().await.unwrap();
    drop(node);
    copy_fixture(data.path(), stale.path(), &mut 0, &mut 0);

    let node = start(catalog.clone(), cfg.clone()).await;
    elect(&node).await;
    assert_eq!(node.shared.state.read().feed.acked, (10, 0));
    let (_, last) = node
        .propose(Command::FeedAcked { through: (20, 0) })
        .await
        .unwrap();
    node.shipper
        .flush(last, 0, || *node.shared.applied.borrow())
        .await
        .unwrap();
    node.raft.shutdown().await.unwrap();
    drop(node);

    // This restart has the older local snapshot and the witnessed WAL tail.
    let node = start(catalog.clone(), cfg.clone()).await;
    elect(&node).await;
    assert_eq!(node.shared.state.read().feed.acked, (20, 0));
    node.raft.shutdown().await.unwrap();
    drop(node);
    let stale_cfg = config(stale.path(), store(primary.path()), 1, cfg.members);
    let prepared = NodeStorage::prepare(catalog, &stale_cfg).await.unwrap();
    let reopened =
        Node::start_guarded(stale_cfg, Arc::new(crate::StandardHost::new()), prepared).await;
    if let Ok(node) = &reopened {
        node.raft.shutdown().await.unwrap();
    }
    assert!(
        reopened.is_err(),
        "old copied cache must not return as a voter"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn three_actual_native_nodes_join_once_and_replicate_checked_proposals() {
    native_group_join(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rebuilt_generation_joins_a_truly_new_learner_without_bootstrapping_again() {
    native_group_join(true).await;
}

async fn native_group_join(rebuild: bool) {
    let primary = tempfile::tempdir().unwrap();
    let mut catalog = Catalog::create(&primary.path().join(".custody"))
        .unwrap()
        .scoped(0, 0);
    let mut listeners = Vec::new();
    let mut members = BTreeMap::new();
    for id in 1..=3 {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        members.insert(id, listener.local_addr().unwrap().to_string());
        listeners.push(listener);
    }
    let mut seeded = BTreeMap::new();
    if rebuild {
        let old_cache = private_dir();
        let old = start(
            catalog.clone(),
            config(
                old_cache.path(),
                store(primary.path()),
                9,
                BTreeMap::from([(9, "127.0.0.1:1".into())]),
            ),
        )
        .await;
        old.bootstrap().await.unwrap();
        old.raft
            .wait(Some(Duration::from_secs(5)))
            .current_leader(9, "pre-rebuild fixture")
            .await
            .unwrap();
        let (_, last) = old
            .propose(Command::FeedAcked { through: (80, 0) })
            .await
            .unwrap();
        old.shipper
            .flush(last, 0, || *old.shared.applied.borrow())
            .await
            .unwrap();
        old.raft.shutdown().await.unwrap();
        drop(old);
        old_cache.close().unwrap();
        for id in 1..=3 {
            seeded.insert(id, private_dir());
        }
        let paths = seeded
            .iter()
            .map(|(id, dir)| (*id, dir.path().to_path_buf()))
            .collect();
        let prepared = catalog
            .freeze()
            .await
            .unwrap()
            .prepare_rebuild(&store(primary.path()), &members, 1 << 20)
            .await
            .unwrap();
        let active = prepared
            .seed(&paths)
            .await
            .unwrap()
            .activate()
            .await
            .unwrap();
        catalog = active.catalog;
    }
    let incarnation = if rebuild { 2 } else { 0 };
    let mut locals = Vec::new();
    let mut nodes = Vec::new();
    let mut servers = Vec::new();
    let mut owners = Vec::new();
    for (id, listener) in (1..=3).zip(listeners) {
        let data = seeded.remove(&id).unwrap_or_else(private_dir);
        let node = start(
            catalog.clone(),
            config(data.path(), store(primary.path()), id, members.clone()),
        )
        .await;
        let (router, owner) = crate::network::router(&node, None);
        servers.push(tokio::spawn(async move {
            axum::serve(listener, router.into_make_service())
                .await
                .unwrap()
        }));
        owners.push(owner);
        nodes.push(node);
        locals.push(data);
    }
    for node in &nodes {
        node.bootstrap().await.unwrap();
    }
    let leader = tokio::time::timeout(Duration::from_secs(12), async {
        loop {
            if let Some(node) = nodes.iter().find(|node| node.is_leader()) {
                break node.clone();
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    let (_, last) = leader
        .propose(Command::FeedAcked { through: (81, 0) })
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(8), async {
        while nodes
            .iter()
            .any(|node| node.shared.state.read().feed.acked != (81, 0))
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    leader
        .shipper
        .flush(last, incarnation, || *leader.shared.applied.borrow())
        .await
        .unwrap();
    let next = leader.shared.state.read().active_protocol_version() + 1;
    leader.finalize_protocol(next).await.unwrap();
    assert_eq!(leader.shared.state.read().active_protocol_version(), next);
    let through = leader.shared.state.read().last_applied.unwrap().index;
    let data = private_dir();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let newcomer = start(
        catalog.clone(),
        config(data.path(), store(primary.path()), 4, BTreeMap::new()),
    )
    .await;
    let (router, owner) = crate::network::router(&newcomer, None);
    servers.push(tokio::spawn(async move {
        axum::serve(listener, router.into_make_service())
            .await
            .unwrap()
    }));
    owners.push(owner);
    newcomer.bootstrap().await.unwrap();
    assert!(!newcomer.raft.is_initialized().await.unwrap());
    tokio::time::timeout(Duration::from_secs(8), leader.add_member(4, address))
        .await
        .unwrap()
        .unwrap();
    // Membership waits for replication, not for the learner's asynchronous
    // state-machine application. Require the exact finalized prefix first.
    newcomer
        .raft
        .wait(Some(Duration::from_secs(8)))
        .applied_index_at_least(Some(through), "new learner applied finalized native prefix")
        .await
        .unwrap();
    assert_eq!(newcomer.shared.state.read().feed.acked, (81, 0));
    assert_eq!(newcomer.shared.state.read().active_protocol_version(), next);
    nodes.push(newcomer);
    locals.push(data);
    for node in &nodes {
        node.raft.shutdown().await.unwrap();
    }
    for server in servers {
        server.abort();
        let _ = server.await;
    }
    drop((owners, nodes, leader));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn normal_feed_custody_coalesces_packs_and_archived_ready_recovers_from_primary_only() {
    use everruns::hosting::spi::session_commands::SessionCommand;
    use everruns_contracts::typed_id::{EventId, SessionId};
    use futures::TryStreamExt;
    let primary = tempfile::tempdir().unwrap();
    let data = private_dir();
    let catalog = Catalog::create(&primary.path().join(".custody"))
        .unwrap()
        .scoped(0, 0);
    let node = start(
        catalog,
        config(
            data.path(),
            store(primary.path()),
            1,
            BTreeMap::from([(1, "127.0.0.1:1".into())]),
        ),
    )
    .await;
    node.bootstrap().await.unwrap();
    node.raft
        .wait(Some(Duration::from_secs(5)))
        .current_leader(1, "native feed Node elected")
        .await
        .unwrap();
    for version in 2..=4 {
        node.finalize_protocol(version).await.unwrap();
    }
    node.propose(Command::Taps {
        taps: BTreeMap::from([("synthetic-org".into(), vec!["*".into()])]),
    })
    .await
    .unwrap();
    for _ in 0..2 {
        let session = SessionId::new();
        let binding = everruns::hosting::SessionBinding {
            framework: 1,
            behavior: everruns::hosting::AgentBuild::new("synthetic", "build-1"),
            harness: None,
            environment: None,
            metadata: serde_json::Value::Null,
        };
        node.propose(Command::Host {
            session,
            command: SessionCommand::Create {
                binding: serde_json::to_value(binding).unwrap(),
            },
            definition: None,
            now_ms: 10,
            seed: EventId::new(),
            blobs: false,
        })
        .await
        .unwrap();
        node.propose(Command::Assign {
            session,
            tenant: "synthetic-org".into(),
            labels: Default::default(),
        })
        .await
        .unwrap();
        let (response, _) = node
            .propose(Command::Host {
                session,
                command: SessionCommand::Seed {
                    id: "synthetic-seed".into(),
                    messages: vec![everruns_core::RuntimeMessage::user("synthetic history")],
                },
                definition: None,
                now_ms: 11,
                seed: EventId::new(),
                blobs: false,
            })
            .await
            .unwrap();
        assert!(
            !matches!(response, crate::state::Response::Rejected { .. }),
            "seed should produce synthetic history"
        );
    }
    let records = node
        .shared
        .state
        .read()
        .feed
        .records
        .iter()
        .cloned()
        .collect::<Vec<_>>();
    assert!(
        records
            .iter()
            .any(|record| matches!(record.record, crate::dp::Record::Events { .. }))
    );
    let sealed = node.custody_prefix(records, 1).await.unwrap();
    let pointer = sealed
        .iter()
        .position(|r| matches!(r.record, crate::dp::Record::Events { .. }))
        .unwrap();
    let mut forged = sealed.clone();
    forged[pointer].org_id = "different-synthetic-org".into();
    assert!(
        node.shared
            .store
            .put_feed("shard-0", 1, &forged)
            .await
            .is_err(),
        "an archive cannot change the tenant bound by the completed feed manifest"
    );
    let mut unsealed = sealed.clone();
    if let crate::dp::Record::Events { custody, .. } = &mut unsealed[pointer].record {
        *custody = None;
    }
    assert!(
        node.shared
            .store
            .put_feed("shard-0", 1, &unsealed)
            .await
            .is_err()
    );
    node.shared
        .store
        .put_feed("shard-0", 1, &sealed)
        .await
        .unwrap();
    assert!(
        !node
            .shared
            .store
            .feed_page("shard-0", 1, None, 256)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        sealed
            .iter()
            .filter_map(|record| match &record.record {
                crate::dp::Record::Events { custody, .. } => Some(custody.is_some()),
                _ => None,
            })
            .all(|present| present)
    );
    let digest = node
        .shared
        .state
        .read()
        .feed
        .custody
        .as_ref()
        .unwrap()
        .manifest_sha256
        .clone();
    let manifest = node.shared.store.event_manifest(&digest).await.unwrap();
    assert_eq!(manifest.entries.len(), 2);
    let mut packs = std::collections::BTreeSet::new();
    for entry in &manifest.entries {
        for segment in node
            .shared
            .store
            .custody_segment_window(entry, entry.from)
            .await
            .unwrap()
        {
            packs.insert(segment.pack.unwrap());
        }
    }
    assert_eq!(
        packs.len(),
        1,
        "small feed records must still coalesce instead of one pack per session"
    );
    assert_eq!(
        node.custody
            .as_ref()
            .unwrap()
            .raw
            .inner
            .list(Some(&node.custody.as_ref().unwrap().raw.key("packs")))
            .try_collect::<Vec<_>>()
            .await
            .unwrap()
            .len(),
        1
    );
    let last = node.shared.state.read().last_applied.unwrap().index;
    node.shipper
        .flush(last, 0, || *node.shared.applied.borrow())
        .await
        .unwrap();
    node.shared.set_leading(true);
    node.raft.trigger().snapshot().await.unwrap();
    tokio::time::timeout(Duration::from_secs(8), async {
        while !node
            .shared
            .custody_checkpoints
            .get()
            .unwrap()
            .covered(last)
            .await
            .unwrap()
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    node.shared.set_leading(false);
    let view = node.shared.store.clone();
    node.raft.shutdown().await.unwrap();
    drop(node);
    data.close().unwrap();
    let restored = crate::restore::state_at_known_tip(
        &view,
        0,
        crate::restore::ShippedTip {
            incarnation: 0,
            last_index: last,
        },
    )
    .await
    .unwrap();
    assert_eq!(
        restored
            .state
            .feed
            .custody
            .as_ref()
            .unwrap()
            .manifest_sha256,
        digest
    );
    let readback = view.event_manifest(&digest).await.unwrap();
    assert!(
        !view
            .feed_page("shard-0", 1, None, 256)
            .await
            .unwrap()
            .is_empty(),
        "the native feed archive survives loss of the original local Node"
    );
    for entry in &readback.entries {
        let refs = view
            .custody_segment_window(entry, entry.from)
            .await
            .unwrap();
        assert!(
            !view
                .load(entry.session, &refs, entry.from, entry.to)
                .await
                .unwrap()
                .is_empty()
        );
    }
}

mod sparse;
