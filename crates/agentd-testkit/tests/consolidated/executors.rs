//! A thin, complete shard deployment (data plane v2 step 6): a three-node
//! shard and a one-node shard whose turns run on executors outside them, each
//! node and executor in its own runtime so a test can kill it outright.
//!
//! What it shows: turns run on executors, never on the nodes; a cancel
//! reaches a turn on an executor; a killed executor's turn finishes on
//! another; a turn survives its shard's leader dying; live deltas reach SSE
//! from an executor; the workspace survives executors and a move; an
//! executor runs a session again after it moved shards; a shard short of
//! memory sheds new work while admitted turns finish; a shard with Raft on
//! its own listener and threads fails over like any other; an executor
//! out of memory takes no turns and drains; a shard that
//! stops committing sheds new work and takes it again once it commits; only
//! the leader says a session is missing; Raft's own listener takes large
//! snapshot chunks; a turn whose executors keep dying finishes alone on
//! the quarantine executor.

#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

use crate::support;

use std::time::{Duration, Instant};

use everruns_agentd::remote::EXECUTOR_IDS;
use serde_json::json;
use support::{Fleet, answers, pulled, types};

/// An executor out of memory takes no turns and drains to restart; the
/// turn runs on an executor with room (memory design, "Executor").
#[tokio::test(flavor = "multi_thread")]
async fn an_executor_out_of_memory_takes_no_turns_and_drains() {
    let mut fleet = Fleet::start().await;
    // A 1 MiB limit: whatever this process holds is past 98% of it.
    let full = fleet.executor_limited(1, 8, 1 << 20);
    let deadline = Instant::now() + Duration::from_secs(10);
    while !full.wants_restart() {
        assert!(Instant::now() < deadline, "the full executor did not drain");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let session = fleet.create("worker").await;
    fleet.say(&session, "go").await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(pulled(&full), 0, "the full executor took a turn");
    let roomy = fleet.executor(2);
    fleet.turns(&session, 1).await;
    assert!(pulled(&roomy) >= 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn turns_run_on_executors_not_nodes() {
    let mut fleet = Fleet::start().await;
    let executor = fleet.executor(1);
    let session = fleet.create("worker").await;
    fleet.say(&session, "go").await;
    fleet.turns(&session, 1).await;
    // The wait and events requests can reach different replicas. Observe the
    // terminal event before asserting its contents, rather than assuming the
    // next follower has applied the head the wait already acknowledged.
    let deadline = Instant::now() + Duration::from_secs(10);
    let events = loop {
        let events = fleet.events(&session).await;
        if types(&events).contains(&"turn.completed") {
            break events;
        }
        assert!(
            Instant::now() < deadline,
            "terminal event did not become visible: {:?}",
            types(&events)
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    let kinds = types(&events);
    assert!(kinds.contains(&"tool.completed"), "{kinds:?}");
    assert!(kinds.contains(&"turn.completed"), "{kinds:?}");
    assert!(pulled(&executor) >= 1, "the executor pulled the turn");

    // A second turn of the same session goes back to the warm executor.
    fleet.say(&session, "again").await;
    fleet.turns(&session, 2).await;
    assert!(pulled(&executor) >= 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancel_reaches_a_turn_on_an_executor() {
    let mut fleet = Fleet::start().await;
    fleet.executor(1);
    let session = fleet.create("slow").await;
    let admitted = fleet.say(&session, "go").await;
    let holder = fleet.held(&session).await;
    assert!(holder >= EXECUTOR_IDS, "held by an executor, not a node");
    let message = admitted["id"].as_str().unwrap();
    fleet
        .post(
            &format!("/v1/sessions/{session}/messages/{message}/cancel"),
            json!({}),
        )
        .await;
    fleet.turns(&session, 1).await;
    let events = fleet.events(&session).await;
    let kinds = types(&events);
    assert!(kinds.contains(&"turn.cancelled"), "{kinds:?}");
    assert!(!kinds.contains(&"turn.completed"), "{kinds:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn current_turn_cancel_uses_the_shards_open_input() {
    let mut fleet = Fleet::start().await;
    fleet.executor(1);
    let session = fleet.create("cancel-slow").await;
    fleet.say(&session, "go").await;
    let holder = fleet.held(&session).await;
    assert!(holder >= EXECUTOR_IDS, "held by an executor, not a node");
    // A claimed epoch can precede TurnStarted. Cancel the active turn only
    // after the shard has recorded which input it is running.
    fleet
        .until("the turn starts", || async {
            types(&fleet.events(&session).await).contains(&"turn.started")
        })
        .await;
    let reply = fleet
        .post(
            &format!("/v1/sessions/{session}/cancel"),
            json!({ "command": uuid::Uuid::new_v4() }),
        )
        .await;
    assert_eq!(reply["status"], "cancelled", "{reply}");
    fleet.turns(&session, 1).await;
    let events = fleet.events(&session).await;
    let kinds = types(&events);
    assert!(kinds.contains(&"turn.cancelled"), "{kinds:?}");
    assert!(!kinds.contains(&"turn.completed"), "{kinds:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_killed_executors_turn_finishes_on_another() {
    let mut fleet = Fleet::start().await;
    fleet.executor(1);
    let session = fleet.create("slow").await;
    fleet.say(&session, "go").await;
    assert_eq!(fleet.held(&session).await, EXECUTOR_IDS + 1);
    let survivor = fleet.executor(2);
    fleet.kill_executor(1);
    fleet.turns(&session, 1).await;
    let events = fleet.events(&session).await;
    let kinds = types(&events);
    assert!(kinds.contains(&"turn.completed"), "{kinds:?}");
    assert!(pulled(&survivor) >= 1, "the survivor resumed the turn");
}

/// Prod 2026-12-07: one turn killed whichever executor ran it, and every
/// other turn there died with it. After its holders died twice it runs
/// its last try on the quarantine executor, alone, and never on another
/// ordinary one while that executor is there.
#[tokio::test(flavor = "multi_thread")]
async fn a_turn_whose_executors_keep_dying_finishes_alone_on_the_quarantine_executor() {
    let mut fleet = Fleet::start().await;
    let quarantine = fleet.executor_quarantine(9);
    fleet.executor(1);
    let session = fleet.create("slow").await;
    fleet.say(&session, "go").await;
    let first = fleet.held(&session).await;
    assert_eq!(first, EXECUTOR_IDS + 1, "ordinary turns skip quarantine");
    // Both ordinary executors start before the handover, so the second
    // holder dies as soon as it is seen: a resumed lease that reports
    // progress (two stored phase boundaries) rightly resets the count.
    let ordinary = [fleet.executor(2), fleet.executor(3)];
    fleet.kill_executor(1);
    let second = fleet.holder_other_than(&session, &[first]).await;
    fleet.kill_executor(second - EXECUTOR_IDS);
    assert!(
        [EXECUTOR_IDS + 2, EXECUTOR_IDS + 3].contains(&second),
        "{second}"
    );
    let spare = if second == EXECUTOR_IDS + 2 {
        &ordinary[1]
    } else {
        &ordinary[0]
    };
    let third = fleet.holder_other_than(&session, &[first, second]).await;
    assert_eq!(third, EXECUTOR_IDS + 9, "the last try runs alone");
    fleet.turns(&session, 1).await;
    let events = fleet.events(&session).await;
    let kinds = types(&events);
    assert!(kinds.contains(&"turn.completed"), "{kinds:?}");
    assert!(pulled(&quarantine) >= 1);
    assert_eq!(pulled(spare), 0, "no ordinary executor took it");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_survives_its_shards_leader_dying() {
    let mut fleet = Fleet::start().await;
    fleet.executor(1);
    let session = fleet.create_in("slow", 0).await;
    fleet.say(&session, "go").await;
    fleet.held(&session).await;
    let leader = fleet.leader(0).await;
    fleet.kill_node(0, leader);
    let next = fleet.leader(0).await;
    assert_ne!(next, leader);
    fleet.turns(&session, 1).await;
    let kinds_events = fleet.events(&session).await;
    let kinds = types(&kinds_events);
    assert!(kinds.contains(&"turn.completed"), "{kinds:?}");
}

/// The same, with Raft on each node's own listener and threads: killing
/// the leader's node stops its Raft too, and the shard elects another.
#[tokio::test(flavor = "multi_thread")]
async fn a_turn_survives_its_leader_dying_with_raft_on_its_own_threads() {
    let mut fleet = Fleet::start_isolated().await;
    fleet.executor(1);
    let session = fleet.create_in("slow", 0).await;
    fleet.say(&session, "go").await;
    fleet.held(&session).await;
    let leader = fleet.leader(0).await;
    fleet.kill_node(0, leader);
    let next = fleet.leader(0).await;
    assert_ne!(next, leader);
    fleet.turns(&session, 1).await;
    let kinds_events = fleet.events(&session).await;
    let kinds = types(&kinds_events);
    assert!(kinds.contains(&"turn.completed"), "{kinds:?}");
}

/// A leader that cannot commit (both followers gone) refuses new input
/// with 429 and a retry hint instead of holding every request to its
/// deadline, and takes input again once its followers are back.
#[tokio::test(flavor = "multi_thread")]
async fn a_shard_that_stops_committing_sheds_new_work_until_it_commits() {
    let mut fleet = Fleet::start().await;
    fleet.executor(1);
    let session = fleet.create_in("worker", 0).await;
    fleet.say(&session, "go").await;
    fleet.turns(&session, 1).await;
    let leader = fleet.leader(0).await;
    let followers: Vec<u64> = (1..=3).filter(|n| *n != leader).collect();
    for node in &followers {
        fleet.kill_node(0, *node);
    }
    let messages = format!("/v1/sessions/{session}/messages");
    let deadline = Instant::now() + Duration::from_secs(60);
    let (status, retry, body) = loop {
        let reply = fleet.post_once(&messages, json!({ "text": "more" })).await;
        if reply.0 == 429 || Instant::now() > deadline {
            break reply;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    };
    assert_eq!(status, 429, "{body}");
    assert_eq!(
        retry.as_deref(),
        Some("2"),
        "the refusal says when to retry"
    );
    let addr = fleet
        .addrs(0)
        .into_iter()
        .find(|(node, _)| *node == leader)
        .map(|(_, addr)| addr)
        .unwrap();
    let metrics = reqwest::get(format!("http://{addr}/metrics"))
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(
        metrics
            .lines()
            .any(|l| l.starts_with("agentd_shard_commit_stalled{") && l.ends_with(" 1")),
        "the leader reports the stall"
    );
    for node in followers {
        fleet.start_node(0, node);
    }
    fleet.leader(0).await;
    fleet.say(&session, "again").await;
    fleet.turns(&session, 2).await;
}

// Normal appends can hold one of the two bulk-admission slots. Retry only
// busy admission so callers still validate the body and token policies.
async fn snapshot_without_header_when_admitted(fleet: &Fleet, raft: &str) -> reqwest::Response {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            // A refusal can also arrive as a broken pipe: the node answers
            // 503 and closes while the 3 MB body is still going out (CI
            // flake 2026-12-15).
            match fleet
                .http
                .post(format!("http://{raft}/raft/snapshot"))
                .body(vec![0u8; 3 << 20])
                .send()
                .await
            {
                Ok(response) if response.status().as_u16() != 503 => break response,
                Ok(_) => {}
                Err(error) if error.is_request() => {}
                Err(error) => panic!("snapshot request: {error}"),
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("Raft snapshot admission stayed unavailable")
}

/// Raft's own listener takes bodies past axum's default 2 MB: snapshot
/// chunks are 16 MB, and a refused chunk left a follower that fell behind
/// unable to catch up for good (EKS run 43803384547).
#[tokio::test(flavor = "multi_thread")]
async fn raft_on_its_own_listener_takes_large_snapshot_chunks() {
    let fleet = Fleet::start_isolated().await;
    let (_, addr) = fleet.addrs(0).into_iter().next().unwrap();
    let raft = everruns_agentd::network::raft_addr(&addr, 1);
    let response = snapshot_without_header_when_admitted(&fleet, &raft).await;
    // Read in full and refused for its missing header, not for its size.
    assert_eq!(response.status().as_u16(), 400);
}

#[tokio::test(flavor = "multi_thread")]
async fn fleet_token_protects_shard_metrics_and_dedicated_raft_routes() {
    let fleet = Fleet::start_isolated_with_token("fleet-secret").await;
    let (_, addr) = fleet.addrs(0).into_iter().next().unwrap();
    let raft = everruns_agentd::network::raft_addr(&addr, 1);
    let anonymous = reqwest::Client::builder().no_proxy().build().unwrap();

    for url in [
        format!("http://{addr}/shard/stats"),
        format!("http://{addr}/metrics"),
    ] {
        let response = anonymous.get(url).send().await.unwrap();
        assert_eq!(response.status().as_u16(), 401);
    }
    assert_eq!(
        anonymous
            .post(format!("http://{raft}/raft/snapshot"))
            .send()
            .await
            .unwrap()
            .status()
            .as_u16(),
        401
    );
    // A freshly started node may answer 503 until its first catch-up check.
    // The health route remains public once it is ready.
    let health = format!("http://{addr}/health");
    let ready_by = Instant::now() + Duration::from_secs(10);
    loop {
        let status = anonymous.get(&health).send().await.unwrap().status();
        if status.as_u16() == 200 {
            break;
        }
        assert!(Instant::now() < ready_by, "health stayed at {status}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(
        fleet
            .http
            .get(format!("http://{addr}/shard/stats"))
            .send()
            .await
            .unwrap()
            .status()
            .as_u16(),
        200
    );
    let response = snapshot_without_header_when_admitted(&fleet, &raft).await;
    assert_eq!(
        response.status().as_u16(),
        400,
        "auth passed body validation"
    );
}

/// Only the leader's "not found" is final. A follower answers from its own
/// copy, and one that rejoined behind (EKS run 43803384547) said "not found"
/// for sessions created while it was down, failing their first message. A
/// follower that has not seen a session sends the caller to another member.
#[tokio::test(flavor = "multi_thread")]
async fn only_the_leader_says_a_session_is_missing() {
    let mut fleet = Fleet::start().await;
    fleet.executor(1);
    let leader = fleet.leader(0).await;
    let unknown = "session_01a1e29c3fd97657b9d3603032190000";
    for (node, addr) in fleet.addrs(0) {
        let response = fleet
            .http
            .get(format!("http://{addr}/shard/sessions/{unknown}"))
            .send()
            .await
            .unwrap();
        let expected = if node == leader { 200 } else { 421 };
        assert_eq!(response.status().as_u16(), expected, "node {node}");
    }
    let (status, _, body) = fleet
        .post_once(
            &format!("/v1/sessions/{unknown}/messages"),
            json!({ "text": "hi" }),
        )
        .await;
    assert_eq!(status, 404, "{body}");

    let follower = (1..=3).find(|n| *n != leader).unwrap();
    fleet.kill_node(0, follower);
    let session = fleet.create_in("worker", 0).await;
    fleet.start_node(0, follower);
    fleet.say(&session, "go").await;
    fleet.turns(&session, 1).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn live_deltas_from_an_executor_reach_sse() {
    let mut fleet = Fleet::start().await;
    fleet.executor(1);
    let session = fleet.create("chat").await;
    let url = format!("{}/v1/sessions/{session}/sse", fleet.base());
    let mut stream = fleet.http.get(&url).send().await.unwrap();
    fleet.say(&session, "tell me").await;
    let mut seen = String::new();
    let deadline = Instant::now() + Duration::from_secs(30);
    while !seen.contains("turn.completed") && Instant::now() < deadline {
        match tokio::time::timeout(Duration::from_secs(15), stream.chunk()).await {
            Ok(Ok(Some(chunk))) => seen.push_str(&String::from_utf8_lossy(&chunk)),
            _ => break,
        }
    }
    assert!(seen.contains("turn.completed"), "{seen}");
    assert!(
        seen.contains("event: output.message.delta"),
        "a live delta streamed: {seen}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_workspace_survives_executors_and_a_move() {
    let mut fleet = Fleet::start().await;
    fleet.executor(1);
    let session = fleet.create_in("files", 0).await;
    fleet.say(&session, "write /notes/plan.md step one").await;
    fleet.turns(&session, 1).await;
    // Larger than an inline entry: its content goes to the object store.
    let big = "lorem ipsum ".repeat(2_000);
    fleet
        .say(&session, &format!("write /notes/big.md {big}tail-marker"))
        .await;
    fleet.turns(&session, 2).await;

    // Another executor, in another shard.
    fleet.kill_executor(1);
    fleet.executor(2);
    let moved = fleet
        .post(
            &format!("/v1/sessions/{session}/move"),
            json!({ "shard": 1 }),
        )
        .await;
    assert_eq!(moved["to"], 1, "{moved}");

    fleet.say(&session, "read /notes/plan.md").await;
    fleet.turns(&session, 3).await;
    fleet.say(&session, "read /notes/big.md").await;
    fleet.turns(&session, 4).await;
    let events = fleet.events(&session).await;
    let answers = answers(&events);
    assert_eq!(answers.len(), 4, "{answers:?}");
    assert!(answers[2].contains("step one"), "{}", answers[2]);
    assert!(
        answers[3].contains("tail-marker"),
        "the big file came back whole"
    );
    assert!(answers.iter().all(|a| !a.contains("error")), "{answers:?}");
}

/// The balancer moves a session that last ran here: the next turn runs
/// here again at once. Log positions are per shard, so what this executor
/// waited for in the old shard means nothing in the new one (a load run
/// found turns waiting for shard 0's position in shard 1's log).
#[tokio::test(flavor = "multi_thread")]
async fn an_executor_runs_a_session_again_after_it_moved_shards() {
    let mut fleet = Fleet::start().await;
    fleet.executor(1);
    // Put shard 0's log well ahead of shard 1's.
    for _ in 0..10 {
        let other = fleet.create_in("chat", 0).await;
        fleet.say(&other, "hello").await;
        fleet.turns(&other, 1).await;
    }
    let session = fleet.create_in("chat", 0).await;
    fleet.say(&session, "hello").await;
    fleet.turns(&session, 1).await;
    let ahead = fleet.stats(0).await["applied"].as_u64().unwrap();

    let moved = fleet
        .post(
            &format!("/v1/sessions/{session}/move"),
            json!({ "shard": 1 }),
        )
        .await;
    assert_eq!(moved["to"], 1, "{moved}");
    let behind = fleet.stats(1).await["applied"].as_u64().unwrap();
    assert!(
        ahead > behind + 30,
        "shard 0 at {ahead}, shard 1 at {behind}"
    );
    let started = Instant::now();
    fleet.say(&session, "again").await;
    fleet.turns(&session, 2).await;
    assert!(
        started.elapsed() < Duration::from_secs(8),
        "the turn after the move took {:?}",
        started.elapsed()
    );
    fleet.check();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_tool_waits_for_approval_and_runs_once_approved() {
    approved("approve", "guarded").await;
}

/// The `tool_approval` capability an agent names (the console's "ask before
/// acting") gates a state-changing tool the same way.
#[tokio::test(flavor = "multi_thread")]
async fn the_approval_capability_gates_a_tool_until_approved() {
    approved("gate", "note").await;
}

/// `agent`'s turn parks on `tool` until a person allows it, then runs it
/// and answers.
async fn approved(agent: &str, tool: &str) {
    let mut fleet = Fleet::start().await;
    fleet.executor(1);
    let session = fleet.create(agent).await;
    fleet.say(&session, "change it").await;
    // The turn parks on the request: no answer until a person decides.
    let deadline = Instant::now() + Duration::from_secs(30);
    let request = loop {
        let events = fleet.events(&session).await;
        if let Some(asked) = events.iter().find(|e| e["type"] == "tool.call_requested") {
            break asked["data"]["tool_calls"][0]["id"]
                .as_str()
                .unwrap()
                .to_owned();
        }
        assert!(
            Instant::now() < deadline,
            "no approval request: {:?}",
            types(&events)
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    let answered = fleet
        .post(
            &format!("/v1/sessions/{session}/tool-approvals"),
            json!({ "decisions": [{ "tool_call_id": request, "decision": "allow" }] }),
        )
        .await;
    assert_eq!(
        answered["resolved"].as_array().map(Vec::len),
        Some(1),
        "{answered}"
    );
    fleet.turns(&session, 1).await;
    let events = fleet.events(&session).await;
    let ran = events.iter().any(|e| {
        e["type"] == "tool.completed"
            && e["data"]["tool_name"] == tool
            && e["data"]["status"] == "success"
    });
    assert!(ran, "{tool} ran once approved: {:?}", types(&events));
    assert_eq!(answers(&events), vec!["Changed, as approved.".to_string()]);
}

/// A shard whose node is past its memory limit refuses new input and new
/// sessions with 429 and a retry hint, lets the turn it already started
/// finish, gets no new sessions from the gateway, and takes work again once
/// memory frees.
#[tokio::test(flavor = "multi_thread")]
async fn a_shard_short_of_memory_sheds_new_work_and_finishes_admitted_turns() {
    let mut fleet = Fleet::start().await;
    fleet.executor(1);
    let session = fleet.create_in("slow", 1).await;
    fleet.say(&session, "go").await;
    // At Emergency a shard starts no turns, so this one starts first.
    fleet
        .until("the turn starts", || async {
            types(&fleet.events(&session).await).contains(&"turn.started")
        })
        .await;
    // Shard 1's only node now measures itself against 1 MiB: past every
    // level, so at Emergency. A restart is due but a test fleet only
    // counts it (`pressure::enable_restart`).
    fleet.restart_with_memory_limit(1, 1, 1 << 20);
    fleet.leader(1).await;
    let say = |text: &str| json!({ "text": text });
    let messages = format!("/v1/sessions/{session}/messages");
    let deadline = Instant::now() + Duration::from_secs(30);
    let (status, retry, body) = loop {
        let reply = fleet.post_once(&messages, say("more")).await;
        if reply.0 == 429 || Instant::now() > deadline {
            break reply;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    };
    assert_eq!(status, 429, "{body}");
    assert_eq!(
        retry.as_deref(),
        Some("2"),
        "the refusal says when to retry"
    );
    // The turn admitted before still finishes, and nothing else ran.
    fleet.turns(&session, 1).await;
    // New sessions: the gateway places them elsewhere, and one asked for
    // in shard 1 is refused.
    let definition = everruns_agentd_testkit::definition("worker").unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let created = fleet
            .post("/v1/sessions", json!({ "agent": definition }))
            .await;
        if created["shard"] == 0 {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "still placed in shard 1: {created}"
        );
    }
    let (status, _, body) = fleet
        .post_once("/v1/sessions", json!({ "agent": definition, "shard": 1 }))
        .await;
    assert_eq!(status, 429, "{body}");
    let metrics = reqwest::get(format!("http://{}/metrics", fleet.addrs(1)[0].1))
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    let level = metrics
        .lines()
        .find(|l| l.starts_with("agentd_shard_overload_level{"))
        .unwrap_or_default();
    assert!(level.ends_with(" 3"), "emergency: {level}");
    let restarts = metrics
        .lines()
        .find(|l| l.starts_with("agentd_memory_actions_total{") && l.contains("restart"))
        .unwrap_or_default();
    assert!(
        restarts.ends_with(" 1"),
        "a restart was due once: {restarts}"
    );
    // Memory frees: the shard takes work again.
    fleet.restart_with_memory_limit(1, 1, 1 << 40);
    fleet.leader(1).await;
    fleet.say(&session, "again").await;
    fleet.turns(&session, 2).await;
}

/// A turn the shard started before it ran short of memory still finishes
/// when its executor dies mid-turn: resuming it is not new work, and only
/// finishing it frees what it holds (R9 soak, 2026-11-26: after node kills,
/// 2,700 turns stayed "running" under pressure for 50 minutes).
#[tokio::test(flavor = "multi_thread")]
async fn a_shard_short_of_memory_resumes_a_started_turn_whose_executor_died() {
    let mut fleet = Fleet::start().await;
    fleet.executor(1);
    let session = fleet.create_in("slow", 1).await;
    fleet.say(&session, "go").await;
    fleet
        .until("the turn starts", || async {
            types(&fleet.events(&session).await).contains(&"turn.started")
        })
        .await;
    fleet.kill_executor(1);
    // Past every level: at Emergency the shard starts no new turns.
    fleet.restart_with_memory_limit(1, 1, 1 << 20);
    fleet.leader(1).await;
    fleet.executor(2);
    fleet.turns(&session, 1).await;
}

/// A shard short of memory starts no turns past its `pressure_turns` floor,
/// even for input it admitted before: an executor pool would otherwise pile
/// into it (EKS run 44355318472). The input waits and runs once memory frees.
#[tokio::test(flavor = "multi_thread")]
async fn a_shard_short_of_memory_starts_no_queued_turns_past_its_floor() {
    let mut fleet = Fleet::start().await;
    // No executor yet: the admitted input waits in shard 1.
    let session = fleet.create_in("worker", 1).await;
    fleet.say(&session, "go").await;
    fleet.restart_with(1, 1, |cfg| {
        cfg.memory_limit = 1 << 20;
        cfg.pressure_turns = 0;
    });
    fleet.leader(1).await;
    fleet.executor(1);
    tokio::time::sleep(Duration::from_secs(3)).await;
    let events = fleet.events(&session).await;
    assert!(
        !events.iter().any(|e| e["type"] == "turn.started"),
        "no turn starts while the shard is short of memory: {:?}",
        types(&events)
    );
    fleet.restart_with(1, 1, |cfg| cfg.memory_limit = 1 << 40);
    fleet.leader(1).await;
    fleet.turns(&session, 1).await;
}

/// `?wait=true` answers once the message's turn ends, with the turn's reply,
/// as the control plane's wait does; a budget shorter than the turn answers
/// 202 with the turn still running.
#[tokio::test(flavor = "multi_thread")]
async fn a_send_that_waits_answers_with_its_turns_reply() {
    let mut fleet = Fleet::start().await;
    fleet.executor(1);
    let session = fleet.create("echo").await;
    let (status, _, waited) = fleet
        .post_once(
            &format!("/v1/sessions/{session}/messages?wait=true"),
            json!({ "text": "ping" }),
        )
        .await;
    assert_eq!(status, 200, "{waited}");
    assert_eq!(waited["status"], "completed", "{waited}");
    assert_eq!(waited["message"]["role"], "user", "{waited}");
    assert!(
        waited["message"]["sequence"].as_i64().unwrap() > 0,
        "the sent message as it was recorded: {waited}"
    );
    let replies = waited["messages"].as_array().unwrap();
    assert!(
        !replies.is_empty() && replies.iter().all(|m| m["role"] == "agent"),
        "{waited}"
    );

    let slow = fleet.create("slow").await;
    let (status, _, waited) = fleet
        .post_once(
            &format!("/v1/sessions/{slow}/messages?wait=true&timeout_ms=200"),
            json!({ "text": "go" }),
        )
        .await;
    assert_eq!(status, 202, "{waited}");
    assert_eq!(waited["status"], "timeout", "{waited}");
    assert!(waited.get("error").is_none(), "{waited}");
}

/// `agentd_memory_actions_total{action="restart"}` on each of `shard`'s nodes.
async fn restarts(fleet: &Fleet, shard: u32) -> Vec<u64> {
    let mut out = vec![];
    for (_, addr) in fleet.addrs(shard) {
        let text = fleet
            .http
            .get(format!("http://{addr}/metrics"))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        let n = text
            .lines()
            .find(|l| {
                l.starts_with("agentd_memory_actions_total") && l.contains("action=\"restart\"")
            })
            .and_then(|l| l.rsplit(' ').next())
            .and_then(|v| v.parse::<f64>().ok())
            .unwrap_or(0.0);
        out.push(n as u64);
    }
    out
}

#[tokio::test(flavor = "multi_thread")]
async fn replicas_out_of_memory_together_restart_one_at_a_time() {
    // Every node of shard 0 measures itself against 1 MiB, all at once: each
    // is past 98% and sees every peer answering. One restarts (a test fleet
    // only counts it); the others wait for it, so the shard keeps a quorum.
    let mut fleet = Fleet::start().await;
    for node in 1..=3 {
        fleet.restart_with_memory_limit(0, node, 1 << 20);
    }
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut seen = vec![];
    while Instant::now() < deadline {
        seen = restarts(&fleet, 0).await;
        assert!(
            seen.iter().sum::<u64>() <= 1,
            "more than one replica restarted: {seen:?}"
        );
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    assert_eq!(
        seen.iter().sum::<u64>(),
        1,
        "one replica restarts: {seen:?}"
    );
    fleet.check();
}
