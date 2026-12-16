// The sans-IO turn planner (EVE-840, Sans-IO Turn State epic).
//
// This is the authoritative turn-planning brain. Every function here is pure and
// deterministic: it reads only its arguments and returns a `TurnPlan` (plus, for
// terminal outcomes, a list of `TurnLifecycleEffect`s the host must perform). It
// never touches a store, socket, process, event bus, or `Utc::now()` — the host
// resolves those facts, passes `now` in, and performs the returned effects.

use super::interaction::{ActDecision, InteractionPolicy};
use crate::engine::{ActInput, ExecutionContext, ReasonResult};
use crate::events::{TokenUsage, TurnCompletedData};
use chrono::{DateTime, Utc};
use everruns_contracts::turn::TurnStopReason;
use everruns_contracts::typed_id::{AgentId, ExecId, HarnessId, MessageId, SessionId, TurnId};
use everruns_contracts::user_facing_error::codes as user_facing_error_codes;
use everruns_contracts::user_facing_error::{
    ErrorDisclosure, UserFacingError, UserFacingErrorContext, classify_runtime_error_message,
};
use serde::{Deserialize, Serialize};
use tracing::info;

/// Host-owned state carried across turn phases.
///
/// A host can persist this between phases or hold it in memory. The type
/// itself is engine-level and has no host or store coupling.
///
/// Hosts are expected to serialize this however they want. `everruns_core::engine`
/// only defines the fields required to resume the next semantic step.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TurnState {
    pub org_id: i64,
    pub session_id: SessionId,
    pub harness_id: HarnessId,
    pub agent_id: Option<AgentId>,
    pub input_message_id: MessageId,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<TurnId>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub previous_response_id: Option<String>,
    #[serde(default = "default_iteration")]
    pub iteration: u32,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub request_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub started_at: Option<DateTime<Utc>>,
    #[serde(flatten)]
    pub projection: TurnProjection,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub time_to_first_token_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub final_message_id: Option<MessageId>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub final_answer_preview: Option<String>,
}

/// Work accounted by the live driver or reconstructed from committed events.
/// Flattened into TurnState so checkpoints retain their wire shape.
#[derive(Default, Debug, Clone, Serialize, Deserialize)]
pub struct TurnProjection {
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub cumulative_usage: Option<TokenUsage>,
    #[serde(default)]
    pub tool_call_count: u32,
    #[serde(default)]
    pub llm_call_count: u32,
    /// Failed tool calls the act phases returned to the model; reported as
    /// `turn.completed.issue_count`.
    #[serde(default)]
    pub issue_count: u32,
}

impl TurnProjection {
    pub(crate) fn record_work(&mut self, models: u32, tools: u32, usage: Option<&TokenUsage>) {
        self.llm_call_count = self.llm_call_count.saturating_add(models);
        self.tool_call_count = self.tool_call_count.saturating_add(tools);
        if let Some(usage) = usage {
            match &mut self.cumulative_usage {
                Some(total) => total.add(usage),
                None => self.cumulative_usage = Some(usage.clone()),
            }
        }
    }
    pub(crate) fn record_issues(&mut self, count: u32) {
        self.issue_count = self.issue_count.saturating_add(count);
    }
}

fn default_iteration() -> u32 {
    1
}

/// Engine-owned act scheduling payload.
///
/// Hosts enqueue or execute this immediately using their own worker model.
#[derive(Debug, Clone)]
pub struct ActPlan {
    pub input: ActInput,
    pub previous_response_id: Option<String>,
    pub iteration: u32,
    pub request_id: Option<String>,
    pub resume_state: Box<TurnState>,
}

/// Generic next-step decision for a host turn.
///
/// This intentionally stops at the semantic boundary:
/// - the engine decides what should happen next
/// - the host decides how to persist, enqueue, retry, or resume it
#[derive(Debug, Clone)]
pub enum TurnPlan {
    ScheduleReason(TurnState),
    ScheduleAct(ActPlan),
    Complete {
        stop_reason: TurnStopReason,
        error: Option<String>,
    },
    WaitForToolResults {
        resume: TurnState,
    },
}

/// A lifecycle side effect the engine decided must be recorded, described as
/// data rather than performed.
///
/// The engine never emits events or fires hooks — it *returns* these, and the
/// host applies them (in list order) through its own lifecycle machinery. This
/// keeps planning deterministic while preserving the exact event stream. These
/// are NOT part of the public [`TurnPlan`]; they travel alongside it.
#[derive(Debug, Clone)]
pub enum TurnLifecycleEffect {
    /// Emit `turn.completed` with the summarized turn fields.
    TurnCompleted {
        input_message_id: MessageId,
        data: TurnCompletedData,
    },
    /// Answer an `ask_user` call the client structurally cannot be asked.
    ///
    /// Emitted instead of parking when the session never declared the
    /// `ask_user` hint — a scheduled run, a trigger, an SDK caller. The host
    /// completes each call with the declared defaults and
    /// `answered_by: "unattended"`, and the turn carries on in the same
    /// iteration (EVE-1057).
    ResolveAskUserUnattended {
        /// The turn that asked, so the completion is filed against it rather
        /// than floating free in the session.
        turn_id: Option<TurnId>,
        input_message_id: MessageId,
        /// The `ask_user` calls to answer, as `(tool_call_id, arguments)`.
        calls: Vec<(String, serde_json::Value)>,
    },
    /// Idle the session and emit `session.idled`.
    SessionIdled {
        turn_id: TurnId,
        input_message_id: MessageId,
        iterations: Option<u32>,
        usage: Option<TokenUsage>,
    },
    /// Fail the turn with the already-disclosure-filtered error, emitting
    /// `turn.failed` + `session.idled`.
    TurnFailedWithDisclosure {
        turn_id: TurnId,
        input_message_id: MessageId,
        text: String,
        user_error: Option<UserFacingError>,
        disclosure: Option<ErrorDisclosure>,
    },
    /// Fire the advisory `turn_end` lifecycle hooks.
    FireTurnEndHooks {
        harness_id: HarnessId,
        agent_id: Option<AgentId>,
        turn_id: TurnId,
        success: bool,
    },
    /// Mark the session `waiting_for_tool_results`.
    WaitingForToolResults,
}

/// Parsed `act` activity output the planner decides over.
#[derive(Debug, Clone, Copy, Default)]
pub struct ActOutcome {
    pub blocked: bool,
    /// A successful soft approval request is the pause; the model must not
    /// reason again and issue another card before the user's next input.
    pub soft_approval_requested: bool,
    /// Tool calls that failed and went back to the model as results. Issues,
    /// not errors: the turn carries on.
    pub issue_count: u32,
    pub waiting_for_tool_results: bool,
    /// The pause is a URL mode elicitation consent card, which only a client
    /// that declared `url_elicitation` can answer.
    pub waiting_for_url_elicitation: bool,
    /// The pause is an `ask_user` question set, which only a client that
    /// declared `ask_user` can answer (EVE-1057).
    pub waiting_for_ask_user: bool,
    /// The pause includes a hard tool-approval request (EVE-1140). Held
    /// whatever the client declared: the gated call already failed closed, and
    /// a person can answer it through the API even when no card is drawn.
    pub waiting_for_tool_approval: bool,
}

fn preview_final_answer(text: &str) -> Option<String> {
    if text.is_empty() {
        return None;
    }

    Some(text.chars().take(2000).collect())
}

impl TurnState {
    fn record_reason(&mut self, reason_result: &ReasonResult) {
        self.projection.record_work(
            reason_result.model_calls(),
            reason_result
                .native_counts
                .as_ref()
                .map_or(reason_result.tool_calls.len() as u32, |counts| {
                    counts.tool_calls
                }),
            reason_result.usage.as_ref(),
        );
        if self.time_to_first_token_ms.is_none() {
            self.time_to_first_token_ms = reason_result.time_to_first_token_ms;
        }
        self.final_message_id = reason_result.output_message_id;
        // An explicit agent's text is working notes, never an answer to preview.
        if !reason_result.commentary {
            self.final_answer_preview = preview_final_answer(&reason_result.text);
        }
        // Replaying a cached native receipt costs no provider request.
        if reason_result.native_counts.is_some() {
            self.iteration = self.projection.llm_call_count.max(1);
        }
    }

    /// Wall-clock duration since `started_at`, measured against the host-supplied
    /// `now` so the calculation stays deterministic.
    fn duration_ms(&self, now: DateTime<Utc>) -> Option<u64> {
        self.started_at
            .map(|started_at| now.signed_duration_since(started_at))
            .and_then(|duration| u64::try_from(duration.num_milliseconds()).ok())
    }
}

fn classify_reason_failure(reason_result: &ReasonResult) -> UserFacingError {
    // The reason atom already classified and disclosure-filtered the failure.
    // Reuse it so the turn.failed event matches what the session message
    // showed; re-classifying strings here could leak past a generic mode.
    if let Some(user_error) = &reason_result.user_facing_error {
        return user_error.clone();
    }

    let from_text =
        classify_runtime_error_message(&reason_result.text, &UserFacingErrorContext::default());

    let Some(error) = reason_result.error.as_deref() else {
        return from_text;
    };

    let from_error = classify_runtime_error_message(error, &UserFacingErrorContext::default());

    if from_error.code == user_facing_error_codes::PROCESSING_ERROR {
        return from_text;
    }

    if from_error.code == from_text.code
        && from_error.fields.is_empty()
        && !from_text.fields.is_empty()
    {
        return from_text;
    }

    from_error
}

/// A reason has one disposition before the host touches the inbox. Only
/// CheckCompletion can be redirected by a review or a last-minute message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReasonDecision {
    Failed,
    Park,
    Limit,
    Act,
    Continue,
    CheckCompletion,
}

impl ReasonDecision {
    pub(crate) fn decide(state: &TurnState, result: &ReasonResult, now: DateTime<Utc>) -> Self {
        if !result.success {
            Self::Failed
        } else if result.waiting_for_tool_results {
            // A remote provider still holds its call open, even at the limit.
            Self::Park
        } else if turn_out_of_time(state, now) || turn_requests_exhausted(state, result) {
            Self::Limit
        } else if result.has_tool_calls {
            Self::Act
        } else if matches!(
            result.continuation,
            super::StepContinuation::Retry | super::StepContinuation::FollowUp
        ) || result.async_tools_pending
        {
            Self::Continue
        } else {
            Self::CheckCompletion
        }
    }
}

/// Longest a turn keeps scheduling model calls. A turn that reaches it ends
/// like one that used its `max_iterations`, at the next reason boundary.
///
/// Decision (2026-12-01): a runaway turn ran four hours and wrote 1,185 model
/// calls (400 MB of events) before anything stopped it. Long work belongs in
/// background tasks or later turns; one turn of two hours is a runaway.
pub const MAX_TURN_DURATION: chrono::TimeDelta = chrono::TimeDelta::hours(2);

/// Tell the model its turn budget up front, in the system prompt.
///
/// Decision (2026-12-09): the wrap-up notice only arrives near a limit, so a
/// model planning long work could not see the budget earlier. The system
/// prompt is stable for the whole turn, so stating the limits there costs no
/// cache churn, unlike a per-call line (which broke Claude message threads,
/// system-message folding and scripted drivers). Agents with no system prompt
/// are left alone: they are bare test or protocol agents.
pub fn state_turn_limits(agent: &mut crate::TurnAgent) {
    if agent.system_prompt.trim().is_empty() || agent.max_iterations == 0 {
        return;
    }
    agent
        .system_prompt
        .push_str(&turn_limits_block(agent.max_iterations));
}

fn turn_limits_block(max_calls: usize) -> String {
    format!(
        "\n\n<turn_limits>\nEach turn can make up to {max_calls} model calls and run for up to {hours} hours. \
         You get a wrap-up notice near either limit. Plan longer work to fit, or continue it in a \
         background task or a later turn.\n</turn_limits>",
        hours = MAX_TURN_DURATION.num_hours(),
    )
}

/// The turn used its model-request budget: `max_iterations` counts reason
/// steps and, since one step can make several provider calls (native tool
/// loops), every model call too. [`plan_after_reason`] adds [`MAX_TURN_DURATION`].
fn turn_requests_exhausted(state: &TurnState, reason_result: &ReasonResult) -> bool {
    let max = reason_result.max_iterations as u32;
    (reason_result.native_counts.is_none() && state.iteration >= max)
        || state
            .projection
            .llm_call_count
            .saturating_add(reason_result.model_calls())
            >= max
}

fn turn_out_of_time(state: &TurnState, now: DateTime<Utc>) -> bool {
    state
        .started_at
        .is_some_and(|started_at| now.signed_duration_since(started_at) >= MAX_TURN_DURATION)
}

impl TurnState {
    /// Begin a fresh turn after the host has recorded and verified its input.
    pub fn started(
        org_id: i64,
        session_id: SessionId,
        harness_id: HarnessId,
        agent_id: Option<AgentId>,
        input_message_id: MessageId,
        turn_id: TurnId,
        now: DateTime<Utc>,
    ) -> Self {
        Self {
            org_id,
            session_id,
            harness_id,
            agent_id,
            input_message_id,
            turn_id: Some(turn_id),
            previous_response_id: None,
            iteration: 1,
            request_id: None,
            started_at: Some(now),
            projection: Default::default(),
            time_to_first_token_ms: None,
            final_message_id: None,
            final_answer_preview: None,
        }
    }
}

/// Compute a reason transition without modifying the caller's checkpoint.
pub fn plan_after_reason(
    state: &TurnState,
    reason_result: ReasonResult,
    pending_user_message_count: usize,
    now: DateTime<Utc>,
) -> (TurnPlan, Vec<TurnLifecycleEffect>) {
    let decision = ReasonDecision::decide(state, &reason_result, now);
    advance_reason(
        &mut state.clone(),
        reason_result,
        decision,
        pending_user_message_count,
        now,
    )
}

/// Commit the decision to the checkpoint exactly once, including on completion.
pub(super) fn advance_reason(
    state: &mut TurnState,
    reason_result: ReasonResult,
    decision: ReasonDecision,
    pending_user_message_count: usize,
    now: DateTime<Utc>,
) -> (TurnPlan, Vec<TurnLifecycleEffect>) {
    // Completion review or inbox delivery may have crossed the deadline.
    // No new work can start then, but an open provider call must still park.
    let decision = match decision {
        ReasonDecision::Act | ReasonDecision::Continue | ReasonDecision::CheckCompletion
            if turn_out_of_time(state, now) =>
        {
            ReasonDecision::Limit
        }
        other => other,
    };
    state.record_reason(&reason_result);
    match decision {
        ReasonDecision::Park => {
            state.previous_response_id = reason_result.response_id;
            state.iteration = state.iteration.saturating_add(1);
            return (
                TurnPlan::WaitForToolResults {
                    resume: state.clone(),
                },
                vec![TurnLifecycleEffect::WaitingForToolResults],
            );
        }
        ReasonDecision::Act => {
            state.previous_response_id = reason_result.response_id;
            let plan = ActPlan {
                input: ActInput {
                    org_id: Some(state.org_id),
                    context: ExecutionContext {
                        session_id: state.session_id,
                        turn_id: state.turn_id.unwrap_or_default(),
                        input_message_id: state.input_message_id,
                        exec_id: ExecId::new(),
                        workspace_id: reason_result.workspace_id,
                        tool_calls_message_id: reason_result.output_message_id,
                    },
                    harness_id: state.harness_id,
                    agent_id: state.agent_id,
                    tool_calls: reason_result.tool_calls,
                    tool_definitions: reason_result.tool_definitions,
                    locale: reason_result.locale,
                    blueprint_id: reason_result.blueprint_id,
                    network_access: reason_result.network_access,
                    // Request-level parallel tool calling preference, carried
                    // from agent config through the reason path (EVE-598).
                    parallel_tool_calls: reason_result.parallel_tool_calls,
                },
                previous_response_id: state.previous_response_id.clone(),
                iteration: state.iteration,
                request_id: state.request_id.clone(),
                resume_state: Box::new(state.clone()),
            };
            return (TurnPlan::ScheduleAct(plan), Vec::new());
        }

        ReasonDecision::Failed | ReasonDecision::Limit => {}
        ReasonDecision::CheckCompletion if pending_user_message_count == 0 => {}
        ReasonDecision::Continue | ReasonDecision::CheckCompletion => {
            if pending_user_message_count > 1 {
                info!(
                    session_id = %state.session_id,
                    pending_user_message_count,
                    "multiple steering messages arrived during turn"
                );
            }

            state.previous_response_id = reason_result.response_id;
            state.iteration = state.iteration.saturating_add(1);
            return (TurnPlan::ScheduleReason(state.clone()), Vec::new());
        }
    }

    let stop_reason = if decision == ReasonDecision::Failed {
        match TurnStopReason::from_provider_finish_reason(reason_result.finish_reason.as_deref()) {
            TurnStopReason::Refusal => TurnStopReason::Refusal,
            _ => TurnStopReason::Error,
        }
    } else if decision == ReasonDecision::Limit
        && (reason_result.has_tool_calls
            || pending_user_message_count > 0
            || reason_result.continuation == super::StepContinuation::Retry
            || reason_result.async_tools_pending)
    {
        TurnStopReason::MaxTurnRequests
    } else {
        TurnStopReason::from_provider_finish_reason(reason_result.finish_reason.as_deref())
    };

    let turn_id = state.turn_id.unwrap_or_default();
    let effects = if reason_result.success {
        completion_effects(
            state,
            turn_id,
            now,
            stop_reason,
            reason_result.finish_reason,
        )
    } else {
        let user_error = classify_reason_failure(&reason_result);
        vec![
            TurnLifecycleEffect::TurnFailedWithDisclosure {
                turn_id,
                input_message_id: state.input_message_id,
                text: reason_result.text,
                user_error: Some(user_error),
                disclosure: reason_result.error_disclosure,
            },
            TurnLifecycleEffect::FireTurnEndHooks {
                harness_id: state.harness_id,
                agent_id: state.agent_id,
                turn_id,
                success: false,
            },
        ]
    };

    (
        TurnPlan::Complete {
            stop_reason,
            error: reason_result.error,
        },
        effects,
    )
}

/// Successful exits have one event order, whether the model answered
/// or a tool requested soft approval.
fn completion_effects(
    state: &TurnState,
    turn_id: TurnId,
    now: DateTime<Utc>,
    stop_reason: TurnStopReason,
    finish_reason: Option<String>,
) -> Vec<TurnLifecycleEffect> {
    vec![
        TurnLifecycleEffect::TurnCompleted {
            input_message_id: state.input_message_id,
            data: TurnCompletedData {
                termination_reason: Some(stop_reason),
                turn_id,
                iterations: state.iteration,
                duration_ms: state.duration_ms(now),
                usage: state.projection.cumulative_usage.clone(),
                input_content: None,
                final_message_id: state.final_message_id,
                final_answer_preview: state.final_answer_preview.clone(),
                time_to_first_token_ms: state.time_to_first_token_ms,
                tool_call_count: Some(state.projection.tool_call_count),
                llm_call_count: Some(state.projection.llm_call_count),
                issue_count: Some(state.projection.issue_count),
                status: Some("completed".to_string()),
                stop_reason: finish_reason,
            },
        },
        TurnLifecycleEffect::SessionIdled {
            turn_id,
            input_message_id: state.input_message_id,
            iterations: Some(state.iteration),
            usage: state.projection.cumulative_usage.clone(),
        },
        TurnLifecycleEffect::FireTurnEndHooks {
            harness_id: state.harness_id,
            agent_id: state.agent_id,
            turn_id,
            success: true,
        },
    ]
}

/// Plan the next step from one decision for the whole batch.
pub fn plan_after_act(
    state: &TurnState,
    now: DateTime<Utc>,
    outcome: ActOutcome,
    policy: InteractionPolicy,
) -> (TurnPlan, Vec<TurnLifecycleEffect>) {
    let decision = policy.decide(outcome);
    if matches!(decision, ActDecision::Blocked | ActDecision::Complete) {
        let stop_reason = TurnStopReason::EndTurn;
        let effects = if decision == ActDecision::Complete {
            completion_effects(
                state,
                state.turn_id.unwrap_or_default(),
                now,
                stop_reason,
                None,
            )
        } else {
            Vec::new()
        };
        return (
            TurnPlan::Complete {
                stop_reason,
                error: None,
            },
            effects,
        );
    }

    let mut next = state.clone();
    next.iteration = next.iteration.saturating_add(1);
    next.projection.record_issues(outcome.issue_count);

    if decision == ActDecision::Park {
        return (
            TurnPlan::WaitForToolResults { resume: next },
            vec![TurnLifecycleEffect::WaitingForToolResults],
        );
    }

    let effects = if decision == ActDecision::AnswerDefaults && !policy.ask_user_calls.is_empty() {
        vec![TurnLifecycleEffect::ResolveAskUserUnattended {
            turn_id: state.turn_id,
            input_message_id: state.input_message_id,
            calls: policy.ask_user_calls,
        }]
    } else {
        Vec::new()
    };

    (TurnPlan::ScheduleReason(next), effects)
}

#[cfg(test)]
mod turn_limits_tests {
    use super::state_turn_limits;
    use crate::TurnAgentBuilder;

    #[test]
    fn states_call_and_time_limits_in_system_prompt() {
        let mut agent = TurnAgentBuilder::new()
            .system_prompt("You help.")
            .max_iterations(40)
            .build();
        state_turn_limits(&mut agent);
        assert!(
            agent
                .system_prompt
                .starts_with("You help.\n\n<turn_limits>")
        );
        assert!(agent.system_prompt.contains("up to 40 model calls"));
        assert!(agent.system_prompt.contains("up to 2 hours"));
        assert!(agent.system_prompt.ends_with("</turn_limits>"));
    }

    #[test]
    fn leaves_agents_without_system_prompt_alone() {
        let mut agent = TurnAgentBuilder::new()
            .system_prompt("")
            .max_iterations(40)
            .build();
        state_turn_limits(&mut agent);
        assert!(agent.system_prompt.is_empty());
    }
}
