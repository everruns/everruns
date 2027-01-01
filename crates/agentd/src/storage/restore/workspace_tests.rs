//! Store-only recovery must resolve durable workspace lists before replay.
use super::*;
use crate::files::{Change, Content, Files};
use bytes::Bytes;
use object_store::ObjectStoreExt;

fn put(path: &str) -> Change {
    Change::Put {
        path: path.into(),
        encoding: "utf-8".into(),
        content: Content::Inline {
            data: "fixture".into(),
        },
        size: 7,
        readonly: false,
        if_absent: false,
        expected: None,
    }
}
async fn fixture() -> (Store, SessionId, ShardState) {
    let store = Store::open("memory:///").unwrap();
    let session = SessionId::new();
    let mut files = Files::default();
    files.commit("before".into(), vec![put("/retained")], 10);
    let list = store
        .put_file_list(None, session, files.version, &files.to_store())
        .await
        .unwrap();
    assert!(files.record_stored(list));
    assert_eq!(files.unload(), 1);
    let state = ShardState {
        last_applied: Some(crate::wal::tests::entry(1, 0).log_id),
        sessions: std::collections::HashMap::from([(
            session,
            SessionState {
                files,
                ..Default::default()
            },
        )]),
        ..Default::default()
    };
    (store, session, state)
}
fn entries(session: SessionId, mode: usize) -> Vec<Entry> {
    let command = Command::Files {
        session,
        fence: None,
        op_id: "after".into(),
        changes: vec![put("/new")],
        now_ms: 20,
    };
    let command = match mode {
        1 => Command::Batch {
            commands: vec![command],
        },
        2 => Command::Chain {
            commands: vec![Command::Batch {
                commands: vec![command],
            }],
        },
        _ => command,
    };
    let commands = if mode == 3 {
        let text = serde_json::to_string(&command).unwrap();
        let mid = text.len() / 2;
        let id = uuid::Uuid::new_v4();
        vec![
            Command::Part {
                id,
                seq: 0,
                total: 2,
                at_ms: 20,
                data: text[..mid].into(),
            },
            Command::Part {
                id,
                seq: 1,
                total: 2,
                at_ms: 20,
                data: text[mid..].into(),
            },
        ]
    } else {
        vec![command]
    };
    commands
        .into_iter()
        .enumerate()
        .map(|(i, command)| Entry {
            log_id: crate::wal::tests::entry(1, i as u64 + 1).log_id,
            payload: EntryPayload::Normal(command),
        })
        .collect()
}
async fn archive(store: &Store, state: &ShardState) {
    let meta = SnapshotMeta {
        last_log_id: state.last_applied,
        last_membership: state.membership.clone(),
        snapshot_id: "unloaded-workspace".into(),
    };
    store
        .put_snapshot(
            0,
            &meta.snapshot_id,
            0,
            0,
            10,
            crate::sm::archived_parts(&meta, Bytes::from(serde_json::to_vec(state).unwrap()))
                .unwrap(),
        )
        .await
        .unwrap();
}
#[tokio::test]
async fn store_only_replay_loads_exact_list_for_direct_nested_and_assembled_commits() {
    for mode in 0..4 {
        let (store, session, state) = fixture().await;
        archive(&store, &state).await;
        let entries = entries(session, mode);
        store
            .put_log(
                0,
                0,
                1,
                entries.len() as u64,
                serde_json::to_vec(&entries).unwrap(),
            )
            .await
            .unwrap();
        let restored = state_at(&store, 0, None).await.unwrap();
        assert_eq!(restored.replayed, entries.len());
        let files = &restored.state.sessions[&session].files;
        assert!(files.entries.contains_key("/retained"));
        assert!(files.entries.contains_key("/new"));
        assert_eq!(files.version, 2);
        assert!(files.replay("before").is_some());
        assert!(files.replay("after").is_some());
        let past = state_at(&store, 0, Some(15)).await.unwrap();
        assert_eq!(past.last, 0, "future commit stays outside PITR");
    }
}
#[tokio::test]
async fn missing_or_corrupt_workspace_list_fails_before_advancing_replay() {
    for corrupt in [false, true] {
        let (store, session, mut state) = fixture().await;
        let key = state.sessions[&session]
            .files
            .stored
            .as_ref()
            .unwrap()
            .key
            .clone();
        if corrupt {
            store
                .inner
                .put(&store.key(&key), Bytes::from_static(b"{}").into())
                .await
                .unwrap();
        } else {
            store.inner.delete(&store.key(&key)).await.unwrap();
        }
        let error = replay_loaded(
            &store,
            &mut state,
            entries(session, 0).remove(0),
            &mut Vec::new(),
        )
        .await
        .unwrap_err();
        assert_eq!(
            error.to_string(),
            "restore workspace list integrity/reference verification failed"
        );
        assert_eq!(state.last_applied.unwrap().index, 0);
        assert_eq!(state.sessions[&session].files.version, 1);
        assert!(state.sessions[&session].files.unloaded());
    }
}

/// Explicit offline-only qualification. No Node/executor is started, no write
/// to the source, and only fixed aggregate metadata leaves the test.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn offline_verified_store_replays_without_starting_executors() {
    let Some(parent) = std::env::var_os("EVERRUNS_OFFLINE_RECOVERY_ROOT") else {
        return;
    };
    use std::os::unix::fs::MetadataExt;
    let parent = PathBuf::from(parent).canonicalize().unwrap();
    let m = std::fs::symlink_metadata(&parent).unwrap();
    assert!(
        m.is_dir() && m.mode() & 0o077 == 0,
        "offline parent must be private"
    );
    let current = std::env::var("EVERRUNS_OFFLINE_RECOVERY_COHORT").as_deref() == Ok("current");
    let root = if current {
        let receipt: serde_json::Value = serde_json::from_slice(
            &std::fs::read(parent.join("current-primary-exact-view-receipt.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(receipt["complete"], true);
        assert_eq!(
            receipt["source_snapshot"],
            "b73b965ebe07f1513051bf1bbce1e00a3663013a0170add650ad5c1225281ef4"
        );
        parent.join("legacy-current-exact-view")
    } else {
        let receipt: serde_json::Value = serde_json::from_slice(
            &std::fs::read(parent.join("full-restore-receipt.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(
            receipt["returncode"], 0,
            "require completed backup byte verification"
        );
        parent.join("legacy-full")
    };
    let store = Store::open(url::Url::from_directory_path(root).unwrap().as_str()).unwrap();
    let points = if std::env::var("EVERRUNS_OFFLINE_RECOVERY_POINTS").as_deref() == Ok("historical")
    {
        let mut copies = store.snapshot_copies(0).await.unwrap();
        copies.sort_by_key(|c| c.clock_ms);
        assert!(
            (3..=1024).contains(&copies.len()),
            "bounded archive selection required"
        );
        vec![
            Some(copies[0].clock_ms + 15 * 60 * 1000),
            Some(copies[copies.len() / 2].clock_ms + 15 * 60 * 1000),
        ]
    } else {
        vec![None]
    };
    for at in points {
        let restored = state_at(&store, 0, at).await.unwrap();
        println!(
            "{}",
            serde_json::json!({
                "kind":"offline-store-only-recovery",
                "cohort_current":current,
                "requested_at_ms":at,
                "incarnation":restored.state.incarnation,
                "last_index":restored.last,
                "replayed":restored.replayed,
                "sessions":restored.state.sessions.len(),
                "partial_assemblies":restored.state.parts.len(),
                "protocol":restored.state.active_protocol_version(),
                "feed_custody_present":restored.state.feed.custody.is_some(),
                "legacy_segment_references":restored.state.sessions.values().flat_map(|s| &s.segments).filter(|s| s.pack.is_none()).count(),
                "packed_segment_references":restored.state.sessions.values().flat_map(|s| &s.segments).filter(|s| s.pack.is_some()).count(),
                "executors_started":false,
                "independent_tip_witness_available":false
            })
        );
    }
}
