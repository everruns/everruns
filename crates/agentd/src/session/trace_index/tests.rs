use everruns_contracts::typed_id::{MessageId, SessionId, TurnId};
use everruns_core::events::{
    Event, EventContext, LlmGenerationData, SessionActivatedData, TurnCompletedData,
    TurnStartedData,
};
use serde_json::json;

use super::*;
use crate::state::SessionState;
use crate::store::Store;

/// `rounds` turns of 10 events each: started, a model call, 7 others,
/// completed.
fn history(session: SessionId, rounds: usize) -> Vec<Event> {
    let mut events = Vec::new();
    for _ in 0..rounds {
        let turn = TurnId::new();
        let ctx = EventContext {
            turn_id: Some(turn),
            ..EventContext::default()
        };
        events.push(Event::new(
            session,
            ctx.clone(),
            TurnStartedData {
                turn_id: turn,
                input_message_id: MessageId::new(),
                input_content: Some("do it".into()),
                agent_id: None,
                agent_name: None,
                agent_description: None,
                origin: None,
            },
        ));
        let generation: LlmGenerationData = serde_json::from_value(json!({
            "output": { "text": "ok", "tool_calls": [] },
            "metadata": { "model": "m", "success": true,
                          "usage": { "input_tokens": 3, "output_tokens": 1 } }
        }))
        .unwrap();
        events.push(Event::new(session, ctx.clone(), generation));
        for _ in 0..7 {
            events.push(Event::new(
                session,
                ctx.clone(),
                SessionActivatedData {
                    turn_id: turn,
                    input_message_id: MessageId::new(),
                },
            ));
        }
        let done: TurnCompletedData = serde_json::from_value(json!({
            "turn_id": turn, "iterations": 1, "duration_ms": 5
        }))
        .unwrap();
        events.push(Event::new(session, ctx, done));
    }
    for (i, e) in events.iter_mut().enumerate() {
        e.sequence = Some(i as i32 + 1);
    }
    events
}

fn whole(events: &[Event]) -> SessionTraceRows {
    let mut fold = TraceFold::default();
    events.iter().for_each(|e| fold.push(e));
    fold.finish()
}

async fn place(shared: &Arc<Shared>, session: SessionId, events: &[Event], stored: usize) {
    let mut segments = Vec::new();
    for chunk in events[..stored].chunks(14) {
        segments.push(shared.store.put_segment(session, chunk, 0).await.unwrap());
    }
    shared.state.write().sessions.insert(
        session,
        SessionState {
            offloaded: stored as i32,
            segments,
            events: events[stored..].to_vec(),
            ..Default::default()
        },
    );
}

/// The guard for the Cost tab's trace read: the first read folds the
/// stored log once (segments of 14 split turns of 10), later reads and a
/// restarted node fold no stored event, and newly stored history is the
/// only part folded next; every read equals a fold of the whole log.
#[tokio::test]
async fn trace_reads_go_on_from_the_newest_checkpoint() {
    let session = SessionId::new();
    let events = history(session, 40);
    let store = Store::open("memory://").unwrap();
    let shared = Shared::new(store.clone(), 0);
    place(&shared, session, &events[..300], 280).await;

    let before = folded(session);
    let rows = shared.trace_rows(session).await.unwrap().unwrap();
    assert_eq!(rows, whole(&events[..300]));
    assert_eq!(rows.turns.len(), 30);
    assert_eq!(folded(session) - before, 280);

    let before = folded(session);
    assert_eq!(
        shared.trace_rows(session).await.unwrap().unwrap(),
        whole(&events[..300])
    );
    assert_eq!(folded(session), before, "a warm read folds nothing stored");

    // A restarted node goes on from the stored checkpoint.
    LATEST.lock().unwrap().remove(&session);
    let restarted = Shared::new(store.clone(), 0);
    place(&restarted, session, &events[..300], 280).await;
    let before = folded(session);
    assert_eq!(
        restarted.trace_rows(session).await.unwrap().unwrap(),
        whole(&events[..300])
    );
    assert_eq!(
        folded(session),
        before,
        "a restarted node folds nothing stored"
    );

    // More history stored: only the new segments are folded.
    place(&restarted, session, &events, 380).await;
    let before = folded(session);
    assert_eq!(
        restarted.trace_rows(session).await.unwrap().unwrap(),
        whole(&events)
    );
    assert_eq!(folded(session) - before, 100);

    assert!(shared.trace_rows(SessionId::new()).await.is_none());
}
