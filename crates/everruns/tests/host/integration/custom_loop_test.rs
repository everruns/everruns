//! A custom turn loop driven over the host-generic seam, with a test-owned
//! inbox: late input, a draining holder, and a log cut off mid-step.
//! Session hosting's own tests are in `tests/hosted_sessions/turn_loop.rs`.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use everruns_contracts::error::Result;
use everruns_contracts::tool_types::ToolCall;
use everruns_contracts::typed_id::{MessageId, SessionId, TurnId};
use everruns_core::events::{
    EventContext, EventRequest, OutputMessageCompletedData, ReasonStartedData,
};
use everruns_core::host::{
    AcceptedTurnInput, HostBackends, HostExtensions, InMemoryTurnLoopStore, InProcessRuntime,
    LoopEnd, LoopOutput, LoopStep, LoopTurn, RuntimeHostAdapter, TurnDrive, TurnLoop, TurnResult,
    drive_turn, in_process_internal_org_id, is_handed_off, resume_entry_plan, resume_plan_from_log,
    turn_entry_plan,
};
use everruns_core::{InputMessage, RuntimeMessage};
use serde_json::json;

use super::turn_loop_test::{TestInbox, count_events};

/// Calls `add` once, then answers every step with its number.
#[derive(Default)]
struct AddThenAnswer {
    steps: AtomicUsize,
    new_input: Mutex<Vec<Vec<MessageId>>>,
}

fn add(id: &str) -> ToolCall {
    ToolCall {
        id: id.into(),
        name: "add".into(),
        arguments: json!({ "a": 1, "b": 2 }),
    }
}

#[async_trait]
impl TurnLoop for AddThenAnswer {
    async fn run(&self, turn: &mut LoopTurn<'_>) -> Result<LoopEnd> {
        loop {
            let step = match turn.begin_step().await? {
                LoopStep::Go(step) => step,
                LoopStep::Ended(end) => return Ok(end),
            };
            self.new_input.lock().unwrap().push(step.new_input);
            let number = self.steps.fetch_add(1, Ordering::SeqCst) + 1;
            let ran = step
                .context
                .messages
                .iter()
                .any(|message| message.tool_result_content().is_some());
            let end = if ran {
                match turn
                    .finish(LoopOutput::answer(format!("answer {number}")))
                    .await?
                {
                    LoopStep::Go(()) => None,
                    LoopStep::Ended(end) => Some(end),
                }
            } else {
                match turn
                    .call_tools(LoopOutput::with_tools("", vec![add("sum")]))
                    .await?
                {
                    LoopStep::Go(results) => {
                        assert_eq!(results.len(), 1);
                        None
                    }
                    LoopStep::Ended(end) => Some(end),
                }
            };
            if let Some(end) = end {
                return Ok(end);
            }
        }
    }
}

async fn runtime(turn_loop: Arc<dyn TurnLoop>) -> (InProcessRuntime, SessionId) {
    let mut extensions = HostExtensions::default();
    extensions.hooks.turn_loop = Some(turn_loop);
    extensions.stores.turn_loop = Some(Arc::new(InMemoryTurnLoopStore::default()));
    let mut capabilities = everruns_core::CapabilityRegistry::new();
    capabilities.register(everruns_test_support::TestMathCapability);
    let runtime = everruns::batteries::runtime_builder()
        .host_composition(everruns_core::host::HostComposition::new(
            capabilities,
            everruns_contracts::driver_registry::DriverRegistry::new(),
        ))
        .backends(HostBackends::in_memory().with_extensions(extensions))
        .provider_with_default_model(
            everruns_contracts::runtime_provider::Provider::new("unused", NoModel),
            "unused",
        )
        .single_session(|session| {
            session
                .harness("chat", "Help.")
                .agent("agent", "Add numbers.")
                .with_capability("test_math")
        })
        .build()
        .await
        .expect("runtime builds");
    let session_id = runtime.default_session_id().expect("one session");
    (runtime, session_id)
}

/// The loop calls its own model; the session's is never asked.
struct NoModel;

#[async_trait]
impl everruns_contracts::driver_registry::ChatDriver for NoModel {
    async fn chat_completion_stream(
        &self,
        _: &everruns_contracts::runtime_provider::ProviderEndpoint,
        _: Vec<everruns_contracts::driver_registry::Message>,
        _: &everruns_contracts::driver_registry::LlmCallConfig,
    ) -> Result<everruns_contracts::driver_registry::LlmResponseStream> {
        panic!("a custom loop must not reach the built-in model call")
    }
}

/// The identity of a turn that answers `text`, whose input is in the log.
async fn admit(runtime: &InProcessRuntime, session_id: SessionId, text: &str) -> TurnDrive {
    let input = runtime
        .persist_accepted_input(session_id, AcceptedTurnInput::new(InputMessage::user(text)))
        .await
        .expect("input stored");
    let snapshot = runtime
        .resolved_execution_snapshot(session_id)
        .await
        .expect("snapshot");
    TurnDrive::new(
        session_id,
        in_process_internal_org_id(&snapshot.organization_id),
        TurnId::new(),
        input,
        snapshot.harness_id,
        snapshot.agent_id,
        snapshot.workspace_id,
    )
}

/// Continue the session's open turn from its log, as the next holder does.
async fn resume(runtime: &InProcessRuntime, drive: &TurnDrive) -> Result<TurnResult> {
    let events = runtime.events().await.expect("events");
    let (state, act) = resume_plan_from_log(runtime, drive.org_id, drive.session_id, events, None)
        .await?
        .expect("an open turn");
    let plan = resume_entry_plan(&state, act);
    let inbox = TestInbox::new(runtime, Vec::new(), Vec::new());
    drive_turn(
        runtime,
        &inbox,
        drive.clone(),
        everruns_core::engine::TurnExecution::new(state),
        plan,
    )
    .await
}

#[tokio::test]
async fn input_that_arrives_before_the_end_keeps_the_turn_open() {
    let turn_loop = Arc::new(AddThenAnswer::default());
    let (runtime, session_id) = runtime(turn_loop.clone()).await;
    let drive = admit(&runtime, session_id, "add").await;
    let inbox = TestInbox::new(
        &runtime,
        Vec::new(),
        vec![AcceptedTurnInput::new(InputMessage::user("late note"))],
    );
    let (execution, plan) = turn_entry_plan(&runtime, &drive).await.expect("entry");
    let result = drive_turn(&runtime, &inbox, drive.clone(), execution, plan)
        .await
        .expect("turn runs");
    assert!(result.success, "{result:?}");
    assert_eq!(result.tool_calls_count, 1);
    assert!(inbox.closed.load(Ordering::SeqCst));
    let new_input = turn_loop.new_input.lock().unwrap().clone();
    assert_eq!(new_input[0], [drive.input_message_id]);
    assert_eq!(
        new_input.iter().flatten().count(),
        2,
        "the late note reached exactly one step: {new_input:?}"
    );
    let events = runtime.events().await.expect("events");
    assert_eq!(count_events(&events, "turn.completed"), 1);
}

#[tokio::test]
async fn a_draining_holder_hands_the_turn_over_between_steps() {
    let turn_loop = Arc::new(AddThenAnswer::default());
    let (runtime, session_id) = runtime(turn_loop.clone()).await;
    let drive = admit(&runtime, session_id, "add").await;
    let inbox = TestInbox::new(&runtime, Vec::new(), Vec::new());
    inbox.hand_off.store(true, Ordering::SeqCst);
    let (execution, plan) = turn_entry_plan(&runtime, &drive).await.expect("entry");
    let error = drive_turn(&runtime, &inbox, drive.clone(), execution, plan)
        .await
        .expect_err("the turn moves");
    assert!(is_handed_off(&error), "{error}");
    assert_eq!(turn_loop.steps.load(Ordering::SeqCst), 1);

    let result = resume(&runtime, &drive).await.expect("the turn goes on");
    assert_eq!(result.response, "answer 2");
    let events = runtime.events().await.expect("events");
    assert_eq!(count_events(&events, "tool.completed"), 1);
    assert_eq!(count_events(&events, "turn.completed"), 1);
}

/// The holder died after the output was stored and before the
/// `reason.completed` that follows it: the call has no result, and nothing
/// says a step finished. The next holder runs it before it calls the loop.
#[tokio::test]
async fn an_output_whose_step_never_closed_gets_its_results_first() {
    let turn_loop = Arc::new(AddThenAnswer::default());
    let (runtime, session_id) = runtime(turn_loop.clone()).await;
    let drive = admit(&runtime, session_id, "add").await;
    turn_entry_plan(&runtime, &drive).await.expect("entry");
    let context = || EventContext::turn(drive.turn_id, drive.input_message_id);
    let emitter = runtime.event_emitter();
    emitter
        .emit(EventRequest::new(
            session_id,
            context(),
            ReasonStartedData {
                harness_id: drive.harness_id,
                agent_id: drive.agent_id,
                metadata: None,
            },
        ))
        .await
        .expect("stored");
    emitter
        .emit(EventRequest::new(
            session_id,
            context(),
            OutputMessageCompletedData::new(RuntimeMessage::assistant_with_tools(
                "",
                vec![add("cut_off")],
            )),
        ))
        .await
        .expect("stored");

    let result = resume(&runtime, &drive).await.expect("the turn goes on");
    assert!(result.success, "{result:?}");
    assert_eq!(result.response, "answer 1", "the loop saw the result");
    assert_eq!(result.tool_calls_count, 1);
    let events = runtime.events().await.expect("events");
    assert_eq!(count_events(&events, "tool.completed"), 1);
    assert_eq!(count_events(&events, "reason.completed"), 2);
    assert_eq!(count_events(&events, "turn.completed"), 1);
}
