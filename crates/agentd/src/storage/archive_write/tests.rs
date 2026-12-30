use super::*;
use crate::state::{SessionState, ShardState};
use std::sync::Arc;

mod readback_identity;

fn fixture(size: usize) -> (crate::sm::Meta, ShardState) {
    let log = openraft::LogId::new(openraft::CommittedLeaderId::new(1, 1), 1);
    let membership = openraft::StoredMembership::new(
        Some(log),
        openraft::Membership::new(
            vec![std::collections::BTreeSet::from([1])],
            std::collections::BTreeMap::from([(
                1,
                openraft::BasicNode {
                    addr: "127.0.0.1:1".into(),
                },
            )]),
        ),
    );
    let state = ShardState {
        last_applied: Some(log),
        membership: membership.clone(),
        incarnation: 1,
        clock_ms: 1000,
        active_protocol_version: crate::protocol::MAX_PROTOCOL_VERSION,
        sessions: std::collections::HashMap::from([(
            everruns_contracts::typed_id::SessionId::new(),
            SessionState {
                branch: 7,
                definition: Arc::new(serde_json::json!({"fixture":"x".repeat(size)})),
                ..Default::default()
            },
        )]),
        ..Default::default()
    };
    let meta = crate::sm::Meta {
        last_log_id: Some(log),
        last_membership: membership,
        snapshot_id: "writer-fixture".into(),
    };
    (meta, state)
}

async fn add_pack(store: &Store, state: &mut ShardState) {
    use everruns_contracts::typed_id::{MessageId, TurnId};
    use everruns_core::events::{Event, EventContext, SessionActivatedData};
    let (&id, session) = state.sessions.iter_mut().next().unwrap();
    let mut event = Event::new(
        id,
        EventContext::default(),
        SessionActivatedData {
            turn_id: TurnId::new(),
            input_message_id: MessageId::new(),
        },
    );
    event.sequence = Some(1);
    let mut pack = crate::packs::PackBuilder::new(PackId::new(0, 1, 1));
    let segment = pack.add(&[event], 0).unwrap();
    store.put_pack(pack).await.unwrap();
    session.segments = vec![segment];
    session.offloaded = 1;
}
fn refs(state: &ShardState) -> Vec<PackId> {
    state
        .sessions
        .values()
        .flat_map(|s| &s.segments)
        .filter_map(|s| s.pack)
        .collect()
}

fn local(root: &std::path::Path) -> Store {
    Store::open(url::Url::from_directory_path(root).unwrap().as_ref()).unwrap()
}
async fn snapshot(
    root: &std::path::Path,
    store: &Store,
    size: usize,
) -> (crate::sm::Meta, ShardState, File) {
    let (_, mut state) = fixture(size);
    add_pack(store, &mut state).await;
    checkpoint(root, store, state).await
}
async fn checkpoint(
    root: &std::path::Path,
    store: &Store,
    state: ShardState,
) -> (crate::sm::Meta, ShardState, File) {
    let shared = crate::sm::Shared::new(store.clone(), 0);
    let mut machine = crate::sm::StateMachine::open(root, shared.clone()).unwrap();
    *shared.state.write() = state.clone();
    shared.applied.send_replace(1);
    use openraft::RaftSnapshotBuilder;
    let meta = machine.build_snapshot().await.unwrap().meta;
    (meta, state, File::open(root.join("current.snap")).unwrap())
}
fn no_staging(root: &std::path::Path) {
    assert!(!std::fs::read_dir(root).unwrap().any(|p| {
        p.unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".archive-stage-")
    }));
}

#[tokio::test]
async fn default_plain_stays_byte_exact_and_compression_rejects_nonlocal_backends() {
    let dir = tempfile::tempdir().unwrap();
    let store = local(dir.path());
    let node = tempfile::tempdir().unwrap();
    let (_, state, file) = snapshot(node.path(), &store, 2048).await;
    let original = std::fs::read(node.path().join("current.snap")).unwrap();
    assert_eq!(store.archive_encoding, ArchiveEncoding::Plain);
    store
        .put_snapshot_file(0, "plain", 1, 1, 1000, &file, &refs(&state))
        .await
        .unwrap();
    let copy = store.snapshot_copies(0).await.unwrap().pop().unwrap();
    assert_eq!(
        store
            .inner
            .get(&copy.key)
            .await
            .unwrap()
            .bytes()
            .await
            .unwrap()
            .as_ref(),
        original
    );
    let compressed = store
        .clone()
        .with_archive_encoding(ArchiveEncoding::Zstd)
        .unwrap();
    compressed
        .put_snapshot_file(0, "plain", 1, 1, 1000, &file, &refs(&state))
        .await
        .unwrap();
    assert_eq!(
        store.snapshot_copies(0).await.unwrap().len(),
        2,
        "opt-in publication never overwrites an old plain name"
    );
    assert_eq!(
        store
            .inner
            .get(&copy.key)
            .await
            .unwrap()
            .bytes()
            .await
            .unwrap()
            .as_ref(),
        original
    );
    assert!(
        Store::open("memory://")
            .unwrap()
            .with_archive_encoding(ArchiveEncoding::Zstd)
            .is_err()
    );
    no_staging(dir.path());
}

#[tokio::test]
async fn compressed_real_file_entry_reads_back_seals_sidecars_seed_and_duplicate_create() {
    let dir = tempfile::tempdir().unwrap();
    let store = local(dir.path())
        .with_archive_encoding(ArchiveEncoding::Zstd)
        .unwrap();
    let node = tempfile::tempdir().unwrap();
    let (_, state, file) = snapshot(node.path(), &store, 2 << 20).await;
    let original = std::fs::read(node.path().join("current.snap")).unwrap();
    let packs = refs(&state);
    store
        .put_snapshot_file(0, "compressed", 1, 1, 1000, &file, &packs)
        .await
        .unwrap();
    let copy = store.snapshot_copies(0).await.unwrap().pop().unwrap();
    let bytes = store
        .inner
        .get(&copy.key)
        .await
        .unwrap()
        .bytes()
        .await
        .unwrap();
    assert!(bytes.starts_with(b"AGENTD-ARCHIVE-ZSTD-V1\n"));
    assert!(bytes.len() < original.len());
    assert_eq!(store.get_snapshot(&copy).await.unwrap().as_ref(), original);
    assert_eq!(
        std::fs::read(node.path().join("current.snap")).unwrap(),
        original,
        "local checkpoint remains plain"
    );
    let refs: Vec<PackId> = serde_json::from_slice(
        &store
            .inner
            .get(&store.pack_refs_key(0, &copy.key))
            .await
            .unwrap()
            .bytes()
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(refs, vec![packs[0]]);
    let restored = crate::restore::state_at(&store, 0, None).await.unwrap();
    assert_eq!(
        restored.state.sessions.values().next().unwrap().definition,
        state.sessions.values().next().unwrap().definition
    );
    let (&session, restored_session) = restored.state.sessions.iter().next().unwrap();
    let history = store
        .load(session, &restored_session.segments, 1, 1)
        .await
        .unwrap();
    assert_eq!(
        history.len(),
        1,
        "the recovered reference reaches the real stored pack"
    );
    let seeded = tempfile::tempdir().unwrap();
    let target = seeded.path().join("node");
    crate::restore::seed(&store, 0, 1, 1, &target)
        .await
        .unwrap();
    let shared = crate::sm::Shared::new(store.clone(), 0);
    let _node = crate::sm::StateMachine::open(target.join("snapshots"), shared.clone()).unwrap();
    assert_eq!(
        shared.state.read().sessions.values().next().unwrap().branch,
        7
    );
    // Actual LocalFileSystem AlreadyExists mapping must be idempotent, never overwrite.
    let backend = store.local_archives.as_ref().unwrap();
    assert!(matches!(
        backend
            .copy_opts(
                &copy.key,
                &copy.key,
                CopyOptions::new().with_mode(CopyMode::Create)
            )
            .await,
        Err(object_store::Error::AlreadyExists { .. })
    ));
    let a = File::open(node.path().join("current.snap")).unwrap();
    let b = File::open(node.path().join("current.snap")).unwrap();
    let (one, two) = tokio::join!(
        store.put_snapshot_file(0, "compressed", 1, 1, 1000, &a, &packs),
        store.put_snapshot_file(0, "compressed", 1, 1, 1000, &b, &packs)
    );
    one.unwrap();
    two.unwrap();
    assert_eq!(
        store
            .inner
            .get(&copy.key)
            .await
            .unwrap()
            .bytes()
            .await
            .unwrap(),
        bytes
    );
    no_staging(dir.path());
}

#[tokio::test]
async fn corrupt_input_and_conflicting_sidecar_never_replace_or_thin_the_old_base() {
    let dir = tempfile::tempdir().unwrap();
    let store = local(dir.path())
        .with_archive_encoding(ArchiveEncoding::Zstd)
        .unwrap();
    let node = tempfile::tempdir().unwrap();
    let (meta, state, file) = snapshot(node.path(), &store, 1024).await;
    store
        .put_snapshot_file(0, "old", 1, 1, 1000, &file, &refs(&state))
        .await
        .unwrap();
    let old = store.snapshot_copies(0).await.unwrap();
    let mut corrupt = tempfile::tempfile().unwrap();
    let mut bytes = std::fs::read(node.path().join("current.snap")).unwrap();
    *bytes.last_mut().unwrap() ^= 1;
    corrupt.write_all(&bytes).unwrap();
    assert!(
        store
            .put_snapshot_file(0, "bad", 1, 2, 2000, &corrupt, &[])
            .await
            .is_err()
    );
    assert_eq!(store.snapshot_copies(0).await.unwrap(), old);
    assert!(
        store
            .put_snapshot_file(0, "old", 1, 1, 1000, &file, &[PackId::new(0, 1, 5)])
            .await
            .is_err()
    );
    assert_eq!(store.snapshot_copies(0).await.unwrap(), old);
    assert!(store.read_snapshot_state(&old[0]).await.is_ok());
    let replacement = tempfile::tempdir().unwrap();
    // The same valid state/stamp can serialize differently on another writer.
    // Content-qualified publication preserves both without replacing the base.
    crate::sm::write_snapshot_file(
        replacement.path(),
        &meta,
        &serde_json::to_vec_pretty(&state).unwrap(),
    )
    .unwrap();
    let different = File::open(replacement.path().join("current.snap")).unwrap();
    store
        .put_snapshot_file(0, "old", 1, 1, 1000, &different, &refs(&state))
        .await
        .unwrap();
    let copies = store.snapshot_copies(0).await.unwrap();
    assert_eq!(copies.len(), 2);
    assert!(copies.iter().any(|c| c.key == old[0].key));
    assert_eq!(
        store
            .read_snapshot_state(&old[0])
            .await
            .unwrap()
            .sessions
            .values()
            .next()
            .unwrap()
            .branch,
        7,
        "a stamp collision cannot overwrite a previous valid body"
    );
    no_staging(dir.path());
}

#[tokio::test]
async fn failed_store_readback_keeps_old_base_and_removes_unpublished_staging() {
    let dir = tempfile::tempdir().unwrap();
    let store = local(dir.path())
        .with_archive_encoding(ArchiveEncoding::Zstd)
        .unwrap();
    let node = tempfile::tempdir().unwrap();
    let (_, state, file) = snapshot(node.path(), &store, 1024).await;
    store
        .put_snapshot_file(0, "base", 1, 1, 1000, &file, &refs(&state))
        .await
        .unwrap();
    let old = store.snapshot_copies(0).await.unwrap();
    let spec = format!("get:{}:503:6", store.key(""));
    let (faulty, handle) = store.clone().with_test_faults(&spec).unwrap();
    assert!(
        faulty
            .put_snapshot_file(0, "unverified", 1, 2, 2000, &file, &refs(&state))
            .await
            .is_err()
    );
    assert_eq!(handle.remaining(), 0);
    assert_eq!(store.snapshot_copies(0).await.unwrap(), old);
    assert!(store.read_snapshot_state(&old[0]).await.is_ok());
    no_staging(dir.path());
}

#[tokio::test]
async fn cancelled_readback_cannot_publish_and_releases_staging() {
    let dir = tempfile::tempdir().unwrap();
    let store = local(dir.path())
        .with_archive_encoding(ArchiveEncoding::Zstd)
        .unwrap();
    let node = tempfile::tempdir().unwrap();
    let (_, state, file) = snapshot(node.path(), &store, 1024).await;
    let mut delayed = store.clone();
    delayed.inner = Arc::new(crate::storage::store_throttle::Slow::new(
        store.inner.clone(),
        std::time::Duration::from_secs(1),
    ));
    let packs = refs(&state);
    let task = tokio::spawn(async move {
        delayed
            .put_snapshot_file(0, "cancel", 1, 1, 1000, &file, &packs)
            .await
    });
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        loop {
            let staged = std::fs::read_dir(dir.path())
                .unwrap()
                .filter_map(Result::ok)
                .any(|p| {
                    p.file_name()
                        .to_string_lossy()
                        .starts_with(".archive-stage-")
                        && p.path()
                            .join("snapshot")
                            .metadata()
                            .is_ok_and(|m| m.len() > 40)
                });
            if staged {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        loop {
            if !std::fs::read_dir(dir.path()).unwrap().any(|p| {
                p.unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".archive-stage-")
            }) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    assert!(store.snapshot_copies(0).await.unwrap().is_empty());
}

#[cfg(unix)]
mod measurement;

#[tokio::test]
async fn natural_leader_archiver_uses_the_opt_in_writer_without_changing_checkpoint_encoding() {
    let dir = tempfile::tempdir().unwrap();
    let store = local(dir.path())
        .with_archive_encoding(ArchiveEncoding::Zstd)
        .unwrap();
    let node = tempfile::tempdir().unwrap();
    let (_, mut state) = fixture(4096);
    add_pack(&store, &mut state).await;
    let shared = crate::sm::Shared::new(store.clone(), 0);
    let mut machine = crate::sm::StateMachine::open(node.path(), shared.clone()).unwrap();
    *shared.state.write() = state.clone();
    shared.applied.send_replace(1);
    use openraft::RaftSnapshotBuilder;
    machine.build_snapshot().await.unwrap();
    let original = std::fs::read(node.path().join("current.snap")).unwrap();
    shared.set_leading(true);
    let copy = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            if let Some(copy) = store.snapshot_copies(0).await.unwrap().pop() {
                break copy;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    shared.set_leading(false);
    let body = store
        .inner
        .get(&copy.key)
        .await
        .unwrap()
        .bytes()
        .await
        .unwrap();
    assert!(body.starts_with(b"AGENTD-ARCHIVE-ZSTD-V1\n"));
    assert_eq!(store.get_snapshot(&copy).await.unwrap().as_ref(), original);
    assert_eq!(
        std::fs::read(node.path().join("current.snap")).unwrap(),
        original
    );
    assert_eq!(
        crate::restore::state_at(&store, 0, None)
            .await
            .unwrap()
            .last,
        1
    );
}

mod sidecar;

#[tokio::test]
async fn overlapping_archive_attempts_do_not_share_the_frozen_file_cursor() {
    use std::io::{Seek, SeekFrom};
    let root = tempfile::tempdir().unwrap();
    let store = local(root.path())
        .with_archive_encoding(ArchiveEncoding::Zstd)
        .unwrap();
    let node = tempfile::tempdir().unwrap();
    let (meta, state, mut file) = snapshot(node.path(), &store, 128 << 10).await;
    file.seek(SeekFrom::Start(7)).unwrap();
    let (first, retry) = tokio::join!(
        store.stage_compressed_snapshot(state.incarnation, 1, state.clock_ms, &file),
        store.stage_compressed_snapshot(state.incarnation, 1, state.clock_ms, &file),
    );
    assert_eq!(first.unwrap().meta(), &meta);
    assert_eq!(retry.unwrap().meta(), &meta);
    assert_eq!(file.stream_position().unwrap(), 7);
    assert!(
        store.snapshot_copies(0).await.unwrap().is_empty(),
        "staging is not selection"
    );
}
