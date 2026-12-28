//! Drives a [`TurnLoop`]: every step it takes is settled by the engine and
//! recorded in the log in the order the built-in loop would.

use std::collections::{HashMap, HashSet};
use std::ops::ControlFlow;
use std::sync::{Arc, Mutex};

use web_time::Instant;

use super::*;
use crate::ExecutionContext;
use crate::engine::tool_detach::ToolDetacher;
use crate::engine::{
    ActInput, ActResult, NativeExecutionCounts, ReasonResult, StepContinuation, TurnExecution,
    TurnPlan,
};
use crate::events::{
    EventContext, EventRequest, OutputMessageCompletedData, ReasonCompletedData, ToolCompletedData,
};
use crate::host::runtime_host::{ActDispatch, open_model_step, reason_turn_context};
use crate::host::turn_loop::{DriveOutcome, TurnTally};
use crate::host::{RuntimeHostAdapter, RuntimeSessionLifecycle, TurnInbox};
use crate::message::RuntimeMessageRole;
use everruns_contracts::tool_types::ToolDefinition;
use everruns_contracts::typed_id::WorkspaceId;
use everruns_contracts::user_facing_error::{
    ErrorDisclosure, UserFacingError, UserFacingErrorContext, classify_runtime_error_message,
};
use everruns_contracts::{ExecutionPhase, PhaseSource};

/// [`LoopTurn`] without the host's type.
#[async_trait]
pub(super) trait Steps: Send + Sync {
    fn identity(&self) -> &TurnDrive;
    /// Fails once the turn ended or a call failed.
    fn usable(&self) -> Result<()>;
    /// Keep `error` for the driver and return a copy for the loop.
    fn latch(&self, error: AgentLoopError) -> AgentLoopError;
    fn park_for_retry(&mut self);
    async fn begin_step(&mut self) -> Result<LoopStep<StepInput>>;
    async fn call_tools(&mut self, output: LoopOutput) -> Result<LoopStep<Vec<RuntimeMessage>>>;
    async fn finish(&mut self, output: LoopOutput) -> Result<LoopStep<()>>;
    async fn fail(&mut self, error: String) -> Result<()>;
    async fn emit(&self, data: EventData) -> Result<()>;
    async fn load(&self, key: &str) -> Result<Option<Value>>;
    async fn save(&self, key: &str, value: Value) -> Result<()>;
}

/// Drive one turn, fresh or resumed, through `turn_loop`.
pub(in crate::host) async fn drive_custom<A: RuntimeHostAdapter>(
    adapter: &A,
    inbox: &dyn TurnInbox,
    drive: TurnDrive,
    execution: TurnExecution,
    plan: TurnPlan,
    detacher: Option<Arc<dyn ToolDetacher>>,
    turn_loop: &dyn TurnLoop,
) -> Result<DriveOutcome> {
    let mut steps = CustomDrive {
        lifecycle: RuntimeSessionLifecycle::new(adapter.clone(), drive.org_id, drive.session_id),
        adapter,
        inbox,
        execution,
        detacher,
        tally: TurnTally::default(),
        surface: None,
        open: None,
        progressed: false,
        recorded: HashMap::new(),
        results: HashMap::new(),
        outcome: None,
        error: Mutex::new(None),
        drive,
    };
    if let LoopStep::Go(()) = steps.enter(plan).await? {
        let ended = turn_loop
            .run(&mut LoopTurn { steps: &mut steps })
            .await
            .map(|LoopEnd(())| ());
        // The driver's own error keeps its kind, whatever the loop made of it.
        if let Some(error) = steps.take_error() {
            return Err(error);
        }
        if steps.outcome.is_none() {
            ended?;
        }
    }
    steps
        .outcome
        .ok_or_else(|| misuse("`run` returned before the turn ended"))
}

/// What a tool batch needs from the agent's configuration.
struct Surface {
    tools: Vec<ToolDefinition>,
    max_iterations: usize,
    /// The agent talks through `send_message`; its text is working notes.
    explicit: bool,
    workspace_id: WorkspaceId,
    blueprint_id: Option<String>,
    locale: Option<String>,
    network_access: Option<crate::engine::network_access::NetworkAccessList>,
    parallel_tool_calls: Option<bool>,
    error_disclosure: ErrorDisclosure,
}

impl Surface {
    fn new(registry: &crate::CapabilityRegistry, context: &AssembledTurnContext) -> Self {
        let agent = &context.turn_agent;
        Self {
            tools: agent.execution_tools(),
            max_iterations: agent.max_iterations,
            explicit: agent.communication.is_explicit(),
            workspace_id: context.snapshot.workspace_id,
            blueprint_id: context.snapshot.blueprint_id.clone(),
            locale: context.resolved_locale.clone(),
            network_access: agent.network_access.clone(),
            parallel_tool_calls: agent.parallel_tool_calls,
            error_disclosure: crate::engine::turn_error_disclosure(registry, context),
        }
    }
}

/// A model step with no output yet.
struct OpenStep {
    /// The scope its `reason.started` opened.
    context: EventContext,
    started: Instant,
}

struct CustomDrive<'a, A: RuntimeHostAdapter> {
    adapter: &'a A,
    inbox: &'a dyn TurnInbox,
    lifecycle: RuntimeSessionLifecycle<A>,
    drive: TurnDrive,
    execution: TurnExecution,
    detacher: Option<Arc<dyn ToolDetacher>>,
    tally: TurnTally,
    surface: Option<Surface>,
    open: Option<OpenStep>,
    /// This drive did some work, so handing the turn off loses nothing and
    /// still moves it forward.
    progressed: bool,
    /// The turn's outputs in the log, with the ids of their calls.
    recorded: HashMap<MessageId, Vec<String>>,
    /// The results of those calls.
    results: HashMap<String, RuntimeMessage>,
    outcome: Option<DriveOutcome>,
    error: Mutex<Option<AgentLoopError>>,
}

impl<A: RuntimeHostAdapter> CustomDrive<'_, A> {
    fn take_error(&self) -> Option<AgentLoopError> {
        self.error.lock().unwrap_or_else(|p| p.into_inner()).take()
    }

    fn end<T>(&mut self, outcome: DriveOutcome) -> LoopStep<T> {
        self.outcome = Some(outcome);
        LoopStep::Ended(LoopEnd(()))
    }

    /// Bring a resumed turn to the point where every call in its log has a
    /// result, and learn what the log holds.
    async fn enter(&mut self, plan: TurnPlan) -> Result<LoopStep<()>> {
        if matches!(plan, TurnPlan::ScheduleReason(_)) {
            self.read_log().await?;
            let Some(output) = self.unfinished_output().await? else {
                return Ok(LoopStep::Go(()));
            };
            // The process died between an output and the `reason.completed`
            // after it. The calls never ran (they start only after it), so
            // finish the step the way it would have.
            let result = self.step_result(&output, 1, None).await?;
            self.emit_reason_completed(
                self.fresh_context(),
                ReasonCompletedData::success(
                    &output.text,
                    true,
                    output.tool_calls.len() as u32,
                    None,
                    None,
                ),
            )
            .await?;
            let plan = self.settle(result).await?;
            return Ok(match self.advance(plan).await? {
                LoopStep::Go(act) => {
                    if let Some(act) = act {
                        self.keep_results(&act).await?;
                    }
                    LoopStep::Go(())
                }
                LoopStep::Ended(end) => LoopStep::Ended(end),
            });
        }
        if let TurnPlan::ScheduleAct(act) = &plan {
            self.tally.tool_calls_count += act.input.tool_calls.len();
        }
        if let LoopStep::Ended(end) = self.advance(plan).await? {
            return Ok(LoopStep::Ended(end));
        }
        self.read_log().await?;
        Ok(LoopStep::Go(()))
    }

    /// The turn's messages: everything after its input.
    async fn turn_messages(&self) -> Result<Vec<RuntimeMessage>> {
        self.adapter
            .event_emitter()
            .wait_stored(self.drive.session_id)
            .await?;
        let mut messages = self
            .adapter
            .message_store()
            .load(self.drive.session_id)
            .await?;
        let input = messages
            .iter()
            .position(|message| message.id == self.drive.input_message_id);
        Ok(messages.split_off(input.map_or(0, |index| index + 1)))
    }

    async fn read_log(&mut self) -> Result<()> {
        for message in self.turn_messages().await? {
            if let Some(result) = message.tool_result_content() {
                self.results.insert(result.tool_call_id.clone(), message);
            } else if message.role == RuntimeMessageRole::Agent {
                let calls = message.tool_calls().iter().map(|c| c.id.clone()).collect();
                self.recorded.insert(message.id, calls);
            }
        }
        Ok(())
    }

    /// The turn's latest output, when it has calls without results.
    async fn unfinished_output(&self) -> Result<Option<LoopOutput>> {
        let messages = self.turn_messages().await?;
        let Some(message) = messages
            .iter()
            .rev()
            .find(|message| message.role == RuntimeMessageRole::Agent)
        else {
            return Ok(None);
        };
        let tool_calls: Vec<ToolCall> = message
            .tool_calls()
            .into_iter()
            .filter(|call| !self.results.contains_key(&call.id))
            .map(|call| ToolCall {
                id: call.id.clone(),
                name: call.name.clone(),
                arguments: call.arguments.clone(),
            })
            .collect();
        if tool_calls.is_empty() {
            return Ok(None);
        }
        let mut output = LoopOutput::with_tools(message.text().unwrap_or_default(), tool_calls);
        output.id = message.id;
        Ok(Some(output))
    }

    async fn surface(&mut self) -> Result<&Surface> {
        if self.surface.is_none() {
            let context = reason_turn_context(
                self.adapter,
                self.drive.org_id,
                self.drive.session_id,
                self.drive.input_message_id,
            )
            .await?;
            self.surface = Some(Surface::new(&self.adapter.capability_registry(), &context));
        }
        self.surface
            .as_ref()
            .ok_or_else(|| misuse("no agent configuration"))
    }

    /// `output` as the engine takes it. `llm_calls` is 0 for a further batch
    /// of the same model step, so one step counts once against the limit.
    async fn step_result(
        &mut self,
        output: &LoopOutput,
        llm_calls: u32,
        usage: Option<TokenUsage>,
    ) -> Result<ReasonResult> {
        let surface = self.surface().await?;
        Ok(ReasonResult {
            native_counts: Some(NativeExecutionCounts {
                llm_calls,
                tool_calls: output.tool_calls.len() as u32,
            }),
            success: true,
            text: output.text.clone(),
            commentary: surface.explicit,
            tool_calls: output.tool_calls.clone(),
            has_tool_calls: !output.tool_calls.is_empty(),
            tool_definitions: surface.tools.clone(),
            max_iterations: surface.max_iterations,
            usage,
            output_message_id: Some(output.id),
            finish_reason: output.finish_reason.clone(),
            workspace_id: Some(surface.workspace_id),
            blueprint_id: surface.blueprint_id.clone(),
            locale: surface.locale.clone(),
            network_access: surface.network_access.clone(),
            parallel_tool_calls: surface.parallel_tool_calls,
            ..Default::default()
        })
    }

    async fn settle(&mut self, result: ReasonResult) -> Result<TurnPlan> {
        self.tally
            .settle_reason(
                &self.lifecycle,
                self.inbox,
                &self.drive,
                &mut self.execution,
                result,
            )
            .await
    }

    /// Run what the engine planned until the next model step or the end.
    async fn advance(&mut self, mut plan: TurnPlan) -> Result<LoopStep<Option<ActResult>>> {
        let mut act = None;
        loop {
            plan = match plan {
                TurnPlan::ScheduleReason(_) => return Ok(LoopStep::Go(act)),
                TurnPlan::ScheduleAct(planned) => {
                    let (next, result) = self.run_act(planned.input).await?;
                    act = Some(result);
                    self.progressed = true;
                    next
                }
                TurnPlan::Complete { stop_reason, error } => {
                    let outcome = self
                        .tally
                        .complete(self.inbox, &self.drive, stop_reason, error)
                        .await?;
                    return Ok(self.end(outcome));
                }
                TurnPlan::WaitForToolResults { resume } => {
                    let outcome = self.tally.park(self.inbox, &self.drive, resume).await?;
                    return Ok(self.end(outcome));
                }
            };
        }
    }

    async fn run_act(&mut self, input: ActInput) -> Result<(TurnPlan, ActResult)> {
        self.tally
            .run_act(
                self.adapter,
                self.inbox,
                &mut self.execution,
                input,
                ActDispatch {
                    detacher: self.detacher.clone(),
                    ..Default::default()
                },
            )
            .await
    }

    /// Keep an act's results as the messages the log holds for them.
    async fn keep_results(&mut self, act: &ActResult) -> Result<()> {
        for entry in &act.results {
            let completed = ToolCompletedData::from_tool_result(
                &entry.tool_call,
                &entry.result,
                &entry.status,
                None,
            );
            self.results.insert(
                entry.tool_call.id.clone(),
                crate::host::events::tool_completed_to_message(completed),
            );
        }
        // A call settled outside the act (a question nobody attends to is
        // answered with its defaults) has its result only in the log.
        if act
            .client_tool_calls
            .iter()
            .any(|call| !self.results.contains_key(&call.id))
        {
            self.read_log().await?;
        }
        Ok(())
    }

    fn fresh_context(&self) -> EventContext {
        let context = ExecutionContext::new(
            self.drive.session_id,
            self.drive.turn_id,
            self.drive.input_message_id,
        );
        let trace_id = self.drive.turn_id.to_string();
        EventContext::from_execution_context(&context).with_span(
            trace_id.clone(),
            uuid::Uuid::now_v7().to_string(),
            Some(trace_id),
        )
    }

    /// A scope under the open step, or under the turn between steps.
    fn child_context(&self) -> EventContext {
        let Some(open) = &self.open else {
            return self.fresh_context();
        };
        open.context.clone().with_span(
            self.drive.turn_id.to_string(),
            uuid::Uuid::now_v7().to_string(),
            open.context.span_id.clone(),
        )
    }

    async fn emit_reason_completed(
        &self,
        context: EventContext,
        data: ReasonCompletedData,
    ) -> Result<()> {
        self.adapter
            .event_emitter()
            .emit(EventRequest::new(self.drive.session_id, context, data))
            .await
            .map(|_| ())
    }

    /// Write `output` to the log, and the end of the model step it closes.
    async fn record(&mut self, output: &LoopOutput) -> Result<ReasonResult> {
        let explicit = self.surface().await?.explicit;
        let has_calls = !output.tool_calls.is_empty();
        let mut message = if has_calls {
            RuntimeMessage::assistant_with_tools(&output.text, output.tool_calls.clone())
        } else {
            RuntimeMessage::assistant(&output.text)
        }
        .with_id(output.id);
        let (phase, source) = if explicit {
            (ExecutionPhase::Commentary, PhaseSource::Communication)
        } else {
            (
                ExecutionPhase::from_has_tool_calls(has_calls),
                PhaseSource::Derived,
            )
        };
        message.phase = Some(phase);
        message.phase_source = Some(source);
        let mut data = OutputMessageCompletedData::new(message);
        if let Some(usage) = &output.usage {
            data = data.with_usage(usage.clone());
        }
        self.adapter
            .event_emitter()
            .emit(EventRequest::new(
                self.drive.session_id,
                self.child_context(),
                data,
            ))
            .await?;
        let open = self.open.take();
        let llm_calls = u32::from(open.is_some());
        if let Some(open) = open {
            self.emit_reason_completed(
                open.context,
                ReasonCompletedData::success(
                    &output.text,
                    has_calls,
                    output.tool_calls.len() as u32,
                    Some(open.started.elapsed().as_millis() as u64),
                    output.usage.clone(),
                ),
            )
            .await?;
        }
        self.recorded.insert(
            output.id,
            output.tool_calls.iter().map(|c| c.id.clone()).collect(),
        );
        self.progressed = true;
        self.step_result(output, llm_calls, output.usage.clone())
            .await
    }

    /// Close a step whose model call produced nothing to record.
    async fn close_silent_step(&mut self, open: OpenStep) -> Result<LoopStep<()>> {
        self.emit_reason_completed(
            open.context,
            ReasonCompletedData::success(
                "",
                false,
                0,
                Some(open.started.elapsed().as_millis() as u64),
                None,
            ),
        )
        .await?;
        let result = ReasonResult {
            continuation: StepContinuation::Retry,
            output_message_id: self.execution.state().final_message_id,
            ..self.step_result(&LoopOutput::answer(""), 1, None).await?
        };
        let plan = self.settle(result).await?;
        Ok(match self.advance(plan).await? {
            LoopStep::Go(_) => LoopStep::Go(()),
            LoopStep::Ended(end) => LoopStep::Ended(end),
        })
    }

    fn results_of(&self, call_ids: &[String]) -> Result<Vec<RuntimeMessage>> {
        call_ids
            .iter()
            .map(|id| {
                self.results
                    .get(id)
                    .cloned()
                    .ok_or_else(|| AgentLoopError::store(format!("tool call {id} has no result")))
            })
            .collect()
    }

    fn store(&self) -> Result<Arc<dyn TurnLoopStore>> {
        self.adapter.turn_loop_store().ok_or_else(|| {
            misuse("the host has no store for its state (`StoreExtensions::turn_loop`)")
        })
    }
}

#[async_trait]
impl<A: RuntimeHostAdapter> Steps for CustomDrive<'_, A> {
    fn identity(&self) -> &TurnDrive {
        &self.drive
    }

    fn usable(&self) -> Result<()> {
        if self.outcome.is_some() {
            return Err(misuse("the turn already ended"));
        }
        if self
            .error
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .is_some()
        {
            return Err(misuse("an earlier call on this turn failed"));
        }
        Ok(())
    }

    fn latch(&self, error: AgentLoopError) -> AgentLoopError {
        let copy = if error.is_non_retryable() {
            AgentLoopError::config(error.to_string())
        } else {
            AgentLoopError::store(error.to_string())
        };
        *self.error.lock().unwrap_or_else(|p| p.into_inner()) = Some(error);
        copy
    }

    fn park_for_retry(&mut self) {
        self.outcome = Some(DriveOutcome::RetryLater);
    }

    async fn begin_step(&mut self) -> Result<LoopStep<StepInput>> {
        if let Some(open) = self.open.take()
            && let LoopStep::Ended(end) = self.close_silent_step(open).await?
        {
            return Ok(LoopStep::Ended(end));
        }
        if self.progressed && self.inbox.should_hand_off() {
            return Ok(self.end(DriveOutcome::HandedOff));
        }
        let iteration = self.execution.state().iteration;
        let mut new_input = std::mem::take(&mut self.tally.prompt_message_ids);
        new_input.extend(self.inbox.take(self.drive.session_id).await?);
        if iteration == 1 {
            new_input.insert(0, self.drive.input_message_id);
        }
        let started = Instant::now();
        let step = match open_model_step(
            &self.lifecycle,
            self.drive.reason_input(iteration, None),
            new_input.clone(),
        )
        .await?
        {
            ControlFlow::Continue(step) => step,
            ControlFlow::Break(stopped) => {
                let plan = self.settle(stopped).await?;
                return Ok(match self.advance(plan).await? {
                    LoopStep::Go(_) => return Err(misuse("a refused step went on")),
                    LoopStep::Ended(end) => LoopStep::Ended(end),
                });
            }
        };
        self.surface = Some(Surface::new(
            &self.adapter.capability_registry(),
            &step.assembled,
        ));
        self.open = Some(OpenStep {
            context: step.event_context,
            started,
        });
        Ok(LoopStep::Go(StepInput {
            context: step.assembled,
            new_input,
        }))
    }

    async fn call_tools(&mut self, output: LoopOutput) -> Result<LoopStep<Vec<RuntimeMessage>>> {
        if let Some(call_ids) = self.recorded.get(&output.id) {
            return Ok(LoopStep::Go(self.results_of(call_ids)?));
        }
        if output.tool_calls.is_empty() {
            return Err(misuse("`call_tools` needs at least one tool call"));
        }
        let mut seen: HashSet<&str> = self
            .recorded
            .values()
            .flatten()
            .map(String::as_str)
            .collect();
        if let Some(call) = output.tool_calls.iter().find(|call| !seen.insert(&call.id)) {
            return Err(misuse(format!(
                "tool call id {:?} was already used in this turn",
                call.id
            )));
        }
        // Between batches of one step the loop's saved state has this output,
        // so another process can take over here. Right after a model call it
        // waits: a loop without state would lose that call.
        if self.open.is_none() && self.progressed && self.inbox.should_hand_off() {
            return Ok(self.end(DriveOutcome::HandedOff));
        }
        let call_ids: Vec<String> = output.tool_calls.iter().map(|c| c.id.clone()).collect();
        let result = self.record(&output).await?;
        let plan = self.settle(result).await?;
        match self.advance(plan).await? {
            LoopStep::Go(Some(act)) => {
                self.keep_results(&act).await?;
                Ok(LoopStep::Go(self.results_of(&call_ids)?))
            }
            LoopStep::Go(None) => Err(misuse("a tool batch did not run")),
            LoopStep::Ended(end) => Ok(LoopStep::Ended(end)),
        }
    }

    async fn finish(&mut self, output: LoopOutput) -> Result<LoopStep<()>> {
        if !output.tool_calls.is_empty() {
            return Err(misuse("`finish` takes no tool calls"));
        }
        // An answer in the log would have ended the turn, had nothing joined
        // it since: carry on.
        if self.recorded.contains_key(&output.id) {
            return Ok(LoopStep::Go(()));
        }
        let result = self.record(&output).await?;
        let plan = self.settle(result).await?;
        Ok(match self.advance(plan).await? {
            LoopStep::Go(_) => LoopStep::Go(()),
            LoopStep::Ended(end) => LoopStep::Ended(end),
        })
    }

    async fn fail(&mut self, error: String) -> Result<()> {
        // Disclosed as a failed built-in model call is: the person gets the
        // classified message, the raw text stays in `reason.completed`.
        let disclosure = self.surface().await?.error_disclosure;
        let source = classify_runtime_error_message(&error, &UserFacingErrorContext::default());
        let shown = source.apply_disclosure(disclosure, Some(&error));
        let mut message = RuntimeMessage::assistant(shown.fallback_message());
        let message_id = message.id;
        let mut metadata = HashMap::new();
        shown.apply_to_message_metadata(&mut metadata);
        UserFacingError::apply_disclosure_to_message_metadata(
            &mut metadata,
            disclosure,
            &source.code,
        );
        message.metadata = Some(metadata);
        self.adapter
            .event_emitter()
            .emit(EventRequest::new(
                self.drive.session_id,
                self.child_context(),
                OutputMessageCompletedData::new(message)
                    .with_user_facing_error(&shown)
                    .with_error_disclosure(disclosure),
            ))
            .await?;
        let open = self.open.take();
        let llm_calls = u32::from(open.is_some());
        if let Some(open) = open {
            self.emit_reason_completed(
                open.context,
                ReasonCompletedData::failure(
                    error.clone(),
                    Some(open.started.elapsed().as_millis() as u64),
                ),
            )
            .await?;
        }
        let result = ReasonResult {
            success: false,
            error: Some(error),
            output_message_id: Some(message_id),
            user_facing_error: Some(shown.clone()),
            error_disclosure: Some(disclosure),
            ..self
                .step_result(
                    &LoopOutput::answer(shown.fallback_message()),
                    llm_calls,
                    None,
                )
                .await?
        };
        let plan = self.settle(result).await?;
        match self.advance(plan).await? {
            LoopStep::Go(_) => Err(misuse("a failed turn went on")),
            LoopStep::Ended(_) => Ok(()),
        }
    }

    // THREAT[TM-TOOL-071]: a loop may add observations only. An event the
    // resume fold reads could claim an approval, a result or an end of turn
    // that did not happen.
    async fn emit(&self, data: EventData) -> Result<()> {
        if !matches!(
            data,
            EventData::OutputMessageStarted(_)
                | EventData::OutputMessageDelta(_)
                | EventData::ReasonThinkingStarted(_)
                | EventData::ReasonThinkingDelta(_)
                | EventData::ReasonThinkingCompleted(_)
                | EventData::ReasonItem(_)
                | EventData::LlmGeneration(_)
        ) {
            return Err(misuse(format!(
                "`{}` is not an event a loop may emit",
                data.event_type()
            )));
        }
        self.adapter
            .event_emitter()
            .emit(EventRequest::new(
                self.drive.session_id,
                self.child_context(),
                data,
            ))
            .await
            .map(|_| ())
    }

    async fn load(&self, key: &str) -> Result<Option<Value>> {
        self.store()?.load(self.drive.session_id, key).await
    }

    async fn save(&self, key: &str, value: Value) -> Result<()> {
        let store = self.store()?;
        self.adapter
            .event_emitter()
            .wait_stored(self.drive.session_id)
            .await?;
        store.save(self.drive.session_id, key, value).await
    }
}
