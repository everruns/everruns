//! Store-only recovery and eventual physical reclamation through actual Raft,
//! archive publication, source selection and the ordinary pack candidate scan.
use super::{
    catalog::Catalog, collector, command::PreparedCommand, dispatch, publication, snapshot,
};
use crate::{sm::Shared, state::Command, store::Store, types::Raft, wal::Wal};
use everruns_contracts::typed_id::{MessageId, SessionId, TurnId};
use everruns_core::events::{Event, EventContext, SessionActivatedData};
use object_store::ObjectStoreExt;
use openraft::RaftLogReader;
use std::{sync::Arc, time::Duration};

struct Live {
    raft: Raft,
    wal: Wal,
    shared: Arc<Shared>,
    catalog: Catalog,
    store: Store,
    checkpoint: crate::sm::StateMachine,
}
impl Live {
    async fn open(local: &std::path::Path, primary: &std::path::Path) -> Self {
        let store = Store::open(url::Url::from_directory_path(primary).unwrap().as_str()).unwrap();
        let catalog = Catalog::create(&primary.join(".custody"))
            .unwrap()
            .scoped(0, 0);
        let shared = Shared::new(store.clone(), 0);
        let wal = Wal::open(local.join("wal"))
            .unwrap()
            .with_custody(super::AppendCustody::new(catalog.clone()));
        let machine =
            crate::sm::StateMachine::open(local.join("snapshots"), shared.clone()).unwrap();
        let checkpoint = machine.clone();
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
        raft.wait(Some(Duration::from_secs(5)))
            .current_leader(1, "single local voter")
            .await
            .unwrap();
        raft.client_write(Command::FeedAcked { through: (0, 0) })
            .await
            .unwrap();
        Self {
            raft,
            wal,
            shared,
            catalog,
            store,
            checkpoint,
        }
    }
    async fn write(&self, command: Command, at: i64) -> (uuid::Uuid, u64) {
        let frames = {
            let mut gate = self.catalog.gate().unwrap();
            let stream = PreparedCommand::encode(&command, 10, 100, 1 << 20, 100)
                .unwrap()
                .framed(&self.store, &mut gate, at, 100, 32 * 1024, 100)
                .unwrap();
            (stream.intent.id, stream.collect())
        };
        let (_, index) = dispatch::write(
            &self.catalog,
            &self.store,
            &self.raft,
            frames.1,
            at + 1,
            &tokio::runtime::Handle::current(),
        )
        .await
        .unwrap();
        let entries = self
            .wal
            .clone()
            .try_get_log_entries(0..=index)
            .await
            .unwrap();
        publication::log(&self.catalog, &self.store, 0, 0, entries)
            .await
            .unwrap();
        self.catalog
            .gate()
            .unwrap()
            .transfer(frames.0, at + 2)
            .unwrap();
        (frames.0, index)
    }
    async fn archive(&self, directory: &std::path::Path) -> crate::restore_points::SnapshotCopy {
        let captured = {
            let state = self.shared.state.read();
            let gate = self.catalog.gate().unwrap();
            let context = snapshot::prepare(&gate, 0, &state, 1000, 100, 1 << 20).unwrap();
            drop(gate);
            context
                .write(
                    directory,
                    &crate::sm::Meta {
                        last_log_id: state.last_applied,
                        last_membership: state.membership.clone(),
                        snapshot_id: uuid::Uuid::new_v4().to_string(),
                    },
                )
                .unwrap()
        };
        publication::snapshot(&self.catalog, &self.store, captured)
            .await
            .unwrap()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn archived_actual_multipart_prefix_recovers_completed_history_after_outage_and_native_purge()
{
    use openraft::{RaftSnapshotBuilder, storage::RaftLogStorage};
    let primary = tempfile::tempdir().unwrap();
    let local = tempfile::tempdir().unwrap();
    let local_path = local.path().to_owned();
    let mut live = Live::open(local.path(), primary.path()).await;
    let session = SessionId::new();
    let mut pack = crate::packs::PackBuilder::new(crate::packs::PackId::new(0, 0, 1));
    let segment = pack.add(&[event(session, 1)], 0).unwrap();
    live.store.put_pack(pack).await.unwrap();
    let command = Command::Import {
        session,
        image: Box::new(crate::state::SessionState {
            generation: 1,
            segments: vec![segment],
            definition: Arc::new(serde_json::json!({"synthetic":"a".repeat(2048)})),
            ..Default::default()
        }),
    };
    let (id, frames) = {
        let mut gate = live.catalog.gate().unwrap();
        let stream = PreparedCommand::encode(&command, 10, 100, 1 << 20, 100)
            .unwrap()
            .framed(&live.store, &mut gate, 10, 100, 64, 1000)
            .unwrap();
        (stream.intent.id, stream.collect::<Vec<_>>())
    };
    assert!(frames.len() > 4);
    let cut = frames.len() / 2;
    let (_, prefix) = dispatch::write(
        &live.catalog,
        &live.store,
        &live.raft,
        frames[..cut].to_vec(),
        11,
        &tokio::runtime::Handle::current(),
    )
    .await
    .unwrap();
    publication::log(
        &live.catalog,
        &live.store,
        0,
        0,
        live.wal
            .clone()
            .try_get_log_entries(0..=prefix)
            .await
            .unwrap(),
    )
    .await
    .unwrap();
    assert!(live.shared.state.read().parts.contains_key(&id));
    assert!(!live.shared.state.read().sessions.contains_key(&session));
    let base = live.archive(&local.path().join("capture")).await;
    assert_eq!(base.index, prefix);
    assert!(
        live.catalog.gate().unwrap().transfer(id, 12).is_err(),
        "the partial prefix cannot discharge remaining frames"
    );
    let (_, last) = dispatch::write(
        &live.catalog,
        &live.store,
        &live.raft,
        frames[cut..].to_vec(),
        13,
        &tokio::runtime::Handle::current(),
    )
    .await
    .unwrap();
    publication::log(
        &live.catalog,
        &live.store,
        0,
        0,
        live.wal
            .clone()
            .try_get_log_entries(prefix + 1..=last)
            .await
            .unwrap(),
    )
    .await
    .unwrap();
    live.catalog.gate().unwrap().transfer(id, 14).unwrap();
    assert!(!live.shared.state.read().parts.contains_key(&id));
    assert_eq!(
        live.shared.state.read().sessions[&session].segments,
        [segment]
    );
    let captured = {
        let state = live.shared.state.read();
        let gate = live.catalog.gate().unwrap();
        let context = snapshot::prepare(&gate, 0, &state, 100, 10, 1 << 20).unwrap();
        drop(gate);
        context
            .write(
                &local.path().join("failed-capture"),
                &crate::sm::Meta {
                    last_log_id: state.last_applied,
                    last_membership: state.membership.clone(),
                    snapshot_id: "outage".into(),
                },
            )
            .unwrap()
    };
    let (faulty, faults) = live.store.clone().with_test_faults("get::503:100").unwrap();
    assert!(
        publication::snapshot(&live.catalog, &faulty, captured)
            .await
            .is_err(),
        "failed replacement readback cannot be selected"
    );
    assert!(
        faults.remaining() < 100,
        "real archive verification outage was injected"
    );
    assert_eq!(live.store.snapshot_copies(0).await.unwrap(), [base]);
    let swept = collector::packs(
        &live.catalog,
        &live.store,
        Duration::from_secs(7 * 86400),
        crate::node::now_ms() + 9 * 86_400_000,
    )
    .await
    .unwrap();
    assert_eq!(
        swept.deleted, 0,
        "the archived opaque prefix and retained suffix own the exact pack"
    );
    // A newer real local checkpoint is not archived. Its actual purge must
    // still leave the older primary base + complete suffix recoverable.
    let snapshot = live.checkpoint.build_snapshot().await.unwrap();
    let through = snapshot.meta.last_log_id.unwrap();
    assert_eq!(through.index, last);
    drop(snapshot);
    live.raft.shutdown().await.unwrap();
    live.wal.clone().purge(through).await.unwrap();
    assert!(
        live.wal
            .clone()
            .try_get_log_entries(..)
            .await
            .unwrap()
            .is_empty()
    );
    drop((faulty, faults, live));
    local.close().unwrap();
    assert!(!local_path.exists());
    for _ in 0..2 {
        let store = Store::open(
            url::Url::from_directory_path(primary.path())
                .unwrap()
                .as_str(),
        )
        .unwrap();
        let restored = crate::restore::state_at_known_tip(
            &store,
            0,
            crate::restore::ShippedTip {
                incarnation: 0,
                last_index: last,
            },
        )
        .await
        .unwrap();
        assert_eq!(restored.state.sessions[&session].segments, [segment]);
        assert!(!restored.state.parts.contains_key(&id));
        assert_eq!(
            store.load(session, &[segment], 1, 1).await.unwrap().len(),
            1
        );
    }
}

fn event(session: SessionId, seq: i32) -> Event {
    let mut event = Event::new(
        session,
        EventContext::default(),
        SessionActivatedData {
            turn_id: TurnId::new(),
            input_message_id: MessageId::new(),
        },
    );
    event.sequence = Some(seq);
    event
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn normal_shipper_transfers_multipart_custody_and_resumes_only_the_selected_prefix() {
    let primary = tempfile::tempdir().unwrap();
    let local = tempfile::tempdir().unwrap();
    let local_path = local.path().to_owned();
    let live = Live::open(local.path(), primary.path()).await;
    let session = SessionId::new();
    let mut pack = crate::packs::PackBuilder::new(crate::packs::PackId::new(0, 0, 1));
    let segment = pack.add(&[event(session, 1)], 0).unwrap();
    live.store.put_pack(pack).await.unwrap();
    let command = Command::Import {
        session,
        image: Box::new(crate::state::SessionState {
            generation: 1,
            segments: vec![segment],
            definition: Arc::new(serde_json::json!({"synthetic":"x".repeat(40_000)})),
            ..Default::default()
        }),
    };
    let (id, mut frames) = {
        let mut gate = live.catalog.gate().unwrap();
        let stream = PreparedCommand::encode(&command, 10, 100, 1 << 20, 100)
            .unwrap()
            .framed(&live.store, &mut gate, 10, 100, 32 * 1024, 100)
            .unwrap();
        (stream.intent.id, stream.collect::<Vec<_>>().into_iter())
    };
    let first = frames.next().unwrap();
    let (_, prefix) = dispatch::write(
        &live.catalog,
        &live.store,
        &live.raft,
        vec![first],
        11,
        &tokio::runtime::Handle::current(),
    )
    .await
    .unwrap();
    assert!(live.shared.state.read().parts.contains_key(&id));
    let shipper = crate::ship::Shipper::new(live.store.clone(), 0, live.wal.clone());
    assert_eq!(shipper.ship(prefix, 0).await.unwrap(), prefix);
    assert_eq!(
        live.catalog.gate().unwrap().phase(id).unwrap(),
        Some(super::catalog::Phase::Queued),
        "shipping a prefix is not completing the multipart parent"
    );

    // An unqualified linked range beyond the applied prefix must not become
    // a shipment receipt after leadership/reset. No such entry is in Raft.
    let future = prefix + 1000;
    live.store
        .put_log(
            0,
            0,
            future,
            future,
            serde_json::to_vec(&vec![crate::types::Entry {
                log_id: openraft::LogId::new(openraft::CommittedLeaderId::new(1, 1), future),
                payload: openraft::EntryPayload::Normal(Command::FeedAcked { through: (99, 0) }),
            }])
            .unwrap(),
        )
        .await
        .unwrap();
    shipper.reset();
    assert_eq!(shipper.ship(prefix, 0).await.unwrap(), prefix);
    let mut last = prefix;
    for frame in frames {
        (_, last) = dispatch::write(
            &live.catalog,
            &live.store,
            &live.raft,
            vec![frame],
            12,
            &tokio::runtime::Handle::current(),
        )
        .await
        .unwrap();
    }
    assert!(last > prefix);
    shipper
        .flush(last, 0, || {
            live.shared.state.read().last_applied.unwrap().index
        })
        .await
        .unwrap();
    assert_eq!(shipper.shipped(), Some(last));
    assert_eq!(
        live.catalog.gate().unwrap().phase(id).unwrap(),
        Some(super::catalog::Phase::Complete),
        "the normal shipper, without a manual transfer receipt, owns every frame on primary"
    );
    assert_eq!(
        live.shared.state.read().sessions[&session].segments,
        [segment]
    );
    let foreign = tempfile::tempdir().unwrap();
    let foreign_store = Store::open(
        url::Url::from_directory_path(foreign.path())
            .unwrap()
            .as_str(),
    )
    .unwrap();
    assert!(
        crate::ship::Shipper::new(foreign_store.clone(), 0, live.wal.clone())
            .ship(last, 0)
            .await
            .is_err()
    );
    assert!(foreign_store.shipped(0, 0).await.unwrap().is_empty());
    let selected = super::backend::guarded(&live.store, &live.catalog).unwrap();
    live.raft.shutdown().await.unwrap();
    drop((shipper, live));
    local.close().unwrap();
    assert!(!local_path.exists());
    for _ in 0..2 {
        let restored = crate::restore::state_at_known_tip(
            &selected,
            0,
            crate::restore::ShippedTip {
                incarnation: 0,
                last_index: last,
            },
        )
        .await
        .unwrap();
        assert_eq!(restored.last, last);
        assert_eq!(restored.state.sessions[&session].segments, [segment]);
        assert_eq!(
            selected
                .load(session, &[segment], 1, 1)
                .await
                .unwrap()
                .len(),
            1
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn normal_batcher_captures_before_fragmenting_and_replays_its_actual_grouped_entries() {
    let primary = tempfile::tempdir().unwrap();
    let local = tempfile::tempdir().unwrap();
    let local_path = local.path().to_owned();
    let live = Live::open(local.path(), primary.path()).await;
    let session = SessionId::new();
    let mut pack = crate::packs::PackBuilder::new(crate::packs::PackId::new(0, 0, 1));
    let segment = pack.add(&[event(session, 1)], 0).unwrap();
    live.store.put_pack(pack).await.unwrap();
    let batcher = crate::batch::Batcher::spawn_guarded(
        live.raft.clone(),
        live.store.clone(),
        live.wal.custody().unwrap(),
        tokio::runtime::Handle::current(),
    );
    let mut tasks = tokio::task::JoinSet::new();
    for n in 1..=8 {
        let batcher = batcher.clone();
        tasks.spawn(async move { batcher.submit(Command::FeedAcked { through: (n, 0) }).await });
    }
    let importer = batcher.clone();
    tasks.spawn(async move {
        importer
            .submit(Command::Import {
                session,
                image: Box::new(crate::state::SessionState {
                    generation: 1,
                    segments: vec![segment],
                    definition: Arc::new(serde_json::json!({"synthetic":"🙂".repeat(12_000)})),
                    ..Default::default()
                }),
            })
            .await
    });
    while let Some(done) = tasks.join_next().await {
        let (response, index) = done.unwrap().unwrap();
        assert!(matches!(response, crate::state::Response::Ok));
        assert!(index > 0);
    }
    let (_, last) = batcher
        .submit(Command::FeedAcked { through: (99, 0) })
        .await
        .unwrap();
    assert_eq!(
        live.shared.state.read().sessions[&session].segments,
        [segment]
    );
    assert!(live.shared.state.read().parts.is_empty());
    let shipper = crate::ship::Shipper::new(live.store.clone(), 0, live.wal.clone());
    shipper
        .flush(last, 0, || {
            live.shared.state.read().last_applied.unwrap().index
        })
        .await
        .unwrap();
    let view = super::backend::guarded(&live.store, &live.catalog).unwrap();
    live.raft.shutdown().await.unwrap();
    drop((batcher, shipper, live));
    local.close().unwrap();
    assert!(!local_path.exists());
    for _ in 0..2 {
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
        assert_eq!(restored.last, last);
        assert_eq!(restored.state.sessions[&session].segments, [segment]);
        assert!(restored.state.parts.is_empty());
        assert_eq!(restored.state.feed.acked, (99, 0));
        assert_eq!(view.load(session, &[segment], 1, 1).await.unwrap().len(), 1);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fencing_cannot_make_an_already_enqueued_unassigned_write_fatal() {
    for cancelled in [false, true] {
        let primary = tempfile::tempdir().unwrap();
        let local = tempfile::tempdir().unwrap();
        let live = Live::open(local.path(), primary.path()).await;
        let (id, frames) = {
            let mut gate = live.catalog.gate().unwrap();
            let stream = PreparedCommand::encode(
                &Command::FeedAcked { through: (7, 0) },
                10,
                100,
                1 << 20,
                100,
            )
            .unwrap()
            .framed(&live.store, &mut gate, 10, 100, 32 * 1024, 100)
            .unwrap();
            (stream.intent.id, stream.collect::<Vec<_>>())
        };
        let paused = crate::wal::tests::pause_mutations(&live.wal).await;
        let catalog = live.catalog.clone();
        let store = live.store.clone();
        let raft = live.raft.clone();
        let runtime = tokio::runtime::Handle::current();
        let original = tokio::spawn(async move {
            dispatch::write(&catalog, &store, &raft, frames, 11, &runtime).await
        });
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                if live.catalog.gate().unwrap().phase(id).unwrap()
                    == Some(super::catalog::Phase::Queued)
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        let original = if cancelled {
            original.abort();
            assert!(original.await.unwrap_err().is_cancelled());
            None
        } else {
            Some(original)
        };
        let deferred = tokio::time::timeout(
            Duration::from_secs(3),
            dispatch::fence(&live.catalog, &live.raft, id, 12),
        )
        .await
        .unwrap()
        .unwrap_err();
        assert!(
            deferred
                .downcast_ref::<super::catalog::ActiveDispatch>()
                .is_some(),
            "the actual owned send, not its HTTP caller, blocks fencing"
        );
        assert_eq!(
            live.catalog.gate().unwrap().phase(id).unwrap(),
            Some(super::catalog::Phase::Queued)
        );
        drop(paused);
        if let Some(original) = original {
            let written = tokio::time::timeout(Duration::from_secs(3), original)
                .await
                .unwrap()
                .unwrap();
            assert!(
                written.is_ok(),
                "fencing must not make a healthy native append fatal: {written:?}"
            );
        }
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                if live.shared.state.read().feed.acked == (7, 0) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        let closed = tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                match dispatch::fence(&live.catalog, &live.raft, id, 13).await {
                    Err(error)
                        if error
                            .downcast_ref::<super::catalog::ActiveDispatch>()
                            .is_some() =>
                    {
                        tokio::time::sleep(Duration::from_millis(5)).await
                    }
                    other => break other,
                }
            }
        })
        .await
        .unwrap();
        assert!(
            closed.is_ok(),
            "only the harmless fence is retried after the send drains: {closed:?}"
        );
        live.raft
            .client_write(Command::FeedAcked { through: (8, 0) })
            .await
            .unwrap();
        assert_eq!(live.shared.state.read().feed.acked, (8, 0));
        live.raft.shutdown().await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn retained_wal_root_expires_only_after_real_replacement_and_repeat_store_only_recovery() {
    let primary = tempfile::tempdir().unwrap();
    let local = tempfile::tempdir().unwrap();
    let path = local.path().to_owned();
    let live = Live::open(local.path(), primary.path()).await;
    live.archive(&local.path().join("capture")).await;
    let session = SessionId::new();
    let mut old = crate::packs::PackBuilder::new(crate::packs::PackId::new(0, 0, 1));
    let first = old.add(&[event(session, 1)], 0).unwrap();
    let second = old.add(&[event(session, 2)], 0).unwrap();
    live.store.put_pack(old).await.unwrap();
    live.write(
        Command::Import {
            session,
            image: Box::new(crate::state::SessionState {
                generation: 1,
                segments: vec![first, second],
                ..Default::default()
            }),
        },
        10,
    )
    .await;
    live.archive(&local.path().join("capture")).await;
    let old_key = super::relative(&live.store, &live.store.pack_key(first.pack.unwrap())).unwrap();
    let now = crate::node::now_ms() + 9 * 86_400_000;
    let window = Duration::from_secs(7 * 86400);
    let swept = collector::packs(&live.catalog, &live.store, window, now)
        .await
        .unwrap();
    assert_eq!(
        swept.deleted, 0,
        "retained base and primary WAL both need the old data"
    );
    // A real compaction replaces two real segments, not a made-up newer
    // applied index or an unused local checkpoint.
    let events = live
        .store
        .load(session, &[first, second], 1, 2)
        .await
        .unwrap();
    let mut new = crate::packs::PackBuilder::new(crate::packs::PackId::new(0, 0, 1));
    let replacement = new.add(&events, 0).unwrap();
    live.store.put_pack(new).await.unwrap();
    let (_, index) = live
        .write(
            Command::Stored {
                session,
                seg: replacement,
            },
            20,
        )
        .await;
    assert_eq!(
        live.shared.state.read().sessions[&session].segments,
        [replacement]
    );
    for _ in 0..3 {
        live.archive(&local.path().join("capture")).await;
    }
    let selected = collector::bases(&live.catalog, &live.store, window, now)
        .await
        .unwrap();
    assert_eq!(selected.snapshots, 2);
    assert!(
        selected.logs > 0,
        "obsolete physical ranges must also progress"
    );
    assert!(
        !live.catalog.gate().unwrap().protected(&old_key).unwrap(),
        "expired WAL ownership must not turn into an indefinite pin"
    );
    let swept = collector::packs(&live.catalog, &live.store, window, now)
        .await
        .unwrap();
    assert_eq!(swept.deleted, 1, "actual old pack must be reclaimed");
    assert!(!primary.path().join(&old_key).exists());
    assert_eq!(
        live.store
            .load(session, &[replacement], 1, 2)
            .await
            .unwrap()
            .len(),
        2
    );
    live.raft.shutdown().await.unwrap();
    drop(live);
    local.close().unwrap();
    assert!(!path.exists(), "no original local checkpoint or WAL");
    for _ in 0..2 {
        let store = Store::open(
            url::Url::from_directory_path(primary.path())
                .unwrap()
                .as_str(),
        )
        .unwrap();
        let restored = crate::restore::state_at_known_tip(
            &store,
            0,
            crate::restore::ShippedTip {
                incarnation: 0,
                last_index: index,
            },
        )
        .await
        .unwrap();
        assert_eq!(restored.state.sessions[&session].segments, [replacement]);
        assert_eq!(
            store
                .load(session, &[replacement], 1, 2)
                .await
                .unwrap()
                .len(),
            2
        );
        assert!(!primary.path().join(&old_key).exists());
        let catalog = Catalog::open(&primary.path().join(".custody"))
            .unwrap()
            .scoped(0, 0);
        assert!(!catalog.gate().unwrap().protected(&old_key).unwrap());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ordinary_snapshot_builder_archives_its_frozen_custody_and_reopens_from_primary_only() {
    use openraft::{RaftSnapshotBuilder, storage::RaftLogStorage};
    let primary = tempfile::tempdir().unwrap();
    let local = tempfile::tempdir().unwrap();
    let local_path = local.path().to_owned();
    let mut live = Live::open(local.path(), primary.path()).await;
    let actor = live.catalog.actor(1).await.unwrap();
    let owned = super::AppendCustody::new(live.catalog.clone())
        .with_actor(actor)
        .unwrap();
    assert!(
        owned.checkpoints(live.store.clone()).is_err(),
        "must not silently enable a codec on a Plain handle"
    );
    let compressed = live
        .store
        .clone()
        .with_archive_encoding(crate::storage::archive_write::ArchiveEncoding::Zstd)
        .unwrap();
    let (brief_outage, faults) = compressed
        .with_test_faults("get:publications-v1/:503:100")
        .unwrap();
    let custody = owned.checkpoints(brief_outage).unwrap();
    assert!(live.shared.custody_checkpoints.set(custody.clone()).is_ok());
    let session = SessionId::new();
    let mut pack = crate::packs::PackBuilder::new(crate::packs::PackId::new(0, 0, 1));
    let segment = pack.add(&[event(session, 1)], 0).unwrap();
    live.store.put_pack(pack).await.unwrap();
    let (_, last) = live
        .write(
            Command::Import {
                session,
                image: Box::new(crate::state::SessionState {
                    generation: 1,
                    segments: vec![segment],
                    definition: Arc::new(serde_json::json!({"synthetic":"checkpoint".repeat(128)})),
                    ..Default::default()
                }),
            },
            10,
        )
        .await;
    let mut orphan = crate::packs::PackBuilder::new(crate::packs::PackId::new(0, 0, 1));
    let orphan_segment = orphan.add(&[event(SessionId::new(), 1)], 0).unwrap();
    live.store.put_pack(orphan).await.unwrap();
    live.shared.set_leading(true);
    let snapshot = live.checkpoint.build_snapshot().await.unwrap();
    let through = snapshot.meta.last_log_id.unwrap();
    assert_eq!(through.index, last);
    let frozen = custody.image(&snapshot.meta).unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while faults.remaining() > 94 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert!(
        !custody.covered(last).await.unwrap(),
        "a whole failed readback retry budget is not selection"
    );
    assert!(live.store.snapshot_copies(0).await.unwrap().is_empty());
    let swept = collector::packs(
        &live.catalog,
        &live.store,
        Duration::from_secs(7 * 86400),
        crate::node::now_ms() + 10 * 86_400_000,
    )
    .await
    .unwrap();
    assert_eq!(
        swept.deleted, 1,
        "outage must not globally pin an actual unrelated orphan"
    );
    assert!(
        live.store
            .inner
            .head(&live.store.pack_key(orphan_segment.pack.unwrap()))
            .await
            .is_err()
    );
    assert_eq!(
        live.store
            .load(session, &[segment], 1, 1)
            .await
            .unwrap()
            .len(),
        1
    );
    faults.clear();
    tokio::time::timeout(Duration::from_secs(8), async {
        while !custody.covered(last).await.unwrap() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(faults.remaining(), 0);
    let before = live.store.snapshot_copies(0).await.unwrap();
    assert_eq!(before.len(), 1);
    let mut wrong = snapshot.meta.clone();
    wrong.snapshot_id.push_str("-unwitnessed");
    assert!(custody.image(&wrong).is_err());
    live.shared.archive(
        &wrong,
        std::fs::File::open(local.path().join("snapshots/current.snap")).unwrap(),
        vec![],
        0,
        10,
    );
    assert_eq!(live.store.snapshot_copies(0).await.unwrap(), before);
    live.shared.set_leading(false);
    drop((snapshot, frozen, custody));
    live.raft.shutdown().await.unwrap();
    live.wal.clone().purge(through).await.unwrap();
    drop((owned, live));
    local.close().unwrap();
    assert!(!local_path.exists());
    for _ in 0..2 {
        let raw = Store::open(
            url::Url::from_directory_path(primary.path())
                .unwrap()
                .as_str(),
        )
        .unwrap();
        let catalog = Catalog::open(&primary.path().join(".custody"))
            .unwrap()
            .scoped(0, 0);
        let selected = super::backend::guarded(&raw, &catalog).unwrap();
        let restored = crate::restore::state_at_known_tip(
            &selected,
            0,
            crate::restore::ShippedTip {
                incarnation: 0,
                last_index: last,
            },
        )
        .await
        .unwrap();
        assert_eq!(restored.last, last);
        assert_eq!(restored.state.sessions[&session].segments, [segment]);
        assert_eq!(
            selected
                .load(session, &[segment], 1, 1)
                .await
                .unwrap()
                .len(),
            1
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cold_checkpoint_reopen_requests_fresh_capture_instead_of_unwitnessed_archive() {
    use openraft::RaftSnapshotBuilder;
    let primary = tempfile::tempdir().unwrap();
    let local = tempfile::tempdir().unwrap();
    let mut live = Live::open(local.path(), primary.path()).await;
    let actor = live.catalog.actor(1).await.unwrap();
    let owned = super::AppendCustody::new(live.catalog.clone())
        .with_actor(actor)
        .unwrap();
    let compressed = live
        .store
        .clone()
        .with_archive_encoding(crate::storage::archive_write::ArchiveEncoding::Zstd)
        .unwrap();
    let custody = owned.checkpoints(compressed).unwrap();
    assert!(live.shared.custody_checkpoints.set(custody).is_ok());
    let (_, last) = live.write(Command::FeedAcked { through: (7, 0) }, 10).await;
    let old = live.checkpoint.build_snapshot().await.unwrap();
    assert_eq!(old.meta.last_log_id.unwrap().index, last);
    assert!(
        live.store.snapshot_copies(0).await.unwrap().is_empty(),
        "follower checkpoint is local only"
    );
    live.raft.shutdown().await.unwrap();
    drop((old, owned, live));

    let raw = Store::open(
        url::Url::from_directory_path(primary.path())
            .unwrap()
            .as_str(),
    )
    .unwrap();
    let shared = Shared::new(raw.clone(), 0);
    let mut machine =
        crate::sm::StateMachine::open(local.path().join("snapshots"), shared.clone()).unwrap();
    let catalog = Catalog::open(&primary.path().join(".custody"))
        .unwrap()
        .scoped(0, 0);
    let actor = catalog.actor(1).await.unwrap();
    let owned = super::AppendCustody::new(catalog)
        .with_actor(actor)
        .unwrap();
    let custody = owned
        .checkpoints(
            raw.clone()
                .with_archive_encoding(crate::storage::archive_write::ArchiveEncoding::Zstd)
                .unwrap(),
        )
        .unwrap();
    assert!(shared.custody_checkpoints.set(custody.clone()).is_ok());
    shared.set_leading(true);
    tokio::time::timeout(Duration::from_secs(5), async {
        while !custody.needs_refresh() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert!(!custody.covered(last).await.unwrap());
    assert!(raw.snapshot_copies(0).await.unwrap().is_empty());
    // Same ordinary builder that the bounded upkeep loop requests, even if
    // applied == snapshot_at: metadata-only reopening cannot fabricate roots.
    let fresh = machine.build_snapshot().await.unwrap();
    assert!(!custody.needs_refresh());
    assert_eq!(fresh.meta.last_log_id.unwrap().index, last);
    tokio::time::timeout(Duration::from_secs(5), async {
        while !custody.covered(last).await.unwrap() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    shared.set_leading(false);
    assert_eq!(raw.snapshot_copies(0).await.unwrap().len(), 1);
}
