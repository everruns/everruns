//! A prod-sized session: tens of thousands of events, flushed to the object
//! store and unloaded from the shard, then asked for one more turn.
//!
//! Decision (2026-12-17): the bugs that reached prod in December all came
//! from session length, not from a feature: a turn of Housekeeping's
//! 36,000-event session decoded its whole history and OOM-killed its 1 GiB
//! executor, and channel lookups walked whole logs past the control plane's
//! 10 s deadline. Every suite ran sessions of a few dozen events, so all of
//! them passed. This test keeps one session at prod scale and bounds what
//! its next turn decodes (`store::EVENTS_DECODED`), which does not depend
//! on how fast the machine is.

#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

use crate::support;

use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use everruns_agentd::platform::Op;
use everruns_agentd::state::{Command, SEGMENT_MAX_EVENTS};
use everruns_agentd::store::EVENTS_DECODED;
use everruns_contracts::typed_id::{EventId, SessionId};
use everruns_core::{EventContext, EventData, EventRequest, MessageReactionData};
use serde_json::{Value, json};
use support::Fleet;

/// Events in the session: Housekeeping's main session held about 40,000
/// when its turns were OOM-killed (2026-12-17).
const EVENTS: usize = 40_000;

/// Events one proposal records, as the leader's batcher writes them.
const BATCH: usize = 500;

fn reaction(session: &str, message: &str) -> EventRequest {
    let data: MessageReactionData = serde_json::from_value(json!({
        "message_id": message,
        "emoji": "👍",
        "actor": { "kind": "user", "id": "user_1", "name": "Ann" },
        "source": "console",
    }))
    .unwrap();
    EventRequest::new(
        SessionId::parse(session).unwrap(),
        EventContext::empty(),
        EventData::message_reaction(data, true),
    )
}

/// The session as the shard's leader holds it: how far it is offloaded
/// and its stored segments.
async fn image(fleet: &Fleet, session: &str) -> Value {
    let leader = fleet.leader(0).await;
    let addr = fleet
        .addrs(0)
        .into_iter()
        .find(|(node, _)| *node == leader)
        .unwrap()
        .1;
    let reply = fleet
        .http
        .get(format!(
            "http://{addr}/shard/sessions/{session}/image?stub=true"
        ))
        .send()
        .await
        .unwrap();
    reply.json::<Value>().await.unwrap()["value"].clone()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_prod_sized_sessions_next_turn_decodes_only_its_newest_events() {
    let mut fleet = Fleet::start().await;
    for (node, _) in fleet.addrs(0) {
        // Idle sessions flush and leave memory at once, as a long-lived
        // prod session does between its turns.
        fleet.restart_with(0, node, |cfg| cfg.unload_idle = Some(Duration::ZERO));
    }
    fleet.leader(0).await;
    fleet.executor(1);
    let session = fleet.create_in("echo", 0).await;
    fleet.say(&session, "first").await;
    fleet.turns(&session, 1).await;
    let reply = fleet
        .events(&session)
        .await
        .into_iter()
        .rev()
        .find(|e| e["type"] == "output.message.completed")
        .and_then(|e| e["data"]["message"]["id"].as_str().map(str::to_owned))
        .unwrap();

    // Grow the log behind the turn.
    let started = Instant::now();
    let id = SessionId::parse(&session).unwrap();
    let since = EventId::new();
    for batch in 0..EVENTS / BATCH {
        let commands: Vec<Command> = (0..BATCH)
            .map(|index| Command::Platform {
                session: id,
                action: Op::Record {
                    event_id: if batch * BATCH + index == EVENTS - 1 {
                        since
                    } else {
                        EventId::new()
                    },
                    request: Box::new(reaction(&session, &reply)),
                },
                now_ms: chrono::Utc::now().timestamp_millis(),
                seed: EventId::new(),
            })
            .collect();
        let answer = fleet
            .propose(
                0,
                serde_json::to_value(Command::Batch { commands }).unwrap(),
            )
            .await;
        assert!(!answer.to_string().contains("ejected"), "{answer}");
    }
    eprintln!("recorded {EVENTS} events in {:?}", started.elapsed());

    // Everything flushed to the store, as an idle prod session is.
    let through = (EVENTS + 1) as i64;
    fleet
        .until("the whole log offloaded to stored segments", || async {
            image(&fleet, &session).await["offloaded"]
                .as_i64()
                .is_some_and(|n| n >= through)
        })
        .await;
    let held = image(&fleet, &session).await;
    let segments = held["segments"].as_array().unwrap();
    // A flush stores what arrived since the last one, which a burst can
    // make bigger than the compaction cap; no segment may come near the
    // whole history, as cascading compactions once made the newest one.
    for segment in segments {
        let len = segment["to"].as_i64().unwrap() - segment["from"].as_i64().unwrap() + 1;
        assert!(
            len <= 2 * SEGMENT_MAX_EVENTS,
            "a segment holds {len} of {EVENTS} events: {segment}"
        );
    }
    eprintln!("{} stored segments", segments.len());

    // A browser cycling its stream should not have to decode all 40k
    // stored events just to find the last one.
    let before = EVENTS_DECODED.load(Ordering::Relaxed);
    let response = fleet
        .http
        .get(format!(
            "{}/v1/sessions/{session}/sse?since_id={since}",
            fleet.base()
        ))
        .send()
        .await
        .unwrap();
    assert!(response.status().is_success(), "{}", response.status());
    drop(response);
    let decoded = EVENTS_DECODED.load(Ordering::Relaxed) - before;
    assert!(
        decoded < SEGMENT_MAX_EVENTS as u64,
        "reconnect decoded {decoded} stored events"
    );

    // The next turn reads its own events and the messages it needs, not
    // the history behind them.
    let before = EVENTS_DECODED.load(Ordering::Relaxed);
    fleet.say(&session, "second").await;
    fleet.turns(&session, 2).await;
    let decoded = EVENTS_DECODED.load(Ordering::Relaxed) - before;
    eprintln!("the second turn decoded {decoded} stored events");
    assert!(
        decoded < SEGMENT_MAX_EVENTS as u64,
        "a turn of a {EVENTS}-event session decoded {decoded} stored events: \
         it read history it does not use"
    );
}
