use super::*;
use crate::state::Command;
use crate::storage::custody::command::PreparedCommand;
use crate::store::Store;
fn log(index: u64) -> LogId {
    LogId::new(openraft::CommittedLeaderId::new(1, 1), index)
}
fn entry(index: u64, command: Command) -> crate::types::Entry {
    crate::types::Entry {
        log_id: log(index),
        payload: openraft::EntryPayload::Normal(command),
    }
}

#[tokio::test]
async fn a_published_barrier_without_its_middle_prefix_cannot_discharge_uncertainty() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(url::Url::from_directory_path(root.path()).unwrap().as_str()).unwrap();
    let catalog = Catalog::create(&root.path().join("custody"))
        .unwrap()
        .scoped(0, 0);
    let mut gate = catalog.gate().unwrap();
    let stream = PreparedCommand::encode(&Command::FeedAcked { through: (1, 0) }, 2, 10, 4096, 10)
        .unwrap()
        .framed(&store, &mut gate, 1, 10, 4096, 10)
        .unwrap();
    let id = stream.intent.id;
    let frames: Vec<_> = stream.collect();
    gate.admit_frames(&frames, 2).unwrap();
    gate.bind_frame(&frames[0], log(4)).unwrap();
    gate.fencing(id, 3).unwrap();
    gate.record_fence(id, log(6)).unwrap(); // Synthetic barrier fixture; real Raft is tested in dispatch.
    assert!(gate.retire_fenced(id, 4).is_err());
    drop(gate);
    crate::storage::custody::publication::log(
        &catalog,
        &store,
        0,
        0,
        vec![entry(4, frames[0].clone())],
    )
    .await
    .unwrap();
    crate::storage::custody::publication::log(
        &catalog,
        &store,
        0,
        0,
        vec![entry(
            6,
            Command::Batch {
                commands: Vec::new(),
            },
        )],
    )
    .await
    .unwrap();
    let gate = catalog.gate().unwrap();
    assert!(
        gate.retire_fenced(id, 5).is_err(),
        "known primary tail cannot hide a middle hole"
    );
    assert_eq!(gate.phase(id).unwrap(), Some(Phase::Fencing));
    drop(gate);
    crate::storage::custody::publication::log(
        &catalog,
        &store,
        0,
        0,
        vec![entry(5, Command::FeedAcked { through: (2, 0) })],
    )
    .await
    .unwrap();
    let gate = catalog.gate().unwrap();
    gate.retire_fenced(id, 6).unwrap();
    assert_eq!(gate.phase(id).unwrap(), Some(Phase::Retired));
    gate.bind_frame(&frames[0], log(4)).unwrap(); // Exact historical replication only.
    assert!(gate.bind_frame(&frames[0], log(7)).is_err());
    drop(gate);
    assert!(catalog.gate().unwrap().admit_frames(&frames, 7).is_err());
}

#[test]
fn fencing_refuses_unassigned_already_admitted_frames_without_blocking_exact_replay() {
    let root = tempfile::tempdir().unwrap();
    let catalog = Catalog::create(&root.path().join("custody"))
        .unwrap()
        .scoped(0, 0);
    let mut gate = catalog.gate().unwrap();
    let store = Store::open("memory:///fenced-append").unwrap();
    let stream = PreparedCommand::encode(&Command::FeedAcked { through: (1, 0) }, 2, 10, 4096, 10)
        .unwrap()
        .framed(&store, &mut gate, 1, 10, 7, 100)
        .unwrap();
    let id = stream.intent.id;
    let frames: Vec<_> = stream.collect();
    assert!(frames.len() > 1);
    gate.admit_frames(&frames, 2).unwrap();
    gate.bind_frame(&frames[0], log(1)).unwrap();
    gate.fencing(id, 3).unwrap();
    gate.fencing(id, 4).unwrap(); // Idempotent barrier recovery, never original dispatch.
    gate.bind_frame(&frames[0], log(1)).unwrap();
    assert!(gate.bind_frame(&frames[1], log(2)).is_err());
    assert!(gate.bind_frame(&frames[0], log(3)).is_err());
    assert!(gate.admit_frames(&frames, 5).is_err());
}
