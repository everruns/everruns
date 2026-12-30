use std::collections::BTreeSet;
use std::io::{self, Write};

use super::*;
use crate::state::{Assembly, Command, SessionState, ShardState};
use crate::store::SegRef;
use everruns_contracts::typed_id::SessionId;

fn pack(index: u64) -> PackId {
    PackId {
        shard: 4,
        inc: 3,
        writer: 2,
        stamp: index,
    }
}

fn image(count: usize) -> SessionState {
    SessionState {
        segments: (0..count)
            .map(|i| SegRef {
                from: i as i32 + 1,
                to: i as i32 + 1,
                pack: Some(pack(i as u64)),
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    }
}

async fn all(store: &Store, root: &Manifest) -> BTreeSet<PackId> {
    let mut cursor = root.cursor(Limits::default()).unwrap();
    let mut packs = BTreeSet::new();
    while let Some(page) = cursor.next(store).await.unwrap() {
        packs.extend(page);
    }
    packs
}

#[tokio::test]
async fn typed_snapshot_over_256_refs_is_complete_and_bytes_stay_legacy() {
    let mut state = ShardState::default();
    state.sessions.insert(SessionId::new(), image(1025));
    state.deleted_history.insert(
        SessionId::new(),
        crate::deleted_history::DeletedHistory {
            segments: image(19).segments,
            ..Default::default()
        },
    );
    let mut json = Vec::new();
    let prepared = encode_state(&state, &mut json, Limits::default()).unwrap();
    assert_eq!(json, serde_json::to_vec(&state).unwrap());
    let decoded: ShardState = serde_json::from_slice(&json).unwrap();
    assert_eq!(
        decoded.sessions.values().next().unwrap().segments.len(),
        1025
    );
    let store = Store::open("memory://").unwrap();
    let root = prepared.publish(&store).await.unwrap();
    root.verify_source(&json).unwrap();
    assert_eq!(root.pages(), 9);
    assert!(root.references() >= 1025);
    assert_eq!(all(&store, &root).await, (0..1025).map(pack).collect());
    json.push(b' ');
    assert!(
        root.verify_source(&json).is_err(),
        "source binding is exact"
    );
}

#[tokio::test]
async fn imports_and_nested_off_path_commands_use_typed_closure_not_strings() {
    let command = Command::Chain {
        commands: vec![
            Command::Import {
                session: SessionId::new(),
                image: Box::new(image(300)),
            },
            Command::Batch {
                commands: vec![Command::Stored {
                    session: SessionId::new(),
                    seg: SegRef {
                        pack: Some(pack(999)),
                        ..Default::default()
                    },
                }],
            },
            Command::Redefine {
                session: SessionId::new(),
                definition: serde_json::json!({"p": "4.3.2.7000"}),
            },
        ],
    };
    let store = Store::open("memory://").unwrap();
    let prepared = encode_command(&command, io::sink(), Limits::default()).unwrap();
    let root = prepared.publish(&store).await.unwrap();
    let expected = (0..300).map(pack).chain([pack(999)]).collect();
    assert_eq!(all(&store, &root).await, expected);
}

#[tokio::test]
async fn empty_typed_closure_publishes_nothing_and_zero_budget_is_honest() {
    let store = Store::open("memory://").unwrap();
    let root = encode_state(&ShardState::default(), io::sink(), Limits { pages: 0 })
        .unwrap()
        .publish(&store)
        .await
        .unwrap();
    assert!(all(&store, &root).await.is_empty());
    assert!(store.inner.list(None).try_next().await.unwrap().is_none());
    assert!(capture::encode(&pack(1), io::sink(), Limits { pages: 0 }).is_err());
    assert!(capture::encode(&pack(1), io::sink(), Limits::default()).is_ok());
}

#[test]
fn multipart_and_snapshot_assembly_are_not_mistaken_for_empty_closures() {
    let command = Command::Part {
        id: uuid::Uuid::new_v4(),
        seq: 0,
        total: 2,
        at_ms: 1,
        data: "{\"op\":\"import\",\"image\":".into(),
    };
    let old = serde_json::to_vec(&command).unwrap();
    assert!(encode_command(&command, io::sink(), Limits::default()).is_err());
    let roundtrip: Command = serde_json::from_slice(&old).unwrap();
    assert_eq!(serde_json::to_vec(&roundtrip).unwrap(), old);
    let mut state = ShardState::default();
    state.parts.insert(
        uuid::Uuid::new_v4(),
        Assembly {
            data: "opaque".into(),
            ..Default::default()
        },
    );
    assert!(encode_state(&state, io::sink(), Limits::default()).is_err());
    // Capture failure does not poison a later operation or baseline encoding.
    assert!(serde_json::to_vec(&state).is_ok());
    assert!(encode_state(&ShardState::default(), io::sink(), Limits::default()).is_ok());
}

#[test]
fn page_budget_error_never_returns_a_partial_manifest() {
    let source: Vec<_> = (0..257).map(pack).collect();
    assert!(capture::encode(&source, io::sink(), Limits { pages: 2 }).is_err());
    assert!(capture::encode(&source, io::sink(), Limits { pages: 3 }).is_ok());
}

#[tokio::test]
async fn typed_wal_ranges_cover_imports_but_do_not_invent_multipart_witnesses() {
    let mut entry = openraft::testing::blank_ent::<crate::types::TypeConfig>(1, 1, 1);
    entry.payload = openraft::EntryPayload::Normal(Command::ImportFork {
        session: SessionId::new(),
        image: Box::new(image(300)),
    });
    let entries = vec![entry];
    let mut json = Vec::new();
    let prepared = encode_entries(&entries, &mut json, Limits::default()).unwrap();
    assert_eq!(json, serde_json::to_vec(&entries).unwrap());
    let store = Store::open("memory://").unwrap();
    let root = prepared.publish(&store).await.unwrap();
    assert_eq!(all(&store, &root).await.len(), 300);
    let mut entries = entries;
    entries[0].payload = openraft::EntryPayload::Normal(Command::Part {
        id: uuid::Uuid::new_v4(),
        seq: 0,
        total: 2,
        at_ms: 1,
        data: "opaque".into(),
    });
    assert!(encode_entries(&entries, io::sink(), Limits::default()).is_err());
}

#[test]
fn a_serializer_cannot_swallow_a_failed_capture_and_return_a_partial_closure() {
    struct Ignores;
    impl Serialize for Ignores {
        fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            for index in 0..129 {
                let _ = capture::record(pack(index));
            }
            serializer.serialize_unit()
        }
    }
    assert!(capture::encode(&Ignores, io::sink(), Limits { pages: 0 }).is_err());
    assert!(capture::encode(&pack(1), io::sink(), Limits::default()).is_ok());
}

#[test]
fn failed_output_and_panicking_serializer_release_the_scoped_capture() {
    struct Failed;
    impl Write for Failed {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::Error::other("failed"))
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    assert!(capture::encode(&pack(1), Failed, Limits::default()).is_err());
    struct Panics;
    impl Serialize for Panics {
        fn serialize<S: serde::Serializer>(&self, _: S) -> Result<S::Ok, S::Error> {
            panic!("fixture")
        }
    }
    assert!(
        std::panic::catch_unwind(|| capture::encode(&Panics, io::sink(), Limits::default()))
            .is_err()
    );
    assert!(capture::encode(&pack(1), io::sink(), Limits::default()).is_ok());
}

#[tokio::test]
async fn publication_restarts_from_real_file_store_without_private_spool() {
    let directory = tempfile::tempdir().unwrap();
    let url = format!("file://{}", directory.path().display());
    let source: Vec<_> = (0..641).map(pack).collect();
    let root = {
        let store = Store::open(&url).unwrap();
        let prepared = capture::encode(&source, io::sink(), Limits::default()).unwrap();
        let root = prepared.publish(&store).await.unwrap();
        // Idempotent preparation uses the same immutable content keys.
        let retry = capture::encode(&source, io::sink(), Limits::default())
            .unwrap()
            .publish(&store)
            .await
            .unwrap();
        assert_eq!(root, retry);
        serde_json::to_vec(&root).unwrap()
    };
    let store = Store::open(&url).unwrap();
    let root: Manifest = serde_json::from_slice(&root).unwrap();
    assert_eq!(all(&store, &root).await, source.into_iter().collect());
}

#[tokio::test]
async fn failed_publication_returns_no_root_and_retry_reuses_orphan_pages() {
    let directory = tempfile::tempdir().unwrap();
    let url = format!("file://{}", directory.path().display());
    let store = Store::open(&url).unwrap();
    let source: Vec<_> = (0..257).map(pack).collect();
    let prepared = capture::encode(&source, io::sink(), Limits::default()).unwrap();
    {
        let spool = prepared.spool.lock().unwrap();
        spool
            .set_len(20000.min(spool.metadata().unwrap().len() - 1))
            .unwrap();
    }
    assert!(prepared.publish(&store).await.is_err());
    assert!(
        store.inner.list(None).try_next().await.unwrap().is_some(),
        "partial pages remain unselected"
    );
    let root = capture::encode(&source, io::sink(), Limits::default())
        .unwrap()
        .publish(&store)
        .await
        .unwrap();
    assert_eq!(all(&store, &root).await.len(), 257);
}

#[tokio::test]
async fn a_lost_put_ack_returns_no_root_and_a_frozen_retry_verifies_the_page() {
    let source: Vec<_> = (0..257).map(pack).collect();
    let (store, faults) = Store::open("memory://")
        .unwrap()
        .with_test_faults("put:replay-manifests/:lost_ack:1")
        .unwrap();
    let prepared = capture::encode(&source, io::sink(), Limits::default()).unwrap();
    assert!(prepared.publish(&store).await.is_err());
    assert_eq!(faults.remaining(), 0);
    assert!(store.inner.list(None).try_next().await.unwrap().is_some());
    let root = capture::encode(&source, io::sink(), Limits::default())
        .unwrap()
        .publish(&store)
        .await
        .unwrap();
    assert_eq!(all(&store, &root).await.len(), 257);
}

#[tokio::test]
async fn a_create_precondition_requires_matching_readback_not_just_a_status() {
    let source: Vec<_> = (0..257).map(pack).collect();
    let store = Store::open("memory://").unwrap();
    let root = capture::encode(&source, io::sink(), Limits::default())
        .unwrap()
        .publish(&store)
        .await
        .unwrap();
    let (store, faults) = store
        .with_test_faults("put:replay-manifests/:precondition:1")
        .unwrap();
    let retry = capture::encode(&source, io::sink(), Limits::default())
        .unwrap()
        .publish(&store)
        .await
        .unwrap();
    assert_eq!(faults.remaining(), 0);
    assert_eq!(root, retry);
    assert_eq!(all(&store, &retry).await.len(), 257);

    let (empty, faults) = Store::open("memory://")
        .unwrap()
        .with_test_faults("put:replay-manifests/:precondition:1")
        .unwrap();
    assert!(
        capture::encode(&source, io::sink(), Limits::default())
            .unwrap()
            .publish(&empty)
            .await
            .is_err()
    );
    assert_eq!(faults.remaining(), 0);
    assert!(empty.inner.list(None).try_next().await.unwrap().is_none());
}

#[tokio::test]
async fn missing_or_corrupt_page_does_not_advance_cursor_or_overwrite_conflict() {
    let store = Store::open("memory://").unwrap();
    let source: Vec<_> = (0..257).map(pack).collect();
    let root = capture::encode(&source, io::sink(), Limits::default())
        .unwrap()
        .publish(&store)
        .await
        .unwrap();
    let key = page_key(&store, root.tail.as_ref().unwrap());
    let bytes = store.inner.get(&key).await.unwrap().bytes().await.unwrap();
    let mut cursor = root.cursor(Limits::default()).unwrap();
    store.inner.delete(&key).await.unwrap();
    assert!(cursor.next(&store).await.is_err());
    store.inner.put(&key, bytes.clone().into()).await.unwrap();
    assert_eq!(cursor.next(&store).await.unwrap().unwrap().len(), 1);
    let mut corrupt = bytes.to_vec();
    *corrupt.last_mut().unwrap() = b' ';
    store.inner.put(&key, corrupt.clone().into()).await.unwrap();
    assert!(
        root.cursor(Limits::default())
            .unwrap()
            .next(&store)
            .await
            .is_err()
    );
    assert!(
        capture::encode(&source, io::sink(), Limits::default())
            .unwrap()
            .publish(&store)
            .await
            .is_err()
    );
    assert_eq!(
        store.inner.get(&key).await.unwrap().bytes().await.unwrap(),
        corrupt
    );
}

#[tokio::test]
async fn cursor_budget_and_forged_chain_counts_fail_closed() {
    let store = Store::open("memory://").unwrap();
    let source: Vec<_> = (0..257).map(pack).collect();
    let mut root = capture::encode(&source, io::sink(), Limits::default())
        .unwrap()
        .publish(&store)
        .await
        .unwrap();
    assert!(root.cursor(Limits { pages: 2 }).is_err());
    root.pages += 1;
    let mut cursor = root.cursor(Limits::default()).unwrap();
    assert!(loop {
        match cursor.next(&store).await {
            Ok(Some(_)) => continue,
            Ok(None) => break false,
            Err(_) => break true,
        }
    });
    root.pages -= 1;
    root.references -= 1;
    let mut cursor = root.cursor(Limits::default()).unwrap();
    cursor.next(&store).await.unwrap();
    cursor.next(&store).await.unwrap();
    assert!(cursor.next(&store).await.is_err());
}

#[test]
fn shared_frozen_witness_can_retry_and_visit_concurrently_without_reencoding() {
    let mut state = ShardState::default();
    state.sessions.insert(SessionId::new(), image(1025));
    let prepared =
        std::sync::Arc::new(encode_state(&state, io::sink(), Limits::default()).unwrap());
    let mut partial = 0;
    assert!(
        prepared
            .visit_ref(|_| {
                partial += 1;
                anyhow::ensure!(partial < 129, "injected interrupted visitor");
                Ok(())
            })
            .is_err()
    );
    let workers: Vec<_> = (0..3)
        .map(|_| {
            let prepared = prepared.clone();
            std::thread::spawn(move || {
                let mut found = BTreeSet::new();
                prepared
                    .visit_ref(|pack| {
                        found.insert(pack);
                        Ok(())
                    })
                    .unwrap();
                assert_eq!(found, (0..1025).map(pack).collect());
            })
        })
        .collect();
    for worker in workers {
        worker.join().unwrap();
    }
    let mut found = BTreeSet::new();
    std::sync::Arc::try_unwrap(prepared)
        .ok()
        .unwrap()
        .visit(|pack| {
            found.insert(pack);
            Ok(())
        })
        .unwrap();
    assert_eq!(found.len(), 1025);
}
