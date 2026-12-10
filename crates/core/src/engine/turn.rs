// The sans-IO turn planner (EVE-840, Sans-IO Turn State epic).
//
// This is the authoritative turn-planning brain. Every function here is pure and
// deterministic: it reads only its arguments and returns a `TurnPlan` (plus, for
// terminal outcomes, a list of `TurnLifecycleEffect`s the host must perform). It
// never touches a store, socket, process, event bus, or `Utc::now()` — the host
// resolves those facts, passes `now` in, and performs the returned effects.

use crate::engine::{ActInput, ExecutionContext, ReasonResult};
use crate::events::{TokenUsage, TurnCompletedData};
use chrono::{DateTime, Utc};
use everruns_contracts::turn::TurnStopReason;
use everruns_contracts::typed_id::{
    AgentId, ExecId, HarnessId, MessageId, SessionId, TurnId, WorkspaceId,
};
use everruns_contracts::user_facing_error::codes as user_facing_error_codes;
use everruns_contracts::user_facing_error::{
    ErrorDisclosure, UserFacingError, UserFacingErrorContext, classify_runtime_error_message,
};
use serde::{Deserialize, Serialize};
use tracing::{debug, info};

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
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub time_to_first_token_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub final_message_id: Option<MessageId>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub final_answer_preview: Option<String>,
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

/// Session facts the host pre-resolves for the reason→act scheduling case.
///
/// The host fetches these (from its session store) only when
/// [`reason_schedules_act`] is true, mirroring the original conditional fetch:
/// `blueprint_id` scopes blueprint tool resolution, and `workspace_id` points
/// tool file I/O at the (possibly shared) workspace rather than the session's
/// own keyspace.
#[derive(Debug, Clone, Default)]
pub struct ActSchedulingFacts {
    pub blueprint_id: Option<String>,
    pub workspace_id: Option<WorkspaceId>,
}

/// Typed, parsed activity output the engine plans the next step from.
///
/// The host parses the raw serialized activity output into this before calling
/// [`plan_next_turn`]; unknown activity kinds are rejected by the host, so the
/// engine stays total.
pub enum ActivityOutcome {
    ProcessInput { turn_id: Option<TurnId> },
    // Boxed: `ReasonResult` dwarfs the other variants (clippy::large_enum_variant).
    Reason(Box<ReasonResult>),
    Act(ActOutcome),
}

/// Host-resolved facts the engine needs but cannot fetch itself.
///
/// The host populates only the field relevant to the completed activity, doing
/// I/O in exactly the same conditions as the original planner:
/// `act_scheduling` only when [`reason_schedules_act`] is true, and
/// `setup_connection_hint_enabled` only when the act paused for tool results.
#[derive(Debug, Clone, Default)]
pub struct HostFacts {
    pub act_scheduling: Option<ActSchedulingFacts>,
    pub setup_connection_hint_enabled: bool,
    pub url_elicitation_hint_enabled: bool,
    pub ask_user_hint_enabled: bool,
    /// The `ask_user` calls the act left pending, as `(tool_call_id,
    /// arguments)`. Carried here rather than on [`ActOutcome`], which is `Copy`
    /// and cannot hold them. Empty unless the act paused on `ask_user`.
    pub ask_user_calls: Vec<(String, serde_json::Value)>,
}

fn preview_final_answer(text: &str) -> Option<String> {
    if text.is_empty() {
        return None;
    }

    Some(text.chars().take(2000).collect())
}

fn add_usage(current: &mut Option<TokenUsage>, next: &TokenUsage) {
    match current {
        Some(current) => current.add(next),
        None => *current = Some(next.clone()),
    }
}

impl TurnState {
    pub(crate) fn with_reason_summary(&self, reason_result: &ReasonResult) -> Self {
        let mut next = self.clone();
        next.llm_call_count = next.llm_call_count.saturating_add(
            reason_result
                .native_counts
                .as_ref()
                .map_or(1, |counts| counts.llm_calls),
        );
        next.tool_call_count = next.tool_call_count.saturating_add(
            reason_result
                .native_counts
                .as_ref()
                .map_or(reason_result.tool_calls.len() as u32, |counts| {
                    counts.tool_calls
                }),
        );
        if let Some(usage) = &reason_result.usage {
            add_usage(&mut next.cumulative_usage, usage);
        }
        if next.time_to_first_token_ms.is_none() {
            next.time_to_first_token_ms = reason_result.time_to_first_token_ms;
        }
        next.final_message_id = reason_result.output_message_id;
        // An explicit agent's text is working notes, never an answer to preview.
        if !reason_result.commentary {
            next.final_answer_preview = preview_final_answer(&reason_result.text);
        }
        next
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

/// Does this reason outcome schedule an act phase?
///
/// The host consults this predicate to decide whether to resolve
/// [`ActSchedulingFacts`] (a session fetch) before calling [`plan_after_reason`]
/// — the same condition under which the original planner fetched the session.
/// The reason planner branches on this same function, so the rule has exactly
/// one definition.
pub fn reason_schedules_act(state: &TurnState, reason_result: &ReasonResult) -> bool {
    let max_turn_requests_reached = turn_requests_exhausted(state, reason_result);
    reason_result.has_tool_calls && reason_result.success && !max_turn_requests_reached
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
/// loops), every model call too. Clock-free, so hosts can evaluate it before
/// resolving act facts; [`plan_after_reason`] adds [`MAX_TURN_DURATION`].
fn turn_requests_exhausted(state: &TurnState, reason_result: &ReasonResult) -> bool {
    let max = reason_result.max_iterations as u32;
    (reason_result.native_counts.is_none() && state.iteration >= max)
        || state.with_reason_summary(reason_result).llm_call_count >= max
}

fn turn_out_of_time(state: &TurnState, now: DateTime<Utc>) -> bool {
    state
        .started_at
        .is_some_and(|started_at| now.signed_duration_since(started_at) >= MAX_TURN_DURATION)
}

/// Plan the next host step after an activity finishes.
///
/// The authoritative, deterministic turn-planning entry point. Given the carried
/// [`TurnState`], the parsed [`ActivityOutcome`], the count of queued steering
/// messages, the host-supplied `now`, and any [`HostFacts`] the host pre-resolved,
/// it returns the [`TurnPlan`] together with the [`TurnLifecycleEffect`]s the
/// host must perform (in order). It performs no I/O of its own.
pub fn plan_next_turn(
    state: &TurnState,
    outcome: ActivityOutcome,
    pending_user_message_count: usize,
    now: DateTime<Utc>,
    facts: HostFacts,
) -> (TurnPlan, Vec<TurnLifecycleEffect>) {
    match outcome {
        ActivityOutcome::ProcessInput { turn_id } => {
            (plan_after_process_input(state, turn_id, now), Vec::new())
        }
        ActivityOutcome::Reason(reason_result) => plan_after_reason(
            state,
            *reason_result,
            pending_user_message_count,
            now,
            facts.act_scheduling,
        ),
        ActivityOutcome::Act(outcome) => plan_after_act(
            state,
            now,
            outcome,
            facts.setup_connection_hint_enabled,
            facts.url_elicitation_hint_enabled,
            facts.ask_user_hint_enabled,
            facts.ask_user_calls.clone(),
        ),
    }
}

/// Plan the reason step that follows a completed `process_input` activity.
pub fn plan_after_process_input(
    state: &TurnState,
    turn_id: Option<TurnId>,
    now: DateTime<Utc>,
) -> TurnPlan {
    let next = TurnState {
        turn_id,
        previous_response_id: None,
        iteration: 1,
        started_at: state.started_at.or(Some(now)),
        ..state.clone()
    };
    debug!(session_id = %state.session_id, turn_id = ?turn_id, "planned reason step");
    TurnPlan::ScheduleReason(next)
}

/// Plan the next step after a `reason` activity finishes.
///
/// When [`reason_schedules_act`] holds, `act_scheduling` supplies the session
/// facts the host resolved for the act phase; it is ignored otherwise. A
/// terminal reason outcome returns the lifecycle effects the host must perform;
/// the continuing outcomes return an empty effect list.
pub fn plan_after_reason(
    state: &TurnState,
    reason_result: ReasonResult,
    pending_user_message_count: usize,
    now: DateTime<Utc>,
    act_scheduling: Option<ActSchedulingFacts>,
) -> (TurnPlan, Vec<TurnLifecycleEffect>) {
    // A cached native receipt can re-enter the planner after recovery without
    // another provider request. Its replay must not consume a request iteration.
    let counted_state = reason_result
        .native_counts
        .as_ref()
        .map(|counts| TurnState {
            iteration: state.llm_call_count.saturating_add(counts.llm_calls).max(1),
            ..state.clone()
        });
    let state = counted_state.as_ref().unwrap_or(state);
    let response_id = reason_result.response_id.clone();
    let summarized_state = state.with_reason_summary(&reason_result);
    let max_turn_requests_reached =
        turn_requests_exhausted(state, &reason_result) || turn_out_of_time(state, now);

    // A remote tool loop paused on a tool call (EVE-1124). Checked before
    // anything else: the provider still holds that call open, so neither a
    // steering message nor the iteration cap may end or advance the turn.
    if reason_result.success && reason_result.waiting_for_tool_results {
        let next = TurnState {
            previous_response_id: response_id,
            iteration: state.iteration.saturating_add(1),
            ..summarized_state
        };
        return (
            TurnPlan::WaitForToolResults { resume: next },
            vec![TurnLifecycleEffect::WaitingForToolResults],
        );
    }

    if reason_schedules_act(state, &reason_result) && !max_turn_requests_reached {
        let facts = act_scheduling.unwrap_or_default();
        let plan = ActPlan {
            input: ActInput {
                org_id: Some(state.org_id),
                context: ExecutionContext {
                    session_id: state.session_id,
                    turn_id: state.turn_id.unwrap_or_default(),
                    input_message_id: state.input_message_id,
                    exec_id: ExecId::new(),
                    workspace_id: facts.workspace_id,
                    tool_calls_message_id: reason_result.output_message_id,
                },
                harness_id: state.harness_id,
                agent_id: state.agent_id,
                tool_calls: reason_result.tool_calls,
                tool_definitions: reason_result.tool_definitions,
                locale: reason_result.locale,
                blueprint_id: facts.blueprint_id,
                network_access: reason_result.network_access,
                // Request-level parallel tool calling preference, carried
                // from agent config through the reason path (EVE-598).
                parallel_tool_calls: reason_result.parallel_tool_calls,
            },
            previous_response_id: response_id,
            iteration: state.iteration,
            request_id: state.request_id.clone(),
            resume_state: Box::new(summarized_state),
        };
        return (TurnPlan::ScheduleAct(plan), Vec::new());
    }

    // The generation lost tool calls to truncation and the output-truncation
    // gate retries: the model was told its calls did not run, so it gets
    // another generation even though it asked for nothing runnable. The
    // response id is already cleared, so the retry does not chain onto the
    // cut-off response.
    let retry_truncation = reason_result.success && reason_result.truncation_retry;
    // An explicit agent answered a person only in notes: one more generation,
    // with a reminder to send it (`reason::send_reminder`).
    let remind_to_send = reason_result.success && reason_result.send_reminder;
    if (retry_truncation
        || remind_to_send
        || (reason_result.success
            && (pending_user_message_count > 0 || reason_result.async_tools_pending)))
        && !max_turn_requests_reached
    {
        if pending_user_message_count > 1 {
            info!(
                session_id = %state.session_id,
                pending_user_message_count,
                "multiple steering messages arrived during turn"
            );
        }

        let next = TurnState {
            previous_response_id: response_id,
            iteration: state.iteration.saturating_add(1),
            ..summarized_state
        };
        return (TurnPlan::ScheduleReason(next), Vec::new());
    }

    let stop_reason = if !reason_result.success {
        match TurnStopReason::from_provider_finish_reason(reason_result.finish_reason.as_deref()) {
            TurnStopReason::Refusal => TurnStopReason::Refusal,
            _ => TurnStopReason::Error,
        }
    } else if max_turn_requests_reached
        && (reason_result.has_tool_calls
            || pending_user_message_count > 0
            || reason_result.truncation_retry
            || reason_result.async_tools_pending)
    {
        TurnStopReason::MaxTurnRequests
    } else {
        TurnStopReason::from_provider_finish_reason(reason_result.finish_reason.as_deref())
    };

    let turn_id = state.turn_id.unwrap_or_default();
    let mut effects = Vec::new();

    if reason_result.success {
        effects.push(TurnLifecycleEffect::TurnCompleted {
            input_message_id: state.input_message_id,
            data: TurnCompletedData {
                termination_reason: Some(stop_reason),
                turn_id,
                iterations: state.iteration,
                duration_ms: summarized_state.duration_ms(now),
                usage: summarized_state.cumulative_usage.clone(),
                input_content: None,
                final_message_id: summarized_state.final_message_id,
                final_answer_preview: summarized_state.final_answer_preview.clone(),
                time_to_first_token_ms: summarized_state.time_to_first_token_ms,
                tool_call_count: Some(summarized_state.tool_call_count),
                llm_call_count: Some(summarized_state.llm_call_count),
                issue_count: Some(summarized_state.issue_count),
                status: Some("completed".to_string()),
                stop_reason: reason_result.finish_reason.clone(),
            },
        });
        effects.push(TurnLifecycleEffect::SessionIdled {
            turn_id,
            input_message_id: state.input_message_id,
            iterations: Some(state.iteration),
            usage: summarized_state.cumulative_usage.clone(),
        });
    } else {
        let user_error = classify_reason_failure(&reason_result);
        effects.push(TurnLifecycleEffect::TurnFailedWithDisclosure {
            turn_id,
            input_message_id: state.input_message_id,
            text: reason_result.text.clone(),
            user_error: Some(user_error),
            disclosure: reason_result.error_disclosure,
        });
    }

    // turn_end lifecycle hooks (advisory). Fired once the turn reaches a
    // terminal reason outcome on the strategy path.
    effects.push(TurnLifecycleEffect::FireTurnEndHooks {
        harness_id: state.harness_id,
        agent_id: state.agent_id,
        turn_id,
        success: reason_result.success,
    });

    (
        TurnPlan::Complete {
            stop_reason,
            error: reason_result.error,
        },
        effects,
    )
}

/// Whether an act outcome parks the turn, given the session's pause hints.
///
/// One definition, so every caller pauses on exactly the same conditions.
pub fn act_pauses_turn(
    outcome: ActOutcome,
    setup_connection_hint_enabled: bool,
    url_elicitation_hint_enabled: bool,
    ask_user_hint_enabled: bool,
) -> bool {
    outcome.waiting_for_tool_results
        && if outcome.waiting_for_tool_approval {
            true
        } else if outcome.waiting_for_ask_user {
            ask_user_hint_enabled
        } else {
            setup_connection_hint_enabled
                || (outcome.waiting_for_url_elicitation && url_elicitation_hint_enabled)
        }
}

/// Plan the next step after an `act` activity finishes.
///
/// `setup_connection_hint_enabled` and `url_elicitation_hint_enabled` are the
/// resolved session hints; the host reads them only when the act reported
/// `waiting_for_tool_results`, so passing `false` otherwise matches the original
/// short-circuit exactly.
pub fn plan_after_act(
    state: &TurnState,
    now: DateTime<Utc>,
    outcome: ActOutcome,
    setup_connection_hint_enabled: bool,
    url_elicitation_hint_enabled: bool,
    ask_user_hint_enabled: bool,
    ask_user_calls: Vec<(String, serde_json::Value)>,
) -> (TurnPlan, Vec<TurnLifecycleEffect>) {
    if outcome.blocked {
        return (
            TurnPlan::Complete {
                stop_reason: TurnStopReason::EndTurn,
                error: None,
            },
            Vec::new(),
        );
    }

    if outcome.soft_approval_requested && !outcome.waiting_for_tool_results {
        // The request itself is the pause. Another reason step can repeat it
        // before a person has answered, creating competing approval cards.
        let turn_id = state.turn_id.unwrap_or_default();
        return (
            TurnPlan::Complete {
                stop_reason: TurnStopReason::EndTurn,
                error: None,
            },
            vec![
                TurnLifecycleEffect::TurnCompleted {
                    input_message_id: state.input_message_id,
                    data: TurnCompletedData {
                        termination_reason: Some(TurnStopReason::EndTurn),
                        turn_id,
                        iterations: state.iteration,
                        duration_ms: state.duration_ms(now),
                        usage: state.cumulative_usage.clone(),
                        input_content: None,
                        final_message_id: state.final_message_id,
                        final_answer_preview: state.final_answer_preview.clone(),
                        time_to_first_token_ms: state.time_to_first_token_ms,
                        tool_call_count: Some(state.tool_call_count),
                        llm_call_count: Some(state.llm_call_count),
                        issue_count: Some(state.issue_count),
                        status: Some("completed".to_string()),
                        stop_reason: None,
                    },
                },
                TurnLifecycleEffect::SessionIdled {
                    turn_id,
                    input_message_id: state.input_message_id,
                    iterations: Some(state.iteration),
                    usage: state.cumulative_usage.clone(),
                },
                TurnLifecycleEffect::FireTurnEndHooks {
                    harness_id: state.harness_id,
                    agent_id: state.agent_id,
                    turn_id,
                    success: true,
                },
            ],
        );
    }

    // A pause is only useful if the client on the other end can answer it. A
    // URL elicitation waits on a consent card, so it needs a client that
    // declared it renders one; everything else rides the `setup_connection`
    // hint as before. Without the matching hint the turn continues and the
    // elicitation reaches the user as an ordinary tool result instead.
    // An `ask_user` pause needs its own hint for the same reason: a question
    // nobody can render is not worth holding a turn for (EVE-1057). It does not
    // ride `setup_connection`, because a client can be able to finish a
    // connection setup and still have no way to draw a question.
    //
    // A hard tool-approval request is the exception that pauses regardless of
    // hints (EVE-1140). Continuing would not let the gated call through — it
    // already failed closed — but it would throw away the only chance a person
    // has to approve it, and an API caller can answer without any card.
    let should_pause_for_tool_results = act_pauses_turn(
        outcome,
        setup_connection_hint_enabled,
        url_elicitation_hint_enabled,
        ask_user_hint_enabled,
    );

    let next = TurnState {
        iteration: state.iteration.saturating_add(1),
        issue_count: state.issue_count.saturating_add(outcome.issue_count),
        ..state.clone()
    };

    if should_pause_for_tool_results {
        return (
            TurnPlan::WaitForToolResults { resume: next },
            vec![TurnLifecycleEffect::WaitingForToolResults],
        );
    }

    if outcome.waiting_for_tool_results {
        info!(
            session_id = %state.session_id,
            waiting_for_url_elicitation = outcome.waiting_for_url_elicitation,
            waiting_for_ask_user = outcome.waiting_for_ask_user,
            waiting_for_tool_approval = outcome.waiting_for_tool_approval,
            "no hint declares this client can answer the pause, continuing turn instead"
        );
    }

    // A URL elicitation continuing unanswered reaches the model as an ordinary
    // tool result, which reads correctly. An `ask_user` call would instead sit
    // in the transcript with nothing answering it, so the defaults are applied
    // here and the model is told plainly that nobody could be asked (EVE-1057).
    let effects = if outcome.waiting_for_ask_user && !ask_user_calls.is_empty() {
        vec![TurnLifecycleEffect::ResolveAskUserUnattended {
            turn_id: state.turn_id,
            input_message_id: state.input_message_id,
            calls: ask_user_calls,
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
