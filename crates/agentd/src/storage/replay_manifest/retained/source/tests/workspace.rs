//! Off-path root observation must hydrate the same immutable list as restore.
use super::*;
use crate::{
    files::{Change, Content, Files},
    state::{Command, SessionState},
};
use bytes::Bytes;
use everruns_contracts::typed_id::SessionId;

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
fn budget() -> ReadBudget {
    ReadBudget {
        replay: ReplayBudget {
            entries: 100,
            references: 100,
            commands: 100,
            encoded_bytes: 1 << 20,
            assembly_bytes: 1 << 20,
            pages: 100,
        },
        ranges: 100,
        rows: 100,
        wal_bytes: 1 << 20,
        snapshot_bytes: 1 << 20,
        workspace_bytes: 1 << 20,
        workspace_objects: 100,
        workspace_object_bytes: 1 << 20,
    }
}
async fn fixture(
    mode: usize,
) -> (
    Store,
    SnapshotCopy,
    Vec<Entry>,
    SessionId,
    crate::files::ListRef,
) {
    let store = Store::open("memory:///workspace-observation").unwrap();
    let session = SessionId::new();
    let mut files = Files::default();
    files.commit("before".into(), vec![put("/retained")], 10);
    let list = store
        .put_file_list(None, session, files.version, &files.to_store())
        .await
        .unwrap();
    assert!(files.record_stored(list.clone()));
    assert_eq!(files.unload(), 1);
    let log = openraft::LogId::new(openraft::CommittedLeaderId::new(1, 1), 0);
    let state = ShardState {
        last_applied: Some(log),
        sessions: std::collections::HashMap::from([(
            session,
            SessionState {
                files,
                ..Default::default()
            },
        )]),
        ..Default::default()
    };
    let meta = crate::sm::Meta {
        last_log_id: Some(log),
        last_membership: state.membership.clone(),
        snapshot_id: "workspace-observation".into(),
    };
    store
        .put_snapshot(
            0,
            &meta.snapshot_id,
            0,
            0,
            10,
            crate::sm::archived_parts(&meta, Bytes::from(serde_json::to_vec(&state).unwrap()))
                .unwrap(),
        )
        .await
        .unwrap();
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
    let entries: Vec<Entry> = commands
        .into_iter()
        .enumerate()
        .map(|(i, command)| Entry {
            log_id: openraft::LogId::new(log.leader_id, i as u64 + 1),
            payload: openraft::EntryPayload::Normal(command),
        })
        .collect();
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
    let base = store.snapshot_copies(0).await.unwrap().remove(0);
    (store, base, entries, session, list)
}
#[tokio::test]
async fn applied_observation_loads_durable_lists_before_direct_nested_and_assembled_commits() {
    for mode in 0..4 {
        let (store, base, entries, _, _) = fixture(mode).await;
        let observed = observe_applied(
            &store,
            0,
            &base,
            ShippedTip {
                incarnation: 0,
                last_index: entries.len() as u64,
            },
            budget(),
        )
        .await
        .unwrap();
        assert_eq!(observed.roots.len(), entries.len());
        assert_eq!(observed.workspace_objects_read, 1);
        assert!(observed.workspace_bytes_read > 0 && observed.workspace_bytes_read < 64 << 10);
    }
}

#[tokio::test]
async fn loaded_replay_preserves_previous_entries_and_replies() {
    for mode in 0..4 {
        let (store, base, entries, session, _) = fixture(mode).await;
        let (_, state) = store
            .with_archived_reader(&base, |input| {
                crate::sm::project_archived_reader::<ShardState>(input)
            })
            .await
            .unwrap();
        let mut replay = Replay::applied(state, budget().replay).unwrap();
        let mut workspace = crate::restore::WorkspaceBudget {
            objects: 10,
            bytes: 1 << 20,
            max_object_bytes: 1 << 20,
        };
        for entry in entries {
            replay
                .load_workspace(&store, &entry, &mut workspace)
                .await
                .unwrap();
            replay.push(&entry).unwrap();
        }
        let state = replay.applied.as_ref().unwrap();
        let files = &state.sessions[&session].files;
        assert!(files.entries.contains_key("/retained"));
        assert!(files.entries.contains_key("/new"));
        assert_eq!(files.version, 2);
        assert!(files.replay("before").is_some());
        assert!(files.replay("after").is_some());
        assert_eq!(workspace.objects, 9);
    }
}

#[tokio::test]
async fn missing_corrupt_or_over_budget_lists_return_no_partial_roots_or_payloads() {
    use object_store::ObjectStoreExt;
    for mode in 0..5 {
        let (store, base, entries, _, list) = fixture(3).await;
        let mut limits = budget();
        match mode {
            0 => store.inner.delete(&store.key(&list.key)).await.unwrap(),
            1 => {
                store
                    .inner
                    .put(
                        &store.key(&list.key),
                        Bytes::from_static(b"SYNTHETIC_PRIVATE_MUST_NOT_APPEAR").into(),
                    )
                    .await
                    .unwrap();
            }
            2 => limits.workspace_bytes = 0,
            3 => limits.workspace_objects = 0,
            _ => limits.workspace_object_bytes = 1,
        }
        let error = observe_applied(
            &store,
            0,
            &base,
            ShippedTip {
                incarnation: 0,
                last_index: entries.len() as u64,
            },
            limits,
        )
        .await
        .err()
        .expect("list failure must not return a closure");
        let text = format!("{error:?}");
        let expected = [
            "workspace_missing",
            "workspace_integrity",
            "budget",
            "budget",
            "workspace_bound",
        ][mode];
        assert!(
            text.contains(&format!("({expected})")),
            "safe workspace failure class differs"
        );
        assert!(!text.contains("SYNTHETIC_PRIVATE_MUST_NOT_APPEAR"));
        assert!(!text.contains(&list.key));
    }
}
