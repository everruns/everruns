//! Real-state recovery gates, intentionally separate from the small codec harness.
use super::*;
use crate::storage::archive_codec;
use object_store::ObjectStoreExt;

#[tokio::test]
async fn sparse_full_archive_reopens_and_replays_between_archives_in_both_formats() {
    let entry = |index, time| Entry {
        log_id: openraft::LogId::new(openraft::CommittedLeaderId::new(1, 1), index),
        payload: EntryPayload::Normal(Command::Reserve {
            session: SessionId::new(),
            now_ms: time,
        }),
    };
    let base_entry = entry(10, 1000);
    let session_id = SessionId::new();
    let mut state = ShardState {
        last_applied: Some(base_entry.log_id),
        clock_ms: 1000,
        active_protocol_version: crate::protocol::MAX_PROTOCOL_VERSION,
        ..Default::default()
    };
    state.sessions.insert(
        session_id,
        SessionState {
            definition: Arc::new(serde_json::json!({"tools":[],"fixture":{"nested":true}})),
            branch: 3,
            ..Default::default()
        },
    );
    let files = &mut state.sessions.get_mut(&session_id).unwrap().files;
    files.commit(
        "fixture-write".into(),
        vec![crate::files::Change::Put {
            path: "/fixture.txt".into(),
            encoding: "text".into(),
            content: crate::files::Content::Inline {
                data: "synthetic inline".into(),
            },
            size: 16,
            readonly: false,
            if_absent: false,
            expected: None,
        }],
        1000,
    );
    let list = crate::files::ListRef {
        version: files.version,
        key: "missing-fixture-list".into(),
        sha256: "ab".into(),
        count: files.entries.len(),
        last_op: Some("fixture-write".into()),
    };
    assert!(files.record_stored(list));
    let expected_files = serde_json::to_value(&*files).unwrap();
    state.deleted.insert(SessionId::new());
    let meta = Meta {
        last_log_id: state.last_applied,
        last_membership: state.membership.clone(),
        snapshot_id: "synthetic-base".into(),
    };
    let local = tempfile::tempdir().unwrap();
    let local_shared = Shared::new(Store::open("memory://").unwrap(), 7);
    let mut machine = StateMachine::open(local.path(), local_shared.clone()).unwrap();
    *local_shared.state.write() = state.clone();
    local_shared.applied.send_replace(10);
    // Exercise the actual Raft checkpoint builder/stub path. A stored-list
    // reference whose object is absent must not erase the loaded fallback.
    machine.build_snapshot().await.unwrap();
    let sealed = std::fs::read(local.path().join("current.snap")).unwrap();
    let mut legacy = serde_json::to_vec(&meta).unwrap();
    legacy.push(b'\n');
    legacy.extend(serde_json::to_vec(&state).unwrap());
    let log = vec![entry(11, 2000), entry(12, 3000), entry(13, 4000)];
    for plain in [sealed, legacy] {
        for compressed in [false, true] {
            let store = Store::open("memory://").unwrap();
            // Publish through the real file + sidecar path first. Replacing the
            // payload below is test-only; production compressed writes stay off.
            let file = std::fs::File::open(local.path().join("current.snap")).unwrap();
            store
                .put_snapshot_file(7, "base", 0, 10, 1000, &file, &[])
                .await
                .unwrap();
            let base = store.snapshot_copies(7).await.unwrap().pop().unwrap();
            let mut transport = Vec::new();
            if compressed {
                archive_codec::encode(&plain[..], &mut transport, plain.len() as u64).unwrap();
            } else {
                transport.extend_from_slice(&plain);
            }
            store
                .inner
                .put(&base.key, transport.clone().into())
                .await
                .unwrap();
            assert_eq!(store.get_snapshot(&base).await.unwrap().as_ref(), plain);
            store
                .put_log(7, 0, 11, 13, serde_json::to_vec(&log).unwrap())
                .await
                .unwrap();
            // The second full archive is later than the chosen PITR time.
            let latest = crate::restore::state_at(&store, 7, None).await.unwrap();
            assert_eq!(latest.last, 13);
            let later_meta = Meta {
                last_log_id: latest.state.last_applied,
                snapshot_id: "later".into(),
                ..meta.clone()
            };
            store
                .put_snapshot(
                    7,
                    "later",
                    0,
                    13,
                    4000,
                    archived_parts(
                        &later_meta,
                        serde_json::to_vec(&latest.state).unwrap().into(),
                    )
                    .unwrap(),
                )
                .await
                .unwrap();
            let restored = crate::restore::state_at(&store, 7, Some(2500))
                .await
                .unwrap();
            assert_eq!(
                (restored.last, restored.replayed, restored.state.clock_ms),
                (11, 1, 2000)
            );
            assert_eq!(restored.state.sessions[&session_id].branch, 3);
            assert_eq!(
                restored.state.sessions[&session_id].definition,
                state.sessions[&session_id].definition
            );
            assert_eq!(restored.state.deleted, state.deleted);
            assert_eq!(
                serde_json::to_value(&restored.state.sessions[&session_id].files).unwrap(),
                expected_files
            );
            assert_eq!(
                restored.state.sessions[&session_id].files.inline_bytes(),
                16
            );
            let target = tempfile::tempdir().unwrap();
            let target_machine =
                StateMachine::open(target.path(), Shared::new(store.clone(), 7)).unwrap();
            let restored_meta = Meta {
                last_log_id: restored.state.last_applied,
                snapshot_id: "pitr".into(),
                ..meta.clone()
            };
            target_machine
                .write_current_from(&restored_meta, &restored.state)
                .unwrap();
            drop(target_machine);
            let reopened_shared = Shared::new(store.clone(), 7);
            let _reopened = StateMachine::open(target.path(), reopened_shared.clone()).unwrap();
            assert_eq!(
                reopened_shared.state.read().last_applied,
                restored.state.last_applied
            );
            assert_eq!(
                reopened_shared.state.read().sessions[&session_id].definition,
                state.sessions[&session_id].definition
            );
            // A missing WAL bridge fails even when a later archive exists.
            store
                .inner
                .delete(
                    &store.key("shards/7/log/i0/00000000000000000011-00000000000000000013.json"),
                )
                .await
                .unwrap();
            store
                .put_log(7, 0, 12, 13, serde_json::to_vec(&log[1..]).unwrap())
                .await
                .unwrap();
            assert!(
                crate::restore::state_at(&store, 7, Some(2500))
                    .await
                    .is_err()
            );
            if compressed {
                transport.pop();
                store.inner.put(&base.key, transport.into()).await.unwrap();
                assert!(
                    store.get_snapshot(&base).await.is_err(),
                    "interrupted compressed publication"
                );
            }
            // Exercise the supported restore command's real rebuild/seed core,
            // after restoring the synthetic objects damaged by negative cases.
            let mut valid = Vec::new();
            if compressed {
                archive_codec::encode(&plain[..], &mut valid, plain.len() as u64).unwrap();
            } else {
                valid.extend_from_slice(&plain);
            }
            store.inner.put(&base.key, valid.into()).await.unwrap();
            store
                .put_log(7, 0, 11, 13, serde_json::to_vec(&log).unwrap())
                .await
                .unwrap();
            let recovery = tempfile::tempdir().unwrap();
            let node = recovery.path().join("node");
            let members = std::collections::BTreeMap::from([(1, "127.0.0.1:1".into())]);
            let local_dirs = std::collections::BTreeMap::from([(1, node.clone())]);
            let rebuilt =
                crate::restore::rebuild(&store, 7, &members, &local_dirs, Some(2500), None)
                    .await
                    .unwrap();
            assert_eq!(
                (rebuilt.last_index, rebuilt.replayed, rebuilt.clock_ms),
                (11, 1, 2000)
            );
            assert_eq!(rebuilt.incarnation, 2);
            let rebuilt_shared = Shared::new(store.clone(), 7);
            let _machine =
                StateMachine::open(node.join("snapshots"), rebuilt_shared.clone()).unwrap();
            let reopened = rebuilt_shared.state.read();
            assert_eq!(reopened.incarnation, 2);
            assert_eq!(
                serde_json::to_value(&reopened.sessions[&session_id].files).unwrap(),
                expected_files
            );
        }
    }
}
