//! A session's managed sandbox on the data plane ("session files and
//! disposable machines", 2026-12-07): the session's files are pushed one
//! way into the sandbox before a call; nothing the sandbox writes comes
//! back unless the agent keeps it (`keep_file`). A lost sandbox is replaced
//! with the session's files and the agent is told the rest is gone;
//! another executor or a killed one never deletes what the sandbox made.
//! One sandbox per session throughout.

#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

use crate::support;

use std::time::{Duration, Instant};

use everruns_agentd_testkit::local_sandbox;
use serde_json::{Value, json};
use support::{Fleet, answers};

/// The workspace file at `path`, through the console's file API.
async fn file(fleet: &Fleet, session: &str, path: &str) -> Option<String> {
    let response = reqwest::Client::builder()
        .no_proxy()
        .build()
        .unwrap()
        .get(format!("{}/v1/sessions/{session}/fs{path}", fleet.base()))
        .send()
        .await
        .unwrap();
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return None;
    }
    let body: Value = response.json().await.unwrap();
    let file = if body["content"].is_null() {
        &body["data"]
    } else {
        &body
    };
    Some(file["content"].as_str().unwrap_or_default().to_owned())
}

/// Say `text` and wait for the answer to turn `turn`.
async fn ask(fleet: &Fleet, session: &str, turn: u64, text: &str) -> String {
    fleet.say(session, text).await;
    fleet.turns(session, turn).await;
    let events = fleet.events(session).await;
    answers(&events).pop().unwrap_or_default()
}

fn the_sandbox(session: &str) -> String {
    let sandboxes = local_sandbox::sandboxes_of(session);
    assert_eq!(
        sandboxes.len(),
        1,
        "one sandbox for {session}: {sandboxes:?}"
    );
    sandboxes[0].clone()
}

#[tokio::test(flavor = "multi_thread")]
async fn session_files_go_in_and_only_kept_files_come_out() {
    let mut fleet = Fleet::start().await;
    fleet.executor(1);
    let session = fleet.create("sandbox").await;

    // What the sandbox's own tools write stays in the sandbox.
    let answer = ask(&fleet, &session, 1, "write /notes/a.md hello").await;
    assert!(!answer.contains("rror"), "{answer}");
    assert_eq!(file(&fleet, &session, "/notes/a.md").await, None);
    let sandbox = the_sandbox(&session);

    // Until the agent keeps it: then it is a session file.
    let answer = ask(
        &fleet,
        &session,
        2,
        r#"call keep_file {"path":"/workspace/notes/a.md"}"#,
    )
    .await;
    assert!(answer.contains("kept_as"), "{answer}");
    assert_eq!(
        file(&fleet, &session, "/notes/a.md").await.as_deref(),
        Some("hello")
    );

    // What a command makes stays in the sandbox too, and removing a kept
    // file in the sandbox does not remove the session file.
    ask(
        &fleet,
        &session,
        3,
        "sh echo built > /workspace/out.txt && rm /workspace/notes/a.md",
    )
    .await;
    assert_eq!(file(&fleet, &session, "/out.txt").await, None);
    assert_eq!(
        file(&fleet, &session, "/notes/a.md").await.as_deref(),
        Some("hello")
    );

    // A person's upload reaches the sandbox before its next call.
    fleet
        .post(
            &format!("/v1/sessions/{session}/fs/in.txt"),
            json!({ "content": "from a person" }),
        )
        .await;
    let answer = ask(&fleet, &session, 4, "sh cat /workspace/in.txt").await;
    assert!(answer.contains("from a person"), "{answer}");

    // A lost sandbox is replaced: the session's files come back, what was
    // never kept is gone, and the agent's next command says so.
    local_sandbox::lose(&sandbox);
    let answer = ask(&fleet, &session, 5, "sh ls -R /workspace").await;
    assert!(
        answer.contains("in.txt") && answer.contains("a.md"),
        "session files are back: {answer}"
    );
    assert!(!answer.contains("out.txt"), "never kept: {answer}");
    assert!(answer.contains("sandbox was replaced"), "{answer}");
    let replaced = the_sandbox(&session);
    assert_ne!(replaced, sandbox);
    // Told once.
    let answer = ask(&fleet, &session, 6, "sh true").await;
    assert!(!answer.contains("sandbox was replaced"), "{answer}");

    // Another executor does not know what this process pushed: it sends
    // what changed and deletes nothing the sandbox made.
    fleet.kill_executor(1);
    fleet.executor(2);
    std::fs::write(
        local_sandbox::workspace(&replaced).join("made.txt"),
        "made in the sandbox",
    )
    .unwrap();
    fleet
        .post(
            &format!("/v1/sessions/{session}/fs/later.txt"),
            json!({ "content": "uploaded later" }),
        )
        .await;
    let answer = ask(&fleet, &session, 7, "sh ls /workspace").await;
    assert!(
        answer.contains("made.txt") && answer.contains("later.txt") && answer.contains("in.txt"),
        "{answer}"
    );
    assert_eq!(the_sandbox(&session), replaced);
    fleet.check();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sandbox_a_dead_executor_created_is_removed_before_the_next() {
    let mut fleet = Fleet::start().await;
    fleet.executor(1);
    let session = fleet.create("sandbox").await;
    // A sandbox labeled with the session that the session never recorded:
    // its executor died between the provider's create and the record.
    let orphan = local_sandbox::orphan(&session);

    ask(&fleet, &session, 1, "sh echo one > /workspace/one.txt").await;
    let sandbox = the_sandbox(&session);
    assert_ne!(sandbox, orphan, "the orphan is gone");
    assert_eq!(file(&fleet, &session, "/one.txt").await, None, "not kept");
}

/// Engine does not run a cut-off call again (`bash` is at most once): the
/// turn reports its outcome unknown. The session keeps its one sandbox and
/// what the cut-off command made in it; nothing reached the session's
/// files.
#[tokio::test(flavor = "multi_thread")]
async fn a_call_cut_off_with_its_executor_leaves_one_sandbox_and_the_workspace() {
    let mut fleet = Fleet::start().await;
    fleet.executor(1);
    let session = fleet.create("sandbox").await;
    ask(&fleet, &session, 1, "sh echo ready > /workspace/ready.txt").await;
    let sandbox = the_sandbox(&session);

    fleet
        .say(
            &session,
            "sh echo started > /workspace/started.txt && sleep 10 && echo slow > /workspace/slow.txt",
        )
        .await;
    // Kill the executor while the command runs. The sleep leaves room for a
    // slow runner to notice `started.txt` and kill before the call finishes.
    let started = local_sandbox::workspace(&sandbox).join("started.txt");
    let deadline = Instant::now() + Duration::from_secs(20);
    while !started.exists() {
        assert!(Instant::now() < deadline, "the command never started");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    fleet.kill_executor(1);
    fleet.executor(2);
    fleet.turns(&session, 2).await;
    let events = fleet.events(&session).await;
    let cut_off = answers(&events).pop().unwrap_or_default();
    assert!(cut_off.contains("cut off"), "{cut_off}");
    assert_eq!(the_sandbox(&session), sandbox, "no second sandbox");
    assert_eq!(file(&fleet, &session, "/started.txt").await, None);

    let answer = ask(&fleet, &session, 3, "sh ls /workspace").await;
    assert!(answer.contains("ready.txt"), "{answer}");
    assert!(
        answer.contains("started.txt"),
        "the sandbox keeps what the command made: {answer}"
    );
    assert_eq!(the_sandbox(&session), sandbox, "no second sandbox");
    assert_eq!(file(&fleet, &session, "/ready.txt").await, None);
}

/// A session with the local provider taking `latency_ms` per call and
/// `create_ms` more to create.
async fn create_with(fleet: &Fleet, latency_ms: u64, create_ms: u64) -> String {
    let mut definition = everruns_agentd_testkit::definition("sandbox").unwrap();
    definition["capabilities"] = json!([local_sandbox::capability(latency_ms, create_ms)]);
    let created = fleet
        .post("/v1/sessions", json!({ "agent": definition }))
        .await;
    created["id"].as_str().unwrap().to_owned()
}

/// The duration of the last `tool.completed`, in ms.
async fn last_tool_ms(fleet: &Fleet, session: &str) -> u64 {
    let events = fleet.events(session).await;
    events
        .iter()
        .rev()
        .find(|e| e["type"] == "tool.completed")
        .and_then(|e| e["data"]["duration_ms"].as_u64())
        .unwrap()
}

/// Step 11.3's gate (design.md): a sandbox starts within 10% of v1, and
/// pushing an unchanged workspace takes under 50 ms. Printed for the step's
/// record (`-- --nocapture`).
///
/// Start: the provider takes 1.5 s to create and 50 ms per call, about
/// Daytona's warm numbers. A v1 start calls create, then exec; on the data
/// plane the first call also looks for an orphan before the create: one
/// round trip more. Nothing is read back after the command.
#[tokio::test(flavor = "multi_thread")]
async fn sandbox_start_and_unchanged_push_costs() {
    let mut fleet = Fleet::start().await;
    let executor = fleet.executor(1);
    const CREATE_MS: u64 = 1_500;
    const CALL_MS: u64 = 50;
    let mut starts = Vec::new();
    for _ in 0..5 {
        let session = create_with(&fleet, CALL_MS, CREATE_MS).await;
        fleet.say(&session, "sh true").await;
        fleet.turns(&session, 1).await;
        starts.push(last_tool_ms(&fleet, &session).await);
        let calls = local_sandbox::calls_of(&session);
        assert_eq!(
            calls,
            [("create", 1), ("exec", 1), ("list_owned", 1)]
                .into_iter()
                .map(|(k, n)| (k.to_owned(), n))
                .collect(),
            "a first call: an orphan check, the create, the command"
        );
    }
    starts.sort_unstable();
    let start = starts[starts.len() / 2];
    // v1's provider time for the same call: create, then exec.
    let v1 = CREATE_MS + 2 * CALL_MS;
    let v2 = v1 + CALL_MS;
    println!(
        "start: median {start} ms; provider time v1 {v1} ms, v2 {v2} ms (+{:.1}%)",
        (v2 - v1) as f64 * 100.0 / v1 as f64
    );
    assert!(v2 * 100 <= v1 * 110);
    assert!(
        start < v2 + 500,
        "{start} ms against {v2} ms of provider time"
    );

    // Unchanged push: a warm session with 200 session files, and commands
    // that make 1000 files in the sandbox, none of which is read back.
    let session = create_with(&fleet, 0, 0).await;
    for i in 0..200 {
        fleet
            .post(
                &format!("/v1/sessions/{session}/fs/src/f{i}.txt"),
                json!({ "content": format!("{i}\n") }),
            )
            .await;
    }
    let answer = ask(
        &fleet,
        &session,
        1,
        "sh cat /workspace/src/f199.txt && mkdir -p /workspace/gen && for i in $(seq 1000); do echo $i > /workspace/gen/g$i.txt; done",
    )
    .await;
    assert!(answer.contains("199"), "{answer}");
    let push = |e: &everruns_agentd::executor::Executor| {
        e.sandboxes
            .sync
            .total(&[("direction", "push"), ("kind", "skip")])
    };
    let before = push(&executor);
    let calls_before = local_sandbox::calls_of(&session);
    for turn in 2..=11 {
        ask(&fleet, &session, turn, "sh true").await;
    }
    let (pushes, push_s) = push(&executor);
    let push_ms = (push_s - before.1) * 1000.0 / (pushes - before.0) as f64;
    println!(
        "unchanged 200-file workspace: push {push_ms:.2} ms ({} calls)",
        pushes - before.0,
    );
    assert_eq!(pushes - before.0, 10, "every push before a call is a skip");
    let calls = local_sandbox::calls_of(&session);
    assert_eq!(
        calls.get("read_file"),
        calls_before.get("read_file"),
        "nothing is read back"
    );
    assert_eq!(
        calls.get("write_file"),
        calls_before.get("write_file"),
        "nothing is written"
    );
    assert_eq!(
        calls.get("exec").copied().unwrap_or(0) - calls_before.get("exec").copied().unwrap_or(0),
        10,
        "one exec per command, no scans"
    );
    assert!(push_ms < 50.0);
    assert!(
        file(&fleet, &session, "/gen/g1.txt").await.is_none(),
        "sandbox files stay in the sandbox"
    );
}
