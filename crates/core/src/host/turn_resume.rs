//! Resuming a turn from the session's event log, generic over the host.
//!
//! Decision: a turn that has not ended is resumed from the log alone. Its
//! `turn.started`, the agent message whose tool calls its act runs, and a
//! `tool.completed` for every call that finished hold everything needed to
//! pick it up again, so no host persists a wait. [`TurnLogFold`] folds those
//! events into the [`OpenTurn`]; [`resume_plan_from_log`] turns it into the
//! engine state and the act that continue it, which
//! [`drive_turn`](crate::host::drive_turn) then runs.
//!
//! Decision: the fold needs only the log's tail from the last `turn.started`
//! on. A host may read just that tail; events before the last `turn.started`
//! never affect the result, and a tail without one has no open turn.
//!
//! Decision: a turn parked on client-side or approval calls is not special.
//! Once their results are recorded as `tool.completed`, it is an open turn
//! whose act has nothing left to run, and resuming it moves it to its next
//! reason. Hosts therefore need no separate parked-turn store to continue it.
//!
//! Decision: what happens to an unfinished call follows what its tool
//! declares and whether the log shows it started. A call is run again when
//! that is safe: the tool is `Pure` or `Idempotent`, it never ran here
//! (client-side, approval-gated, `ask_user`), the host says it waits on a
//! person ([`WaitsOnPerson`]), or the log has no `tool.started` for it. Every
//! other call reuses its durable result if available, or is settled as
//! `interrupted` with an unknown outcome. A turn cut
//! off outside its act (in a reason, or between steps) reasons again from the
//! log.
//!
//! Decision: a missing `tool.started` proves the call never ran because the
//! act does not run an `AtMostOnce` call until that event is stored (hosts
//! store it before `emit` returns; the worker does not queue it). Logs written
//! before that rule queued the event, so a call cut off within milliseconds of
//! its start on an older worker could read as never started. That needs a
//! crash in that window during the upgrade itself, and workers drain on
//! shutdown, so no log-format marker guards it.
//!
//! Decision: the tool each call is looked up in is the surface a reason on
//! this host would hand its act now (the reason's MCP and host-augmented
//! tools included), not the plain assembled context, so a rerun decision
//! matches what the act will actually run.

use std::collections::HashSet;

use chrono::{DateTime, Utc};
use everruns_contracts::error::Result;
use everruns_contracts::tool_types::{
    ASK_USER_TOOL_NAME, SideEffectClass, ToolCall, ToolDefinition, ToolPolicy,
};
use everruns_contracts::typed_id::{MessageId, SessionId, TurnId};

use crate::ExecutionContext;
use crate::engine::{ActInput, ActPlan, TurnPlan, TurnState};
use crate::events::TurnCompletedData;
use crate::events::{
    Event, EventContext, EventData, EventRequest, ReasonCompletedData, RecoveryMode, TokenUsage,
    ToolCompletedData,
};
use crate::host::runtime_host::{RuntimeHostAdapter, reason_turn_context};
use crate::runtime_context::AssembledTurnContext;

/// A turn a process exit cut off: its unfinished calls and which of them
/// resume does not run again.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct InterruptedToolCalls {
    /// Original admitted input, retained across executor replacement.
    pub input_message_id: MessageId,
    /// The cut-off turn; resuming it keeps this id.
    pub turn_id: TurnId,
    /// The calls without a recorded result, in the order the model made them.
    /// Empty when the turn was cut off outside its act.
    pub tool_calls: Vec<ToolCall>,
    /// The subset of [`tool_calls`](Self::tool_calls) resume does not run
    /// again, because running them twice may not be safe. Resume restores
    /// their durable results when present, or settles them as `interrupted`.
    pub not_rerun: Vec<ToolCall>,
}

/// Whether a tool call waits on a person before it runs (an approval rule
/// the host checks itself), so resume may safely run it again.
pub type WaitsOnPerson = std::sync::Arc<dyn Fn(&ToolCall) -> bool + Send + Sync>;

/// The borrowed form of [`WaitsOnPerson`] the resume functions take.
pub type WaitsOnPersonFn = dyn Fn(&ToolCall) -> bool + Send + Sync;

/// The session's last turn as its log tells it, while it has no terminal
/// event. Built by [`TurnLogFold`].
#[derive(Debug, Clone)]
pub struct OpenTurn {
    trace_metadata: Option<serde_json::Value>,
    session_id: SessionId,
    turn_id: TurnId,
    input_message_id: MessageId,
    started_at: DateTime<Utc>,
    projection: crate::engine::TurnProjection,
    latest_reason_completed: bool,
    final_message_id: Option<MessageId>,
    /// Text of the turn's latest agent message: the answer once `answered`.
    final_text: String,
    /// The tool calls of the turn's latest agent message.
    calls: Vec<ToolCall>,
    /// Calls with a `tool.completed`.
    settled: HashSet<String>,
    /// Calls with a `tool.started`: they may have run.
    started: HashSet<String>,
    /// The latest agent message made no tool calls, and no steering reached
    /// the turn after the reason that wrote it started: the turn has its
    /// answer and only its end is missing.
    answered: bool,
    async_results: bool,
    /// Accepted Messages responses account work before reason.completed can be lost.
    counted_async_messages: HashSet<MessageId>,
    async_response_accounted: bool,
    /// Turn input (steering) reached the log after the turn's latest
    /// `reason.started`, so that reason did not read it.
    steered_since_reason: bool,
    /// The latest reason's agent message is in the log.
    reason_answered: bool,
}

impl OpenTurn {
    pub(crate) fn restore_causal_context<A: RuntimeHostAdapter>(&self, adapter: &A) {
        adapter.event_emitter().restore_turn_context(
            &crate::events::EventContext::turn(self.turn_id, self.input_message_id),
            self.trace_metadata.as_ref(),
        );
    }
    /// The session the turn runs in.
    pub fn session_id(&self) -> SessionId {
        self.session_id
    }

    /// The open turn's id.
    pub fn turn_id(&self) -> TurnId {
        self.turn_id
    }

    /// The message that started the turn.
    pub fn input_message_id(&self) -> MessageId {
        self.input_message_id
    }

    /// Completed reasons, including accepted async responses whose trailing phase event was lost.
    pub fn reasons(&self) -> u32 {
        self.projection.llm_call_count
    }

    /// The token usage the turn's reasons recorded, summed.
    pub fn usage(&self) -> Option<&TokenUsage> {
        self.projection.cumulative_usage.as_ref()
    }

    /// Complete a saved answer without discarding its identity and work summary.
    pub(crate) fn completed_data(&self, now: DateTime<Utc>) -> TurnCompletedData {
        // Output can commit before reason.completed. Its saved answer proves
        // that final phase ran, but its missing usage must not become a partial
        // total presented as the complete turn's usage.
        let calls = self
            .projection
            .llm_call_count
            .saturating_add(u32::from(!self.latest_reason_completed));
        TurnCompletedData {
            turn_id: self.turn_id,
            iterations: calls,
            duration_ms: Some(
                u64::try_from(
                    now.signed_duration_since(self.started_at)
                        .num_milliseconds(),
                )
                .unwrap_or_default(),
            ),
            usage: if self.latest_reason_completed {
                self.projection.cumulative_usage.clone()
            } else {
                None
            },
            final_message_id: self.final_message_id,
            tool_call_count: Some(self.projection.tool_call_count),
            llm_call_count: Some(calls),
            issue_count: Some(self.projection.issue_count),
            status: Some("completed".to_string()),
            ..Default::default()
        }
    }

    /// The answer's text, when [`is_answered`](Self::is_answered).
    pub fn final_text(&self) -> &str {
        &self.final_text
    }

    /// Tool calls the turn made so far.
    pub fn tool_call_count(&self) -> u32 {
        self.projection.tool_call_count
    }

    /// Whether the turn's latest agent message made no tool calls and was
    /// written by a reason that read every steering message the turn got: it
    /// has its answer and only its end is missing, so resuming it would
    /// answer twice.
    pub fn is_answered(&self) -> bool {
        self.answered
    }

    /// The turn's latest agent message made calls, and the `reason.completed`
    /// that follows it is not in the log. No call of it started: an act
    /// starts after that event.
    fn lost_reason_completed(&self) -> bool {
        !self.latest_reason_completed && !self.calls.is_empty() && self.reason_answered
    }

    /// Whether the log shows `call_id` started, so it may have run. A call
    /// without a `tool.started` never ran; see the module notes.
    pub fn may_have_run(&self, call_id: &str) -> bool {
        self.started.contains(call_id)
    }

    /// The calls of the turn's latest agent message without a recorded
    /// result, in the order the model made them.
    pub fn unfinished_calls(&self) -> Vec<ToolCall> {
        self.calls
            .iter()
            .filter(|call| !self.settled.contains(&call.id))
            .cloned()
            .collect()
    }
}

/// Folds a session's events, read forward, into its last turn while that
/// turn is open.
///
/// Feed it the whole log or only its tail from the last `turn.started`; see
/// the module note.
#[derive(Debug, Clone, Default)]
pub struct TurnLogFold {
    open: Option<OpenTurn>,
}

impl TurnLogFold {
    /// An empty fold.
    pub fn new() -> Self {
        Self::default()
    }

    /// Fold every event of `events`, read forward, and return the open turn.
    pub fn from_events(events: impl IntoIterator<Item = Event>) -> Option<OpenTurn> {
        let mut fold = Self::new();
        for event in events {
            fold.observe(event);
        }
        fold.open_turn()
    }

    /// Fold the next event of the log.
    pub fn observe(&mut self, event: Event) {
        let open = &mut self.open;
        let ends = |turn_id: &TurnId| open.as_ref().is_some_and(|turn| turn.turn_id == *turn_id);
        match &event.data {
            EventData::TurnStarted(data) => {
                *open = Some(OpenTurn {
                    trace_metadata: event
                        .metadata
                        .as_ref()
                        .and_then(|metadata| metadata.get("everruns.turn_traceparent"))
                        .and_then(|value| value.as_str())
                        .filter(|value| value.len() == 55)
                        .map(|value| serde_json::json!({"everruns.turn_traceparent":value})),
                    session_id: event.session_id,
                    turn_id: data.turn_id,
                    input_message_id: data.input_message_id,
                    started_at: event.ts,
                    projection: Default::default(),
                    latest_reason_completed: false,
                    final_message_id: None,
                    final_text: String::new(),
                    calls: Vec::new(),
                    async_results: false,
                    counted_async_messages: HashSet::new(),
                    async_response_accounted: false,
                    settled: HashSet::new(),
                    started: HashSet::new(),
                    answered: false,
                    steered_since_reason: false,
                    reason_answered: false,
                });
                return;
            }
            EventData::TurnCompleted(data) if ends(&data.turn_id) => *open = None,
            EventData::TurnFailed(data) if ends(&data.turn_id) => *open = None,
            EventData::TurnCancelled(data) if ends(&data.turn_id) => *open = None,
            EventData::TurnSealed(data) if ends(&data.turn_id) => *open = None,
            // Steering: input without a turn id that joined the open turn.
            // An answer from a reason that started before it does not answer
            // it (chaos harness, EVE-1279): the holder took it for one more
            // reason, committed it as consumed, and died before that reason
            // answered. Read as answered, the survivor completed the turn and
            // the message was never answered. The turn reasons again instead.
            EventData::InputMessage(data) if event.context.turn_id.is_none() => {
                if let Some(turn) = open
                    .as_mut()
                    .filter(|turn| data.message.id != turn.input_message_id)
                {
                    turn.steered_since_reason = true;
                    turn.answered = false;
                }
                return;
            }
            _ => {}
        }
        let Some(turn) = open
            .as_mut()
            .filter(|turn| event.context.turn_id == Some(turn.turn_id))
        else {
            return;
        };
        match event.data {
            // A reason reads the log as it stands when it starts; a restarted
            // one (`reason.recovered`, mode restart) reads it again. A
            // finalized one completes the dead attempt's text, which read
            // only what was there at that attempt's `reason.started`.
            EventData::ReasonStarted(_) => {
                turn.steered_since_reason = false;
                turn.latest_reason_completed = false;
                turn.reason_answered = false;
                turn.async_response_accounted = false;
            }
            EventData::ReasonRecovered(data) if matches!(data.mode, RecoveryMode::Restart) => {
                turn.steered_since_reason = false;
                turn.latest_reason_completed = false;
                turn.reason_answered = false;
                turn.async_response_accounted = false;
            }
            EventData::ReasonCompleted(data) => {
                if !turn.async_response_accounted {
                    turn.projection
                        .record_work(1, data.tool_call_count, data.usage.as_ref());
                }
                turn.latest_reason_completed = true;
            }
            EventData::OutputMessageCompleted(data) => {
                turn.reason_answered = true;
                turn.final_message_id = Some(data.message.id);
                turn.final_text = data.message.text().unwrap_or_default().to_string();
                let async_results = data
                    .message
                    .metadata
                    .as_ref()
                    .is_some_and(|m| m.contains_key("everruns.async_tools_turn"));
                let calls: Vec<_> = data
                    .message
                    .tool_calls()
                    .into_iter()
                    .map(|call| ToolCall {
                        id: call.id.clone(),
                        name: call.name.clone(),
                        arguments: call.arguments.clone(),
                    })
                    .collect();
                if async_results {
                    // The canonical accepted response owns its usage even when a
                    // crash prevents the trailing reason.completed from committing.
                    if turn.counted_async_messages.insert(data.message.id) {
                        turn.projection
                            .record_work(1, calls.len() as u32, data.usage.as_ref());
                    }
                    turn.async_response_accounted = true;
                    turn.latest_reason_completed = true;
                    turn.async_results = true;
                    for call in calls {
                        if !turn.calls.iter().any(|old| old.id == call.id) {
                            turn.calls.push(call);
                        }
                    }
                    turn.answered = turn.unfinished_calls().is_empty()
                        && !turn.steered_since_reason
                        && data
                            .message
                            .metadata
                            .as_ref()
                            .and_then(|m| m.get("everruns.async_tools_pending"))
                            .and_then(serde_json::Value::as_bool)
                            == Some(false);
                } else {
                    turn.calls = calls;
                    turn.answered = turn.calls.is_empty() && !turn.steered_since_reason;
                    turn.settled.clear();
                    turn.started.clear();
                }
            }
            // A completion check's automatic continuation joins the turn like
            // steering: the answer before it does not end the turn, so a turn
            // cut off after the continuation was stored reasons again on it
            // instead of completing on the unfinished answer.
            EventData::InputMessage(data) if data.message.is_turn_continuation() => {
                turn.steered_since_reason = true;
                turn.answered = false;
            }
            EventData::ToolStarted(data) => {
                turn.started.insert(data.tool_call.id);
            }
            EventData::ToolCompleted(data) => {
                if !data.success {
                    turn.projection.record_issues(1);
                }
                turn.settled.insert(data.tool_call_id);
            }
            _ => {}
        }
    }

    /// The last turn, when it has no terminal event.
    pub fn open_turn(self) -> Option<OpenTurn> {
        self.open
    }
}

/// What resume does with an open turn: the calls it runs again, the calls
/// it settles as interrupted, and the context that decision used.
struct ResumeDecision {
    turn: OpenTurn,
    rerun: Vec<ToolCall>,
    not_rerun: Vec<ToolCall>,
    context: AssembledTurnContext,
}

/// Decide what resume does with `turn`. `None` once the turn answered.
async fn decide<A: RuntimeHostAdapter>(
    adapter: &A,
    org_id: i64,
    turn: OpenTurn,
    waits_on_person: Option<&WaitsOnPersonFn>,
) -> Result<Option<ResumeDecision>> {
    if turn.answered {
        return Ok(None);
    }
    let unfinished = turn.unfinished_calls();
    let context =
        reason_turn_context(adapter, org_id, turn.session_id, turn.input_message_id).await?;
    let (rerun, not_rerun) = unfinished.into_iter().partition(|call| {
        !turn.may_have_run(&call.id)
            || reruns(
                call,
                context
                    .turn_agent
                    .tools
                    .iter()
                    .find(|tool| tool.name() == call.name),
                waits_on_person,
            )
    });
    Ok(Some(ResumeDecision {
        turn,
        rerun,
        not_rerun,
        context,
    }))
}

/// `turn`'s unfinished calls and which of them resume does not run again,
/// without writing anything. `None` when the turn already has its answer
/// and only lacks its end.
///
/// # Errors
///
/// A store error when the session's turn context cannot be loaded.
pub async fn interrupted_tool_calls<A: RuntimeHostAdapter>(
    adapter: &A,
    org_id: i64,
    turn: OpenTurn,
    waits_on_person: Option<&WaitsOnPersonFn>,
) -> Result<Option<InterruptedToolCalls>> {
    Ok(decide(adapter, org_id, turn, waits_on_person)
        .await?
        .map(|decision| InterruptedToolCalls {
            input_message_id: decision.turn.input_message_id,
            turn_id: decision.turn.turn_id,
            tool_calls: decision.turn.unfinished_calls(),
            not_rerun: decision.not_rerun,
        }))
}

/// The step that continues `turn`: the engine state it resumes from and the
/// act that runs its rerunnable calls again (no calls when the turn should
/// reason again). Records a durable result or an interruption for each call
/// it does not run again through `adapter.event_emitter()` before returning. `None` when the turn
/// already has its answer and only lacks its end.
///
/// Pass the result to [`resume_entry_plan`] for the plan
/// [`drive_turn`](crate::host::drive_turn) starts from.
///
/// # Errors
///
/// A store error when the session's turn context cannot be loaded, or the
/// settled results cannot be recorded.
pub async fn resume_open_turn<A: RuntimeHostAdapter>(
    adapter: &A,
    org_id: i64,
    turn: OpenTurn,
    waits_on_person: Option<&WaitsOnPersonFn>,
) -> Result<Option<(TurnState, ActPlan)>> {
    turn.restore_causal_context(adapter);
    let Some(ResumeDecision {
        mut turn,
        rerun: tool_calls,
        not_rerun,
        context,
    }) = decide(adapter, org_id, turn, waits_on_person).await?
    else {
        return Ok(None);
    };
    if turn.lost_reason_completed() {
        // The holder died between the message that makes the calls and the
        // `reason.completed` after it. Close that step the way it would have
        // been: uncounted, a first step read as a turn that never reasoned,
        // which reasoned again and told the model its calls were lost.
        let calls = turn.calls.len() as u32;
        turn.projection.record_work(1, calls, None);
        adapter
            .event_emitter()
            .emit(EventRequest::new(
                turn.session_id,
                EventContext::turn(turn.turn_id, turn.input_message_id),
                ReasonCompletedData::success(&turn.final_text, true, calls, None, None),
            ))
            .await?;
    }
    let mut recovered_issues = 0_u32;
    let store = adapter.recovery().durable_tool_result_store;
    for call in &not_rerun {
        let completed = interrupted_completion(store.as_deref(), turn.turn_id, call).await?;
        recovered_issues = recovered_issues.saturating_add(u32::from(!completed.success));
        adapter
            .event_emitter()
            .emit(EventRequest::new(
                turn.session_id,
                EventContext::turn(turn.turn_id, turn.input_message_id),
                completed,
            ))
            .await?;
    }
    let snapshot = &context.snapshot;
    let state = TurnState {
        org_id,
        session_id: turn.session_id,
        harness_id: snapshot.harness_id,
        agent_id: snapshot.agent_id,
        input_message_id: turn.input_message_id,
        turn_id: Some(turn.turn_id),
        // A resumed turn holds no provider-side conversation.
        previous_response_id: None,
        iteration: turn.projection.llm_call_count.max(1),
        request_id: None,
        started_at: Some(turn.started_at),
        projection: {
            let mut projection = turn.projection.clone();
            projection.record_issues(recovered_issues);
            projection
        },
        time_to_first_token_ms: None,
        final_message_id: turn.final_message_id,
        final_answer_preview: None,
    };
    let plan = ActPlan {
        input: ActInput {
            org_id: Some(org_id),
            context: ExecutionContext::new(turn.session_id, turn.turn_id, turn.input_message_id)
                .with_workspace_id(snapshot.workspace_id)
                .next_exec()
                .with_tool_calls_message(turn.final_message_id),
            harness_id: snapshot.harness_id,
            agent_id: snapshot.agent_id,
            tool_calls: if turn.async_results {
                vec![]
            } else {
                tool_calls
            },
            tool_definitions: context.turn_agent.tools.clone(),
            locale: context.resolved_locale.clone(),
            blueprint_id: snapshot.blueprint_id.clone(),
            network_access: context.turn_agent.network_access.clone(),
            parallel_tool_calls: context.turn_agent.parallel_tool_calls,
        },
        previous_response_id: None,
        iteration: state.iteration,
        request_id: None,
        resume_state: Box::new(state.clone()),
    };
    Ok(Some((state, plan)))
}

/// Fold `events` (the session's log, or its tail from the last
/// `turn.started`) and build the step that continues its open turn, as
/// [`resume_open_turn`] does. `None` when the session has no open turn, or
/// its open turn already has its answer.
///
/// `session_id` guards against a log of another session: an open turn of a
/// different session is ignored.
///
/// # Errors
///
/// As [`resume_open_turn`].
pub async fn resume_plan_from_log<A: RuntimeHostAdapter>(
    adapter: &A,
    org_id: i64,
    session_id: SessionId,
    events: Vec<Event>,
    waits_on_person: Option<&WaitsOnPersonFn>,
) -> Result<Option<(TurnState, ActPlan)>> {
    let Some(turn) = TurnLogFold::from_events(events).filter(|turn| turn.session_id == session_id)
    else {
        return Ok(None);
    };
    resume_open_turn(adapter, org_id, turn, waits_on_person).await
}

/// The plan [`drive_turn`](crate::host::drive_turn) resumes a turn with,
/// from [`resume_open_turn`]'s result.
///
/// A turn cut off before its first reason has no act to finish and reasons.
/// Any other turn finishes its act, which may have nothing left to run and
/// only moves the turn to its next reason.
pub fn resume_entry_plan(state: &TurnState, act: ActPlan) -> TurnPlan {
    if state.projection.llm_call_count == 0 {
        TurnPlan::ScheduleReason(state.clone())
    } else {
        TurnPlan::ScheduleAct(act)
    }
}

/// Reuse a settled result before reporting an unknown outcome. A missing
/// or unfinished claim never makes it safe to execute the tool again.
async fn interrupted_completion(
    store: Option<&dyn crate::durability::DurableToolResultStore>,
    turn_id: TurnId,
    call: &ToolCall,
) -> Result<ToolCompletedData> {
    if let Some(store) = store
        && let Some(crate::durability::DurableToolCallStatus::Settled { result_json }) = store
            .get_tool_call_status(&turn_id.to_string(), &call.id)
            .await?
        && let Ok(result) =
            serde_json::from_value::<everruns_contracts::tool_types::ToolResult>(result_json)
        && result.tool_call_id == call.id
    {
        return Ok(
            ToolCompletedData::from_tool_result(call, &result, "error", None).with_fingerprints(
                crate::tool_fingerprint::tool_call_fingerprint(call),
                crate::tool_fingerprint::tool_result_fingerprint(&call.name, &result),
            ),
        );
    }
    let message = format!(
        "tool '{}' was cut off by a restart while it ran; its outcome is unknown \
         and it was not run again, because running it twice may not be safe",
        call.name
    );
    Ok(ToolCompletedData::failure(
        call.id.clone(),
        call.name.clone(),
        "interrupted".to_string(),
        message,
        None,
    ))
}

/// Whether resume may run `call` again. `definition` is its tool in the
/// session's current surface; a call whose tool is gone is not run.
fn reruns(
    call: &ToolCall,
    definition: Option<&ToolDefinition>,
    waits_on_person: Option<&WaitsOnPersonFn>,
) -> bool {
    let Some(definition) = definition else {
        return false;
    };
    // Never ran here: the client runs it, or it waits for a decision first.
    if matches!(
        definition.policy(),
        ToolPolicy::ClientSide | ToolPolicy::RequiresApproval
    ) || call.name == ASK_USER_TOOL_NAME
    {
        return true;
    }
    matches!(
        definition.side_effect_class(),
        SideEffectClass::Pure | SideEffectClass::Idempotent
    ) || waits_on_person.is_some_and(|predicate| predicate(call))
}

#[cfg(test)]
#[path = "turn_resume_tests.rs"]
mod tests;
