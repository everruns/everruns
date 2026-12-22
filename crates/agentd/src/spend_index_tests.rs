use std::sync::atomic::Ordering;

use everruns_contracts::typed_id::{MessageId, SessionId, TurnId};
use everruns_core::events::{Event, EventContext, LlmGenerationData, SessionActivatedData};
use serde_json::json;

use super::*;
use crate::state::SessionState;

fn generation(session: SessionId, seq: i32, tokens: u32) -> Event {
    let data: LlmGenerationData = serde_json::from_value(json!({
        "output": { "text": "ok", "tool_calls": [] },
        "metadata": {
            "model": "test-model",
            "success": true,
            "usage": { "input_tokens": tokens, "output_tokens": 1 }
        }
    }))
    .unwrap();
    let mut e = Event::new(session, EventContext::default(), data);
    e.sequence = Some(seq);
    e
}

fn filler(session: SessionId, seq: i32) -> Event {
    let mut e = Event::new(
        session,
        EventContext::default(),
        SessionActivatedData {
            turn_id: TurnId::new(),
            input_message_id: MessageId::new(),
        },
    );
    e.sequence = Some(seq);
    e
}

/// The guard for long sessions (prod 2026-12-22: a 40k-event session's
/// spend read passed the control plane's 10 s deadline on every ask).
/// The first read folds each stored segment once; every later read, a
/// restarted node's included, decodes no stored event and still adds up
/// the same calls, the resident tail's among them.
#[tokio::test]
async fn a_long_sessions_spend_reads_no_stored_event_after_the_first() {
    const EVENTS: i32 = 40_000;
    const STORED: i32 = 39_900;
    let session = SessionId::new();
    let events: Vec<Event> = (1..=EVENTS)
        .map(|seq| {
            if seq % 1000 == 0 || seq == EVENTS - 3 {
                generation(session, seq, seq as u32)
            } else {
                filler(session, seq)
            }
        })
        .collect();
    let store = Store::open("memory://").unwrap();
    let mut segments = Vec::new();
    for chunk in events[..STORED as usize].chunks(2_000) {
        segments.push(store.put_segment(session, chunk, 0).await.unwrap());
    }
    let shared = Shared::new(store.clone(), 0);
    shared.state.write().sessions.insert(
        session,
        SessionState {
            offloaded: STORED,
            segments: segments.clone(),
            events: events[STORED as usize..].to_vec(),
            ..Default::default()
        },
    );
    let expected: Vec<i64> = (1..=EVENTS)
        .filter(|s| s % 1000 == 0 || *s == EVENTS - 3)
        .map(i64::from)
        .collect();
    let tokens = |inputs: &SpendInputs| -> Vec<i64> {
        inputs.calls.iter().map(|c| c.input_tokens).collect()
    };

    let folded = FOLDED.load(Ordering::Relaxed);
    let first = shared.spend_inputs(session).await.unwrap().unwrap();
    assert_eq!(tokens(&first), expected);
    assert_eq!(
        FOLDED.load(Ordering::Relaxed) - folded,
        STORED as u64,
        "the first read folds each stored event once"
    );

    // Warm: nothing stored is read again.
    let folded = FOLDED.load(Ordering::Relaxed);
    let again = shared.spend_inputs(session).await.unwrap().unwrap();
    assert_eq!(tokens(&again), expected);
    assert_eq!(FOLDED.load(Ordering::Relaxed), folded);

    // A restarted node (no parts in memory) reads the stored parts.
    PARTS
        .lock()
        .unwrap()
        .retain(|key, _| !key.contains(&session.to_string()));
    let restarted = Shared::new(store, 0);
    restarted.state.write().sessions.insert(
        session,
        SessionState {
            offloaded: STORED,
            segments,
            events: events[STORED as usize..].to_vec(),
            ..Default::default()
        },
    );
    let folded = FOLDED.load(Ordering::Relaxed);
    let after_restart = restarted.spend_inputs(session).await.unwrap().unwrap();
    assert_eq!(tokens(&after_restart), expected);
    assert_eq!(
        FOLDED.load(Ordering::Relaxed),
        folded,
        "a restarted node decodes no stored event"
    );

    // An unknown session is not here.
    assert!(shared.spend_inputs(SessionId::new()).await.is_none());
}

/// Overlapping segments (a compaction's merged segment beside the ones it
/// replaced) count each event once, as the event pages read them.
#[tokio::test]
async fn overlapping_segments_count_each_event_once() {
    let session = SessionId::new();
    let events: Vec<Event> = (1..=30).map(|seq| generation(session, seq, 1)).collect();
    let store = Store::open("memory://").unwrap();
    let a = store.put_segment(session, &events[..10], 0).await.unwrap();
    let b = store
        .put_segment(session, &events[10..20], 0)
        .await
        .unwrap();
    let merged = store.put_segment(session, &events[..20], 0).await.unwrap();
    let shared = Shared::new(store, 0);
    shared.state.write().sessions.insert(
        session,
        SessionState {
            offloaded: 20,
            segments: vec![a, b, merged],
            events: events[20..].to_vec(),
            ..Default::default()
        },
    );
    let inputs = shared.spend_inputs(session).await.unwrap().unwrap();
    assert_eq!(inputs.calls.len(), 30);
}
