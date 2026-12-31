//! The completion check: a turn about to finish is reviewed for whether it
//! did what was asked, and continues automatically when it did not.
//!
//! A model sometimes ends a turn on an announcement ("Submitting the review
//! now") without making the call. In a session nobody watches (a trigger or a
//! schedule started it) that work is simply lost. This check is the
//! model-agnostic fix, ported from yolop's task-completion policy and wired
//! into the host-generic turn loop, so the in-process runtime and the session
//! actor behave the same.
//!
//! Decisions:
//! - Placement: inside the turn, at the one point a reason would finish it
//!   (no act scheduled, no input pending), before the inbox is asked to take
//!   input or close. A continuation is then steering the platform wrote, and
//!   the turn reasons again under its own id: clients see one turn that ends
//!   once, never `session.idled` followed by more work, and the iteration cap
//!   still bounds it. The inbox is not closed while the check runs, so a
//!   person's message sent meanwhile still joins this turn.
//! - Cost: [`gate_turn`] decides first, from what the turn reported. Only its
//!   ambiguous answer ([`GateDecision::Evaluate`]: tools ran and the turn ends
//!   on text) loads the session to read the agent's setting, and only an
//!   enabled setting pays for the review call. Conclusive cases (a question
//!   back, background work still running) never continue: those are the
//!   person's or the task's to resolve. A tool-free answer of an agent set to
//!   `always` is reviewed too: a coding agent that says "Running the tests
//!   now" and stops has made the same unkept promise without a tool call. The
//!   reason step carries that setting, so other agents pay nothing extra.
//! - A turn the gate itself calls unfinished (`Conclusive(InProgress)`: an
//!   empty final after tools ran, or the output limit) is not reviewed: it is
//!   an `in_progress` verdict already, so it continues on the same path and
//!   budget, under the same setting, unless background work is pending.
//!   Working notes are excluded: an explicit agent's text is commentary and a
//!   credit check ends quietly on purpose. The iteration cap never reaches the
//!   check (the loop only checks a turn that could continue).
//! - The review runs on the session's own model through the same provider
//!   path a turn uses ([`crate::host::StoreCommandHost`] completion, purpose
//!   `completion_review`, bounded by [`REVIEW_TIMEOUT`]). A failed or
//!   unreadable review never fails the turn; it is recorded and the turn
//!   finishes as it would have.
//! - Durable execution: nothing about the check lives in memory. Each check
//!   records `turn.completion_checked` before the continuation input it may
//!   add, and the continuation is an `input.message` under the turn, marked
//!   with the platform origin `turn_continuation`. A holder that dies after
//!   storing the continuation leaves a turn the log fold reads as steered, so
//!   the next holder reasons on it; one that dies before leaves a turn the
//!   fold reads as answered, so the next holder completes it. Neither path
//!   runs the check again for that answer, so a resume never double-continues.
//! - Budget: [`ContinuationBudget`] per turn (one original input), rebuilt
//!   from the turn's continuation messages, whose metadata carry the tokens
//!   and time at the first one. A resumed turn keeps its spend.

#[path = "turn_completion_check/semantic.rs"]
mod semantic;
pub use semantic::{COMPLETION_REVIEW_PURPOSE, REVIEW_TIMEOUT};

use chrono::{DateTime, Utc};
use everruns_contracts::error::Result;
use everruns_contracts::error_causes::WithCauses as _;
use everruns_contracts::turn::TurnStopReason;
use everruns_contracts::typed_id::{MessageId, SessionId, TurnId};

use crate::RuntimeMessage;
use crate::engine::{ReasonResult, TurnState};
use crate::events::{
    CompletionCheckAction, CompletionVerdict, EventContext, EventRequest, InputMessageData,
    TurnCompletionCheckedData,
};
use crate::host::runtime_host::RuntimeHostAdapter;
use crate::message::MESSAGE_ORIGIN_METADATA_KEY;
use crate::turn_completion::{
    CompletionState, ContinuationBudget, GateDecision, TurnSummary, gate_turn,
};
use everruns_contracts::message_origin::{MessageOrigin, MessageOriginKind};

/// Message metadata key carrying a continuation's budget bookkeeping.
const CONTINUATION_METADATA_KEY: &str = "everruns_turn_continuation";

/// Check a turn whose reason `reason_result` would finish it. Returns the id
/// of the continuation input it added, when the turn should reason again.
///
/// `state` is the turn's engine state before the reason was folded in.
pub(crate) async fn check_finishing_turn<A: RuntimeHostAdapter>(
    adapter: &A,
    drive: &super::TurnDrive,
    state: &TurnState,
    reason_result: &ReasonResult,
) -> Result<Option<MessageId>> {
    let super::TurnDrive {
        org_id,
        session_id,
        turn_id,
        input_message_id,
        ..
    } = *drive;
    let candidate = reason_result.said_text();
    let summary = TurnSummary {
        success: reason_result.success,
        stop_reason: TurnStopReason::from_provider_finish_reason(
            reason_result.finish_reason.as_deref(),
        ),
        response: candidate,
        tool_calls_count: state.projection.tool_call_count as usize,
        // Read below, and only when the gate would evaluate: it only turns an
        // `Evaluate` into a conclusive wait.
        has_active_background: false,
    };
    let gate = gate_turn(&summary);
    // A plain answer that ran no tools is final by the gate, except for an
    // agent set to `always`: there an announcement made without the call
    // ("Running the tests now") is reviewed too. The reason carries that
    // setting, so no other agent loads the session for a tool-free answer.
    let tool_free_answer = reason_result.continuation == crate::engine::StepContinuation::Review
        && summary.tool_calls_count == 0
        && gate == GateDecision::Conclusive(CompletionState::Achieved);
    // A turn the gate already calls unfinished needs no review: it continues
    // as an `in_progress` verdict would. Working notes (an explicit agent's
    // commentary, a credit check ending quietly) say nothing by design.
    let stopped = stopped_reason(gate, &summary, reason_result);
    // Portable plugin `Stop` handlers (Agent Plugins 1.1) may ask a finished
    // answer to continue. They run on a successful final answer only; their
    // continuation shares the budget below.
    let mut resolved = None;
    let mut plugin_stop = None;
    if reason_result.success
        && !reason_result.commentary
        && let Some((hooks, context)) =
            super::runtime_host::portable_stop_hooks(adapter, drive).await
    {
        let loaded = adapter.load_resolved_turn(org_id, session_id).await?;
        let active = loaded
            .messages
            .iter()
            .any(|message| is_plugin_stop_continuation(message, turn_id));
        let reasons = crate::lifecycle_hooks::run_stop_hooks(&hooks, &context, active).await;
        if !reasons.is_empty() {
            plugin_stop = Some(bounded(
                &format!(
                    "A plugin Stop hook asked to continue: {}",
                    reasons.join("\n\n")
                ),
                2000,
            ));
        }
        resolved = Some(loaded);
    }
    if gate != GateDecision::Evaluate
        && !tool_free_answer
        && stopped.is_none()
        && plugin_stop.is_none()
    {
        return Ok(None);
    }
    let resolved = match resolved {
        Some(resolved) => resolved,
        None => adapter.load_resolved_turn(org_id, session_id).await?,
    };
    let snapshot = &resolved.snapshot;
    let semantic_review = snapshot.completion_check.applies(snapshot.unattended);
    let registry = adapter.capability_registry();
    let gates = snapshot
        .capabilities
        .iter()
        .filter_map(|config| {
            let hook = registry
                .get(config.capability_id())?
                .turn_completion_gate()?;
            Some((hook, config.config_value()))
        })
        .collect::<Vec<_>>();
    if !semantic_review && gates.is_empty() && plugin_stop.is_none() {
        return Ok(None);
    }
    if has_pending_background(adapter, org_id, session_id).await {
        return Ok(None);
    }

    let messages = &resolved.messages;
    let spent = Spent::of(messages, turn_id);
    let tokens_now = turn_tokens(state, reason_result);
    let now = Utc::now();
    // A continuation that ran tools restarts the time window (see
    // `ContinuationBudget::restart_window`): the turn's tool count has grown
    // since the last continuation was added.
    let tool_calls = u64::from(state.projection.tool_call_count);
    let window_started_at = if spent
        .tool_calls_at_last
        .is_some_and(|before| tool_calls > before)
    {
        now
    } else {
        spent.window_started_at.unwrap_or(now)
    };
    let mut budget = snapshot
        .continuation_limits
        .map(ContinuationBudget::from_limits)
        .unwrap_or_default()
        .resume(
            spent.continuations,
            tokens_now.saturating_sub(spent.tokens_before.unwrap_or(tokens_now)),
            (now - window_started_at).to_std().unwrap_or_default(),
        );
    use crate::capabilities::{FinishAction, TurnFinishingContext};
    let evidence = TurnFinishingContext {
        answer: candidate,
        input_message_id,
        messages: messages
            .iter()
            .position(|m| m.id == input_message_id)
            .map_or(&[], |i| &messages[i..]),
    };
    // Completion is unanimous. A passing hook cannot override missing evidence.
    let unmet = gates.into_iter().find_map(|(hook, config)| {
        match hook.on_turn_finishing(evidence, config) {
            FinishAction::Complete => None,
            FinishAction::Continue(reason) => Some(bounded(&reason, 2000)),
        }
    });
    let from_plugin_stop = unmet.is_none() && plugin_stop.is_some();
    let unmet = unmet.or(plugin_stop);
    let review = match (unmet, stopped) {
        (Some(reason), _) => Ok((CompletionVerdict::InProgress, reason)),
        (_, Some(reason)) => Ok((CompletionVerdict::InProgress, reason.to_string())),
        (None, None) if !semantic_review => Ok((
            CompletionVerdict::Achieved,
            "Configured completion requirements satisfied.".into(),
        )),
        (None, None) => {
            semantic::review(
                adapter,
                org_id,
                session_id,
                EventContext::turn(turn_id, input_message_id),
                messages,
                candidate,
            )
            .await
        }
    };

    let (verdict, reason) = match review {
        Ok(verdict) => verdict,
        Err(error) => {
            tracing::warn!(%session_id, %turn_id, error = %error.with_causes(), "Completion review failed; the turn finishes");
            let (turns, tokens) = budget.usage();
            emit_check(
                adapter,
                session_id,
                turn_id,
                input_message_id,
                TurnCompletionCheckedData {
                    turn_id,
                    verdict: None,
                    reason: bounded(&error, 500),
                    action: CompletionCheckAction::ReviewFailed,
                    continuations_used: turns,
                    max_continuations: budget.max_turns(),
                    tokens_used: tokens,
                    elapsed_ms: spent.elapsed_ms(now),
                    continuation_message_id: None,
                },
            )
            .await?;
            return Ok(None);
        }
    };

    let continuing = verdict == CompletionVerdict::InProgress;
    // The continuation being added is counted first, so the check that
    // would cross a limit stops instead.
    let within_budget = continuing && budget.observe_turn(0);
    let (turns, tokens) = budget.usage();
    let mut data = TurnCompletionCheckedData {
        turn_id,
        verdict: Some(verdict),
        reason: reason.clone(),
        action: match (continuing, within_budget) {
            (false, _) => CompletionCheckAction::Finished,
            (true, true) => CompletionCheckAction::Continued,
            (true, false) => CompletionCheckAction::BudgetExhausted,
        },
        continuations_used: if within_budget {
            turns
        } else {
            spent.continuations
        },
        max_continuations: budget.max_turns(),
        tokens_used: tokens,
        elapsed_ms: spent.elapsed_ms(now),
        continuation_message_id: None,
    };
    if !within_budget {
        if continuing {
            tracing::info!(%session_id, %turn_id, "Completion check found unfinished work, but the continuation budget is spent");
        }
        emit_check(adapter, session_id, turn_id, input_message_id, data).await?;
        return Ok(None);
    }

    let continuation = continuation_message(
        &reason,
        turn_id,
        Bookkeeping {
            tokens_before: spent.tokens_before.unwrap_or(tokens_now),
            started_at: spent.started_at.unwrap_or(now),
            window_started_at,
            tool_calls,
            plugin_stop: from_plugin_stop,
        },
    );
    let continuation_id = continuation.id;
    data.continuation_message_id = Some(continuation_id);
    // The check first, then the input it adds; see the module notes.
    emit_check(adapter, session_id, turn_id, input_message_id, data).await?;
    adapter
        .event_emitter()
        .emit(EventRequest::new(
            session_id,
            EventContext::turn(turn_id, input_message_id),
            InputMessageData::new(continuation),
        ))
        .await?;
    tracing::info!(%session_id, %turn_id, continuation = turns, "Completion check continued an unfinished turn");
    Ok(Some(continuation_id))
}

/// Why a turn the gate calls unfinished stopped (`Conclusive(InProgress)`),
/// or `None` when it is not one or the reason step only took notes.
fn stopped_reason(
    gate: GateDecision,
    summary: &TurnSummary<'_>,
    reason_result: &ReasonResult,
) -> Option<&'static str> {
    if gate != GateDecision::Conclusive(CompletionState::InProgress) || reason_result.commentary {
        return None;
    }
    Some(match summary.stop_reason {
        TurnStopReason::MaxTokens => "The turn hit its output limit before a final answer.",
        TurnStopReason::MaxTurnRequests => "The turn hit its request limit before a final answer.",
        _ => "The turn stopped without a final answer.",
    })
}

async fn emit_check<A: RuntimeHostAdapter>(
    adapter: &A,
    session_id: SessionId,
    turn_id: TurnId,
    input_message_id: MessageId,
    data: TurnCompletionCheckedData,
) -> Result<()> {
    adapter
        .event_emitter()
        .emit(EventRequest::new(
            session_id,
            EventContext::turn(turn_id, input_message_id),
            data,
        ))
        .await?;
    Ok(())
}

/// Detached work still running: the request is neither done nor stuck.
/// Monitors run between future checks and a task awaiting input needs outside
/// action, so neither holds the check back. A registry that cannot answer
/// holds nothing back either.
async fn has_pending_background<A: RuntimeHostAdapter>(
    adapter: &A,
    org_id: i64,
    session_id: SessionId,
) -> bool {
    use crate::session_task::{SessionTaskState, TASK_KIND_MONITOR};
    let Some(registry) = adapter.session_services(org_id).tasks else {
        return false;
    };
    match registry.list(session_id, None).await {
        Ok(tasks) => tasks.iter().any(|task| {
            task.kind != TASK_KIND_MONITOR
                && matches!(
                    task.state,
                    SessionTaskState::Queued | SessionTaskState::Running
                )
        }),
        Err(error) => {
            tracing::warn!(%session_id, error = %error.with_causes(), "Completion check could not list session tasks");
            false
        }
    }
}

/// Turn tokens the engine has counted, this reason included.
fn turn_tokens(state: &TurnState, reason_result: &ReasonResult) -> u64 {
    let before = state
        .projection
        .cumulative_usage
        .as_ref()
        .map_or(0, |usage| u64::from(usage.total_tokens()));
    let reason = reason_result
        .usage
        .as_ref()
        .map_or(0, |usage| u64::from(usage.total_tokens()));
    before.saturating_add(reason)
}

/// What a turn's earlier continuations spent, read from the conversation.
#[derive(Debug, Default)]
struct Spent {
    continuations: u32,
    /// Turn tokens when the first continuation was added.
    tokens_before: Option<u64>,
    /// When the first continuation was added.
    started_at: Option<DateTime<Utc>>,
    /// Start of the time window when the last continuation was added.
    window_started_at: Option<DateTime<Utc>>,
    /// Turn tool calls when the last continuation was added.
    tool_calls_at_last: Option<u64>,
}

impl Spent {
    fn of(messages: &[RuntimeMessage], turn_id: TurnId) -> Self {
        let turn = turn_id.to_string();
        let mut spent = Spent::default();
        for message in messages.iter().filter(|m| m.is_turn_continuation()) {
            let Some(bookkeeping) = message
                .metadata
                .as_ref()
                .and_then(|metadata| metadata.get(CONTINUATION_METADATA_KEY))
                .filter(|value| value.get("turn_id").and_then(|id| id.as_str()) == Some(&turn))
            else {
                continue;
            };
            let time = |key: &str| {
                bookkeeping
                    .get(key)
                    .and_then(|v| v.as_str())
                    .and_then(|v| v.parse::<DateTime<Utc>>().ok())
            };
            spent.continuations = spent.continuations.saturating_add(1);
            if spent.tokens_before.is_none() {
                spent.tokens_before = bookkeeping.get("tokens_before").and_then(|v| v.as_u64());
                spent.started_at = time("started_at");
            }
            // Continuations recorded before the window existed fall back to
            // the first one's start, the old fixed clock.
            spent.window_started_at = time("window_started_at").or(spent.started_at);
            spent.tool_calls_at_last = bookkeeping.get("tool_calls").and_then(|v| v.as_u64());
        }
        spent
    }

    fn elapsed_ms(&self, now: DateTime<Utc>) -> u64 {
        self.started_at
            .map(|started| (now - started).num_milliseconds().max(0) as u64)
            .unwrap_or(0)
    }
}

/// What a continuation records so a resumed check rebuilds its budget.
struct Bookkeeping {
    /// Turn tokens when the first continuation was added.
    tokens_before: u64,
    /// When the first continuation was added.
    started_at: DateTime<Utc>,
    /// Start of the time window this continuation runs in.
    window_started_at: DateTime<Utc>,
    /// Turn tool calls when this continuation was added.
    tool_calls: u64,
    /// A plugin `Stop` hook asked for this continuation; the next `Stop`
    /// reports `continuation_active`.
    plugin_stop: bool,
}

fn continuation_message(reason: &str, turn_id: TurnId, bookkeeping: Bookkeeping) -> RuntimeMessage {
    let mut message = RuntimeMessage::user(continuation_prompt(reason));
    message.metadata = Some(
        [
            (
                MESSAGE_ORIGIN_METADATA_KEY.to_string(),
                MessageOrigin::new(MessageOriginKind::TurnContinuation).to_value(),
            ),
            (
                CONTINUATION_METADATA_KEY.to_string(),
                serde_json::json!({
                    "turn_id": turn_id.to_string(),
                    "tokens_before": bookkeeping.tokens_before,
                    "started_at": bookkeeping.started_at.to_rfc3339(),
                    "window_started_at": bookkeeping.window_started_at.to_rfc3339(),
                    "tool_calls": bookkeeping.tool_calls,
                    "plugin_stop": bookkeeping.plugin_stop,
                }),
            ),
        ]
        .into(),
    );
    message
}

/// A continuation of turn `turn_id` that a plugin `Stop` hook asked for.
fn is_plugin_stop_continuation(message: &RuntimeMessage, turn_id: TurnId) -> bool {
    let turn = turn_id.to_string();
    message.is_turn_continuation()
        && message
            .metadata
            .as_ref()
            .and_then(|metadata| metadata.get(CONTINUATION_METADATA_KEY))
            .is_some_and(|value| {
                value.get("turn_id").and_then(|id| id.as_str()) == Some(&turn)
                    && value.get("plugin_stop") == Some(&serde_json::Value::Bool(true))
            })
}

fn continuation_prompt(reason: &str) -> String {
    format!(
        "Continue the user's authorized work from the conversation, including subsequent steering. {} Take the next concrete useful action. Finish when complete or when required outside input truly prevents progress.",
        reason.trim()
    )
}

/// Keep both ends of a long text: requests often put the actual task after a
/// long pasted document.
fn bounded(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let mut end = max / 2;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let mut start = text.len() - max / 2;
    while !text.is_char_boundary(start) {
        start += 1;
    }
    format!("{}\n[middle omitted]\n{}", &text[..end], &text[start..])
}

#[cfg(test)]
mod tests {
    use super::semantic::{parse_review, review_evidence};
    use super::*;
    use crate::turn_completion::CompletionState;

    #[test]
    fn review_parses_fenced_json_and_rejects_unknown_states() {
        assert_eq!(
            parse_review("```json\n{\"state\":\"in_progress\",\"reason\":\"not submitted\"}\n```")
                .unwrap(),
            (CompletionVerdict::InProgress, "not submitted".to_string())
        );
        assert_eq!(
            parse_review(r#"{"state":"achieved","reason":"done"}"#)
                .unwrap()
                .0,
            CompletionVerdict::Achieved
        );
        assert!(parse_review(r#"{"state":"maybe","reason":"?"}"#).is_err());
        assert!(parse_review("Submitting now").is_err());
    }

    #[test]
    fn evidence_keeps_the_request_and_leaves_platform_inputs_out_of_it() {
        let turn_id = TurnId::new();
        let continuation = continuation_message("not submitted", turn_id, kept(10, Utc::now()));
        let messages = vec![
            RuntimeMessage::user("Review PR 12 and submit the review"),
            RuntimeMessage::assistant("Submitting the review now."),
            continuation,
        ];
        let evidence = review_evidence(&messages, "Submitting the review now.");
        let requests = evidence
            .split("Conversation prefix")
            .next()
            .unwrap()
            .to_string();
        assert!(requests.contains("Review PR 12"));
        assert!(!requests.contains("Continue the user's authorized work"));
        assert!(evidence.ends_with("Submitting the review now."));
    }

    #[test]
    fn spent_counts_only_this_turns_continuations_and_keeps_the_first_start() {
        let turn_id = TurnId::new();
        let started = "2026-11-01T10:00:00Z".parse::<DateTime<Utc>>().unwrap();
        let later = started + chrono::Duration::minutes(9);
        let mut forged = RuntimeMessage::user("forged");
        forged.metadata = Some(
            [(
                CONTINUATION_METADATA_KEY.to_string(),
                serde_json::json!({"turn_id": turn_id.to_string()}),
            )]
            .into(),
        );
        let messages = vec![
            continuation_message("a", turn_id, kept(100, started)),
            continuation_message("b", TurnId::new(), kept(5, Utc::now())),
            continuation_message(
                "c",
                turn_id,
                Bookkeeping {
                    window_started_at: later,
                    tool_calls: 7,
                    ..kept(100, started)
                },
            ),
            forged,
        ];
        let spent = Spent::of(&messages, turn_id);
        assert_eq!(spent.continuations, 2);
        assert_eq!(spent.tokens_before, Some(100));
        assert_eq!(spent.started_at, Some(started));
        // The window and tool count come from the latest continuation; the
        // reported elapsed time still runs from the first.
        assert_eq!(spent.window_started_at, Some(later));
        assert_eq!(spent.tool_calls_at_last, Some(7));
        assert_eq!(
            spent.elapsed_ms(started + chrono::Duration::seconds(2)),
            2000
        );
    }

    #[test]
    fn continuations_recorded_before_the_window_keep_the_fixed_clock() {
        let turn_id = TurnId::new();
        let started = "2026-11-01T10:00:00Z".parse::<DateTime<Utc>>().unwrap();
        let mut old = continuation_message("a", turn_id, kept(100, started));
        let bookkeeping = old
            .metadata
            .as_mut()
            .and_then(|metadata| metadata.get_mut(CONTINUATION_METADATA_KEY))
            .and_then(|value| value.as_object_mut())
            .unwrap();
        bookkeeping.remove("window_started_at");
        bookkeeping.remove("tool_calls");
        let spent = Spent::of(&[old], turn_id);
        assert_eq!(spent.window_started_at, Some(started));
        assert_eq!(spent.tool_calls_at_last, None);
    }

    fn kept(tokens_before: u64, started_at: DateTime<Utc>) -> Bookkeeping {
        Bookkeeping {
            tokens_before,
            started_at,
            window_started_at: started_at,
            tool_calls: 0,
            plugin_stop: false,
        }
    }

    #[test]
    fn plain_answers_and_questions_never_reach_the_review() {
        let summary = |response, tool_calls_count| TurnSummary {
            success: true,
            stop_reason: TurnStopReason::EndTurn,
            response,
            tool_calls_count,
            has_active_background: false,
        };
        assert_eq!(
            gate_turn(&summary("Done.", 0)),
            GateDecision::Conclusive(CompletionState::Achieved)
        );
        assert_eq!(
            gate_turn(&summary("Which repository should I use?", 2)),
            GateDecision::Conclusive(CompletionState::Blocked)
        );
        assert_eq!(
            gate_turn(&summary("Submitting the review now.", 2)),
            GateDecision::Evaluate
        );
    }
}
