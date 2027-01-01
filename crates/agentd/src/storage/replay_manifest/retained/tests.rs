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
        workspace_bytes: 1 << 20,
        workspace_objects: 100,
        workspace_object_bytes: 1 << 20,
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

#[test]
fn committed_new_part_expires_old_base_assembly_like_the_real_state_machine() {
    let old = uuid::Uuid::new_v4();
    let parts = BTreeMap::from([(
        old,
        Assembly {
            at_ms: 1,
            total: 2,
            next: 1,
            data: "{\"op\":".into(),
        },
    )]);
    let command = Command::Part {
        id: uuid::Uuid::new_v4(),
        seq: 0,
        total: 1,
        at_ms: 1 + 10 * 60 * 1000,
        data: serde_json::to_string(&Command::FeedAcked { through: (0, 0) }).unwrap(),
    };
    let mut state = ShardState {
        parts: parts.clone(),
        ..Default::default()
    };
    state.apply(command.clone(), &mut Vec::new());
    assert!(state.parts.is_empty());
    let mut replay = Replay::new(0, parts, budget()).unwrap();
    replay.push(&row(1, command)).unwrap();
    assert_eq!(replay.finish(1).unwrap().len(), 1);
}

#[test]
fn wall_clock_or_unrelated_committed_work_does_not_expire_opaque_parts() {
    let parts = BTreeMap::from([(
        uuid::Uuid::new_v4(),
        Assembly {
            at_ms: 1,
            total: 2,
            next: 1,
            data: "{\"op\":".into(),
        },
    )]);
    let mut replay = Replay::new(0, parts, budget()).unwrap();
    replay
        .push(&row(
            1,
            Command::Reserve {
                session: SessionId::new(),
                now_ms: i64::MAX,
            },
        ))
        .unwrap();
    assert!(replay.finish(1).is_err());
}

#[test]
fn conditional_fragment_cannot_expire_a_prefix_when_chain_may_skip_it() {
    let parts = BTreeMap::from([(
        uuid::Uuid::new_v4(),
        Assembly {
            at_ms: 1,
            total: 2,
            next: 1,
            data: "{\"op\":".into(),
        },
    )]);
    // A missing session rejects RevertPrepare. Its following fragment is not
    // applied, so a projection without sessions cannot use its time as proof.
    let command = Command::Chain {
        commands: vec![
            Command::RevertPrepare {
                session: SessionId::new(),
                incarnation: 1,
                generation: 0,
                current_branch: 0,
                expected_pending: None,
                branch: 99,
            },
            Command::Part {
                id: uuid::Uuid::new_v4(),
                seq: 0,
                total: 1,
                at_ms: 1 + 10 * 60 * 1000,
                data: serde_json::to_string(&Command::FeedAcked { through: (0, 0) }).unwrap(),
            },
        ],
    };
    let mut state = ShardState {
        parts: parts.clone(),
        ..Default::default()
    };
    state.apply(command.clone(), &mut Vec::new());
    assert_eq!(state.parts.len(), 1);
    let mut replay = Replay::new(0, parts, budget()).unwrap();
    assert!(replay.push(&row(1, command)).is_err());
}

#[test]
fn legacy_segment_context_is_preserved_through_completed_multipart_and_nested_images() {
    let session = SessionId::new();
    let other = SessionId::new();
    let legacy = SegRef::legacy(1, 8, 7);
    let command = Command::Batch {
        commands: vec![
            Command::Stored {
                session,
                seg: legacy,
            },
            Command::Import {
                session: other,
                image: Box::new(SessionState {
                    segments: vec![legacy, SegRef::legacy(9, 10, 0)],
                    ..Default::default()
                }),
            },
        ],
    };
    let text = serde_json::to_string(&command).unwrap();
    let id = uuid::Uuid::new_v4();
    let split = text.len() / 2;
    let mut replay = Replay::new(0, BTreeMap::new(), budget()).unwrap();
    for (seq, data) in [&text[..split], &text[split..]].into_iter().enumerate() {
        replay
            .push(&row(
                seq as u64 + 1,
                Command::Part {
                    id,
                    seq: seq as u32,
                    total: 2,
                    at_ms: 1,
                    data: data.into(),
                },
            ))
            .unwrap();
    }
    let roots = replay.finish(2).unwrap();
    assert!(roots[0].legacy_segments.is_empty());
    assert_eq!(
        roots[1].legacy_segments,
        BTreeSet::from([
            LegacySegment {
                session,
                from: 1,
                to: 8,
                branch: 7
            },
            LegacySegment {
                session: other,
                from: 1,
                to: 8,
                branch: 7
            },
            LegacySegment {
                session: other,
                from: 9,
                to: 10,
                branch: 0
            },
        ])
    );
    let store = Store::open("memory:///legacy-context").unwrap();
    let expected = [
        store.segment_key(session, legacy),
        store.messages_key(session, legacy),
    ];
    assert_eq!(
        LegacySegment {
            session,
            from: 1,
            to: 8,
            branch: 7
        }
        .keys(&store),
        expected
    );
}

#[test]
fn legacy_references_share_the_explicit_budget_and_poison_partial_results() {
    let mut replay = Replay::new(
        0,
        BTreeMap::new(),
        ReplayBudget {
            references: 1,
            ..budget()
        },
    )
    .unwrap();
    assert!(
        replay
            .push(&row(
                1,
                Command::Import {
                    session: SessionId::new(),
                    image: Box::new(SessionState {
                        segments: vec![SegRef::legacy(1, 2, 0), SegRef::legacy(3, 4, 0)],
                        ..Default::default()
                    })
                }
            ))
            .is_err()
    );
    assert!(replay.finish(1).is_err());
}

#[test]
fn rejected_runtime_batch_cannot_expire_an_assembly_via_its_unapplied_part() {
    let parts = BTreeMap::from([(
        uuid::Uuid::new_v4(),
        Assembly {
            at_ms: 1,
            total: 2,
            next: 1,
            data: "{\"op\":".into(),
        },
    )]);
    let session = SessionId::new();
    let mut state = ShardState {
        active_protocol_version: 5,
        parts: parts.clone(),
        sessions: std::collections::HashMap::from([(
            session,
            SessionState {
                definition: std::sync::Arc::new(
                    serde_json::json!({"capabilities":[{"ref":"injected:custom_context","config":{"runtime_services":{"session_spend":true}}}]}),
                ),
                ..Default::default()
            },
        )]),
        ..Default::default()
    };
    let command = Command::Batch {
        commands: vec![
            Command::Redefine {
                session,
                definition: serde_json::json!({}),
            },
            Command::Part {
                id: uuid::Uuid::new_v4(),
                seq: 0,
                total: 1,
                at_ms: 1 + 10 * 60 * 1000,
                data: serde_json::to_string(&Command::FeedAcked { through: (0, 0) }).unwrap(),
            },
        ],
    };
    let response = state.apply(command.clone(), &mut Vec::new());
    assert!(matches!(response, crate::state::Response::Rejected { .. }));
    assert_eq!(state.parts.len(), 1);
    let mut replay = Replay::new(0, parts, budget()).unwrap();
    assert!(replay.push(&row(1, command)).is_err());
}

#[test]
fn applied_legacy_replay_uses_actual_chain_outcomes_and_then_makes_progress() {
    let log_zero = row(0, Command::FeedAcked { through: (0, 0) }).log_id;
    let old = uuid::Uuid::new_v4();
    let state = ShardState {
        last_applied: Some(log_zero),
        parts: BTreeMap::from([(
            old,
            Assembly {
                at_ms: 1,
                total: 2,
                next: 1,
                data: "{\"op\":".into(),
            },
        )]),
        ..Default::default()
    };
    let clear = |id| Command::Part {
        id,
        seq: 0,
        total: 1,
        at_ms: 1 + crate::state::PART_TTL_MS,
        data: serde_json::to_string(&Command::FeedAcked { through: (0, 0) }).unwrap(),
    };
    let mut replay = Replay::applied(state, budget()).unwrap();
    replay
        .push(&row(
            1,
            Command::Chain {
                commands: vec![
                    Command::RevertPrepare {
                        session: SessionId::new(),
                        incarnation: 1,
                        generation: 0,
                        current_branch: 0,
                        expected_pending: None,
                        branch: 99,
                    },
                    clear(uuid::Uuid::new_v4()),
                ],
            },
        ))
        .unwrap();
    assert!(replay.parts.contains_key(&old));
    replay.push(&row(2, clear(uuid::Uuid::new_v4()))).unwrap();
    let roots = replay.finish(2).unwrap();
    assert!(
        roots
            .iter()
            .all(|root| root.packs.is_empty() && root.legacy_segments.is_empty())
    );
}

#[test]
fn applied_replay_captures_committed_legacy_restarts_but_not_rejected_images() {
    let log_zero = row(0, Command::FeedAcked { through: (0, 0) }).log_id;
    let id = uuid::Uuid::new_v4();
    let state = ShardState {
        last_applied: Some(log_zero),
        parts: BTreeMap::from([(
            id,
            Assembly {
                at_ms: 1,
                total: 2,
                next: 1,
                data: "abandoned".into(),
            },
        )]),
        ..Default::default()
    };
    let session = SessionId::new();
    let command = Command::Import {
        session,
        image: Box::new(SessionState {
            generation: 1,
            ..image(300)
        }),
    };
    let mut replay = Replay::applied(state, budget()).unwrap();
    replay
        .push(&row(
            1,
            Command::Part {
                id,
                seq: 0,
                total: 1,
                at_ms: 2,
                data: serde_json::to_string(&command).unwrap(),
            },
        ))
        .unwrap();
    // This stale generation is rejected by the real reducer; its 700 packs
    // are not a new owner and must not prevent eventual orphan collection.
    replay
        .push(&row(
            2,
            Command::Import {
                session,
                image: Box::new(image(700)),
            },
        ))
        .unwrap();
    let roots = replay.finish(2).unwrap();
    assert_eq!(roots[0].packs.len(), 300);
    assert!(roots[1].packs.is_empty());
}

mod budget_scope;
