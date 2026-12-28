//! A v2 session's reads and recorded events for the control plane (data
//! plane v2, step 11.6): the control plane serves a session's Trace view,
//! reactions, ratings, context meter and export for a v2 session from the
//! session's events here, and records a reaction on the session's own log.
//! The session's own `/v1` events take the console's search filters and
//! summary, and its storage is read and changed by the control plane, with
//! secrets that arrive sealed.

#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

use crate::support;

use everruns_agentd::platform::Op;
use everruns_agentd::session_records::RecordOp;
use everruns_agentd::state::Command;
use everruns_agentd_testkit::fake_cp::FakeCp;
use everruns_contracts::runtime::session_resource::{
    RegisterSessionResource, SessionResourceStatus,
};
use everruns_contracts::typed_id::{EventId, SessionId};
use everruns_core::{EventContext, EventData, EventRequest, MessageReactionData};
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use support::Fleet;
use support::org::{DATA_KEY, DATA_KEY_ID, ORG, command, org_executor, org_fleet, session};

/// One of the session's reads, as the control plane asks it.
async fn read(fleet: &Fleet, cp: &FakeCp, session: &str, read: &str) -> (StatusCode, Value) {
    cp.call(
        &fleet.base(),
        Method::GET,
        &format!("/v1/namespaces/{ORG}/sessions/{session}/reads/{read}"),
        &Value::Null,
    )
    .await
    .unwrap()
}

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

#[tokio::test(flavor = "multi_thread")]
async fn standalone_resources_read_the_shards_session_registry() {
    let fleet = Fleet::start().await;
    let session = fleet.create_in("echo", 0).await;
    let id = SessionId::parse(&session).unwrap();
    let path = format!("/v1/sessions/{session}/resources");
    assert_eq!(fleet.get(&path).await, json!([]));

    let entry = RegisterSessionResource {
        session_id: id,
        resource_id: "sandbox-1".into(),
        kind: "sandbox".into(),
        display_name: "Sandbox".into(),
        status: SessionResourceStatus::Active,
        metadata: json!({ "provider": "test" }),
    };
    let command = Command::Platform {
        session: id,
        action: Op::Records(RecordOp::RegisterResource { entry }),
        now_ms: chrono::Utc::now().timestamp_millis(),
        seed: EventId::new(),
    };
    let reply = fleet
        .propose(0, serde_json::to_value(command).unwrap())
        .await;
    assert_eq!(reply["result"], "value", "{reply}");

    fleet
        .until(
            "resource visible on the gateway's shard replica",
            || async {
                fleet
                    .get(&path)
                    .await
                    .as_array()
                    .is_some_and(|rows| rows.len() == 1)
            },
        )
        .await;
    let resources = fleet.get(&path).await;
    assert_eq!(resources.as_array().unwrap().len(), 1, "{resources}");
    assert_eq!(resources[0]["resource_id"], "sandbox-1");
    assert_eq!(resources[0]["status"], "active");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_control_plane_reads_a_v2_session_and_records_a_reaction() {
    let (fleet, cp) = org_fleet(&[]).await;
    let session = session(&fleet, &cp).await;
    let message = json!({ "id": everruns_contracts::typed_id::MessageId::new(), "text": "ping" });
    let (status, _) = command(&fleet, &cp, ORG, &session, "messages", message).await;
    assert_eq!(status, StatusCode::OK);
    fleet.turns(&session, 1).await;

    // The Trace view's rows: one completed turn.
    let (status, trace) = read(&fleet, &cp, &session, "trace").await;
    assert_eq!(status, StatusCode::OK, "{trace}");
    assert_eq!(trace["turn_count"], 1, "{trace}");
    assert_eq!(trace["turns"][0]["status"], "completed", "{trace}");

    // The agent's reply, by type, then by its message id.
    let (_, replies) = read(
        &fleet,
        &cp,
        &session,
        "events?types=output.message.completed&last=1",
    )
    .await;
    let reply = replies[0]["data"]["message"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let (_, found) = read(&fleet, &cp, &session, &format!("events?messages={reply}")).await;
    assert_eq!(found.as_array().unwrap().len(), 1, "{found}");
    assert_eq!(found[0]["event_type"], "output.message.completed");

    // A reaction is recorded on the session's log once, however often it
    // is sent; the control plane may record nothing else.
    let body = json!({ "event_id": EventId::new(), "event": reaction(&session, &reply) });
    for _ in 0..2 {
        let (status, recorded) = command(&fleet, &cp, ORG, &session, "record", body.clone()).await;
        assert_eq!(status, StatusCode::OK, "{recorded}");
        assert_eq!(recorded["type"], "message.reaction.added", "{recorded}");
    }
    let (_, reactions) = read(&fleet, &cp, &session, "events?types=message.reaction.added").await;
    assert_eq!(reactions.as_array().unwrap().len(), 1, "{reactions}");
    let mut forged = reaction(&session, &reply);
    forged.event_type = "input.message".into();

    let (status, _) = command(
        &fleet,
        &cp,
        ORG,
        &session,
        "record",
        json!({ "event_id": EventId::new(), "event": forged }),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    let other = self::session(&fleet, &cp).await;
    let (status, _) = command(
        &fleet,
        &cp,
        ORG,
        &other,
        "record",
        json!({ "event_id": EventId::new(), "event": reaction(&session, &reply) }),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "another session's event");

    // The whole log, for an export: every event, deltas left out.
    let (status, log) = read(&fleet, &cp, &session, "log?after=0").await;
    assert_eq!(status, StatusCode::OK, "{log}");
    let log = log.as_array().unwrap();
    assert!(log.iter().any(|e| e["type"] == "message.reaction.added"));
    assert!(
        log.iter()
            .all(|e| !e["type"].as_str().unwrap().ends_with(".delta"))
    );

    // The console's search and summary on the session's own events.
    let search = fleet
        .get(&format!(
            "/v1/sessions/{session}/events?q=PING&types=input.message"
        ))
        .await;
    assert_eq!(search["data"].as_array().unwrap().len(), 1, "{search}");
    let summary = fleet
        .get(&format!("/v1/sessions/{session}/events/summary"))
        .await;
    assert_eq!(summary["turn_count"], 1, "{summary}");
    assert_eq!(summary["error_count"], 0, "{summary}");

    // Another org's session reads as missing; an unknown read is refused.
    let (status, _) = cp
        .call(
            &fleet.base(),
            Method::GET,
            &format!("/v1/namespaces/org_other/sessions/{session}/reads/trace"),
            &Value::Null,
        )
        .await
        .unwrap();
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = read(&fleet, &cp, &session, "passwords").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_control_plane_reads_and_changes_a_v2_sessions_storage() {
    use everruns_contracts::dataplane_seal as seal;
    let (fleet, cp) = org_fleet(&[]).await;
    let session = session(&fleet, &cp).await;
    let storage = |body: Value| command(&fleet, &cp, ORG, &session, "storage", body);

    let (status, set) =
        storage(json!({ "kind": "set_value", "key": "tool_approval/mode", "value": "auto" })).await;
    assert_eq!(status, StatusCode::OK, "{set}");
    let sealed =
        seal::seal_session_secret(&DATA_KEY, DATA_KEY_ID, ORG, &session, "TOKEN", "hunter2")
            .unwrap();
    let (status, set) =
        storage(json!({ "kind": "set_secret", "name": "TOKEN", "sealed": sealed })).await;
    assert_eq!(status, StatusCode::OK, "{set}");

    // A secret that is not sealed for this session never enters its log.
    let (status, _) =
        storage(json!({ "kind": "set_secret", "name": "PLAIN", "sealed": "hunter2" })).await;
    assert_eq!(status, StatusCode::CONFLICT);
    let other = self::session(&fleet, &cp).await;
    let elsewhere =
        seal::seal_session_secret(&DATA_KEY, DATA_KEY_ID, ORG, &other, "TOKEN", "x").unwrap();
    let (status, _) =
        storage(json!({ "kind": "set_secret", "name": "TOKEN", "sealed": elsewhere })).await;
    assert_eq!(status, StatusCode::CONFLICT, "sealed for another session");

    // Values and secret names, never a secret's value.
    let (status, listed) = read(&fleet, &cp, &session, "storage").await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    assert_eq!(listed["values"]["tool_approval/mode"], "auto", "{listed}");
    assert_eq!(listed["secrets"], json!(["TOKEN"]), "{listed}");
    assert!(!listed.to_string().contains("ciphertext"), "{listed}");
    // The control plane alone reads the secrets, as sealed, to copy them
    // into a fork or manage the session's sandbox.
    let (status, stored) = read(&fleet, &cp, &session, "secrets").await;
    assert_eq!(status, StatusCode::OK, "{stored}");
    let stored = stored["secrets"]["TOKEN"].as_str().unwrap();
    assert!(!stored.contains("hunter2"), "{stored}");
    assert_eq!(
        seal::open_session_secret(&DATA_KEY, DATA_KEY_ID, ORG, &session, "TOKEN", stored).unwrap(),
        "hunter2"
    );

    let (_, deleted) = storage(json!({ "kind": "delete_secret", "name": "TOKEN" })).await;
    assert_eq!(deleted, json!(true));
    let (_, deleted) = storage(json!({ "kind": "delete_secret", "name": "TOKEN" })).await;
    assert_eq!(deleted, json!(false));
    let (_, listed) = read(&fleet, &cp, &session, "storage").await;
    assert_eq!(listed["secrets"], json!([]), "{listed}");

    // The executor opens the org's data key that session secrets are
    // sealed with.
    let (key, id) = org_executor(&fleet).data_key(ORG).await.unwrap().unwrap();
    assert_eq!((key, id.as_str()), (*DATA_KEY, DATA_KEY_ID));
}

// 2026-12-04: one events read of a long session's large rows ran a server
// pod out of memory. A paged read stops at its byte bound, says so, and
// the next page continues after it; the newest rows fit the bound too.
#[tokio::test(flavor = "multi_thread")]
async fn an_events_read_is_bounded_by_bytes_and_says_more() {
    let (fleet, cp) = org_fleet(&[]).await;
    let session = session(&fleet, &cp).await;
    let large = "x".repeat(1536 * 1024);
    for turn in 1..=4 {
        let message =
            json!({ "id": everruns_contracts::typed_id::MessageId::new(), "text": large });
        let (status, sent) = command(&fleet, &cp, ORG, &session, "messages", message).await;
        assert_eq!(status, StatusCode::OK, "{sent}");
        fleet.turns(&session, turn).await;
    }
    let bound = everruns_contracts::dataplane::SESSION_EVENTS_MAX_BYTES;
    let size = |page: &Value| page["events"].to_string().len();

    let (status, first) = read(&fleet, &cp, &session, "events?types=input.message&paged=1").await;
    assert_eq!(status, StatusCode::OK);
    let rows = first["events"].as_array().unwrap();
    assert_eq!(rows.len(), 2, "two 1.5 MiB rows fit 4 MiB");
    assert_eq!(first["more"], true);
    assert!(size(&first) <= bound + 4096, "{}", size(&first));
    let next = rows[1]["sequence"].as_i64().unwrap() + 1;
    let (_, second) = read(
        &fleet,
        &cp,
        &session,
        &format!("events?types=input.message&paged=1&from={next}"),
    )
    .await;
    assert_eq!(second["events"].as_array().unwrap().len(), 2);
    assert_eq!(second["more"], false);

    // The newest: as many as fit, newest kept.
    let (_, newest) = read(
        &fleet,
        &cp,
        &session,
        "events?types=input.message&paged=1&last=4",
    )
    .await;
    let rows = newest["events"].as_array().unwrap();
    assert_eq!(rows.len(), 2, "{}", size(&newest));
    assert_eq!(rows[1]["sequence"], second["events"][1]["sequence"]);

    // A control plane from before pages still gets the bare rows, bounded.
    let (_, bare) = read(&fleet, &cp, &session, "events?types=input.message").await;
    assert_eq!(bare.as_array().unwrap().len(), 2);
}

/// The shard that holds `session`.
async fn shard_of(fleet: &Fleet, session: &str) -> u32 {
    for shard in 0..4u32 {
        for (_, addr) in fleet.addrs(shard) {
            let url = format!("http://{addr}/shard/sessions/{session}");
            if let Ok(reply) = fleet.http.get(&url).send().await
                && let Ok(found) = reply.json::<Value>().await
                && found["found"] == "here"
            {
                return shard;
            }
        }
    }
    panic!("no shard holds {session}");
}

/// Events in the long session below. Prod's Housekeeping session had about
/// 35k when its Slack posts began to time out (2026-12-13); 20k is enough to
/// make a whole-log read cost many times one newest-first window (2,000).
const LONG_LOG: usize = 20_000;

// 2026-12-15: every Slack post of a 35k-event session read the session's
// whole log forward to find its input and missed the control plane's 10 s
// deadline, which only showed on prod. The reads a channel post makes (the
// newest input, an input by its message id, the canonical input) must cost
// what the newest few thousand events cost, however long the session is.
#[tokio::test(flavor = "multi_thread")]
async fn a_long_sessions_newest_reads_do_not_read_its_whole_log() {
    use std::time::{Duration, Instant};

    let (fleet, cp) = org_fleet(&[]).await;
    let session = session(&fleet, &cp).await;
    let message_id = everruns_contracts::typed_id::MessageId::new();
    let message = json!({ "id": message_id, "text": "ping" });
    let (status, _) = command(&fleet, &cp, ORG, &session, "messages", message).await;
    assert_eq!(status, StatusCode::OK);
    fleet.turns(&session, 1).await;
    let (_, replies) = read(
        &fleet,
        &cp,
        &session,
        "events?types=output.message.completed&last=1",
    )
    .await;
    let reply = replies[0]["data"]["message"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    // Grow the log behind the input with recorded reactions, written as
    // the leader's batcher writes them: many in one Raft entry. One HTTP
    // record per event takes minutes (each waits for its own commit).
    let started = Instant::now();
    let id = SessionId::parse(&session).unwrap();
    let shard = shard_of(&fleet, &session).await;
    let batch = |_| {
        let commands: Vec<Command> = (0..500)
            .map(|_| Command::Platform {
                session: id,
                action: Op::Record {
                    event_id: EventId::new(),
                    request: Box::new(reaction(&session, &reply)),
                },
                now_ms: chrono::Utc::now().timestamp_millis(),
                seed: EventId::new(),
            })
            .collect();
        serde_json::to_value(Command::Batch { commands }).unwrap()
    };
    for part in 0..LONG_LOG / 500 {
        let answer = fleet.propose(shard, batch(part)).await;
        assert!(!answer.to_string().contains("ejected"), "{answer}");
    }
    eprintln!("recorded {LONG_LOG} events in {:?}", started.elapsed());

    async fn timed(fleet: &Fleet, cp: &FakeCp, session: &str, query: &str) -> (Duration, Value) {
        let started = Instant::now();
        let (status, rows) = read(fleet, cp, session, query).await;
        assert_eq!(status, StatusCode::OK, "{query}: {rows}");
        (started.elapsed(), rows)
    }

    // The baseline: a read that has to see every event.
    let (whole, rows) = timed(&fleet, &cp, &session, "events?types=input.message").await;
    assert_eq!(rows.as_array().unwrap().len(), 1, "{rows}");

    let input = format!("{message_id}");
    for query in [
        "events?types=input.message&last=1".to_owned(),
        format!("events?messages={input}"),
        "canonical-inputs?last=1".to_owned(),
        format!("canonical-inputs?messages={input}"),
    ] {
        let (took, rows) = timed(&fleet, &cp, &session, &query).await;
        assert_eq!(rows.as_array().unwrap().len(), 1, "{query}: {rows}");
        assert_eq!(rows[0]["data"]["message"]["id"], input, "{query}: {rows}");
        // Behind all 20k events, a newest-first read walks back through
        // every window to reach it: found, at about a whole-log cost.
        eprintln!("{query}: {took:?} (whole log {whole:?})");
    }

    // A new input at the head: the reads a Slack post makes find it in the
    // newest window, a small part of what reading the whole log costs.
    let newest = everruns_contracts::typed_id::MessageId::new();
    let (status, _) = command(
        &fleet,
        &cp,
        ORG,
        &session,
        "messages",
        json!({ "id": newest, "text": "pong" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    fleet.turns(&session, 2).await;
    let newest = format!("{newest}");
    for query in [
        "events?types=input.message&last=1".to_owned(),
        format!("events?messages={newest}"),
        "canonical-inputs?last=1".to_owned(),
        format!("canonical-inputs?messages={newest}"),
    ] {
        let (took, rows) = timed(&fleet, &cp, &session, &query).await;
        assert_eq!(rows.as_array().unwrap().len(), 1, "{query}: {rows}");
        assert_eq!(rows[0]["data"]["message"]["id"], newest, "{query}: {rows}");
        eprintln!("{query}: {took:?} (whole log {whole:?})");
        assert!(
            took * 4 < whole,
            "{query} took {took:?}: close to reading the whole log ({whole:?})"
        );
    }
}
