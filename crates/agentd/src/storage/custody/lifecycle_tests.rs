//! Store-only recovery and eventual physical reclamation through actual Raft,
//! archive publication, source selection and the ordinary pack candidate scan.
use super::{
    catalog::Catalog, collector, command::PreparedCommand, dispatch, publication, snapshot,
};
use crate::{sm::Shared, state::Command, store::Store, types::Raft, wal::Wal};
use everruns_contracts::typed_id::{MessageId, SessionId, TurnId};
use everruns_core::events::{Event, EventContext, SessionActivatedData};
use openraft::RaftLogReader;
use std::{sync::Arc, time::Duration};

struct Live {
    raft: Raft,
    wal: Wal,
    shared: Arc<Shared>,
    catalog: Catalog,
    store: Store,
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
        let (_, index) = dispatch::write(&self.catalog, &self.store, &self.raft, frames.1, at + 1)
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
