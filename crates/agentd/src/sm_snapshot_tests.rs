//! Snapshot installation and change-index regressions.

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
