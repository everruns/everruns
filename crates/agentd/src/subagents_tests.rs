//! Reading a child's outcome and answer from its events.

use super::*;
use everruns_core::events::EventContext;
use serde_json::Value;

fn event(kind: &str, data: Value) -> Event {
    let mut event: Event = serde_json::from_value(serde_json::json!({
        "id": everruns_contracts::typed_id::EventId::new(),
        "type": kind,
        "ts": "2027-01-15T08:00:00Z",
        "session_id": SessionId::new(),
        "context": EventContext::default(),
        "data": data,
    }))
    .unwrap();
    event.event_type = kind.to_owned();
    event
}

#[test]
fn the_latest_finished_turn_is_the_outcome() {
    let started = || event("turn.started", serde_json::json!({}));
    let done = || event("turn.completed", serde_json::json!({}));
    let failed = || event("turn.failed", serde_json::json!({}));
    assert_eq!(outcome(None, &[]), None);
    assert_eq!(outcome(None, &[started(), done()]), Some("completed"));
    assert_eq!(
        outcome(None, &[started(), done(), started()]),
        None,
        "one runs"
    );
    assert_eq!(
        outcome(None, &[started(), done(), started(), failed()]),
        Some("failed")
    );
    let first_page = outcome(None, &[started(), done()]);
    assert_eq!(outcome(first_page, &[started(), failed()]), Some("failed"));
}

#[test]
fn a_message_reads_as_its_text() {
    let said = |text: &str| {
        let message = everruns_core::RuntimeMessage::assistant(text);
        event(
            "output.message.completed",
            serde_json::json!({ "message": message }),
        )
    };
    assert_eq!(text_of(&said("found it")).as_deref(), Some("found it"));
    assert_eq!(text_of(&said("")), None);
}

#[test]
fn recent_subagent_messages_stay_bounded_across_pages() {
    let said = |text: &str| {
        event(
            "output.message.completed",
            serde_json::json!({
                "message": everruns_core::RuntimeMessage::assistant(text)
            }),
        )
    };
    let mut messages = std::collections::VecDeque::new();
    collect_messages(&mut messages, vec![said("old"), said("middle")], 2);
    collect_messages(&mut messages, vec![said("new")], 2);
    assert_eq!(messages.len(), 2);
    assert_eq!(messages.pop_front().unwrap().content, "middle");
    assert_eq!(messages.pop_front().unwrap().content, "new");
}
