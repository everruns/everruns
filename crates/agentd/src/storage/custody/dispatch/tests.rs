use super::*;
use crate::sm::{Shared, StateMachine};
use crate::storage::custody::{AppendCustody, command::PreparedCommand};
use crate::store::Store;
use crate::wal::Wal;
use std::sync::Arc;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn real_raft_enqueue_and_owned_wal_append_use_the_same_durable_intent() {
    let root = tempfile::tempdir().unwrap();
    let primary = root.path().join("primary");
    std::fs::create_dir(&primary).unwrap();
    let store = Store::open(url::Url::from_directory_path(&primary).unwrap().as_str()).unwrap();
    let catalog = Catalog::create(&root.path().join("custody"))
        .unwrap()
        .scoped(0, 0);
    let shared = Shared::new(store.clone(), 0);
    let wal = Wal::open(root.path().join("wal"))
        .unwrap()
        .with_custody(AppendCustody::new(catalog.clone(), 0));
    let machine = StateMachine::open(root.path().join("snapshots"), shared.clone()).unwrap();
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
        write(&catalog, &store, &raft, frames.clone(), 11),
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
        write(&catalog, &store, &raft, frames, 12).await.is_err(),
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
    raft.shutdown().await.unwrap();
}
