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

    state.active_protocol_version = 2;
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
        error.to_string().contains("protocol version 2 is outside"),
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
async fn a_failed_snapshot_install_keeps_the_live_state_and_applied_index() {
    use super::{Shared, StateMachine};
    use crate::state::{SessionState, ShardState};
    use crate::store::Store;
    use everruns_contracts::typed_id::SessionId;
    use openraft::storage::RaftStateMachine;
    use std::io::Cursor;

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
    assert!(
        machine
            .install_snapshot(&meta, Box::new(Cursor::new(data.clone())))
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
        .install_snapshot(&meta, Box::new(Cursor::new(data)))
        .await
        .unwrap();
    assert!(!shared.state.read().sessions.contains_key(&old));
    assert!(shared.state.read().sessions.contains_key(&new));
    assert_eq!(*shared.applied.borrow(), 8);
    assert_eq!(shared.changed_at(new), 8);
    assert_eq!(shared.changed_at(old), 8);
    assert_eq!(
        machine.read_current().unwrap().unwrap().0.snapshot_id,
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
