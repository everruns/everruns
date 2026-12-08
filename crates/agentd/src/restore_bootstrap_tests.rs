//! Bootstrap membership must survive log-only protocol and mutable-state recovery.
use super::*;
use crate::dp::{MutableAuthority, MutableRecoveryStep};
use crate::platform::Op;
use crate::session_records::RecordOp;
use crate::wal::tests::append_durable;
use everruns_contracts::runtime::session_resource::{
    RegisterSessionResource, SessionResourceStatus,
};
use everruns_contracts::typed_id::EventId;
use std::collections::BTreeSet;

fn fixture() -> (SessionId, Vec<Entry>) {
    let session = SessionId::new();
    let members = BTreeMap::from([(
        1,
        BasicNode {
            addr: "127.0.0.1:1".into(),
        },
    )]);
    let mut log = vec![Entry {
        log_id: crate::wal::tests::entry(0, 0).log_id,
        payload: EntryPayload::Membership(Membership::new(vec![BTreeSet::from([1])], members)),
    }];
    let authority = MutableAuthority {
        session,
        org: "org".into(),
        incarnation: 1,
        generation: 1,
        history_branch: 0,
        revision: 0,
        pending: true,
    };
    let request = EventId::new();
    let resource = |name: &str, now_ms| Command::Platform {
        session,
        action: Op::Records(RecordOp::RegisterResource {
            entry: RegisterSessionResource {
                session_id: session,
                resource_id: "same".into(),
                kind: "browser".into(),
                display_name: name.into(),
                status: SessionResourceStatus::Active,
                metadata: serde_json::json!({}),
            },
        }),
        now_ms,
        seed: EventId::new(),
    };
    let commands = vec![
        Command::Import {
            session,
            image: Box::new(SessionState {
                tenant: Some("org".into()),
                generation: 1,
                ..Default::default()
            }),
        },
        Command::Activate {
            session,
            generation: 1,
        },
        Command::BumpProtocol {
            version: 2,
            members: vec![1],
        },
        Command::BumpProtocol {
            version: 3,
            members: vec![1],
        },
        Command::BumpProtocol {
            version: 4,
            members: vec![1],
        },
        Command::CompleteMutableRecovery {
            step: MutableRecoveryStep {
                authority: authority.clone(),
                request,
                activate: false,
            },
            now_ms: 100,
        },
        Command::CompleteMutableRecovery {
            step: MutableRecoveryStep {
                authority,
                request,
                activate: true,
            },
            now_ms: 100,
        },
        resource("before-point", 100),
        resource("future", 300),
    ];
    log.extend(
        commands
            .into_iter()
            .enumerate()
            .map(|(offset, command)| Entry {
                log_id: crate::wal::tests::entry(1, offset as u64 + 1).log_id,
                payload: EntryPayload::Normal(command),
            }),
    );
    (session, log)
}
fn assert_state(restored: &Restored, session: SessionId, latest: bool) {
    assert_eq!(restored.state.active_protocol_version(), 4);
    assert_eq!(
        restored
            .state
            .membership
            .membership()
            .voter_ids()
            .collect::<Vec<_>>(),
        vec![1]
    );
    let held = &restored.state.sessions[&session];
    assert!(held.mutable_projection);
    assert_eq!(held.mutation_revision, if latest { 3 } else { 2 });
    assert_eq!(
        held.platform.records.resources["same"].display_name,
        if latest { "future" } else { "before-point" }
    );
    assert_eq!(held.state_revision, if latest { 9 } else { 8 });
    let positions: Vec<_> = restored
        .state
        .feed
        .records
        .iter()
        .map(|r| r.index)
        .collect();
    assert!(
        positions.contains(&7),
        "baseline uses activation index: {positions:?}"
    );
    assert!(
        positions.contains(&8),
        "resource uses mutation index: {positions:?}"
    );
}

#[tokio::test]
async fn shipped_bootstrap_membership_replays_protocol_and_mutable_state_at_latest_and_pit() {
    for snapshot_at_zero in [false, true] {
        let (session, log) = fixture();
        let dir = tempfile::tempdir().unwrap();
        let wal = crate::wal::Wal::open(dir.path()).unwrap();
        append_durable(&wal, log.clone()).await;
        let store = Store::open("memory:///").unwrap();
        if snapshot_at_zero {
            let mut state = ShardState::default();
            replay(&mut state, log[0].clone(), &mut Vec::new()).unwrap();
            let meta = SnapshotMeta {
                last_log_id: state.last_applied,
                last_membership: state.membership.clone(),
                snapshot_id: "bootstrap".into(),
            };
            store
                .put_snapshot(
                    0,
                    "bootstrap",
                    0,
                    0,
                    0,
                    crate::sm::archived_parts(
                        &meta,
                        bytes::Bytes::from(serde_json::to_vec(&state).unwrap()),
                    )
                    .unwrap(),
                )
                .await
                .unwrap();
        }
        let shipper = crate::ship::Shipper::new(store.clone(), 0, wal);
        assert_eq!(shipper.ship(9, 0).await.unwrap(), 9);
        assert_eq!(store.shipped(0, 0).await.unwrap(), vec![(0, 9)]);
        assert_state(&state_at(&store, 0, None).await.unwrap(), session, true);
        assert_state(
            &state_at(&store, 0, Some(200)).await.unwrap(),
            session,
            false,
        );
    }
}

#[tokio::test]
async fn a_survivor_without_any_archived_state_replays_its_bootstrap_membership() {
    let (session, log) = fixture();
    let dir = tempfile::tempdir().unwrap();
    let wal = crate::wal::Wal::open(dir.path().join("wal")).unwrap();
    append_durable(&wal, log).await;
    let store = Store::open("memory:///").unwrap();
    let restored = with_survivor(&store, 0, dir.path()).await.unwrap();
    assert_eq!(restored.from_survivor, 10);
    assert_state(&restored, session, true);
}

#[tokio::test]
async fn a_live_replica_backfills_the_actual_bootstrap_entry_omitted_by_an_older_writer() {
    let (session, log) = fixture();
    let dir = tempfile::tempdir().unwrap();
    let wal = crate::wal::Wal::open(dir.path()).unwrap();
    append_durable(&wal, log.clone()).await;
    let store = Store::open("memory:///").unwrap();
    store
        .put_log(0, 0, 1, 9, serde_json::to_vec(&log[1..]).unwrap())
        .await
        .unwrap();
    let shipper = crate::ship::Shipper::new(store.clone(), 0, wal);
    shipper.ship(9, 0).await.unwrap();
    assert_eq!(store.shipped(0, 0).await.unwrap(), vec![(0, 0), (1, 9)]);
    assert_state(&state_at(&store, 0, None).await.unwrap(), session, true);
}

#[tokio::test]
async fn missing_bootstrap_refuses_modern_replay_instead_of_silently_dropping_the_ratchet() {
    let (_, log) = fixture();
    let store = Store::open("memory:///").unwrap();
    store
        .put_log(0, 0, 1, 9, serde_json::to_vec(&log[1..]).unwrap())
        .await
        .unwrap();
    let error = state_at(&store, 0, None).await.unwrap_err();
    assert!(
        error.to_string().contains("without bootstrap membership"),
        "{error}"
    );
    let mut state = ShardState::default();
    let nested = Entry {
        log_id: log[1].log_id,
        payload: EntryPayload::Normal(Command::Batch {
            commands: vec![Command::Chain {
                commands: vec![Command::BumpProtocol {
                    version: 2,
                    members: vec![],
                }],
            }],
        }),
    };
    let error = replay(&mut state, nested, &mut Vec::new()).unwrap_err();
    assert!(
        error.to_string().contains("without bootstrap membership"),
        "{error}"
    );
    assert!(
        state.last_applied.is_none(),
        "refusal must not advance replay state"
    );
}

#[tokio::test]
async fn missing_bootstrap_needs_a_real_archived_base_after_the_wal_purges_it() {
    use openraft::storage::RaftLogStorage;
    let (session, log) = fixture();
    let dir = tempfile::tempdir().unwrap();
    let mut wal = crate::wal::Wal::open(dir.path()).unwrap();
    append_durable(&wal, log.clone()).await;
    wal.purge(log[0].log_id).await.unwrap();
    let store = Store::open("memory:///").unwrap();
    store
        .put_log(0, 0, 1, 9, serde_json::to_vec(&log[1..]).unwrap())
        .await
        .unwrap();
    let shipper = crate::ship::Shipper::new(store.clone(), 0, wal.clone());
    let error = shipper.ship(9, 0).await.unwrap_err();
    assert!(
        error.to_string().contains("bootstrap membership is absent"),
        "{error}"
    );
    let empty_store = Store::open("memory:///").unwrap();
    let no_prefix = crate::ship::Shipper::new(empty_store, 0, wal);
    let error = no_prefix.ship(9, 0).await.unwrap_err();
    assert!(
        error.to_string().contains("has no archived snapshot"),
        "{error}"
    );
    let mut state = ShardState::default();
    replay(&mut state, log[0].clone(), &mut Vec::new()).unwrap();
    let meta = SnapshotMeta {
        last_log_id: state.last_applied,
        last_membership: state.membership.clone(),
        snapshot_id: "bootstrap".into(),
    };
    store
        .put_snapshot(
            0,
            "bootstrap",
            0,
            0,
            0,
            crate::sm::archived_parts(
                &meta,
                bytes::Bytes::from(serde_json::to_vec(&state).unwrap()),
            )
            .unwrap(),
        )
        .await
        .unwrap();
    shipper.ship(9, 0).await.unwrap();
    assert_state(&state_at(&store, 0, None).await.unwrap(), session, true);
}

#[tokio::test]
async fn an_archived_index_zero_requires_the_survivor_to_prove_its_join() {
    let (_, log) = fixture();
    let store = Store::open("memory:///").unwrap();
    store
        .put_log(0, 0, 0, 0, serde_json::to_vec(&log[..1]).unwrap())
        .await
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let wal = crate::wal::Wal::open(dir.path().join("wal")).unwrap();
    append_durable(
        &wal,
        vec![
            crate::wal::tests::entry(2, 0),
            crate::wal::tests::entry(2, 1),
        ],
    )
    .await;
    let error = with_survivor(&store, 0, dir.path()).await.unwrap_err();
    assert!(
        error.to_string().contains("not this shard's log"),
        "{error}"
    );
}

#[tokio::test]
async fn an_empty_wal_cannot_claim_that_index_zero_is_durable() {
    let dir = tempfile::tempdir().unwrap();
    let wal = crate::wal::Wal::open(dir.path()).unwrap();
    let store = Store::open("memory:///").unwrap();
    let shipper = crate::ship::Shipper::new(store.clone(), 0, wal);
    let error = shipper.flush(0, 0, || 0).await.unwrap_err();
    assert!(
        error.to_string().contains("no archived snapshot covers"),
        "{error}"
    );
    assert_eq!(shipper.shipped(), None);
    assert!(store.shipped(0, 0).await.unwrap().is_empty());
}

#[tokio::test]
async fn a_survivor_bootstrap_repairs_old_archive_replay_only_after_proving_the_join() {
    let (session, log) = fixture();
    let store = Store::open("memory:///").unwrap();
    store
        .put_log(0, 0, 1, 9, serde_json::to_vec(&log[1..]).unwrap())
        .await
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let wal = crate::wal::Wal::open(dir.path().join("wal")).unwrap();
    append_durable(&wal, log.clone()).await;
    let restored = with_survivor(&store, 0, dir.path()).await.unwrap();
    assert_eq!(restored.from_survivor, 1);
    assert_state(&restored, session, true);
    assert_eq!(
        store.shipped(0, 0).await.unwrap(),
        vec![(1, 9)],
        "read-only restore must not publish a provisional bootstrap"
    );
    let wrong_dir = tempfile::tempdir().unwrap();
    let wrong_wal = crate::wal::Wal::open(wrong_dir.path().join("wal")).unwrap();
    let wrong: Vec<_> = log
        .into_iter()
        .map(|mut entry| {
            entry.log_id = crate::wal::tests::entry(2, entry.log_id.index).log_id;
            entry
        })
        .collect();
    append_durable(&wrong_wal, wrong).await;
    let error = with_survivor(&store, 0, wrong_dir.path())
        .await
        .unwrap_err();
    assert!(
        error.to_string().contains("not this shard's log"),
        "{error}"
    );
}

#[tokio::test]
async fn an_unarchived_local_snapshot_recovers_old_archive_ratchets_only_after_a_real_join() {
    use openraft::storage::RaftLogStorage;
    let (session, mut log) = fixture();
    log.push(crate::wal::tests::entry(1, 10));
    let mut state = ShardState::default();
    for entry in &log {
        replay(&mut state, entry.clone(), &mut Vec::new()).unwrap();
    }
    let meta = SnapshotMeta {
        last_log_id: state.last_applied,
        last_membership: state.membership.clone(),
        snapshot_id: "local-only".into(),
    };
    let store = Store::open("memory:///").unwrap();
    store
        .put_log(0, 0, 1, 9, serde_json::to_vec(&log[1..10]).unwrap())
        .await
        .unwrap();
    for (wrong_term, purge_tip) in [(false, false), (true, false), (false, true)] {
        let dir = tempfile::tempdir().unwrap();
        let mut wal = crate::wal::Wal::open(dir.path().join("wal")).unwrap();
        let mut held = log.clone();
        if wrong_term {
            for entry in &mut held {
                entry.log_id = crate::wal::tests::entry(2, entry.log_id.index).log_id;
            }
        }
        append_durable(&wal, held.clone()).await;
        wal.purge(held[if purge_tip { 10 } else { 0 }].log_id)
            .await
            .unwrap();
        crate::sm::write_snapshot_file(
            &dir.path().join("snapshots"),
            &meta,
            &serde_json::to_vec(&state).unwrap(),
        )
        .unwrap();
        let result = with_survivor(&store, 0, dir.path()).await;
        if wrong_term {
            assert!(
                result
                    .unwrap_err()
                    .to_string()
                    .contains("not this shard's log")
            );
        } else if purge_tip {
            assert!(
                result
                    .unwrap_err()
                    .to_string()
                    .contains("snapshot ancestry cannot be verified")
            );
        } else {
            let restored = result.unwrap();
            assert_eq!(restored.last, 10);
            assert_state(&restored, session, true);
            assert!(
                restored.from.is_none(),
                "local snapshot must not pretend to be archived"
            );
        }
    }
    assert!(store.snapshot_copies(0).await.unwrap().is_empty());
    assert_eq!(
        store.shipped(0, 0).await.unwrap(),
        vec![(1, 9)],
        "provisional recovery never writes Store"
    );
}
