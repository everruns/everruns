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
