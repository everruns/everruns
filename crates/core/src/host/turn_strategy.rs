// Thin host I/O wrapper over the pure turn planner in `everruns_core::engine`.
//
// Decision (EVE-840, Sans-IO Turn State epic): the authoritative turn-planning
// brain lives in `everruns_core::engine` as pure, deterministic functions. This
// module is the runtime host's I/O shell around it: it resolves the same facts
// via the adapter *in exactly the same conditions as before* (fetch the session
// only when scheduling an act; read the setup_connection hint only when the act
// paused for tool results), supplies `Utc::now()`, calls the engine planner,
// then performs any returned `TurnLifecycleEffect`s via `RuntimeSessionLifecycle`
// (identical order to the pre-extraction code), and returns the plan. The
// runtime carries no second copy of the planning brain.

use crate::Controls;
use crate::engine::{
    ActOutcome, ActSchedulingFacts, ActivityOutcome, Execution, HostFacts, ReasonResult,
    TurnLifecycleEffect, TurnPlan, TurnState, reason_schedules_act,
};
use crate::host::{RuntimeHostAdapter, RuntimeSessionLifecycle};
use chrono::Utc;
use everruns_contracts::error::{AgentLoopError, Result};
use everruns_contracts::typed_id::{MessageId, SessionId, TurnId};

/// Determine the next host step after an activity finishes.
///
/// The host provides:
/// - `completed_activity`: which phase just finished
/// - `state`: host-carried turn state
/// - `output`: serialized activity output
/// - `pending_user_message_count`: number of queued steering messages already consumed by the host
///
/// The engine owns the semantic decision; this wrapper owns the I/O around it.
/// Hosts translate the returned plan into their own queueing / persistence model.
///
/// Typical host mapping:
/// - `ScheduleReason` => enqueue or invoke a reason phase with the returned state
/// - `ScheduleAct` => enqueue or invoke an act phase with the returned payload
/// - `WaitForToolResults` => persist the resume state until external tool input arrives
/// - `Complete` => mark the host-owned workflow/session turn complete
pub async fn advance_host_execution<A: RuntimeHostAdapter, E: Execution>(
    adapter: &A,
    execution: &mut E,
    completed_activity: &str,
    output: &serde_json::Value,
    pending_user_message_count: usize,
) -> Result<TurnPlan> {
    let state = execution.state().clone();
    match completed_activity {
        "process_input" => {
            let turn_id: Option<TurnId> = output
                .get("turn_id")
                .and_then(|value| value.as_str())
                .and_then(|value| value.parse().ok());
            let transition = execution.advance(
                ActivityOutcome::ProcessInput { turn_id },
                pending_user_message_count,
                Utc::now(),
                HostFacts::default(),
            );
            perform_effects(adapter, state.org_id, state.session_id, transition.effects).await?;
            Ok(transition.plan)
        }
        "reason" => {
            let reason_result: ReasonResult = serde_json::from_value(output.clone())
                .map_err(|error| AgentLoopError::Internal(error.into()))?;

            let act_scheduling = resolve_act_scheduling(adapter, &state, &reason_result).await?;

            let transition = execution.advance(
                ActivityOutcome::Reason(Box::new(reason_result)),
                pending_user_message_count,
                Utc::now(),
                HostFacts {
                    act_scheduling,
                    ..HostFacts::default()
                },
            );
            perform_effects(adapter, state.org_id, state.session_id, transition.effects).await?;
            Ok(transition.plan)
        }
        "act" => {
            let results: Vec<crate::engine::ToolCallResult> = output
                .get("results")
                .cloned()
                .map(serde_json::from_value)
                .transpose()
                .map_err(|error| AgentLoopError::Internal(error.into()))?
                .unwrap_or_default();
            let client_tool_calls: Vec<everruns_contracts::tool_types::ToolCall> = output
                .get("client_tool_calls")
                .cloned()
                .map(serde_json::from_value)
                .transpose()
                .map_err(|error| AgentLoopError::Internal(error.into()))?
                .unwrap_or_default();
            let ask_user_calls = pending_ask_user_calls_from_slice(&client_tool_calls);
            let outcome = ActOutcome {
                blocked: output
                    .get("blocked")
                    .and_then(|value| value.as_bool())
                    .unwrap_or(false),
                // `ActResult::error_count`: failed calls returned to the model.
                issue_count: output
                    .get("error_count")
                    .and_then(|value| value.as_u64())
                    .map_or(0, |count| u32::try_from(count).unwrap_or(u32::MAX)),
                waiting_for_tool_results: output
                    .get("waiting_for_tool_results")
                    .and_then(|value| value.as_bool())
                    .unwrap_or(false),
                waiting_for_url_elicitation: output
                    .get("waiting_for_url_elicitation")
                    .and_then(|value| value.as_bool())
                    .unwrap_or(false),
                waiting_for_ask_user: !ask_user_calls.is_empty(),
                waiting_for_tool_approval: crate::engine::has_pending_tool_approval(
                    &client_tool_calls,
                ),
                soft_approval_requested: soft_approval_requested(&results),
            };

            let hints = resolve_pause_hints(
                adapter,
                state.org_id,
                state.session_id,
                state.input_message_id,
                outcome,
            )
            .await?;

            let transition = execution.advance(
                ActivityOutcome::Act(outcome),
                pending_user_message_count,
                Utc::now(),
                HostFacts {
                    setup_connection_hint_enabled: hints.setup_connection,
                    url_elicitation_hint_enabled: hints.url_elicitation,
                    ask_user_hint_enabled: hints.ask_user,
                    ask_user_calls,
                    ..HostFacts::default()
                },
            );
            perform_effects(adapter, state.org_id, state.session_id, transition.effects).await?;
            Ok(transition.plan)
        }
        other => Err(AgentLoopError::config(format!(
            "Unknown activity type completed: {other}"
        ))),
    }
}

/// Resolve the act-scheduling session facts, fetching the session only when the
/// reason outcome actually schedules an act — the exact condition the
/// pre-extraction planner fetched under.
///
/// Shared by immediate and durable hosts so both resolve the same I/O facts
/// under the same condition.
pub(crate) async fn resolve_act_scheduling<A: RuntimeHostAdapter>(
    adapter: &A,
    state: &TurnState,
    reason_result: &ReasonResult,
) -> Result<Option<ActSchedulingFacts>> {
    if !reason_schedules_act(state, reason_result) {
        return Ok(None);
    }
    let session = adapter
        .session_store(state.org_id)
        .get_session(state.session_id)
        .await?;
    Ok(Some(ActSchedulingFacts {
        blueprint_id: session.as_ref().and_then(|s| s.blueprint_id.clone()),
        // Attach the session's workspace so tool file I/O addresses the
        // (possibly shared) workspace, not the session's own keyspace.
        workspace_id: session.as_ref().map(|s| s.workspace_id),
    }))
}

/// The pause hints a session declares: which kinds of pause its client can
/// actually answer.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct PauseHints {
    pub setup_connection: bool,
    pub url_elicitation: bool,
    /// The client declared it renders `ask_user` question cards. Without it the
    /// turn answers the question with the declared defaults rather than
    /// parking on a card nobody can draw (EVE-1057).
    pub ask_user: bool,
}

/// Resolve the pause hints only when the act actually paused for tool results,
/// so the session fetch happens under exactly the original condition.
pub(crate) async fn resolve_pause_hints<A: RuntimeHostAdapter>(
    adapter: &A,
    org_id: i64,
    session_id: SessionId,
    input_message_id: MessageId,
    outcome: ActOutcome,
) -> Result<PauseHints> {
    if outcome.blocked || !outcome.waiting_for_tool_results {
        return Ok(PauseHints::default());
    }
    match adapter.session_store(org_id).get_session(session_id).await {
        Ok(Some(session)) => {
            // Resolve against this turn's input, not the latest message: a new
            // caller can override older session defaults without changing them.
            let message = adapter
                .message_store()
                .get(session_id, input_message_id)
                .await?;
            let message_hints = message
                .as_ref()
                .and_then(|message| message.controls.as_ref())
                .and_then(|controls| controls.hints.as_ref());
            let hints = Controls::resolve_hints(session.hints.as_ref(), message_hints);
            let flag = |name: &str| {
                hints
                    .get(name)
                    .and_then(|value| value.as_bool())
                    .unwrap_or(false)
            };
            Ok(PauseHints {
                setup_connection: flag("setup_connection"),
                url_elicitation: flag("url_elicitation"),
                ask_user: flag("ask_user"),
            })
        }
        _ => Ok(PauseHints::default()),
    }
}

/// Perform the engine-returned lifecycle effects, in list order, via
/// `RuntimeSessionLifecycle`. The engine never emits — it returns these — so
/// this is the single place the runtime host translates a planning decision
/// into event/status/hook I/O, preserving the exact stream and ordering.
pub(crate) async fn perform_effects<A: RuntimeHostAdapter>(
    adapter: &A,
    org_id: i64,
    session_id: SessionId,
    effects: Vec<TurnLifecycleEffect>,
) -> Result<()> {
    if effects.is_empty() {
        return Ok(());
    }
    let lifecycle = RuntimeSessionLifecycle::new(adapter.clone(), org_id, session_id);
    for effect in effects {
        match effect {
            TurnLifecycleEffect::TurnCompleted {
                input_message_id,
                data,
            } => {
                lifecycle
                    .emit_turn_completed(input_message_id, data)
                    .await?;
            }
            TurnLifecycleEffect::SessionIdled {
                turn_id,
                input_message_id,
                iterations,
                usage,
            } => {
                lifecycle
                    .emit_session_idled(turn_id, input_message_id, iterations, usage)
                    .await?;
            }
            TurnLifecycleEffect::TurnFailedWithDisclosure {
                turn_id,
                input_message_id,
                text,
                user_error,
                disclosure,
            } => {
                lifecycle
                    .turn_failed_with_disclosure(
                        turn_id,
                        input_message_id,
                        &text,
                        user_error.as_ref(),
                        disclosure,
                    )
                    .await?;
            }
            TurnLifecycleEffect::FireTurnEndHooks {
                harness_id,
                agent_id,
                turn_id,
                success,
            } => {
                lifecycle
                    .fire_turn_end_hooks(harness_id, agent_id, turn_id, success)
                    .await;
                #[cfg(feature = "builtins")]
                if success
                    && let Err(error) =
                        super::dreaming::after_turn(adapter.clone(), org_id, session_id, turn_id)
                            .await
                {
                    tracing::debug!(%error, "dreaming not scheduled");
                }
            }
            TurnLifecycleEffect::WaitingForToolResults => {
                lifecycle.waiting_for_tool_results().await?;
            }
            TurnLifecycleEffect::ResolveAskUserUnattended {
                turn_id,
                input_message_id,
                calls,
            } => {
                lifecycle
                    .resolve_ask_user_unattended(turn_id, input_message_id, calls)
                    .await?;
            }
        }
    }
    Ok(())
}

/// The `ask_user` calls an act left pending, as `(tool_call_id, arguments)`.
///
/// Carried to the planner so it can answer them with declared defaults when no
/// client declared it renders questions (EVE-1057). Empty unless the act
/// actually paused on `ask_user`.
pub(crate) fn pending_ask_user_calls(
    act_result: &crate::engine::ActResult,
) -> Vec<(String, serde_json::Value)> {
    pending_ask_user_calls_from_slice(&act_result.client_tool_calls)
}

pub(crate) fn pending_ask_user_calls_from_slice(
    client_tool_calls: &[everruns_contracts::tool_types::ToolCall],
) -> Vec<(String, serde_json::Value)> {
    client_tool_calls
        .iter()
        .filter(|call| call.name == everruns_contracts::ASK_USER_TOOL_NAME)
        .map(|call| (call.id.clone(), call.arguments.clone()))
        .collect()
}

/// True when an act paused on at least one `ask_user` call (EVE-1057).
pub(crate) fn has_pending_ask_user(act_result: &crate::engine::ActResult) -> bool {
    act_result
        .client_tool_calls
        .iter()
        .any(|call| call.name == everruns_contracts::ASK_USER_TOOL_NAME)
}

/// Texts of the messages this act delivered with `send_message`, in call order.
pub(crate) fn sent_texts(act_result: &crate::engine::ActResult) -> Vec<String> {
    act_result
        .results
        .iter()
        .filter(|call| call.success)
        .filter_map(|call| {
            crate::conversation::sent_message(
                &call.tool_call.name,
                &call.tool_call.id,
                &call.tool_call.arguments,
                call.result.result.as_ref(),
            )
        })
        .map(|sent| sent.text)
        .collect()
}

/// Build the planner's [`ActOutcome`] from a completed act, deriving the
/// `ask_user` pause from the client tool calls it left pending (EVE-1057).
pub(crate) fn act_outcome(act_result: &crate::engine::ActResult) -> ActOutcome {
    ActOutcome {
        blocked: act_result.blocked,
        issue_count: act_result.error_count,
        waiting_for_tool_results: act_result.waiting_for_tool_results,
        waiting_for_url_elicitation: act_result.waiting_for_url_elicitation,
        waiting_for_ask_user: has_pending_ask_user(act_result),
        waiting_for_tool_approval: crate::engine::has_pending_tool_approval(
            &act_result.client_tool_calls,
        ),
        soft_approval_requested: soft_approval_requested(&act_result.results),
    }
}

fn soft_approval_requested(results: &[crate::engine::ToolCallResult]) -> bool {
    // ToolResult can carry the approval payload as a text content part. The
    // successful built-in call is the durable signal that the pause was raised.
    results
        .iter()
        .any(|entry| entry.success && entry.tool_call.name == "request_approval")
}

#[cfg(test)]
mod tests {
    use super::soft_approval_requested;
    use crate::engine::ToolCallResult;
    use everruns_contracts::tool_types::{ToolCall, ToolResult};

    fn result(name: &str, success: bool) -> ToolCallResult {
        ToolCallResult {
            tool_call: ToolCall {
                id: "call_1".into(),
                name: name.into(),
                arguments: serde_json::json!({"action": "simulated deployment"}),
            },
            // The built-in payload can be encoded as a content part by the
            // host; the success and tool identity still describe the pause.
            result: ToolResult {
                tool_call_id: "call_1".into(),
                result: Some(serde_json::json!([{"text": "awaiting approval"}])),
                ..ToolResult::default()
            },
            success,
            status: if success { "success" } else { "error" }.into(),
            connection_required: None,
            determinism_fatal: None,
        }
    }

    #[test]
    fn only_successful_approval_calls_end_the_turn() {
        assert!(soft_approval_requested(&[result("request_approval", true)]));
        assert!(!soft_approval_requested(&[result(
            "request_approval",
            false
        )]));
        assert!(!soft_approval_requested(&[result("other_tool", true)]));
    }
}
