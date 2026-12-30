use super::*;
use crate::sm::{Shared, StateMachine};
use crate::storage::custody::{AppendCustody, command::PreparedCommand};
use crate::store::Store;
use crate::wal::Wal;
use std::sync::Arc;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn real_raft_enqueue_and_owned_wal_append_use_the_same_durable_intent() {
    let root = tempfile::tempdir().unwrap();
    let local = tempfile::tempdir().unwrap();
    let local_path = local.path().to_owned();
    let primary = root.path().join("primary");
    std::fs::create_dir(&primary).unwrap();
    let store = Store::open(url::Url::from_directory_path(&primary).unwrap().as_str()).unwrap();
    let catalog = Catalog::create(&primary.join(".custody"))
        .unwrap()
        .scoped(0, 0);
    let shared = Shared::new(store.clone(), 0);
    let wal = Wal::open(local.path().join("wal"))
        .unwrap()
        .with_custody(AppendCustody::new(catalog.clone()));
    let machine = StateMachine::open(local.path().join("snapshots"), shared.clone()).unwrap();
    let mut checkpoint = machine.clone();
    let config = openraft::Config {
        heartbeat_interval: 50,
        election_timeout_min: 150,
        election_timeout_max: 300,
        snapshot_policy: openraft::SnapshotPolicy::LogsSinceLast(100),
        ..Default::default()
    }
    .validate()
    .unwrap();
    let raft = Raft::new(
        1,
        Arc::new(config),
        crate::network::Network::new(0, None),
        wal.clone(),
        machine,
    )
    .await
    .unwrap();
    raft.initialize(std::collections::BTreeMap::from([(
        1,
        openraft::BasicNode {
            addr: "127.0.0.1:0".into(),
        },
    )]))
    .await
    .unwrap();
    raft.wait(Some(std::time::Duration::from_secs(5)))
        .current_leader(1, "single local voter")
        .await
        .unwrap();
    use openraft::RaftSnapshotBuilder;
    raft.client_write(Command::FeedAcked { through: (0, 0) })
        .await
        .unwrap();
    let base = checkpoint.build_snapshot().await.unwrap();
    let base_index = base.meta.last_log_id.unwrap().index;
    let base_file = std::fs::File::open(local.path().join("snapshots/current.snap")).unwrap();
    let base_clock = shared.state.read().clock_ms;
    store
        .put_snapshot_file(
            0,
            &base.meta.snapshot_id,
            0,
            base_index,
            base_clock,
            &base_file,
            &[],
        )
        .await
        .unwrap();
    drop((base, base_file));
    use everruns_contracts::typed_id::{MessageId, SessionId, TurnId};
    use everruns_core::events::{Event, EventContext, SessionActivatedData};
    let session = SessionId::new();
    let mut event = Event::new(
        session,
        EventContext::default(),
        SessionActivatedData {
            turn_id: TurnId::new(),
            input_message_id: MessageId::new(),
        },
    );
    event.sequence = Some(1);
    let mut pack = crate::packs::PackBuilder::new(crate::packs::PackId::new(0, 0, 1));
    let segment = pack.add(&[event], 0).unwrap();
    store.put_pack(pack).await.unwrap();
    let command = Command::Batch {
        commands: vec![
            Command::Import {
                session,
                image: Box::new(crate::state::SessionState {
                    generation: 1,
                    segments: vec![segment],
                    ..Default::default()
                }),
            },
            Command::FeedAcked { through: (7, 0) },
        ],
    };
    let mut gate = catalog.gate().unwrap();
    let stream = PreparedCommand::encode(&command, 10, 100, 1 << 20, 100)
        .unwrap()
        .framed(&store, &mut gate, 10, 100, 32 * 1024, 100)
        .unwrap();
    let intent = stream.intent.id;
    let frames: Vec<_> = stream.collect();
    drop(gate);
    let (response, index) = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        write(
            &catalog,
            &store,
            &raft,
            frames.clone(),
            11,
            &tokio::runtime::Handle::current(),
        ),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(
        matches!(response, Response::Batch{responses:ref results} if matches!(results.as_slice(),[Response::Ok,Response::Ok])),
        "{response:?}"
    );
    assert_eq!(shared.state.read().last_applied.unwrap().index, index);
    assert_eq!(shared.state.read().feed.acked, (7, 0));
    assert_eq!(shared.state.read().sessions[&session].segments, [segment]);
    assert_eq!(
        store.load(session, &[segment], 1, 1).await.unwrap().len(),
        1
    );
    let gate = catalog.gate().unwrap();
    gate.bind_frame(
        &frames[0],
        openraft::LogId::new(
            openraft::CommittedLeaderId::new(raft.metrics().borrow().current_term, 1),
            index,
        ),
    )
    .unwrap();
    assert!(
        gate.bind_frame(
            &frames[0],
            openraft::LogId::new(
                openraft::CommittedLeaderId::new(raft.metrics().borrow().current_term, 1),
                index + 1
            )
        )
        .is_err()
    );
    drop(gate);
    assert!(
        write(
            &catalog,
            &store,
            &raft,
            frames,
            12,
            &tokio::runtime::Handle::current()
        )
        .await
        .is_err(),
        "no automatic retry of an uncertain/already admitted intent"
    );
    assert_eq!(shared.state.read().last_applied.unwrap().index, index);
    // A quorum/local append is NOT primary ownership. Transfer cannot clear
    // Queued until the exact committed WAL source is durable and verified.
    assert!(catalog.gate().unwrap().transfer(intent, 13).is_err());
    use openraft::RaftLogReader;
    let entries = wal
        .clone()
        .try_get_log_entries(index..=index)
        .await
        .unwrap();
    super::super::publication::log(&catalog, &store, 0, 0, entries)
        .await
        .unwrap();
    let gate = catalog.gate().unwrap();
    gate.transfer(intent, 14).unwrap();
    assert_eq!(
        gate.phase(intent).unwrap(),
        Some(super::super::catalog::Phase::Complete)
    );
    let key = super::super::relative(&store, &store.pack_key(segment.pack.unwrap())).unwrap();
    assert!(
        gate.protected(&key).unwrap(),
        "the exact WAL source now owns the data"
    );
    drop(gate);
    let wire = store.get_log(0, 0, index, index).await.unwrap();
    let decoded: Vec<crate::types::Entry> = serde_json::from_slice(&wire).unwrap();
    assert_eq!(decoded[0].log_id.index, index);
    let mut unrelated = crate::packs::PackBuilder::new(crate::packs::PackId::new(0, 0, 1));
    let mut event = Event::new(
        session,
        EventContext::default(),
        SessionActivatedData {
            turn_id: TurnId::new(),
            input_message_id: MessageId::new(),
        },
    );
    event.sequence = Some(9);
    let unrelated_segment = unrelated.add(&[event], 0).unwrap();
    store.put_pack(unrelated).await.unwrap();
    let swept = super::super::collector::packs(
        &catalog,
        &store,
        std::time::Duration::from_secs(7 * 86400),
        crate::node::now_ms() + 9 * 86_400_000,
    )
    .await
    .unwrap();
    assert_eq!(
        swept.deleted, 1,
        "the actual collector must reclaim a real unowned pack"
    );
    assert!(swept.skipped.is_none());
    use object_store::ObjectStoreExt;
    assert!(matches!(
        store
            .inner
            .head(&store.pack_key(unrelated_segment.pack.unwrap()))
            .await,
        Err(object_store::Error::NotFound { .. })
    ));
    assert_eq!(
        store.load(session, &[segment], 1, 1).await.unwrap().len(),
        1
    );
    let mut event = Event::new(
        session,
        EventContext::default(),
        SessionActivatedData {
            turn_id: TurnId::new(),
            input_message_id: MessageId::new(),
        },
    );
    event.sequence = Some(2);
    let mut pack = crate::packs::PackBuilder::new(crate::packs::PackId::new(0, 0, 1));
    let orphan = pack.add(&[event], 0).unwrap();
    store.put_pack(pack).await.unwrap();
    let orphan_key = super::super::relative(&store, &store.pack_key(orphan.pack.unwrap())).unwrap();
    let objects = super::super::objects::LocalObjects::open(&store).unwrap();
    let stamp = objects.durable(&orphan_key).unwrap();
    let mut gate = catalog.gate().unwrap();
    let stream = PreparedCommand::encode(
        &Command::Stored {
            session,
            seg: orphan,
        },
        10,
        100,
        1 << 20,
        100,
    )
    .unwrap()
    .framed(&store, &mut gate, 20, 100, 32 * 1024, 100)
    .unwrap();
    let uncertain = stream.intent.id;
    let unsent: Vec<_> = stream.collect();
    gate.validate_objects(&objects, &unsent, 100).unwrap();
    gate.admit_frames(&unsent, 21).unwrap();
    // Simulated caller cancellation at the durable queued / before-send cut.
    // The actual object cannot be reclaimed merely because no local reply ran.
    assert!(!objects.unlink(&gate, &orphan_key, stamp).unwrap());
    drop(gate);
    let barrier = fence(&catalog, &raft, uncertain, 22).await.unwrap();
    let gate = catalog.gate().unwrap();
    assert!(
        gate.retire_fenced(uncertain, 23).is_err(),
        "local barrier is not primary proof"
    );
    let late = openraft::LogId::new(
        openraft::CommittedLeaderId::new(raft.metrics().borrow().current_term, 1),
        barrier + 1,
    );
    assert!(
        gate.bind_frame(&unsent[0], late).is_err(),
        "a delayed send cannot acquire a WAL slot after fencing"
    );
    drop(gate);
    let entries = wal.clone().try_get_log_entries(0..=barrier).await.unwrap();
    super::super::publication::log(&catalog, &store, 0, 0, entries)
        .await
        .unwrap();
    let gate = catalog.gate().unwrap();
    gate.retire_fenced(uncertain, 24).unwrap();
    assert_eq!(
        gate.phase(uncertain).unwrap(),
        Some(super::super::catalog::Phase::Retired)
    );
    assert!(
        objects.unlink(&gate, &orphan_key, stamp).unwrap(),
        "a real never-sent orphan must eventually be reclaimed"
    );
    assert!(!primary.join(&orphan_key).exists());
    let needed = objects.durable(&key).unwrap();
    assert!(
        !objects.unlink(&gate, &key, needed).unwrap(),
        "a stale mark still cannot delete live primary-owned data"
    );
    drop(gate);
    let reopen = Catalog::open(&primary.join(".custody"))
        .unwrap()
        .scoped(0, 0);
    assert_eq!(
        reopen.gate().unwrap().phase(uncertain).unwrap(),
        Some(super::super::catalog::Phase::Retired)
    );
    assert_eq!(
        store.load(session, &[segment], 1, 1).await.unwrap().len(),
        1
    );
    let later = checkpoint.build_snapshot().await.unwrap();
    assert!(later.meta.last_log_id.unwrap().index > base_index);
    let later_file = std::fs::File::open(local.path().join("snapshots/current.snap")).unwrap();
    let later_clock = shared.state.read().clock_ms;
    let (outage, faults) = store
        .clone()
        .with_test_faults("put:shards/0/snapshots/:503:100")
        .unwrap();
    assert!(
        outage
            .put_snapshot_file(
                0,
                &later.meta.snapshot_id,
                0,
                barrier,
                later_clock,
                &later_file,
                &[segment.pack.unwrap()]
            )
            .await
            .is_err()
    );
    assert!(faults.remaining() < 100, "archive outage actually injected");
    assert_eq!(store.snapshot_copies(0).await.unwrap().len(), 1);
    drop((later, later_file, outage, faults));
    raft.shutdown().await.unwrap();
    drop((raft, wal, checkpoint, shared, store));
    local.close().unwrap();
    assert!(
        !local_path.exists(),
        "no original local checkpoint or WAL remains"
    );
    for _ in 0..2 {
        let store = Store::open(url::Url::from_directory_path(&primary).unwrap().as_str()).unwrap();
        let restored = crate::restore::state_at_known_tip(
            &store,
            0,
            crate::restore::ShippedTip {
                incarnation: 0,
                last_index: barrier,
            },
        )
        .await
        .unwrap();
        assert_eq!(restored.last, barrier);
        assert_eq!(restored.state.sessions[&session].segments, [segment]);
        assert_eq!(restored.state.feed.acked, (7, 0));
        assert_eq!(
            store.load(session, &[segment], 1, 1).await.unwrap().len(),
            1
        );
        assert!(!primary.join(&orphan_key).exists());
        assert!(reopen.gate().unwrap().protected(&key).unwrap());
    }
}
