//! A host's own turn loop on session hosting: the same log as the built-in
//! loop writes, input and parking, limits, and restarts at every point.
use super::*;
use everruns::SessionEvent;
use everruns::hosting::spi::error::{AgentLoopError, Result};
use everruns::hosting::spi::turn_loop::{
    HostExtensions, LoopEnd, LoopOutput, LoopStep, LoopTurn, ToolCall, TurnLoop,
};
use everruns_contracts::driver_registry::Message;
use serde_json::{Value, json};
use std::sync::Mutex;
use tokio::sync::Notify;

fn call(id: &str, name: &str) -> ToolCall {
    ToolCall {
        id: id.into(),
        name: name.into(),
        arguments: json!({}),
    }
}

/// Where a run of the loop stops for good, so the test can kill its process.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Hang {
    Never,
    /// The output is saved and not handed over.
    BeforeHandOver,
    /// The tools ran and the loop has not saved anything since.
    AfterTools,
}

/// "Calls a model" by reading the next output of a script. Everything it
/// needs after a restart is in its saved state.
struct Scripted {
    script: Vec<LoopOutput>,
    hang: Mutex<Hang>,
    hung: Notify,
    /// The message texts each step's context held.
    contexts: Mutex<Vec<Vec<String>>>,
    /// The results each `call_tools` returned.
    results: Mutex<Vec<Vec<Value>>>,
    model_calls: AtomicUsize,
}

impl Scripted {
    fn new(script: Vec<LoopOutput>) -> Arc<Self> {
        Arc::new(Self {
            script,
            hang: Mutex::new(Hang::Never),
            hung: Notify::new(),
            contexts: Mutex::default(),
            results: Mutex::default(),
            model_calls: AtomicUsize::new(0),
        })
    }

    async fn maybe_hang(&self, here: Hang) {
        if *self.hang.lock().unwrap() == here {
            self.hung.notify_one();
            std::future::pending::<()>().await;
        }
    }
}

#[async_trait::async_trait]
impl TurnLoop for Scripted {
    async fn run(&self, turn: &mut LoopTurn<'_>) -> Result<LoopEnd> {
        let mut next: usize = turn.load_state("next").await?.unwrap_or(0);
        let mut pending: Option<LoopOutput> = turn.load_turn_state("pending").await?;
        loop {
            if let Some(output) = pending.take() {
                self.maybe_hang(Hang::BeforeHandOver).await;
                if output.tool_calls.is_empty() {
                    if let LoopStep::Ended(end) = turn.finish(output).await? {
                        return Ok(end);
                    }
                } else {
                    match turn.call_tools(output).await? {
                        LoopStep::Ended(end) => return Ok(end),
                        LoopStep::Go(results) => self.results.lock().unwrap().push(
                            results
                                .iter()
                                .map(|message| {
                                    let result = message.tool_result_content().unwrap();
                                    json!([result.tool_call_id, result.result, result.error])
                                })
                                .collect(),
                        ),
                    }
                    self.maybe_hang(Hang::AfterTools).await;
                }
            }
            let step = match turn.begin_step().await? {
                LoopStep::Go(step) => step,
                LoopStep::Ended(end) => return Ok(end),
            };
            self.contexts.lock().unwrap().push(
                step.context
                    .messages
                    .iter()
                    .map(|message| message.content_to_llm_string())
                    .collect(),
            );
            self.model_calls.fetch_add(1, Ordering::SeqCst);
            let Some(output) = self.script.get(next).cloned() else {
                return turn.fail("the script is over").await;
            };
            next += 1;
            turn.save_state("next", &next).await?;
            turn.save_turn_state("pending", &output).await?;
            pending = Some(output);
        }
    }
}

fn hosted<H: SessionHosting>(profile: H, turn_loop: Arc<dyn TurnLoop>) -> Rebind<H> {
    let mut extensions = HostExtensions::default();
    extensions.hooks.turn_loop = Some(turn_loop);
    Rebind(profile, Arc::default(), extensions)
}

/// An agent with a server tool that counts its runs and a client tool. The
/// model must never be called by the custom loop.
fn tool_agent(model: Model, runs: Arc<AtomicUsize>, max_iterations: usize) -> Agent {
    Agent::builder()
        .instructions("Use the tools.")
        .model(model)
        .max_iterations(max_iterations)
        .tool(everruns::FunctionTool::new(
            "count",
            "Count one run.",
            json!({"type": "object"}),
            move |_: Value| {
                let runs = runs.clone();
                async move {
                    let run = runs.fetch_add(1, Ordering::SeqCst) + 1;
                    Ok::<_, String>(json!({ "run": run }))
                }
            },
        ))
        .client_tool("confirm", "Ask the person.", json!({"type": "object"}))
        .build()
        .unwrap()
}

fn unused_model() -> (Model, Arc<Mutex<Vec<Vec<Message>>>>) {
    let calls = Arc::new(Mutex::new(Vec::new()));
    (
        Model::simulated_with_config(
            everruns::LlmSimConfig::fixed("the built-in loop ran")
                .with_message_capture(calls.clone()),
        ),
        calls,
    )
}

fn kinds(events: &[SessionEvent]) -> Vec<&str> {
    events
        .iter()
        .map(|event| event.event_type())
        // Written by the built-in model call, which a loop replaces.
        .filter(|kind| {
            !matches!(
                *kind,
                "llm.generation" | "output.message.started" | "output.message.delta"
            )
        })
        .collect()
}

fn count(events: &[SessionEvent], kind: &str) -> usize {
    events
        .iter()
        .filter(|event| event.event_type() == kind)
        .count()
}

/// The payload of the turn's `turn.completed`.
fn completed(events: &[SessionEvent]) -> Value {
    events
        .iter()
        .find(|event| event.event_type() == "turn.completed")
        .expect("the turn completed")
        .canonical_json()["data"]
        .clone()
}

#[tokio::test]
async fn a_custom_loop_writes_the_log_the_built_in_loop_writes() {
    let runs = Arc::new(AtomicUsize::new(0));
    let (model, model_calls) = unused_model();
    let turn_loop = Scripted::new(vec![
        LoopOutput::with_tools("Counting.", vec![call("a", "count"), call("b", "count")]),
        LoopOutput::answer("Counted."),
    ]);
    let custom = engine(
        hosted(MemoryHosting::default(), turn_loop.clone()),
        tool_agent(model, runs.clone(), 8),
    );
    let session = custom
        .create_registered(SessionId::new(), &build())
        .await
        .unwrap();
    let turn = session.send("count twice").await.unwrap().wait().await;
    let turn = turn.unwrap();
    assert!(turn.success, "{turn:?}");
    assert_eq!(turn.response, "Counted.");
    assert_eq!(runs.load(Ordering::SeqCst), 2);
    assert!(model_calls.lock().unwrap().is_empty());
    let results = turn_loop.results.lock().unwrap().clone();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0][0][0], "a", "results follow the calls");
    assert_eq!(results[0][1][0], "b");
    assert!(
        turn_loop.contexts.lock().unwrap()[1]
            .iter()
            .any(|text| text.contains("\"run\"")),
        "the next step's context holds the results"
    );
    let custom_events = session.events_after(0).await.unwrap();

    let built_in = engine(
        MemoryHosting::default(),
        tool_agent(
            Model::simulated_with_config(
                everruns::LlmSimConfig::sequence(vec!["Counting.".into(), "Counted.".into()])
                    .with_tool_call_sequence(vec![
                        vec![call("a", "count"), call("b", "count")],
                        vec![],
                    ]),
            ),
            Arc::default(),
            8,
        ),
    );
    let session = built_in
        .create_registered(SessionId::new(), &build())
        .await
        .unwrap();
    session
        .send("count twice")
        .await
        .unwrap()
        .wait()
        .await
        .unwrap();
    let built_in_events = session.events_after(0).await.unwrap();
    assert_eq!(kinds(&custom_events), kinds(&built_in_events));

    let (ours, theirs) = (completed(&custom_events), completed(&built_in_events));
    for field in [
        "iterations",
        "llm_call_count",
        "tool_call_count",
        "final_answer_preview",
        "termination_reason",
    ] {
        assert_eq!(ours[field], theirs[field], "{field}");
        assert!(!ours[field].is_null(), "{field}");
    }
}

#[tokio::test]
async fn state_carries_over_to_the_next_turn() {
    let (model, _) = unused_model();
    let turn_loop = Scripted::new(vec![LoopOutput::answer("one"), LoopOutput::answer("two")]);
    let engine = engine(
        hosted(MemoryHosting::default(), turn_loop),
        tool_agent(model, Arc::default(), 8),
    );
    let session = engine
        .create_registered(SessionId::new(), &build())
        .await
        .unwrap();
    for expected in ["one", "two"] {
        let turn = session.send("next").await.unwrap().wait().await.unwrap();
        assert_eq!(turn.response, expected);
    }
}

/// Kill the process at `hang`, take the session over, and expect the turn to
/// finish as if nothing happened: one answer, no tool run twice.
async fn survives_a_restart(profile: impl SessionHosting + Clone, hang: Hang) {
    let runs = Arc::new(AtomicUsize::new(0));
    let (model, _) = unused_model();
    let turn_loop = Scripted::new(vec![
        LoopOutput::with_tools("", vec![call("a", "count")]),
        LoopOutput::answer("Counted."),
    ]);
    *turn_loop.hang.lock().unwrap() = hang;
    let make = || {
        engine(
            hosted(External(profile.clone()), turn_loop.clone()),
            tool_agent(model.clone(), runs.clone(), 8),
        )
    };
    let first = make();
    let id = SessionId::new();
    let session = first.create_registered(id, &build()).await.unwrap();
    let message = MessageId::new();
    session.send_with_id(message, "count").await.unwrap();
    let executor = tokio::spawn(async move { first.activate(id).await });
    turn_loop.hung.notified().await;
    executor.abort();
    let _ = executor.await;
    drop(session);
    *turn_loop.hang.lock().unwrap() = Hang::Never;
    tokio::time::advance(std::time::Duration::from_secs(11)).await;
    let replacement = make();
    replacement.activate(id).await.unwrap();
    let session = replacement.resume(id).await.unwrap();
    let turn = session.admission(message).await.unwrap().unwrap();
    let turn = turn.wait().await.unwrap();
    assert!(turn.success, "{hang:?}: {turn:?}");
    assert_eq!(turn.response, "Counted.", "{hang:?}");
    assert_eq!(
        runs.load(Ordering::SeqCst),
        1,
        "{hang:?}: no tool ran twice"
    );
    assert_eq!(
        turn_loop.model_calls.load(Ordering::SeqCst),
        2,
        "{hang:?}: no model call was repeated"
    );
    let events = session.events_after(0).await.unwrap();
    for (kind, expected) in [
        ("turn.started", 1),
        ("output.message.completed", 2),
        ("tool.completed", 1),
        ("turn.completed", 1),
    ] {
        assert_eq!(count(&events, kind), expected, "{hang:?}: {kind}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_restart_before_an_output_is_handed_over_loses_nothing() {
    survives_a_restart(MemoryHosting::default(), Hang::BeforeHandOver).await;
}

#[tokio::test(start_paused = true)]
async fn a_restart_after_the_tools_ran_returns_their_recorded_results() {
    survives_a_restart(MemoryHosting::default(), Hang::AfterTools).await;
}

#[tokio::test]
async fn a_client_side_call_parks_the_turn_and_its_result_continues_it() {
    let (model, _) = unused_model();
    let turn_loop = Scripted::new(vec![
        LoopOutput::with_tools("", vec![call("ask", "confirm")]),
        LoopOutput::answer("Confirmed."),
    ]);
    let engine = engine(
        hosted(MemoryHosting::default(), turn_loop.clone()),
        tool_agent(model, Arc::default(), 8),
    );
    let session = engine
        .create_registered(SessionId::new(), &build())
        .await
        .unwrap();
    let sent = session.send("confirm").await.unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while session.pending_tools().await.unwrap().is_empty() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let turn_id = engine
        .session_status(session.session_id())
        .await
        .unwrap()
        .open_turn
        .unwrap();
    session
        .resolve_tools(
            uuid::Uuid::new_v4(),
            turn_id,
            vec![everruns::ToolAnswer {
                tool_call_id: "ask".into(),
                tool_name: "confirm".into(),
                result: json!("yes"),
                error: None,
            }],
        )
        .await
        .unwrap();
    let turn = sent.wait().await.unwrap();
    assert_eq!(turn.response, "Confirmed.");
    assert_eq!(
        *turn_loop.results.lock().unwrap(),
        vec![vec![json!(["ask", "yes", null])]],
        "handing the output over again returns the person's answer"
    );
}

#[tokio::test]
async fn the_iteration_limit_ends_the_turn_before_the_tools_run() {
    let runs = Arc::new(AtomicUsize::new(0));
    let (model, _) = unused_model();
    let turn_loop = Scripted::new(
        ["a", "b", "c"]
            .map(|id| LoopOutput::with_tools("", vec![call(id, "count")]))
            .to_vec(),
    );
    let engine = engine(
        hosted(MemoryHosting::default(), turn_loop.clone()),
        tool_agent(model, runs.clone(), 2),
    );
    let session = engine
        .create_registered(SessionId::new(), &build())
        .await
        .unwrap();
    session.send("loop").await.unwrap().wait().await.unwrap();
    assert_eq!(turn_loop.model_calls.load(Ordering::SeqCst), 2);
    assert_eq!(runs.load(Ordering::SeqCst), 1, "the last batch never ran");
    let events = session.events_after(0).await.unwrap();
    assert_eq!(
        completed(&events)["termination_reason"],
        "max_turn_requests"
    );
}

#[tokio::test]
async fn a_failed_loop_fails_the_turn_once() {
    let (model, _) = unused_model();
    let engine = engine(
        hosted(MemoryHosting::default(), Scripted::new(vec![])),
        tool_agent(model, Arc::default(), 8),
    );
    let session = engine
        .create_registered(SessionId::new(), &build())
        .await
        .unwrap();
    let turn = session.send("go").await.unwrap().wait().await.unwrap();
    assert!(!turn.success);
    let events = session.events_after(0).await.unwrap();
    assert_eq!(count(&events, "turn.failed"), 1);
    assert_eq!(count(&events, "turn.completed"), 0);
    for event in &events {
        let shown = matches!(
            event.event_type(),
            "turn.failed" | "output.message.completed"
        );
        assert!(
            !shown
                || !event
                    .canonical_json()
                    .to_string()
                    .contains("the script is over"),
            "the raw error is not shown: {}",
            event.canonical_json()
        );
    }
    assert_eq!(
        count(&events, "output.message.completed"),
        1,
        "the person is told that the turn failed"
    );
}

#[tokio::test]
async fn an_exhausted_budget_stops_a_custom_loop_too() {
    let (model, _) = unused_model();
    let turn_loop = Scripted::new(vec![LoopOutput::answer("too late")]);
    let mut profile = hosted(MemoryHosting::default(), turn_loop.clone());
    profile.2.authorities.budget = Some(Arc::new(|_| {
        Some(Arc::new(Exhausted) as Arc<dyn everruns_core::tool_execution::BudgetChecker>)
    }));
    let engine = engine(profile, tool_agent(model, Arc::default(), 8));
    let session = engine
        .create_registered(SessionId::new(), &build())
        .await
        .unwrap();
    let turn = session.send("go").await.unwrap().wait().await.unwrap();
    assert!(!turn.success);
    assert_eq!(turn_loop.model_calls.load(Ordering::SeqCst), 0);
}

/// Breaks one rule per turn; each breaks the turn, not the session.
struct Misbehaving(&'static str);

#[async_trait::async_trait]
impl TurnLoop for Misbehaving {
    async fn run(&self, turn: &mut LoopTurn<'_>) -> Result<LoopEnd> {
        match self.0 {
            "lifecycle event" => {
                let id = turn.identity().turn_id;
                let refused = turn
                    .emit(everruns_core::events::TurnCancelledData {
                        turn_id: id,
                        reason: None,
                        usage: None,
                    })
                    .await;
                assert!(refused.is_err());
                // The error cannot be handled: the turn is over.
                assert!(turn.begin_step().await.is_err());
            }
            "reused call id" => {
                for _ in 0..2 {
                    let output = LoopOutput::with_tools("", vec![call("same", "count")]);
                    if let LoopStep::Ended(end) = turn.call_tools(output).await? {
                        return Ok(end);
                    }
                }
            }
            _ => unreachable!(),
        }
        Err(AgentLoopError::store("a retryable error must not hide it"))
    }
}

#[tokio::test]
async fn breaking_a_rule_fails_the_turn() {
    for rule in ["lifecycle event", "reused call id"] {
        let runs = Arc::new(AtomicUsize::new(0));
        let (model, _) = unused_model();
        let engine = engine(
            hosted(MemoryHosting::default(), Arc::new(Misbehaving(rule))),
            tool_agent(model, runs.clone(), 8),
        );
        let session = engine
            .create_registered(SessionId::new(), &build())
            .await
            .unwrap();
        let sent = session.send("go").await.unwrap();
        let turn = tokio::time::timeout(std::time::Duration::from_secs(10), sent.wait())
            .await
            .unwrap_or_else(|_| panic!("{rule}: the turn ends"))
            .unwrap();
        assert!(!turn.success, "{rule}");
        assert!(runs.load(Ordering::SeqCst) <= 1, "{rule}");
        let events = session.events_after(0).await.unwrap();
        assert_eq!(count(&events, "turn.failed"), 1, "{rule}");
        assert_eq!(count(&events, "turn.cancelled"), 0, "{rule}");
    }
}

/// Runs two batches in one model step, as a model whose code calls tools
/// does, and a step that says nothing.
struct CodeMode;

#[async_trait::async_trait]
impl TurnLoop for CodeMode {
    async fn run(&self, turn: &mut LoopTurn<'_>) -> Result<LoopEnd> {
        // A context compaction: a model call with nothing to record.
        if let LoopStep::Ended(end) = turn.begin_step().await? {
            return Ok(end);
        }
        if let LoopStep::Ended(end) = turn.begin_step().await? {
            return Ok(end);
        }
        for id in ["a", "b", "c"] {
            let output = LoopOutput::with_tools("", vec![call(id, "count")]);
            if let LoopStep::Ended(end) = turn.call_tools(output).await? {
                return Ok(end);
            }
        }
        match turn.finish(LoopOutput::answer("done")).await? {
            LoopStep::Ended(end) => Ok(end),
            LoopStep::Go(()) => turn.fail("unexpected input").await,
        }
    }
}

#[tokio::test]
async fn batches_of_one_model_step_count_as_one_iteration() {
    let runs = Arc::new(AtomicUsize::new(0));
    let (model, _) = unused_model();
    let engine = engine(
        hosted(MemoryHosting::default(), Arc::new(CodeMode)),
        // Two model calls, five batches and answers: only the calls count.
        tool_agent(model, runs.clone(), 3),
    );
    let session = engine
        .create_registered(SessionId::new(), &build())
        .await
        .unwrap();
    let turn = session.send("go").await.unwrap().wait().await.unwrap();
    assert!(turn.success, "{turn:?}");
    assert_eq!(turn.response, "done");
    assert_eq!(runs.load(Ordering::SeqCst), 3);
    let events = session.events_after(0).await.unwrap();
    assert_eq!(count(&events, "reason.started"), 2);
    assert_eq!(count(&events, "reason.completed"), 2);
    let completed = completed(&events);
    assert_eq!(completed["llm_call_count"], 2);
    assert_eq!(completed["tool_call_count"], 3);
}
