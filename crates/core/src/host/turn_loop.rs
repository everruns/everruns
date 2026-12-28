//! The loop that drives one turn, from its entry plan to completion or a
//! park, generic over the host.
//!
//! Decision: the loop is host-generic. Every reason-vs-act-vs-complete choice
//! comes from [`crate::engine`]; the loop only runs the step each plan names
//! through the generic activity functions and performs the lifecycle effects
//! the engine returns. What differs between hosts is where a turn's input
//! comes from and where a park is kept, so that is the one port the loop
//! takes: a [`TurnInbox`]. The in-process runtime implements it over its
//! in-memory steering queue, its session wake queue
//! and its in-memory parked turns; a worker running whole turns on a session
//! lease implements it over its own queue.
//!
//! Decision: only a reason that would otherwise finish the turn may close the
//! inbox, and the check for pending input and the close are one atomic step
//! ([`TurnInbox::after_reason`]). A send is therefore always either steering
//! for this turn or the start of the next one, never lost between the two.

use async_trait::async_trait;
use chrono::Utc;
use everruns_contracts::error::Result;
use everruns_contracts::tool_types::ToolCall;
use everruns_contracts::typed_id::{AgentId, HarnessId, MessageId, SessionId, TurnId, WorkspaceId};

use crate::ExecutionContext;
use crate::engine::TurnExecution;
use crate::engine::{
    ActInput, ActResult, ReasonDecision, ReasonInput, ReasonResult, TurnPlan, TurnState,
};
use crate::host::RuntimeSessionLifecycle;
use crate::host::runtime_host::{RuntimeHostAdapter, run_reason};
use crate::host::turn_strategy;
use everruns_contracts::turn::TurnStopReason;

/// Summary of one driven turn, as [`drive_turn`] returns it.
#[derive(Debug, Clone)]
pub struct TurnResult {
    /// Final text response produced by the turn.
    pub response: String,
    /// Number of reason iterations executed.
    pub iterations: usize,
    /// Total number of tool calls executed during the turn.
    pub tool_calls_count: usize,
    /// Whether the turn completed without an unrecoverable failure.
    pub success: bool,
    /// Failure message when `success` is false.
    pub error: Option<String>,
    /// Structured reason the turn stopped.
    pub stop_reason: TurnStopReason,
    /// Turn identifier used to correlate emitted events.
    pub turn_id: TurnId,
}

/// The identity of the turn [`drive_turn`] runs: what its steps are
/// addressed to, fixed by the turn's entry step.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct TurnDrive {
    /// The session the turn runs in.
    pub session_id: SessionId,
    /// The host's internal org id the turn's steps run under.
    pub org_id: i64,
    /// The turn's id, carried by every event it emits.
    pub turn_id: TurnId,
    /// The message that started the turn.
    pub input_message_id: MessageId,
    /// The harness the turn resolves its configuration from.
    pub harness_id: HarnessId,
    /// The agent the turn runs, when the session has one.
    pub agent_id: Option<AgentId>,
    /// The workspace the turn's tools run against.
    pub workspace_id: WorkspaceId,
}

impl TurnDrive {
    pub(super) fn reason_input(
        &self,
        iteration: u32,
        previous_response_id: Option<String>,
    ) -> ReasonInput {
        ReasonInput {
            context: ExecutionContext::new(self.session_id, self.turn_id, self.input_message_id)
                .with_workspace_id(self.workspace_id),
            org_id: self.org_id,
            harness_id: self.harness_id,
            agent_id: self.agent_id,
            mcp_tool_definitions: vec![],
            previous_response_id,
            iteration,
        }
    }

    /// A turn of `session_id` with the given identity.
    pub fn new(
        session_id: SessionId,
        org_id: i64,
        turn_id: TurnId,
        input_message_id: MessageId,
        harness_id: HarnessId,
        agent_id: Option<AgentId>,
        workspace_id: WorkspaceId,
    ) -> Self {
        Self {
            session_id,
            org_id,
            turn_id,
            input_message_id,
            harness_id,
            agent_id,
            workspace_id,
        }
    }

    /// The turn `state` carries (after its input step), running against
    /// `workspace_id`. A state without a turn id gets a fresh one.
    pub fn for_state(state: &TurnState, workspace_id: WorkspaceId) -> Self {
        Self::new(
            state.session_id,
            state.org_id,
            state.turn_id.unwrap_or_default(),
            state.input_message_id,
            state.harness_id,
            state.agent_id,
            workspace_id,
        )
    }
}

/// Input still pending after a reason, as [`TurnInbox::after_reason`]
/// reports it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct PendingInput {
    /// How many inputs are waiting for the turn. A non-zero count keeps a
    /// turn that would otherwise finish going for another reason.
    pub count: usize,
    /// Ids of the inputs already persisted for the next reason, whose
    /// `user_prompt_submit` hooks that reason applies. Inputs counted but
    /// not taken yet arrive through the next [`TurnInbox::take`].
    pub prompt_message_ids: Vec<MessageId>,
}

impl PendingInput {
    /// `count` pending inputs, of which `prompt_message_ids` are persisted.
    pub fn new(count: usize, prompt_message_ids: Vec<MessageId>) -> Self {
        Self {
            count,
            prompt_message_ids,
        }
    }
}

/// Where a running turn's input comes from and where its park is kept: the
/// one host port [`drive_turn`] takes.
///
/// Input reaches a turn only at a reason boundary. The loop calls
/// [`take`](Self::take) before every reason, [`after_reason`](Self::after_reason)
/// after every reason, and ends the turn through [`close`](Self::close)
/// (it completed) or [`park`](Self::park) (it waits for tool results).
#[async_trait]
pub trait TurnInbox: Send + Sync {
    /// Observe incoming input without consuming or closing it while tools run.
    async fn pending_input(&self, _session_id: SessionId) -> Result<bool> {
        Ok(false)
    }

    /// Optional explicit-redirection admission gate for the next tool batch.
    fn tool_batch_steering(
        &self,
    ) -> Option<std::sync::Arc<dyn crate::engine::tool_steering::ToolBatchSteering>> {
        None
    }

    /// Take every input that arrived since the last reason boundary, persist
    /// it in the session's log if the host has not already, and return the
    /// ids of its messages. The next reason runs prompt hooks on them.
    async fn take(&self, session_id: SessionId) -> Result<Vec<MessageId>>;

    /// Report the input pending after a reason.
    ///
    /// `would_finish` is true when the reason would otherwise end the turn:
    /// it scheduled no act and the turn may still continue. Then, and only
    /// then, the inbox takes its pending input or, when there is none,
    /// closes, in one atomic step, so any later input belongs to the next
    /// turn. Otherwise it only counts input it must deliver at the next
    /// boundary; the count still decides the stop reason of a turn that hit
    /// its iteration cap.
    async fn after_reason(&self, session_id: SessionId, would_finish: bool)
    -> Result<PendingInput>;

    /// Stop accepting input for this turn: it is ending. Later input
    /// belongs to the next turn.
    async fn close(&self, session_id: SessionId) -> Result<()>;

    /// The turn parked waiting for the results of `client_tool_calls` (empty
    /// when a reason parked it) and continues from `resume` once they are
    /// recorded. Close the inbox, persist input it accepted that no reason
    /// will see now, and record the park where the host resumes it from.
    async fn park(
        &self,
        session_id: SessionId,
        turn_id: TurnId,
        client_tool_calls: Vec<ToolCall>,
        resume: TurnState,
    ) -> Result<()>;

    /// Whether the host wants the turn to stop at the next step boundary and
    /// hand it to another holder (a draining worker). Checked before every
    /// step but the first; the turn then ends with [`handed_off`] after the
    /// last step's events, and the next holder resumes it from the log.
    fn should_hand_off(&self) -> bool {
        false
    }
}

#[derive(Debug, thiserror::Error)]
#[error("turn handed off between steps")]
struct HandedOff;

/// The error [`drive_turn`] returns when the inbox asked it to stop between
/// steps ([`TurnInbox::should_hand_off`]). Control flow, not a failure.
pub fn handed_off() -> everruns_contracts::error::AgentLoopError {
    everruns_contracts::error::AgentLoopError::Internal(HandedOff.into())
}

/// Whether `error` is [`handed_off`].
pub fn is_handed_off(error: &everruns_contracts::error::AgentLoopError) -> bool {
    matches!(error, everruns_contracts::error::AgentLoopError::Internal(inner) if inner.is::<HandedOff>())
}

/// Activate the session, record the turn start, verify the stored input
/// and schedule the first model request. Both hosts use this entry point.
/// Interrupted turns use [`resume_entry_plan`](crate::host::resume_entry_plan).
///
/// # Errors
///
/// A store error when the input step cannot read the input message or
/// record the turn's start.
pub async fn turn_entry_plan<A: RuntimeHostAdapter>(
    adapter: &A,
    drive: &TurnDrive,
) -> Result<(TurnExecution, TurnPlan)> {
    let effort = adapter.reasoning_control(drive.session_id);
    if let Some(handle) = effort.live {
        handle.set(effort.initial);
    }
    RuntimeSessionLifecycle::new(adapter.clone(), drive.org_id, drive.session_id)
        .turn_started(drive.turn_id, drive.input_message_id, drive.agent_id)
        .await?;
    let state = TurnState::started(
        drive.org_id,
        drive.session_id,
        drive.harness_id,
        drive.agent_id,
        drive.input_message_id,
        drive.turn_id,
        Utc::now(),
    );
    Ok((
        TurnExecution::new(state.clone()),
        TurnPlan::ScheduleReason(state),
    ))
}

/// Drive one turn from the plan its entry step produced (a new input's
/// input step, a resume after tool results, or a resume from the log) until
/// it completes or parks.
///
/// Generic over the host: every step runs through the shared activity
/// functions on `adapter`, and the turn's input arrives through `inbox`.
pub async fn drive_turn<A: RuntimeHostAdapter>(
    adapter: &A,
    inbox: &dyn TurnInbox,
    drive: TurnDrive,
    execution: TurnExecution,
    plan: TurnPlan,
) -> Result<TurnResult> {
    // Keep the public host result stable for existing embedders.
    match drive_outcome(adapter, inbox, drive, execution, plan, None).await? {
        DriveOutcome::Completed(result) | DriveOutcome::Suspended(result) => Ok(result),
        DriveOutcome::HandedOff => Err(handed_off()),
        DriveOutcome::RetryLater => Err(everruns_contracts::durable_retry::parked()),
    }
}

/// Only a completed turn lets a lease skip past concurrent resolutions.
pub(super) enum DriveOutcome {
    Completed(TurnResult),
    Suspended(TurnResult),
    HandedOff,
    RetryLater,
}

pub(super) async fn drive_outcome<A: RuntimeHostAdapter>(
    adapter: &A,
    inbox: &dyn TurnInbox,
    drive: TurnDrive,
    execution: TurnExecution,
    plan: TurnPlan,
    detacher: Option<std::sync::Arc<dyn crate::engine::tool_detach::ToolDetacher>>,
) -> Result<DriveOutcome> {
    // The host's own loop replaces the reason/act loop below; everything
    // around the turn (lease, inbox, recovery) stays the same.
    #[cfg(feature = "turn-loop")]
    if let Some(turn_loop) = adapter.turn_loop() {
        let outcome = Box::pin(super::custom_loop::drive_custom(
            adapter,
            inbox,
            drive,
            execution,
            plan,
            detacher,
            turn_loop.as_ref(),
        ))
        .await;
        return retry_later_when_parked(outcome);
    }
    // Messages jobs are native-only. Portable hosts must not create a Tokio
    // timer merely to run an ordinary turn under their injected runtime.
    #[cfg(target_arch = "wasm32")]
    let result = Box::pin(drive_turn_inner(
        adapter, inbox, drive, execution, plan, detacher,
    ))
    .await;
    #[cfg(not(target_arch = "wasm32"))]
    let result = {
        let jobs = super::async_results::Jobs::default();
        // Box before crossing the async boundary. A foreground child turn
        // is polled inside its parent's tool call on the same worker stack.
        let work = Box::pin(drive_turn_inner(
            adapter,
            inbox,
            drive.clone(),
            execution,
            plan,
            detacher,
            &jobs,
        ));
        let result = jobs.maintain(work).await;
        if let Some(turn) = jobs.current() {
            let cleanup = if matches!(result, Ok(DriveOutcome::HandedOff)) {
                turn.suspend().await
            } else {
                turn.finish(adapter, &drive.reason_input(1, None)).await
            };
            if matches!(
                result,
                Ok(DriveOutcome::Completed(_) | DriveOutcome::Suspended(_))
            ) {
                cleanup?;
            }
        }
        result
    };
    retry_later_when_parked(result)
}

fn retry_later_when_parked(result: Result<DriveOutcome>) -> Result<DriveOutcome> {
    match result {
        Err(error) if everruns_contracts::durable_retry::is_parked(&error) => {
            Ok(DriveOutcome::RetryLater)
        }
        other => other,
    }
}

/// What a drive adds up for its [`TurnResult`], and how a finished model step
/// or tool batch moves the turn on. Shared by the built-in loop and a host's
/// own ([`TurnLoop`](crate::host::TurnLoop)), so limits, completion checks,
/// late input and parking cannot differ between them.
#[derive(Default)]
pub(super) struct TurnTally {
    iterations: usize,
    pub(super) tool_calls_count: usize,
    reply: crate::conversation::TurnReply,
    /// Input already persisted whose prompt hooks the next reason runs.
    pub(super) prompt_message_ids: Vec<MessageId>,
    /// The client-side calls the last act left for the caller to run.
    client_tool_calls: Vec<ToolCall>,
}

impl TurnTally {
    /// Settle a finished reason: what it means for the turn, the input that
    /// arrived meanwhile, and the lifecycle effects of the decision.
    pub(super) async fn settle_reason<A: RuntimeHostAdapter>(
        &mut self,
        lifecycle: &RuntimeSessionLifecycle<A>,
        inbox: &dyn TurnInbox,
        drive: &TurnDrive,
        execution: &mut TurnExecution,
        reason_result: ReasonResult,
    ) -> Result<TurnPlan> {
        self.iterations += reason_result.model_calls() as usize;
        if let Some(counts) = &reason_result.native_counts {
            self.tool_calls_count += counts.tool_calls as usize;
        }
        self.reply
            .push_text(reason_result.said_text(), reason_result.has_tool_calls);

        // Review and atomic drain-or-close are only legal when
        // the engine has no further work and can still accept input.
        let decision = ReasonDecision::decide(execution.state(), &reason_result, Utc::now());
        let finishing = decision == ReasonDecision::CheckCompletion;
        let continued = finishing
            && lifecycle
                .on_turn_finishing(drive, execution.state(), &reason_result)
                .await?
                .is_some();
        let pending = inbox
            .after_reason(drive.session_id, finishing && !continued)
            .await?;
        self.prompt_message_ids.extend(pending.prompt_message_ids);
        if matches!(decision, ReasonDecision::Failed | ReasonDecision::Limit) {
            inbox.close(drive.session_id).await?;
        }
        let transition = execution.advance_reason(
            reason_result,
            decision,
            pending.count + usize::from(continued),
            Utc::now(),
        );
        turn_strategy::perform_effects(lifecycle, transition.effects).await?;
        Ok(transition.plan)
    }

    /// Run one tool batch and settle it.
    pub(super) async fn run_act<A: RuntimeHostAdapter>(
        &mut self,
        adapter: &A,
        inbox: &dyn TurnInbox,
        execution: &mut TurnExecution,
        input: ActInput,
        dispatch: super::runtime_host::ActDispatch,
    ) -> Result<(TurnPlan, ActResult)> {
        let act_result = super::runtime_host::dispatch_act(
            adapter,
            input,
            inbox.tool_batch_steering(),
            dispatch,
        )
        .await?;
        self.reply
            .extend_sent(turn_strategy::sent_texts(&act_result));
        let plan = turn_strategy::advance_after_act(adapter, execution, &act_result).await?;
        if matches!(plan, TurnPlan::WaitForToolResults { .. }) {
            self.client_tool_calls = act_result.client_tool_calls.clone();
        }
        Ok((plan, act_result))
    }

    /// End the turn a terminal engine plan completed.
    pub(super) async fn complete(
        &mut self,
        inbox: &dyn TurnInbox,
        drive: &TurnDrive,
        stop_reason: TurnStopReason,
        error: Option<String>,
    ) -> Result<DriveOutcome> {
        inbox.close(drive.session_id).await?;
        Ok(DriveOutcome::Completed(self.result(
            drive.turn_id,
            stop_reason,
            error,
        )))
    }

    /// Return the turn to the caller, who runs the parked client-side calls
    /// and continues it once their results are recorded; the inbox keeps the
    /// resume state until then. The session has already been marked
    /// `waiting_for_tool_results` by the effect.
    pub(super) async fn park(
        &mut self,
        inbox: &dyn TurnInbox,
        drive: &TurnDrive,
        resume: TurnState,
    ) -> Result<DriveOutcome> {
        inbox
            .park(
                drive.session_id,
                drive.turn_id,
                std::mem::take(&mut self.client_tool_calls),
                resume,
            )
            .await?;
        Ok(DriveOutcome::Suspended(self.result(
            drive.turn_id,
            TurnStopReason::EndTurn,
            None,
        )))
    }

    fn result(
        &mut self,
        turn_id: TurnId,
        stop_reason: TurnStopReason,
        error: Option<String>,
    ) -> TurnResult {
        finish_turn(
            turn_id,
            stop_reason,
            error,
            self.reply.take(),
            self.iterations,
            self.tool_calls_count,
        )
    }
}

async fn drive_turn_inner<A: RuntimeHostAdapter>(
    adapter: &A,
    inbox: &dyn TurnInbox,
    drive: TurnDrive,
    mut execution: TurnExecution,
    mut plan: TurnPlan,
    detacher: Option<std::sync::Arc<dyn crate::engine::tool_detach::ToolDetacher>>,
    #[cfg(not(target_arch = "wasm32"))] jobs: &super::async_results::Jobs,
) -> Result<DriveOutcome> {
    let TurnDrive {
        session_id,
        org_id,
        input_message_id,
        ..
    } = drive;

    // Host-side bookkeeping for the returned `TurnResult`. These are
    // summaries of what the host executed, not inputs to any decision.
    let mut tally = TurnTally::default();
    // Steps this drive ran; a hand-off waits for at least one, so a turn
    // always moves forward before it changes holder.
    let mut steps: usize = 0;

    loop {
        let next_is_step = matches!(plan, TurnPlan::ScheduleReason(_) | TurnPlan::ScheduleAct(_));
        if steps > 0 && next_is_step && inbox.should_hand_off() {
            return Ok(DriveOutcome::HandedOff);
        }
        steps += 1;
        match plan {
            TurnPlan::ScheduleReason(_) => {
                let state = execution.state();
                let mut prompt_message_ids = std::mem::take(&mut tally.prompt_message_ids);
                // Iteration boundary: input that arrived during the previous
                // step (or, for wakes, while the session was idle) joins this
                // reason before the LLM call (EVE-681, part A).
                #[cfg(not(target_arch = "wasm32"))]
                if let Some(turn) = jobs.current()
                    && turn
                        .boundary(adapter, inbox, &drive.reason_input(state.iteration, None))
                        .await?
                        .is_break()
                {
                    return Ok(DriveOutcome::HandedOff);
                }
                prompt_message_ids.extend(inbox.take(session_id).await?);
                if state.iteration == 1 {
                    prompt_message_ids.insert(0, input_message_id);
                }
                let mut lifecycle =
                    RuntimeSessionLifecycle::new(adapter.clone(), org_id, session_id);
                let reason_result = run_reason(
                    &mut lifecycle,
                    drive.reason_input(state.iteration, state.previous_response_id.clone()),
                    prompt_message_ids,
                    #[cfg(not(target_arch = "wasm32"))]
                    Some(super::async_results::Step {
                        jobs,
                        count: state.projection.llm_call_count,
                        steering: inbox.tool_batch_steering(),
                    }),
                )
                .await?;

                plan = tally
                    .settle_reason(&lifecycle, inbox, &drive, &mut execution, reason_result)
                    .await?;
            }
            TurnPlan::ScheduleAct(act_plan) => {
                tally.tool_calls_count += act_plan.input.tool_calls.len();
                (plan, _) = tally
                    .run_act(
                        adapter,
                        inbox,
                        &mut execution,
                        act_plan.input,
                        super::runtime_host::ActDispatch {
                            #[cfg(not(target_arch = "wasm32"))]
                            scheduler: jobs.current().map(|turn| turn.scheduler.clone()),
                            detacher: detacher.clone(),
                            ..Default::default()
                        },
                    )
                    .await?;
            }
            TurnPlan::Complete { stop_reason, error } => {
                return tally.complete(inbox, &drive, stop_reason, error).await;
            }
            TurnPlan::WaitForToolResults { resume } => {
                return tally.park(inbox, &drive, resume).await;
            }
        }
    }
}

/// Summarize a terminal engine plan into the public [`TurnResult`].
///
/// The engine reports the stop reason and the carried error; the host supplies
/// the running summaries it accumulated while executing the planned steps. A
/// carried error is the failure signal (it is exactly what the pre-engine state
/// machine kept in `pending_error`), and a failed turn reports no response and
/// no tool calls, matching the engine's terminal-failure mapping.
fn finish_turn(
    turn_id: TurnId,
    stop_reason: TurnStopReason,
    error: Option<String>,
    response: String,
    iterations: usize,
    tool_calls_count: usize,
) -> TurnResult {
    if error.is_some() {
        return TurnResult {
            response: String::new(),
            iterations,
            tool_calls_count: 0,
            success: false,
            error,
            stop_reason,
            turn_id,
        };
    }

    TurnResult {
        response,
        iterations,
        tool_calls_count,
        success: true,
        error: None,
        stop_reason,
        turn_id,
    }
}
