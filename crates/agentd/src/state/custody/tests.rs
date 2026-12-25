//! Feed custody races and replay are state machine invariants, not HTTP timing.
use super::*;
use crate::state::SessionState;
use everruns_core::events::{Event, EventContext, InputMessageData};
use std::sync::Arc;

fn event(session: SessionId) -> Event {
    let mut event = Event::new(
        session,
        EventContext::empty(),
        InputMessageData::new(everruns_core::RuntimeMessage::user("original")),
    );
    event.sequence = Some(1);
    event
}
fn state(session: SessionId) -> ShardState {
    let mut state = ShardState {
        active_protocol_version: 4,
        incarnation: 2,
        ..Default::default()
    };
    state.sessions.insert(
        session,
        SessionState {
            tenant: Some("org".into()),
            generation: 7,
            branch: 10,
            events: vec![event(session)],
            ..Default::default()
        },
    );
    state
}
fn pointer(state: &mut ShardState, session: SessionId, index: u64, modern: bool) {
    state.feed.push(
        index,
        "org",
        1,
        crate::dp::Record::Events {
            session_id: session.to_string(),
            from: 1,
            to: 1,
            types: vec!["input.message".into()],
            history_branch: modern.then_some(10),
            custody: None,
        },
    );
}
fn ready(hash: &str) -> Command {
    Command::FeedCustodyReady {
        incarnation: 2,
        expected_acked: (0, 0),
        start: (20, 0),
        through: (21, 0),
        manifest_sha256: hash.repeat(64),
    }
}
fn prepare(session: SessionId, expected_pending: Option<u64>, branch: u64) -> Command {
    Command::RevertPrepare {
        session,
        incarnation: 2,
        generation: 7,
        current_branch: 10,
        expected_pending,
        branch,
    }
}
fn revert(session: SessionId, branch: u64) -> Command {
    Command::Revert {
        session,
        image: Box::new(SessionState::default()),
        branch,
        now_ms: 1,
    }
}

#[test]
fn lost_reply_restart_and_partial_ack_keep_one_winning_manifest() {
    let id = SessionId::new();
    let mut state = state(id);
    let mut changes = Vec::new();
    pointer(&mut state, id, 20, true);
    pointer(&mut state, id, 21, true);
    assert!(matches!(
        state.apply(ready("a"), &mut changes),
        Response::Ok
    ));
    assert!(matches!(
        state.apply(ready("b"), &mut changes),
        Response::Frozen
    ));
    let mut state: ShardState =
        serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
    assert!(matches!(
        state.apply(ready("a"), &mut changes),
        Response::Duplicate
    ));
    state.apply(Command::FeedAcked { through: (20, 0) }, &mut changes);
    assert_eq!(
        state.feed.custody.as_ref().unwrap().manifest_sha256,
        "a".repeat(64)
    );
    assert_eq!(state.feed.records.len(), 1);
    state.apply(Command::FeedAcked { through: (21, 0) }, &mut changes);
    assert!(state.feed.custody.is_none() && state.feed.records.is_empty());
    assert!(matches!(
        state.apply(ready("b"), &mut changes),
        Response::Rejected { .. }
    ));
}

#[test]
fn a_delayed_old_incarnation_seal_cannot_bind_a_rebuilt_feed() {
    let id = SessionId::new();
    let mut state = state(id);
    let mut changes = Vec::new();
    pointer(&mut state, id, 20, true);
    pointer(&mut state, id, 21, true);
    state.incarnation = 3;
    assert!(matches!(
        state.apply(ready("a"), &mut changes),
        Response::Rejected { .. }
    ));
    assert!(state.feed.custody.is_none());
}

#[test]
fn restore_waits_for_modern_and_legacy_sync_ack_then_fences_old_commands() {
    for modern in [false, true] {
        let id = SessionId::new();
        let mut state = state(id);
        let mut changes = Vec::new();
        pointer(&mut state, id, 20, modern);
        assert!(matches!(
            state.apply(prepare(id, None, 11), &mut changes),
            Response::Ok
        ));
        changes.clear();
        assert!(matches!(
            state.apply(revert(id, 11), &mut changes),
            Response::Frozen
        ));
        assert_eq!(state.sessions[&id].branch, 10);
        assert!(matches!(
            state.apply(
                Command::Thaw {
                    session: id,
                    generation: None,
                    to: None
                },
                &mut changes
            ),
            Response::Frozen
        ));
        state.apply(Command::FeedAcked { through: (20, 0) }, &mut changes);
        assert!(matches!(
            state.apply(revert(id, 11), &mut changes),
            Response::Ok
        ));
        assert_eq!(state.sessions[&id].branch, 11);
        assert!(state.sessions[&id].revert_pending.is_none());
        assert!(state.sessions[&id].authority.fence > 0);
        assert!(matches!(
            state.apply(prepare(id, None, 12), &mut changes),
            Response::Rejected { .. }
        ));
    }
}

#[test]
fn same_coalesced_entry_events_cannot_be_reinterpreted_by_revert() {
    let id = SessionId::new();
    let mut state = state(id);
    state.orgs.taps.insert("org".into(), vec!["*".into()]);
    // Represents the earlier append's Change in the same Batch/Chain, before
    // the outer tap has created its feed pointer.
    let mut changes = vec![Change::Event(id, Arc::new(event(id)))];
    assert!(matches!(
        state.apply(prepare(id, None, 11), &mut changes),
        Response::Ok
    ));
    assert!(matches!(
        state.apply(revert(id, 11), &mut changes),
        Response::Frozen
    ));
    assert_eq!(state.sessions[&id].branch, 10);
}

#[test]
fn delete_and_moveback_import_cannot_destroy_an_unacknowledged_source() {
    let id = SessionId::new();
    let mut state = state(id);
    let mut changes = Vec::new();
    pointer(&mut state, id, 20, true);
    let image = SessionState {
        generation: 8,
        ..Default::default()
    };
    assert!(matches!(
        state.apply(
            Command::Import {
                session: id,
                image: Box::new(image.clone())
            },
            &mut changes
        ),
        Response::Frozen
    ));
    assert!(matches!(
        state.apply(
            Command::DeleteSession {
                session: id,
                now_ms: 1
            },
            &mut changes
        ),
        Response::Frozen
    ));
    state.apply(Command::FeedAcked { through: (20, 0) }, &mut changes);
    assert!(matches!(
        state.apply(
            Command::Import {
                session: id,
                image: Box::new(image)
            },
            &mut changes
        ),
        Response::Ok
    ));
    assert_eq!(state.sessions[&id].generation, 8);
}

#[test]
fn competing_restore_prepare_is_generation_and_pending_cas() {
    let id = SessionId::new();
    let mut state = state(id);
    let mut changes = Vec::new();
    assert!(matches!(
        state.apply(prepare(id, None, 11), &mut changes),
        Response::Ok
    ));
    assert!(matches!(
        state.apply(prepare(id, None, 12), &mut changes),
        Response::Frozen
    ));
    assert!(matches!(
        state.apply(prepare(id, Some(11), 12), &mut changes),
        Response::Ok
    ));
    assert!(matches!(
        state.apply(prepare(id, None, 11), &mut changes),
        Response::Frozen
    ));
    assert_eq!(state.sessions[&id].revert_pending, Some(12));
    assert!(matches!(
        state.apply(revert(id, 11), &mut changes),
        Response::Rejected { .. }
    ));
}

#[test]
fn new_custody_commands_declare_protocol_four() {
    assert_eq!(ready("a").minimum_write_protocol(), 4);
    assert_eq!(
        prepare(SessionId::new(), None, 1).minimum_write_protocol(),
        4
    );
}

#[test]
fn protocol_four_requires_draining_unbound_legacy_pointers_first() {
    let id = SessionId::new();
    let mut state = state(id);
    state.active_protocol_version = 3;
    pointer(&mut state, id, 20, false);
    let mut changes = Vec::new();
    assert!(matches!(
        state.apply(
            Command::BumpProtocol {
                version: 4,
                members: Vec::new()
            },
            &mut changes
        ),
        Response::Rejected { .. }
    ));
    state.apply(Command::FeedAcked { through: (20, 0) }, &mut changes);
    assert!(matches!(
        state.apply(
            Command::BumpProtocol {
                version: 4,
                members: Vec::new()
            },
            &mut changes
        ),
        Response::Ok
    ));
    assert_eq!(state.active_protocol_version(), 4);
}

#[test]
fn revert_refreshes_projection_without_manufacturing_another_outcome() {
    let id = SessionId::new();
    let mut state = state(id);
    let mut changes = Vec::new();
    assert!(matches!(
        state.apply(prepare(id, None, 11), &mut changes),
        Response::Ok
    ));
    assert!(matches!(
        state.apply(revert(id, 11), &mut changes),
        Response::Ok
    ));
    assert!(
        matches!(&state.feed.records.back().unwrap().record,crate::dp::Record::Session{history_branch:Some(11),projection_only:true,last_turn,..} if last_turn.is_empty())
    );
    assert!(crate::state::mutable_recovery::blocked(
        &state.sessions[&id]
    ));
}
