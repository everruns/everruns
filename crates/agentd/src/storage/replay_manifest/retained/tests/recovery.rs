//! Cold-store preparation + the real additive collector path, with quiesced
//! writers. This does not qualify online admission, selection or fencing.

use super::*;
use crate::packs::PackBuilder;
use crate::state::Command;
use crate::types::Entry;
use object_store::ObjectStoreExt;
use openraft::RaftSnapshotBuilder;
use std::fs::File;
use std::time::Duration;

fn entry(index: u64, command: Command) -> Entry {
    Entry {
        log_id: openraft::LogId::new(openraft::CommittedLeaderId::new(1, 1), index),
        payload: openraft::EntryPayload::Normal(command),
    }
}

async fn checkpoint(
    store: &Store,
    local: &std::path::Path,
    state: &ShardState,
) -> (crate::sm::Meta, File, Vec<PackId>) {
    let packs = state
        .sessions
        .values()
        .flat_map(|s| s.segments.iter().filter_map(|s| s.pack))
        .collect::<Vec<_>>();
    let shared = crate::sm::Shared::new(store.clone(), 0);
    let mut machine = crate::sm::StateMachine::open(local, shared.clone()).unwrap();
    *shared.state.write() = state.clone();
    shared
        .applied
        .send_replace(state.last_applied.map_or(0, |id| id.index));
    let meta = machine.build_snapshot().await.unwrap().meta;
    let file = File::open(local.join("current.snap")).unwrap();
    (meta, file, packs)
}

fn initial(session: SessionId, other: SessionId, start: i64) -> ShardState {
    let log_zero = openraft::LogId::new(openraft::CommittedLeaderId::new(1, 1), 0);
    ShardState {
        last_applied: Some(log_zero),
        clock_ms: start,
        active_protocol_version: crate::protocol::MAX_PROTOCOL_VERSION,
        membership: openraft::StoredMembership::new(
            Some(log_zero),
            openraft::Membership::new(
                vec![std::collections::BTreeSet::from([1])],
                std::collections::BTreeMap::from([(
                    1,
                    openraft::BasicNode {
                        addr: "127.0.0.1:1".into(),
                    },
                )]),
            ),
        ),
        sessions: std::collections::HashMap::from([
            (session, SessionState::default()),
            (
                other,
                SessionState {
                    branch: 7,
                    ..Default::default()
                },
            ),
        ]),
        ..Default::default()
    }
}

#[tokio::test]
async fn prepared_current_wal_roots_preserve_history_and_allow_real_orphan_reclaim() {
    archive_outage(false).await;
}

#[tokio::test]
async fn prepared_mixed_legacy_roots_preserve_history_and_eventually_expire() {
    archive_outage(true).await;
}

async fn archive_outage(legacy_first: bool) {
    let primary = tempfile::tempdir().unwrap();
    let local = tempfile::tempdir().unwrap();
    let local_path = local.path().to_owned();
    let url = url::Url::from_directory_path(primary.path()).unwrap();
    let store = Store::open(url.as_ref()).unwrap();
    assert_eq!(store.archive_encoding, crate::store::ArchiveEncoding::Plain);
    let session = SessionId::new();
    let other = SessionId::new();
    let start = crate::node::now_ms();
    let day = 86_400_000;
    let base = initial(session, other, start);
    let (meta, file, packs) = checkpoint(&store, local.path(), &base).await;
    store
        .put_snapshot_file(0, &meta.snapshot_id, 0, 0, start, &file, &packs)
        .await
        .unwrap();
    drop(file);
    drop(base);

    let needed = pack_with_one(&store, session).await;
    let garbage = pack_with_one(&store, SessionId::new()).await;
    let rows = vec![
        entry(
            1,
            Command::Stored {
                session,
                seg: needed,
            },
        ),
        entry(
            2,
            Command::Reserve {
                session: other,
                now_ms: start + day,
            },
        ),
        entry(
            3,
            Command::Chain {
                commands: vec![
                    Command::RevertPrepare {
                        session,
                        incarnation: 1,
                        generation: 0,
                        current_branch: 0,
                        expected_pending: None,
                        branch: 99,
                    },
                    Command::Revert {
                        session,
                        image: Box::new(SessionState::default()),
                        branch: 99,
                        now_ms: start + 6 * day,
                    },
                ],
            },
        ),
    ];
    // Commit to both primary shipment and the durable local WAL before
    // simulating loss of every original local checkpoint and log.
    if legacy_first {
        // Historical raw JSON via the real off-path object API, followed by
        // a current sealed range. A new put_log sidecar alone cannot cover it.
        store
            .put_object(
                "shards/0/log/i0/00000000000000000001-00000000000000000001.json",
                serde_json::to_vec(&rows[..1]).unwrap(),
            )
            .await
            .unwrap();
        store
            .put_log(0, 0, 2, 3, serde_json::to_vec(&rows[1..]).unwrap())
            .await
            .unwrap();
    } else {
        store
            .put_log(0, 0, 1, 3, serde_json::to_vec(&rows).unwrap())
            .await
            .unwrap();
    }
    let wal = crate::wal::Wal::open(local.path().join("wal")).unwrap();
    crate::wal::tests::append_durable(&wal, rows).await;
    let witness = crate::restore::ShippedTip {
        incarnation: 0,
        last_index: 3,
    };
    let newest = crate::restore::state_at_known_tip(&store, 0, witness)
        .await
        .unwrap();
    assert_eq!(
        newest.state.sessions[&session].branch, 99,
        "restore handshake applied"
    );
    assert!(newest.state.sessions[&session].segments.is_empty());
    assert_eq!(newest.state.sessions[&other].branch, 7);
    let middle = crate::restore::state_at(&store, 0, Some(start + 3 * day))
        .await
        .unwrap();
    assert_eq!(middle.last, 2);
    assert_eq!(middle.state.sessions[&session].segments, [needed]);
    assert_eq!(store.load(session, &[needed], 1, 5).await.unwrap().len(), 5);

    // The local checkpoint exists, but its actual archival publication fails.
    let (meta, file, packs) = checkpoint(&store, local.path(), &middle.state).await;
    let (outage, faults) = store
        .clone()
        .with_test_faults("put:shards/0/snapshots/:503:100")
        .unwrap();
    assert!(
        outage
            .put_snapshot_file(0, &meta.snapshot_id, 0, 2, start + day, &file, &packs)
            .await
            .is_err()
    );
    assert!(faults.remaining() < 100, "failure actually injected");
    assert_eq!(store.snapshot_copies(0).await.unwrap().len(), 1);
    drop((outage, faults, file, middle, newest, wal, store));
    local.close().unwrap();
    assert!(
        !local_path.exists(),
        "no original checkpoint or WAL remains"
    );

    let store = Store::open(url.as_ref()).unwrap();
    let latest = crate::restore::state_at_known_tip(&store, 0, witness)
        .await
        .unwrap();
    assert_eq!(latest.state.sessions[&session].branch, 99);
    assert_eq!(latest.state.sessions[&other].branch, 7);
    let window = Duration::from_secs(7 * 24 * 3600);
    let later = start + 9 * day;
    let base = store.snapshot_copies(0).await.unwrap().remove(0);
    let observed = observe(&store, 0, &base, witness, read_budget())
        .await
        .unwrap();
    let applied = observe_applied(&store, 0, &base, witness, read_budget())
        .await
        .unwrap();
    assert_eq!(applied.base_sha256, observed.base_sha256);
    assert_eq!(applied.last_index, observed.last_index);
    assert_eq!(applied.roots.len(), observed.roots.len());
    for (actual, projected) in applied.roots.iter().zip(&observed.roots) {
        assert_eq!(actual.log_id, projected.log_id);
        assert_eq!(actual.packs, projected.packs);
        assert_eq!(actual.legacy_segments, projected.legacy_segments);
    }
    assert_eq!(observed.roots.len(), 3);
    assert_eq!(
        observed.roots[0].packs,
        BTreeSet::from([needed.pack.unwrap()])
    );
    assert!(observed.roots[1..].iter().all(|r| r.packs.is_empty()));
    let protection = observed
        .roots
        .iter()
        .flat_map(|r| r.packs.iter().copied())
        .collect();
    let collected = store
        .sweep_packs_retaining(window, later, protection)
        .await
        .unwrap();
    let past = crate::restore::state_at(&store, 0, Some(start + 3 * day))
        .await
        .unwrap();
    assert_eq!(past.last, 2);
    assert_eq!(past.state.sessions[&session].segments, [needed]);
    let history = store
        .load(session, &past.state.sessions[&session].segments, 1, 5)
        .await;
    let needed_missing = matches!(
        store
            .inner
            .head(&store.pack_key(needed.pack.unwrap()))
            .await,
        Err(object_store::Error::NotFound { .. })
    );
    let garbage_reclaimed = matches!(
        store
            .inner
            .head(&store.pack_key(garbage.pack.unwrap()))
            .await,
        Err(object_store::Error::NotFound { .. })
    );
    assert!(
        history.is_ok(),
        "retained-WAL history lost: legacy_first={legacy_first}, needed_pack_missing={needed_missing}, garbage_reclaimed={garbage_reclaimed}, packs_removed={}",
        collected.deleted
    );
    assert_eq!(history.unwrap().len(), 5);
    assert!(garbage_reclaimed, "keeping every pack does not pass");
    assert_eq!(collected.deleted, 1);
    drop((past, latest));
    let store = Store::open(url.as_ref()).unwrap();
    let observed = observe(&store, 0, &base, witness, read_budget())
        .await
        .unwrap();
    let protection = observed.roots.into_iter().flat_map(|r| r.packs).collect();
    let repeated = store
        .sweep_packs_retaining(window, later, protection)
        .await
        .unwrap();
    assert_eq!(
        repeated.skipped, None,
        "complete known roots must not globally defer"
    );
    assert_eq!(repeated.deleted, 0);
    // A durable empty replacement subsumes the old entry, even while the
    // physical range ending at that base remains for bootstrap. Exercise the
    // SAME preparation/additive collector path, not a fallback legacy pass.
    let replacement = crate::restore::state_at_known_tip(&store, 0, witness)
        .await
        .unwrap();
    let scratch = tempfile::tempdir().unwrap();
    for n in 0..4 {
        let (_meta, file, packs) = checkpoint(&store, scratch.path(), &replacement.state).await;
        store
            .put_snapshot_file(
                0,
                &format!("replacement-{n}"),
                0,
                3,
                start + 6 * day,
                &file,
                &packs,
            )
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    store.collect(0, false, window, later + day).await.unwrap();
    let kept = store.snapshot_copies(0).await.unwrap();
    assert!(kept.iter().all(|c| c.index == 3));
    assert!(!kept.iter().any(|c| c.key == base.key));
    assert_eq!(
        store.shipped(0, 0).await.unwrap(),
        if legacy_first {
            vec![(2, 3)]
        } else {
            vec![(1, 3)]
        }
    );
    let base = kept.first().unwrap();
    let observed = observe(&store, 0, base, witness, read_budget())
        .await
        .unwrap();
    assert!(observed.roots.is_empty());
    let protection = observed.roots.into_iter().flat_map(|r| r.packs).collect();
    let expired = store
        .sweep_packs_retaining(window, later + day, protection)
        .await
        .unwrap();
    assert_eq!(
        expired.deleted, 1,
        "subsumed logical roots must not pin forever"
    );
    assert!(matches!(
        store
            .inner
            .head(&store.pack_key(needed.pack.unwrap()))
            .await,
        Err(object_store::Error::NotFound { .. })
    ));
    drop((replacement, store));
    scratch.close().unwrap();
    let store = Store::open(url.as_ref()).unwrap();
    assert_eq!(
        crate::restore::state_at_known_tip(&store, 0, witness)
            .await
            .unwrap()
            .last,
        3
    );
}

async fn pack_with_one(store: &Store, session: SessionId) -> SegRef {
    use everruns_core::events::{Event, EventContext, SessionActivatedData};
    let events = (1..=5)
        .map(|seq| {
            let mut event = Event::new(
                session,
                EventContext::default(),
                SessionActivatedData {
                    turn_id: everruns_contracts::typed_id::TurnId::new(),
                    input_message_id: everruns_contracts::typed_id::MessageId::new(),
                },
            );
            event.sequence = Some(seq);
            event
        })
        .collect::<Vec<_>>();
    let mut pack = PackBuilder::new(PackId::new(0, 0, 1));
    let seg = pack.add(&events, 0).unwrap();
    store.put_pack(pack).await.unwrap();
    seg
}
