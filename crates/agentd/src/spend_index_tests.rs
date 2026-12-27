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

    let before = folded(session);
    let first = shared.spend_inputs(session).await.unwrap().unwrap();
    assert_eq!(tokens(&first), expected);
    assert_eq!(
        folded(session) - before,
        STORED as u64,
        "the first read folds each stored event once"
    );

    // Warm: nothing stored is read again.
    let before = folded(session);
    let again = shared.spend_inputs(session).await.unwrap().unwrap();
    assert_eq!(tokens(&again), expected);
    assert_eq!(folded(session), before);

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
    let before = folded(session);
    let after_restart = restarted.spend_inputs(session).await.unwrap().unwrap();
    assert_eq!(tokens(&after_restart), expected);
    assert_eq!(
        folded(session),
        before,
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

/// A segment checkpointed as it is written is never decoded for spend,
/// on this node or (from the part its first read saved) on a restarted
/// one; writing it saves nothing to the store by itself.
#[tokio::test]
async fn a_segment_checkpointed_on_write_is_never_decoded_for_spend() {
    let session = SessionId::new();
    let events: Vec<Event> = (1..=50)
        .map(|seq| {
            if seq % 5 == 0 {
                generation(session, seq, 7)
            } else {
                filler(session, seq)
            }
        })
        .collect();
    let store = Store::open("memory://").unwrap();
    let seg = store.put_segment(session, &events[..40], 0).await.unwrap();
    record(session, seg, &events[..40]);
    let key = part_key(session, &seg, seg.from, seg.to);
    assert!(
        store.get_object(&key).await.is_err(),
        "nothing saved on write"
    );
    let state = || SessionState {
        offloaded: 40,
        segments: vec![seg],
        events: events[40..].to_vec(),
        ..Default::default()
    };
    let shared = Shared::new(store.clone(), 0);
    shared.state.write().sessions.insert(session, state());
    let before = folded(session);
    let inputs = shared.spend_inputs(session).await.unwrap().unwrap();
    assert_eq!(inputs.calls.len(), 10);
    assert_eq!(folded(session), before);

    // The read saved the checkpoint, so it serves a node that never saw
    // the write.
    assert!(store.get_object(&key).await.is_ok());
    PARTS.lock().unwrap().remove(&key);
    let restarted = Shared::new(store, 0);
    restarted.state.write().sessions.insert(session, state());
    let inputs = restarted.spend_inputs(session).await.unwrap().unwrap();
    assert_eq!(inputs.calls.len(), 10);
    assert_eq!(folded(session), before);
}

/// The Cost tab's inputs come from the same checkpoints: equal to a fold
/// of the whole log, a turn finding its input message's origin in an
/// earlier segment, and no stored event decoded once warm.
#[tokio::test]
async fn cost_inputs_from_checkpoints_match_the_whole_log() {
    use everruns_contracts::runtime::session_cost::cost_inputs;
    use everruns_core::RuntimeMessage;
    use everruns_core::events::{InputMessageData, TurnStartedData};

    let session = SessionId::new();
    let mut events = Vec::new();
    let mut push = |mut e: Event| {
        e.sequence = Some(events.len() as i32 + 1);
        events.push(e);
    };
    for round in 0..6 {
        let mut message = RuntimeMessage::user("hi");
        everruns_contracts::message_origin::MessageOrigin::schedule(
            format!("sched_{round}"),
            "Check",
        )
        .write(&mut message.metadata);
        let input = message.id;
        push(Event::new(
            session,
            EventContext::default(),
            InputMessageData::new(message),
        ));
        for _ in 0..7 {
            push(filler(session, 0));
        }
        push(Event::new(
            session,
            EventContext::default(),
            TurnStartedData {
                turn_id: TurnId::new(),
                input_message_id: input,
                input_content: None,
                agent_id: None,
                agent_name: None,
                agent_description: None,
                origin: None,
            },
        ));
        push(generation(session, 0, round + 1));
    }
    let store = Store::open("memory://").unwrap();
    // Segments of 4 split each input message from its turn.
    let mut segments = Vec::new();
    for chunk in events[..48].chunks(4) {
        segments.push(store.put_segment(session, chunk, 0).await.unwrap());
    }
    let shared = Shared::new(store, 0);
    shared.state.write().sessions.insert(
        session,
        SessionState {
            offloaded: 48,
            segments,
            events: events[48..].to_vec(),
            ..Default::default()
        },
    );
    let whole = serde_json::to_value(cost_inputs(&events)).unwrap();
    let got = shared.cost_inputs(session).await.unwrap().unwrap();
    assert_eq!(serde_json::to_value(&got).unwrap(), whole);
    assert_eq!(got.origins.len(), 6);
    assert!(got.origins.iter().all(|o| o.source_id.is_some()));

    let before = folded(session);
    let again = shared.cost_inputs(session).await.unwrap().unwrap();
    assert_eq!(serde_json::to_value(&again).unwrap(), whole);
    assert_eq!(folded(session), before);
}
