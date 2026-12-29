use super::*;
use crate::state::{SessionState, ShardState};
use crate::store::{SegRef, Store};
use everruns_contracts::typed_id::SessionId;

mod recovery;
mod source_guards;

fn budget() -> ReplayBudget {
    ReplayBudget {
        entries: 100,
        references: 4096,
        commands: 4096,
        encoded_bytes: 8 << 20,
        assembly_bytes: 1 << 20,
        pages: 100,
    }
}
fn read_budget() -> ReadBudget {
    ReadBudget {
        replay: budget(),
        ranges: 100,
        rows: 100,
        wal_bytes: 8 << 20,
        snapshot_bytes: 8 << 20,
    }
}
fn row(index: u64, command: Command) -> Entry {
    Entry {
        log_id: openraft::LogId::new(openraft::CommittedLeaderId::new(1, 1), index),
        payload: openraft::EntryPayload::Normal(command),
    }
}
fn image(count: usize) -> SessionState {
    SessionState {
        segments: (0..count)
            .map(|stamp| SegRef {
                pack: Some(PackId {
                    shard: 7,
                    inc: 1,
                    writer: 3,
                    stamp: stamp as u64,
                }),
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    }
}

#[test]
fn logical_entries_not_whole_physical_ranges_own_the_refs() {
    let entry = row(
        1,
        Command::Import {
            session: SessionId::new(),
            image: Box::new(image(1025)),
        },
    );
    let mut replay = Replay::new(0, BTreeMap::new(), budget()).unwrap();
    replay.push(&entry).unwrap();
    let roots = replay.finish(1).unwrap();
    assert_eq!(roots.len(), 1);
    assert_eq!(roots[0].packs.len(), 1025);
    let mut subsumed = Replay::new(3, BTreeMap::new(), budget()).unwrap();
    subsumed.push(&entry).unwrap();
    assert!(subsumed.finish(3).unwrap().is_empty());
}

#[test]
fn base_assembly_and_nested_fragments_reconstruct_before_capture() {
    let command = Command::Import {
        session: SessionId::new(),
        image: Box::new(image(300)),
    };
    let text = serde_json::to_string(&command).unwrap();
    let split = text.len() / 2;
    let id = uuid::Uuid::new_v4();
    let prefix = Assembly {
        total: 2,
        next: 1,
        at_ms: 1,
        data: text[..split].into(),
    };
    let mut replay = Replay::new(1, BTreeMap::from([(id, prefix)]), budget()).unwrap();
    replay
        .push(&row(
            2,
            Command::Batch {
                commands: vec![Command::Part {
                    id,
                    seq: 1,
                    total: 2,
                    at_ms: 1,
                    data: text[split..].into(),
                }],
            },
        ))
        .unwrap();
    let roots = replay.finish(2).unwrap();
    assert_eq!(roots[0].packs.len(), 300);
}

#[test]
fn missing_tail_middle_or_unfinished_legacy_is_not_an_empty_closure() {
    let command = || Command::FeedAcked { through: (0, 0) };
    let mut replay = Replay::new(0, BTreeMap::new(), budget()).unwrap();
    replay.push(&row(1, command())).unwrap();
    assert!(replay.finish(2).is_err());
    let mut replay = Replay::new(0, BTreeMap::new(), budget()).unwrap();
    assert!(replay.push(&row(2, command())).is_err());
    assert!(
        replay.push(&row(1, command())).is_err(),
        "failed preparation must stay poisoned"
    );
    assert!(replay.finish(0).is_err());
    let mut replay = Replay::new(0, BTreeMap::new(), budget()).unwrap();
    replay
        .push(&row(
            1,
            Command::Part {
                id: uuid::Uuid::new_v4(),
                seq: 0,
                total: 2,
                at_ms: 1,
                data: "{\"op\":".into(),
            },
        ))
        .unwrap();
    assert!(replay.finish(1).is_err());
}

#[test]
fn budgets_poison_preparation_without_publishing_partial_refs() {
    for limits in [
        ReplayBudget {
            references: 256,
            ..budget()
        },
        ReplayBudget {
            pages: 2,
            ..budget()
        },
        ReplayBudget {
            encoded_bytes: 1,
            ..budget()
        },
        ReplayBudget {
            commands: 0,
            ..budget()
        },
    ] {
        let mut replay = Replay::new(0, BTreeMap::new(), limits).unwrap();
        assert!(
            replay
                .push(&row(
                    1,
                    Command::Import {
                        session: SessionId::new(),
                        image: Box::new(image(300))
                    }
                ))
                .is_err()
        );
        assert!(replay.finish(0).is_err());
    }
    let mut replay = Replay::new(
        0,
        BTreeMap::new(),
        ReplayBudget {
            assembly_bytes: 2,
            ..budget()
        },
    )
    .unwrap();
    assert!(
        replay
            .push(&row(
                1,
                Command::Part {
                    id: uuid::Uuid::new_v4(),
                    seq: 0,
                    total: 2,
                    at_ms: 1,
                    data: "oversized".into()
                }
            ))
            .is_err()
    );
    assert!(replay.finish(0).is_err());
}

#[test]
fn invalid_or_restarted_fragment_is_not_silently_discarded() {
    let id = uuid::Uuid::new_v4();
    let part = |seq: u64| {
        row(
            seq + 1,
            Command::Part {
                id,
                seq: 0,
                total: 2,
                at_ms: 1,
                data: "{".into(),
            },
        )
    };
    let mut replay = Replay::new(0, BTreeMap::new(), budget()).unwrap();
    replay.push(&part(0)).unwrap();
    assert!(replay.push(&part(1)).is_err());
    assert!(replay.finish(1).is_err());
}

#[test]
fn unsupported_protocol_witness_is_not_a_pack_free_command() {
    let mut replay = Replay::new(0, BTreeMap::new(), budget()).unwrap();
    assert!(
        replay
            .push(&row(
                1,
                Command::BumpProtocol {
                    version: crate::protocol::MAX_PROTOCOL_VERSION + 1,
                    members: vec![1]
                }
            ))
            .is_err()
    );
    assert!(replay.finish(1).is_err());
}
