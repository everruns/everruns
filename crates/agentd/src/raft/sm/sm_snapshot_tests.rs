//! Snapshot installation and change-index regressions.

#[test]
fn future_protocol_snapshot_fails_before_a_node_opens() {
    use super::{Meta, Shared, StateMachine, archived_parts, decode_archived, write_snapshot_file};
    use crate::state::ShardState;
    use crate::store::Store;

    let dir = tempfile::tempdir().unwrap();
    let mut state = ShardState::default();
    assert_eq!(state.active_protocol_version(), 1);
    let legacy = serde_json::to_value(&state).unwrap();
    assert!(legacy.get("active_protocol_version").is_none());

    state.active_protocol_version = crate::protocol::MAX_PROTOCOL_VERSION + 1;
    let meta = Meta {
        last_log_id: None,
        last_membership: Default::default(),
        snapshot_id: "future".into(),
    };
    let body = serde_json::to_vec(&state).unwrap();
    write_snapshot_file(dir.path(), &meta, &body).unwrap();
    let error = StateMachine::open(
        dir.path(),
        Shared::new(Store::open("memory://").unwrap(), 0),
    )
    .err()
    .unwrap();
    assert!(
        error.to_string().contains(&format!(
            "protocol version {} is outside",
            crate::protocol::MAX_PROTOCOL_VERSION + 1
        )),
        "{error}"
    );
    let parts = archived_parts(&meta, body.into()).unwrap();
    let archived = [parts[0].as_ref(), parts[1].as_ref()].concat();
    assert!(decode_archived(&archived).is_err());
}

#[test]
fn versioned_snapshots_verify_local_and_archived_bodies_but_read_legacy_headers() {
    use super::{
        Meta, Shared, StateMachine, archived_parts, read_snapshot_file, split_snapshot,
        write_snapshot_file,
    };
    use crate::state::ShardState;
    use crate::store::Store;

    let dir = tempfile::tempdir().unwrap();
    let state = ShardState::default();
    let data = serde_json::to_vec(&state).unwrap();
    let meta = Meta {
        last_log_id: None,
        last_membership: Default::default(),
        snapshot_id: "checked".into(),
    };
    let machine = StateMachine::open(
        dir.path(),
        Shared::new(Store::open("memory://").unwrap(), 0),
    )
    .unwrap();
    machine.write_current_from(&meta, &state).unwrap();
    let path = dir.path().join("current.snap");
    let original = std::fs::read(&path).unwrap();
    let header_end = original.iter().position(|byte| *byte == b'\n').unwrap();
    assert!(
        original[..header_end]
            .windows(b"agentd_snapshot_format".len())
            .any(|window| window == b"agentd_snapshot_format")
    );
    let older_reader: Meta = serde_json::from_slice(&original[..header_end]).unwrap();
    assert_eq!(older_reader.snapshot_id, meta.snapshot_id);
    let (read_meta, read_data) = read_snapshot_file(dir.path()).unwrap().unwrap();
    assert_eq!(read_meta.snapshot_id, meta.snapshot_id);
    assert_eq!(read_data, data);

    let mut flipped = original.clone();
    *flipped.last_mut().unwrap() ^= 1;
    std::fs::write(&path, flipped).unwrap();
    assert!(read_snapshot_file(dir.path()).is_err(), "body bit flip");
    std::fs::write(&path, &original[..original.len() - 1]).unwrap();
    assert!(read_snapshot_file(dir.path()).is_err(), "truncated body");
    let mut changed_digest = original.clone();
    let digest_key = b"\"agentd_snapshot_sha256\":\"";
    let digest = changed_digest
        .windows(digest_key.len())
        .position(|window| window == digest_key)
        .unwrap()
        + digest_key.len();
    changed_digest[digest] ^= 1;
    std::fs::write(&path, changed_digest).unwrap();
    assert!(read_snapshot_file(dir.path()).is_err(), "changed digest");
    let mut changed_meta = original.clone();
    let id_key = b"\"snapshot_id\":\"checked\"";
    let id = changed_meta
        .windows(id_key.len())
        .position(|window| window == id_key)
        .unwrap()
        + b"\"snapshot_id\":\"".len();
    changed_meta[id] = b'd';
    std::fs::write(&path, changed_meta).unwrap();
    assert!(read_snapshot_file(dir.path()).is_err(), "changed metadata");

    let parts = archived_parts(&meta, data.clone().into()).unwrap();
    let mut archived = [parts[0].as_ref(), parts[1].as_ref()].concat();
    assert_eq!(split_snapshot(&archived).unwrap().0.snapshot_id, "checked");
    *archived.last_mut().unwrap() ^= 1;
    assert!(split_snapshot(&archived).is_err(), "corrupt archived copy");

    let mut legacy = serde_json::to_vec(&meta).unwrap();
    legacy.push(b'\n');
    legacy.extend(&data);
    std::fs::write(&path, legacy).unwrap();
    assert_eq!(
        read_snapshot_file(dir.path())
            .unwrap()
            .unwrap()
            .0
            .snapshot_id,
        "checked"
    );
    write_snapshot_file(dir.path(), &meta, &data).unwrap();
    assert_eq!(read_snapshot_file(dir.path()).unwrap().unwrap().1, data);
}

#[test]
fn versioned_snapshot_reads_populated_raft_membership() {
    use super::{Meta, Shared, StateMachine, read_snapshot_file, write_snapshot_file};
    use crate::state::ShardState;
    use crate::store::Store;
    use std::collections::BTreeSet;

    let dir = tempfile::tempdir().unwrap();
    let membership = openraft::Membership::new(vec![BTreeSet::from([1_u64, 2])], ());
    let meta = Meta {
        last_log_id: None,
        last_membership: openraft::StoredMembership::new(None, membership),
        snapshot_id: "members".into(),
    };
    let state = ShardState::default();
    let data = serde_json::to_vec(&state).unwrap();
    write_snapshot_file(dir.path(), &meta, &data).unwrap();
    let (read_meta, body) = read_snapshot_file(dir.path()).unwrap().unwrap();
    assert_eq!(read_meta.last_membership, meta.last_membership);
    assert_eq!(body, data);

    let machine = StateMachine::open(
        dir.path(),
        Shared::new(Store::open("memory://").unwrap(), 0),
    )
    .unwrap();
    machine.write_current_from(&meta, &state).unwrap();
    let (read_meta, body) = read_snapshot_file(dir.path()).unwrap().unwrap();
    assert_eq!(read_meta.last_membership, meta.last_membership);
    assert_eq!(body, data);
}

#[tokio::test]
async fn snapshot_stream_round_trips_and_rejects_corrupt_stored_body() {
    use super::{Meta, Shared, StateMachine, write_snapshot_file};
    use crate::state::ShardState;
    use crate::store::Store;
    use openraft::storage::RaftStateMachine;
    use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};

    let source_dir = tempfile::tempdir().unwrap();
    let target_dir = tempfile::tempdir().unwrap();
    let state = ShardState::default();
    let mut body = serde_json::to_vec(&state).unwrap();
    // Exercise header read-ahead, full copy buffers and a partial tail.
    // Whitespace keeps the JSON valid even after corrupting the final byte.
    body.resize((2 << 20) + 317, b' ');
    let meta = Meta {
        last_log_id: None,
        last_membership: Default::default(),
        snapshot_id: "streamed".into(),
    };
    write_snapshot_file(source_dir.path(), &meta, &body).unwrap();
    let mut source = StateMachine::open(
        source_dir.path(),
        Shared::new(Store::open("memory://").unwrap(), 0),
    )
    .unwrap();
    let mut target = StateMachine::open(
        target_dir.path(),
        Shared::new(Store::open("memory://").unwrap(), 0),
    )
    .unwrap();
    let mut outgoing = source.get_current_snapshot().await.unwrap().unwrap();
    assert_eq!(outgoing.meta, meta);
    let mut received = target.begin_receiving_snapshot().await.unwrap();
    tokio::io::copy(&mut outgoing.snapshot, &mut received)
        .await
        .unwrap();
    received.flush().await.unwrap();
    received.rewind().await.unwrap();
    target.install_snapshot(&meta, received).await.unwrap();
    let mut installed = target.get_current_snapshot().await.unwrap().unwrap();
    let mut copied = Vec::new();
    installed.snapshot.read_to_end(&mut copied).await.unwrap();
    assert_eq!(copied, body);

    let path = source_dir.path().join("current.snap");
    let mut bytes = std::fs::read(&path).unwrap();
    *bytes.last_mut().unwrap() = b'\n';
    std::fs::write(&path, bytes).unwrap();
    assert!(source.get_current_snapshot().await.is_err());
}

#[tokio::test]
async fn a_build_and_an_install_publish_in_order() {
    use super::{Meta, Shared, StateMachine};
    use crate::state::ShardState;
    use crate::store::Store;
    use openraft::{RaftSnapshotBuilder, storage::RaftStateMachine};
    use std::time::Duration;
    use tokio::io::AsyncWriteExt;

    let dir = tempfile::tempdir().unwrap();
    let shared = Shared::new(Store::open("memory://").unwrap(), 0);
    let mut machine = StateMachine::open(dir.path(), shared.clone()).unwrap();
    let mut builder = machine.get_snapshot_builder().await;
    let meta = Meta {
        last_log_id: None,
        last_membership: Default::default(),
        snapshot_id: "incoming".into(),
    };
    let replacement = ShardState {
        clock_ms: 42,
        ..Default::default()
    };
    let mut file = machine.begin_receiving_snapshot().await.unwrap();
    file.write_all(&serde_json::to_vec(&replacement).unwrap())
        .await
        .unwrap();
    file.flush().await.unwrap();

    // Poll the builder only once. Its blocking write can finish, but it
    // cannot yet publish the stamp. An install must not overtake it.
    let mut build = std::pin::pin!(builder.build_snapshot());
    assert!(futures::poll!(&mut build).is_pending());
    let mut install = std::pin::pin!(machine.install_snapshot(&meta, file));
    assert!(
        tokio::time::timeout(Duration::from_millis(200), &mut install)
            .await
            .is_err()
    );
    build.await.unwrap();
    install.await.unwrap();
    assert_eq!(shared.state.read().clock_ms, 42);
    assert_eq!(
        shared.snapshot_stamp.lock().as_ref().unwrap().id,
        "incoming"
    );
    let (restored, state) = super::snapshot_format::decode_snapshot_file(dir.path())
        .unwrap()
        .unwrap();
    assert_eq!(restored, meta);
    assert_eq!(state.clock_ms, 42);
}

#[tokio::test]
async fn a_failed_snapshot_install_keeps_the_live_state_and_applied_index() {
    use super::{Shared, StateMachine};
    use crate::state::{SessionState, ShardState};
    use crate::store::Store;
    use everruns_contracts::typed_id::SessionId;
    use openraft::storage::RaftStateMachine;
    use std::io::{Seek, Write};

    let dir = tempfile::tempdir().unwrap();
    let shared = Shared::new(Store::open("memory://").unwrap(), 0);
    let mut machine = StateMachine::open(dir.path(), shared.clone()).unwrap();
    let old = SessionId::new();
    let new = SessionId::new();
    shared
        .state
        .write()
        .sessions
        .insert(old, SessionState::default());
    shared.applied.send_replace(7);
    shared.publish_at(crate::state::Change::Session(old), 7);

    let log_id = openraft::LogId::new(openraft::CommittedLeaderId::new(1, 1), 8);
    let mut replacement = ShardState {
        last_applied: Some(log_id),
        ..Default::default()
    };
    replacement.sessions.insert(new, SessionState::default());
    let meta = super::Meta {
        last_log_id: Some(log_id),
        last_membership: Default::default(),
        snapshot_id: "replacement".into(),
    };
    let data = serde_json::to_vec(&replacement).unwrap();
    std::fs::create_dir(dir.path().join("current.snap.tmp")).unwrap();
    let received = |bytes: &[u8]| {
        let mut file = tempfile::tempfile_in(dir.path()).unwrap();
        file.write_all(bytes).unwrap();
        file.rewind().unwrap();
        Box::new(tokio::fs::File::from_std(file))
    };
    assert!(
        machine
            .install_snapshot(&meta, received(&data))
            .await
            .is_err()
    );
    assert!(shared.state.read().sessions.contains_key(&old));
    assert!(!shared.state.read().sessions.contains_key(&new));
    assert_eq!(*shared.applied.borrow(), 7);
    assert_eq!(shared.changed_at(new), 0);
    assert_eq!(shared.changed_at(old), 7);

    std::fs::remove_dir(dir.path().join("current.snap.tmp")).unwrap();
    machine
        .install_snapshot(&meta, received(&data))
        .await
        .unwrap();
    assert!(!shared.state.read().sessions.contains_key(&old));
    assert!(shared.state.read().sessions.contains_key(&new));
    assert_eq!(*shared.applied.borrow(), 8);
    assert_eq!(shared.changed_at(new), 8);
    assert_eq!(shared.changed_at(old), 8);
    assert_eq!(
        super::read_snapshot_file(&machine.dir)
            .unwrap()
            .unwrap()
            .0
            .snapshot_id,
        "replacement"
    );
}

#[tokio::test]
async fn batch_changes_keep_their_own_log_indices() {
    use super::{Shared, StateMachine};
    use crate::state::{Command, SessionState};
    use crate::store::Store;
    use crate::types::Entry;
    use everruns_contracts::typed_id::SessionId;
    use openraft::EntryPayload;
    use openraft::storage::RaftStateMachine;

    let dir = tempfile::tempdir().unwrap();
    let shared = Shared::new(Store::open("memory://").unwrap(), 0);
    let mut machine = StateMachine::open(dir.path(), shared.clone()).unwrap();
    let first = SessionId::new();
    let second = SessionId::new();
    shared
        .state
        .write()
        .sessions
        .insert(first, SessionState::default());
    shared
        .state
        .write()
        .sessions
        .insert(second, SessionState::default());
    let entry = |index, session| Entry {
        log_id: openraft::LogId::new(openraft::CommittedLeaderId::new(1, 1), index),
        payload: EntryPayload::Normal(Command::Assign {
            session,
            tenant: "tenant".into(),
            labels: Default::default(),
        }),
    };
    machine
        .apply(vec![entry(3, first), entry(4, second)])
        .await
        .unwrap();
    assert_eq!(*shared.applied.borrow(), 4);
    assert_eq!(shared.changed_at(first), 3);
    assert_eq!(shared.changed_at(second), 4);
}

#[test]
fn replicas_of_one_shard_snapshot_apart() {
    use super::staggered;
    assert_eq!(staggered(20_000, 1), 20_000);
    assert_eq!(staggered(20_000, 2), 22_000);
    assert_eq!(staggered(20_000, 3), 24_000);
    // Large ids stay within twice the interval.
    assert_eq!(staggered(20_000, 1_000), 38_000);
}

/// Only the leader copies its snapshots to the object store: the
/// current one when it starts leading, then each it builds, one upload
/// at a time with only the newest waiting.
#[tokio::test]
async fn only_the_leader_copies_its_snapshots_one_at_a_time() {
    use super::{Shared, StateMachine};
    use openraft::RaftSnapshotBuilder;
    use std::sync::atomic::Ordering;
    use std::time::Duration;

    let store = crate::store::Store::open("memory://").unwrap();
    let shared = Shared::new(store.clone(), 0);
    let dir = tempfile::tempdir().unwrap();
    let mut machine = StateMachine::open(dir.path(), shared.clone()).unwrap();
    let copies = || async {
        let mut ids: Vec<String> = store
            .snapshot_copies(0)
            .await
            .unwrap()
            .into_iter()
            .map(|c| format!("{c:?}"))
            .collect();
        ids.sort();
        ids
    };
    let settle = || async {
        for _ in 0..200 {
            if !shared.archiver.busy.load(Ordering::Acquire) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };

    machine.build_snapshot().await.unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(
        copies().await.is_empty(),
        "a follower keeps its snapshot local"
    );

    shared.set_leading(true);
    for _ in 0..200 {
        if copies().await.len() == 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    settle().await;
    assert_eq!(
        copies().await.len(),
        1,
        "a new leader copies its current snapshot"
    );

    // An upload in flight: later snapshots wait, the newest replacing
    // the older.
    shared.archiver.busy.store(true, Ordering::Release);
    let second = machine.build_snapshot().await.unwrap().meta.snapshot_id;
    let third = machine.build_snapshot().await.unwrap().meta.snapshot_id;
    let waiting = shared.archiver.next.lock().as_ref().map(|c| c.id.clone());
    assert_eq!(waiting, Some(third), "only the newest waits, not {second}");
    assert_eq!(
        copies().await.len(),
        1,
        "nothing uploads while one is in flight"
    );

    shared.archiver.busy.store(false, Ordering::Release);
    machine.build_snapshot().await.unwrap();
    settle().await;
    assert_eq!(copies().await.len(), 2, "the leader copies what it builds");
    assert!(shared.archiver.next.lock().is_none());

    shared.set_leading(false);
    machine.build_snapshot().await.unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(copies().await.len(), 2, "no copies once it stops leading");
}

#[tokio::test]
async fn losing_leadership_cancels_an_inflight_snapshot_copy() {
    use super::{Shared, StateMachine};
    use crate::storage::store_throttle::Slow;
    use crate::store::Store;
    use openraft::RaftSnapshotBuilder;
    use std::sync::Arc;
    use std::sync::atomic::Ordering;
    use std::time::Duration;

    let store = Store::open("memory://").unwrap();
    let mut slowed = store.clone();
    slowed.inner = Arc::new(Slow::new(store.inner.clone(), Duration::from_millis(500)));
    let shared = Shared::new(slowed, 0);
    let dir = tempfile::tempdir().unwrap();
    let mut machine = StateMachine::open(dir.path(), shared.clone()).unwrap();
    machine.build_snapshot().await.unwrap();

    shared.set_leading(true);
    tokio::time::timeout(Duration::from_secs(1), async {
        while !shared.archiver.busy.load(Ordering::Acquire) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;
    machine.build_snapshot().await.unwrap();
    assert!(shared.archiver.next.lock().is_some());
    shared.set_leading(false);
    tokio::time::timeout(Duration::from_millis(200), async {
        while shared.archiver.busy.load(Ordering::Acquire) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the old upload must stop promptly");
    assert!(shared.archiver.next.lock().is_none());
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert!(store.snapshot_copies(0).await.unwrap().is_empty());

    shared.set_leading(true);
    tokio::time::timeout(Duration::from_secs(4), async {
        while store.snapshot_copies(0).await.unwrap().is_empty() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the new leader must copy its current snapshot");
}

#[test]
fn previous_release_snapshot_still_decodes() {
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/protocol-v1/snapshots");
    let (meta, bytes) = super::read_snapshot_file(&fixture).unwrap().unwrap();
    let state: crate::state::ShardState = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(state.active_protocol_version(), 1);
    assert_eq!(state.sessions.len(), 10);
    assert_eq!(meta.last_log_id.unwrap().index, 135);
    crate::protocol::ensure_supported(state.active_protocol_version()).unwrap();
}

/// A shard state of about `bytes` of JSON, naming `packs`: a large
/// definition stands in for workspace files, one session for segments.
fn large_state(
    bytes: usize,
    inc: u64,
    clock_ms: i64,
    packs: &[crate::packs::PackId],
) -> crate::state::ShardState {
    use crate::state::{SessionState, ShardState};
    use crate::store::SegRef;
    let mut state = ShardState {
        incarnation: inc,
        clock_ms,
        ..Default::default()
    };
    let segments = packs
        .iter()
        .map(|pack| {
            let mut seg = SegRef::legacy(1, 5, 0);
            seg.pack = Some(*pack);
            seg
        })
        .collect();
    let mut session = SessionState {
        segments,
        ..Default::default()
    };
    session.labels.insert("padding".into(), "x".repeat(bytes));
    state
        .sessions
        .insert(everruns_contracts::typed_id::SessionId::new(), session);
    state
}

fn meta(id: &str) -> super::Meta {
    super::Meta {
        last_log_id: None,
        last_membership: Default::default(),
        snapshot_id: id.into(),
    }
}

/// A node decodes its snapshot from the file as it reads it (no buffer
/// the size of the file), and still refuses one that fails its digest.
#[test]
fn a_node_streams_its_snapshot_in_and_still_refuses_a_corrupt_one() {
    use super::{Shared, StateMachine, write_snapshot_file};
    use crate::store::Store;

    let dir = tempfile::tempdir().unwrap();
    let state = large_state(3 << 20, 3, 77, &[]);
    let body = serde_json::to_vec(&state).unwrap();
    write_snapshot_file(dir.path(), &meta("streamed"), &body).unwrap();
    let shared = Shared::new(Store::open("memory://").unwrap(), 0);
    StateMachine::open(dir.path(), shared.clone()).unwrap();
    {
        let opened = shared.state.read();
        assert_eq!((opened.incarnation, opened.clock_ms), (3, 77));
        assert_eq!(
            serde_json::to_value(&opened.sessions).unwrap(),
            serde_json::to_value(&state.sessions).unwrap()
        );
    }
    let stamp = shared.snapshot_stamp.lock().clone().unwrap();
    assert_eq!(
        (stamp.id.as_str(), stamp.inc, stamp.clock_ms),
        ("streamed", 3, 77)
    );

    let path = dir.path().join("current.snap");
    let original = std::fs::read(&path).unwrap();
    // Still valid JSON, so only the digest can tell.
    let mut flipped = original.clone();
    let at = flipped.len() / 2;
    assert_eq!(flipped[at], b'x');
    flipped[at] = b'y';
    std::fs::write(&path, &flipped).unwrap();
    let fresh = || Shared::new(Store::open("memory://").unwrap(), 0);
    let error = StateMachine::open(dir.path(), fresh()).err().unwrap();
    assert!(error.to_string().contains("SHA-256"), "{error}");
    std::fs::write(&path, &original[..original.len() - 1]).unwrap();
    assert!(
        StateMachine::open(dir.path(), fresh()).is_err(),
        "truncated body"
    );
    let mut trailing = original.clone();
    trailing.extend_from_slice(b"{}");
    std::fs::write(&path, &trailing).unwrap();
    assert!(
        StateMachine::open(dir.path(), fresh()).is_err(),
        "trailing data"
    );
}

/// A leader copies a large snapshot in parts straight from the file, names
/// it by the snapshot's own stamp and packs, and does not copy again a
/// snapshot the store already holds.
#[tokio::test]
async fn a_leader_streams_its_snapshot_copy_and_skips_one_the_store_holds() {
    use super::{Shared, StateMachine, decode_archived, write_snapshot_file};
    use crate::packs::PackId;
    use crate::store::Store;
    use std::time::Duration;

    let store = Store::open("memory://").unwrap();
    let dir = tempfile::tempdir().unwrap();
    let packs = [PackId::new(0, 2, 1), PackId::new(0, 2, 2)];
    let state = large_state(12 << 20, 2, 55, &packs);
    let body = serde_json::to_vec(&state).unwrap();
    write_snapshot_file(dir.path(), &meta("large"), &body).unwrap();
    let shared = Shared::new(store.clone(), 0);
    StateMachine::open(dir.path(), shared.clone()).unwrap();
    // The live state moves on; the copy is still named by the snapshot.
    shared.state.write().clock_ms = 99;

    let copied = || async {
        for _ in 0..400 {
            let copies = store.snapshot_copies(0).await.unwrap();
            if !copies.is_empty() {
                return copies;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!("no copy");
    };
    shared.set_leading(true);
    let copies = copied().await;
    assert_eq!(copies.len(), 1);
    assert_eq!(
        (copies[0].inc, copies[0].index, copies[0].clock_ms),
        (2, 0, 55)
    );
    let archived = store.get_snapshot(&copies[0]).await.unwrap();
    let decoded = decode_archived(&archived).unwrap();
    assert_eq!(
        serde_json::to_value(&decoded.sessions).unwrap(),
        serde_json::to_value(&state.sessions).unwrap()
    );
    let sidecar = store
        .get(store.pack_refs_key(0, &copies[0].key))
        .await
        .unwrap();
    let named: Vec<PackId> = serde_json::from_slice(&sidecar).unwrap();
    assert_eq!(named, packs.to_vec());

    // Leading again: the store holds this snapshot, so nothing uploads.
    shared.set_leading(false);
    tokio::time::sleep(Duration::from_millis(20)).await;
    shared.set_leading(true);
    tokio::time::sleep(Duration::from_millis(200)).await;
    let again = store.snapshot_copies(0).await.unwrap();
    assert_eq!(again.len(), 1);
    assert_eq!(again[0].stored_ms, copies[0].stored_ms, "copied again");

    // A snapshot this process never decoded is named by scanning its file.
    shared.set_leading(false);
    let other = large_state(1 << 10, 4, 66, &[PackId::new(0, 4, 9)]);
    write_snapshot_file(
        dir.path(),
        &meta("received"),
        &serde_json::to_vec(&other).unwrap(),
    )
    .unwrap();
    shared.set_leading(true);
    for _ in 0..400 {
        if store.snapshot_copies(0).await.unwrap().len() == 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let copies = store.snapshot_copies(0).await.unwrap();
    let newest = copies.iter().find(|c| c.inc == 4).expect("scanned copy");
    assert_eq!(newest.clock_ms, 66);
}

#[test]
fn capture_reopen_and_move_preserve_mutable_recovery_quota_and_deletion_metadata() {
    use super::{Meta, Shared, StateMachine};
    use crate::state::{MutableCatalogSize, SessionState};
    use crate::store::{SegRef, Store};
    use everruns_contracts::typed_id::{MessageId, SessionId, TurnId};
    use everruns_core::events::{Event, EventContext, SessionActivatedData};
    use std::sync::Arc;

    let id = SessionId::new();
    let deleted = SessionId::new();
    let events: Vec<_> = (1..=4)
        .map(|sequence| {
            let mut event = Event::new(
                id,
                EventContext::default(),
                SessionActivatedData {
                    turn_id: TurnId::new(),
                    input_message_id: MessageId::new(),
                },
            );
            event.sequence = Some(sequence);
            event
        })
        .collect();
    let mut session = SessionState {
        tenant: Some("org".into()),
        definition: Arc::new(serde_json::json!({"name":"snapshot-agent"})),
        events,
        segments: vec![SegRef::legacy(1, 2, 0)],
        branch: 17,
        generation: 9,
        mutation_revision: 73,
        mutable_projection: true,
        mutable_baseline_revision: 61,
        mutable_catalog_size: Some(MutableCatalogSize {
            catalog_bytes: 1234,
            notice_bytes: 567,
        }),
        state_revision: 101,
        ..Default::default()
    };
    session.record.title = Some("durable record".into());
    crate::state::mutable_recovery::suspend(&mut session, false);
    let now = chrono::DateTime::from_timestamp_millis(1_800_000_000_000).unwrap();
    let schedule = crate::platform_store::build(
        id,
        "later".into(),
        None,
        Some(now + chrono::Duration::hours(1)),
        "UTC".into(),
        now,
    )
    .unwrap();
    let schedule_id = schedule.id;
    session
        .platform
        .schedules
        .insert(schedule.id.to_string(), schedule);
    session
        .platform
        .quota_reauthorization_required
        .insert("pending".into(), schedule_id);
    let expected_session = serde_json::to_value(&session).unwrap();

    // Move images change only event residency, not causal authority or fences.
    let mut expected_image = expected_session.clone();
    expected_image["offloaded"] = serde_json::json!(2);
    expected_image["events"] = serde_json::json!(&session.events[2..]);
    let moved = super::move_image(&session);
    let moved: SessionState = serde_json::from_slice(&serde_json::to_vec(&moved).unwrap()).unwrap();
    assert_eq!(serde_json::to_value(&moved).unwrap(), expected_image);
    assert!(crate::state::mutable_recovery::blocked(&moved));
    let mut target = crate::state::ShardState {
        active_protocol_version: 4,
        ..Default::default()
    };
    assert!(matches!(
        target.apply(
            crate::state::Command::Import {
                session: id,
                image: Box::new(moved),
            },
            &mut Vec::new()
        ),
        crate::state::Response::Ok
    ));
    let imported = &target.sessions[&id];
    assert_eq!(imported.mutation_revision, 73);
    assert!(imported.mutable_projection);
    assert_eq!(imported.mutable_baseline_revision, 61);
    assert_eq!(imported.branch, 17);
    assert!(crate::state::mutable_recovery::blocked(imported));
    let measured = crate::state::mutable_catalog::full_size(imported, id).unwrap();
    let retained_size = imported.mutable_catalog_size.unwrap();
    assert_eq!(retained_size.catalog_bytes, measured.catalog_bytes);
    assert_eq!(retained_size.notice_bytes, measured.notice_bytes);

    let dir = tempfile::tempdir().unwrap();
    let shared = Shared::new(Store::open("memory://").unwrap(), 0);
    let machine = StateMachine::open(dir.path(), shared.clone()).unwrap();
    {
        let mut state = shared.state.write();
        state.active_protocol_version = 4;
        state.incarnation = 5;
        state.registry_revision = 29;
        state.sessions.insert(id, session);
        state.schedule_inventory = serde_json::from_value(serde_json::json!({
            "versions":{"org":13}, "exhausted":["exhausted-org"]
        }))
        .unwrap();
        let crate::state::ShardState {
            schedule_inventory,
            sessions,
            ..
        } = &mut *state;
        schedule_inventory.rebuild(sessions);
        state.deleted.insert(deleted);
        state.directory_deleted.insert(deleted);
        state.deleted_history.insert(
            deleted,
            crate::deleted_history::DeletedHistory {
                tenant: Some("org".into()),
                generation: 8,
                branch: 6,
                segments: vec![SegRef::legacy(1, 12, 0)],
                through: 12,
                expires_ms: None,
            },
        );
        state.deleted_discard.push(SessionState::default());
        state.feed.custody = Some(crate::event_custody::Seal {
            start: (20, 0),
            through: (23, 1),
            manifest_sha256: "a".repeat(64),
        });
        state
            .orgs
            .orgs
            .entry("org".into())
            .or_default()
            .schedule_quota = Some(crate::schedule_quota::Ledger {
            permits: Default::default(),
            revision: 31,
        });
    }
    let mut expected = serde_json::to_value(&*shared.state.read()).unwrap();
    expected["sessions"][id.to_string()] = expected_image;
    let mut captured = machine.snapshot_state();
    {
        let mut live = shared.state.write();
        let active = live.sessions.get_mut(&id).unwrap();
        let frozen = &captured.sessions[&id];
        // Copying the snapshot must not walk every session's receipt
        // history while Raft apply is blocked on the state lock.
        assert!(std::ptr::eq(
            &active.authority.pending,
            &frozen.authority.pending,
        ));
        let inbox = frozen.authority.inbox;
        active.authority.inbox += 1;
        assert_eq!(frozen.authority.inbox, inbox);
        assert_eq!(active.authority.inbox, inbox + 1);
    }
    assert!(
        captured.deleted_discard.is_empty(),
        "removed payloads are process-local work"
    );
    assert_eq!(shared.state.read().deleted_discard.len(), 1);
    assert_eq!(shared.state.read().sessions[&id].events.len(), 4);
    assert_eq!(
        captured.sessions[&id].events.len(),
        2,
        "only the unstored tail is copied"
    );
    assert_eq!(serde_json::to_value(&captured).unwrap(), expected);
    captured.share_definitions();
    machine
        .write_current_from(
            &Meta {
                last_log_id: None,
                last_membership: Default::default(),
                snapshot_id: "metadata".into(),
            },
            &captured,
        )
        .unwrap();
    drop(captured);
    drop(machine);
    let reopened = Shared::new(Store::open("memory://").unwrap(), 0);
    let _machine = StateMachine::open(dir.path(), reopened.clone()).unwrap();
    let restored = reopened.state.read();
    assert_eq!(serde_json::to_value(&*restored).unwrap(), expected);
    assert_eq!(restored.schedule_inventory.revision("org").unwrap(), 13);
    assert!(
        restored
            .schedule_inventory
            .revision("exhausted-org")
            .is_err()
    );
    assert_eq!(restored.schedule_inventory.page("org", None).0.len(), 1);
    assert_eq!(restored.schedule_inventory.pending_page(None).len(), 1);
    assert_eq!(
        restored.schedule_inventory.mutable_pending_page(None),
        vec![id]
    );
    assert!(crate::state::mutable_recovery::blocked(
        &restored.sessions[&id]
    ));

    // Both full and incremental executor copies carry the same causal metadata.
    let mut mirror = crate::state::ShardState::default();
    assert!(crate::remote::merge(
        &mut mirror,
        id,
        crate::remote::delta(&restored, 101, id, None)
    ));
    assert!(crate::remote::merge(
        &mut mirror,
        id,
        crate::remote::delta(&restored, 102, id, Some(3))
    ));
    assert_eq!(
        serde_json::to_value(&mirror.sessions[&id]).unwrap(),
        expected["sessions"][id.to_string()]
    );
}

#[tokio::test]
async fn snapshot_copy_yields_the_raft_worker_while_state_is_busy() {
    use super::{Shared, StateMachine};
    use crate::store::Store;
    use openraft::RaftSnapshotBuilder;
    use std::time::Duration;

    let dir = tempfile::tempdir().unwrap();
    let shared = Shared::new(Store::open("memory://").unwrap(), 0);
    let mut machine = StateMachine::open(dir.path(), shared.clone()).unwrap();
    let (locked, ready) = tokio::sync::oneshot::channel();
    let (release, wait) = std::sync::mpsc::channel();
    let writer = tokio::task::spawn_blocking(move || {
        let _guard = shared.state.write();
        locked.send(()).unwrap();
        // A regression must fail the test without hanging the runtime.
        wait.recv_timeout(Duration::from_secs(5))
    });
    ready.await.unwrap();
    let snapshot = machine.build_snapshot();
    tokio::pin!(snapshot);
    assert!(futures::poll!(&mut snapshot).is_pending());
    release.send(()).expect("snapshot blocked the Raft worker");
    writer.await.unwrap().unwrap();
    snapshot.await.unwrap();
}
