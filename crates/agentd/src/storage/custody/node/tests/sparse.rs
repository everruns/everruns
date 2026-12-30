//! Real checkpoint/archiver/WAL paths with bounded synthetic state only.
use super::*;
use crate::storage::custody::{checkpoints::ArchiveCadence, collector};
use openraft::storage::RaftLogStorage;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn spaced_archives_keep_local_checkpoints_and_primary_only_replay_during_outage() {
    let primary = tempfile::tempdir().unwrap();
    let local = private_dir();
    let catalog = Catalog::create(&primary.path().join(".custody"))
        .unwrap()
        .scoped(0, 0);
    let cfg = config(
        local.path(),
        store(primary.path()),
        1,
        BTreeMap::from([(1, "127.0.0.1:1".into())]),
    );
    let storage = NodeStorage::prepare(catalog.clone(), &cfg)
        .await
        .unwrap()
        .with_archive_cadence(ArchiveCadence::spaced(Duration::from_secs(3600)).unwrap())
        .await
        .unwrap();
    let node = Node::start_guarded(cfg.clone(), Arc::new(crate::StandardHost::new()), storage)
        .await
        .unwrap();
    node.bootstrap().await.unwrap();
    node.raft
        .wait(Some(Duration::from_secs(5)))
        .current_leader(1, "spaced archive leader")
        .await
        .unwrap();
    let (_, first) = node
        .propose(Command::Reserve {
            session: everruns_contracts::typed_id::SessionId::new(),
            now_ms: 10,
        })
        .await
        .unwrap();
    node.shipper
        .flush(first, 0, || *node.shared.applied.borrow())
        .await
        .unwrap();
    node.shared.set_leading(true);
    node.raft.trigger().snapshot().await.unwrap();
    let custody = node.shared.custody_checkpoints.get().unwrap().clone();
    tokio::time::timeout(Duration::from_secs(8), async {
        while !custody.covered(first).await.unwrap() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let first_copy = cfg.store.snapshot_copies(0).await.unwrap().pop().unwrap();
    assert!(first_copy.clock_ms > 0);
    let point_between = first_copy.clock_ms + 1;
    tokio::time::sleep(Duration::from_millis(5)).await;
    node.propose(Command::Reserve {
        session: everruns_contracts::typed_id::SessionId::new(),
        now_ms: first_copy.clock_ms + 100,
    })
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
    cfg.store.put_pack(pack).await.unwrap();
    let (_, imported) = node
        .propose(Command::Import {
            session,
            image: Box::new(crate::state::SessionState {
                generation: 1,
                segments: vec![segment],
                ..Default::default()
            }),
        })
        .await
        .unwrap();

    let tail = Command::FeedAcked { through: (17, 0) };
    assert!(!crate::ship::ships_first(&tail));
    let (_, last) = node.propose(tail).await.unwrap();
    assert!(last > imported);
    assert_eq!(
        node.wal
            .custody()
            .unwrap()
            .primary_tip(&cfg.store, 0, 0)
            .await
            .unwrap(),
        Some(imported),
        "fixture must contain a genuinely unshipped tail"
    );
    node.raft.trigger().snapshot().await.unwrap();
    tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            if let Some((meta, _)) =
                crate::sm::open_snapshot_file(&local.path().join("snapshots")).unwrap()
            {
                if meta.last_log_id.is_some_and(|log| log.index >= last)
                    && custody.image(&meta).is_ok()
                {
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert!(
        !custody.covered(last).await.unwrap(),
        "local checkpoint must not become an archived floor"
    );
    assert_eq!(
        cfg.store.snapshot_copies(0).await.unwrap(),
        [first_copy.clone()]
    );
    let (meta, _) = crate::sm::open_snapshot_file(&local.path().join("snapshots"))
        .unwrap()
        .unwrap();
    let image = custody.image(&meta).unwrap();
    let due = first_copy.stored_ms + 3_600_001;
    assert!(
        custody
            .coupled_for_test()
            .publish_at_for_test(image.clone(), due, cfg.store.clone())
            .await
            .is_err(),
        "registered coupled member must not select a base that bridges unshipped WAL during mixed cadence transition"
    );
    assert!(
        custody
            .publish_at_for_test(image.clone(), due, cfg.store.clone())
            .await
            .is_err(),
        "sparse archive must not bridge a missing WAL tail and silently destroy intermediate PITR"
    );
    assert!(
        custody
            .publish_direct_for_test(image.clone())
            .await
            .is_err(),
        "final native selection must independently guard a read-back body"
    );
    assert!(!custody.covered(last).await.unwrap());
    let selected = backend::guarded(
        &cfg.store,
        &Catalog::open(&primary.path().join(".custody")).unwrap(),
    )
    .unwrap();
    assert_eq!(
        cfg.store.snapshot_copies(0).await.unwrap().len(),
        2,
        "read-back pending body remains physical"
    );
    assert_eq!(
        selected.snapshot_copies(0).await.unwrap().len(),
        1,
        "pending is not a selected PITR base"
    );
    assert!(
        crate::restore::state_at_known_tip(
            &selected,
            0,
            crate::restore::ShippedTip {
                incarnation: 0,
                last_index: last
            }
        )
        .await
        .is_err(),
        "pending body cannot hide a missing final WAL range"
    );
    node.shipper
        .flush(last, 0, || *node.shared.applied.borrow())
        .await
        .unwrap();
    let (outage, faults) = cfg
        .store
        .clone()
        .with_test_faults("get:publications-v1/:503:100")
        .unwrap();
    assert!(
        custody
            .publish_at_for_test(image.clone(), due, outage.clone())
            .await
            .is_err()
    );
    assert!(
        faults.remaining() < 100,
        "actual publication readback was attempted"
    );
    assert_eq!(selected.snapshot_copies(0).await.unwrap().len(), 1);
    let mut wal = node.wal.clone();
    wal.purge(meta.last_log_id.unwrap()).await.unwrap();
    node.shared.set_leading(false);
    node.raft.shutdown().await.unwrap();
    drop(node);
    local.close().unwrap();
    let view = backend::guarded(
        &cfg.store,
        &Catalog::open(&primary.path().join(".custody")).unwrap(),
    )
    .unwrap();
    let tip = crate::restore::ShippedTip {
        incarnation: 0,
        last_index: last,
    };
    let recovered = crate::restore::state_at_known_tip(&view, 0, tip)
        .await
        .unwrap();
    let between = crate::restore::state_at(&view, 0, Some(point_between))
        .await
        .unwrap();
    assert_eq!(between.state.clock_ms, first_copy.clock_ms);
    assert!(
        between
            .state
            .last_applied
            .is_some_and(|log| log.index >= first_copy.index)
    );
    assert!(
        !between.state.sessions.contains_key(&session),
        "WAL point between full archives must stop before the later timed command"
    );
    assert_eq!(recovered.state.sessions[&session].segments, [segment]);
    assert_eq!(
        cfg.store
            .load(session, &[segment], 1, 1)
            .await
            .unwrap()
            .len(),
        1
    );
    faults.clear();
    custody
        .publish_at_for_test(image, due, cfg.store.clone())
        .await
        .unwrap();
    assert!(custody.covered(last).await.unwrap());
    assert_eq!(cfg.store.snapshot_copies(0).await.unwrap().len(), 2);
    let between_again = crate::restore::state_at(&view, 0, Some(point_between))
        .await
        .unwrap();
    assert_eq!(between_again.state.clock_ms, between.state.clock_ms);
    assert_eq!(between_again.state.last_applied, between.state.last_applied);
    assert!(!between_again.state.sessions.contains_key(&session));
    let window = Duration::from_secs(7 * 86400);
    collector::bases(&catalog, &cfg.store, window, due + 8 * 86_400_000)
        .await
        .unwrap();
    collector::packs(&catalog, &cfg.store, window, due + 8 * 86_400_000)
        .await
        .unwrap();
    let recovered = crate::restore::state_at_known_tip(&view, 0, tip)
        .await
        .unwrap();
    assert_eq!(recovered.state.sessions[&session].segments, [segment]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn normal_native_collection_reaps_unadmitted_preparation_but_not_unknown_dispatch() {
    let primary = tempfile::tempdir().unwrap();
    let local = private_dir();
    let catalog = Catalog::create(&primary.path().join(".custody"))
        .unwrap()
        .scoped(0, 0);
    let cfg = config(
        local.path(),
        store(primary.path()),
        1,
        BTreeMap::from([(1, "127.0.0.1:1".into())]),
    );
    let storage = NodeStorage::prepare(catalog.clone(), &cfg).await.unwrap();
    let (prepared, queued) = {
        let mut gate = catalog.gate().unwrap();
        let prepared = gate
            .fixture_prepare([1; 32], std::iter::empty(), 0, 10)
            .unwrap();
        let queued = gate
            .fixture_prepare([2; 32], std::iter::empty(), 0, 10)
            .unwrap();
        gate.fixture_queued(&queued, 0).unwrap();
        (prepared.id, queued.id)
    };
    storage
        .collect(Duration::from_secs(7 * 86400), 8 * 86_400_000, false)
        .await
        .unwrap();
    let gate = catalog.gate().unwrap();
    assert!(gate.phase(prepared).unwrap().is_none());
    assert_eq!(
        gate.phase(queued).unwrap(),
        Some(crate::storage::custody::catalog::Phase::Queued),
        "age is never proof of a failed dispatch"
    );
}
