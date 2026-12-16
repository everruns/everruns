//! Resolve session facts for engine decisions and apply lifecycle effects in order.

use crate::Controls;
use crate::engine::{
    ActOutcome, ExecutionTransition, InteractionPolicy, TurnExecution, TurnLifecycleEffect,
    TurnPlan,
};
use crate::host::{RuntimeHostAdapter, RuntimeSessionLifecycle};
use chrono::Utc;
use everruns_contracts::error::Result;
use everruns_contracts::typed_id::{MessageId, SessionId};

/// Apply ordered effects before handing the next plan back to the driver.
pub async fn apply_transition<A: RuntimeHostAdapter>(
    adapter: &A,
    execution: &TurnExecution,
    transition: ExecutionTransition,
) -> Result<TurnPlan> {
    let state = execution.state();
    perform_effects(adapter, state.org_id, state.session_id, transition.effects).await?;
    Ok(transition.plan)
}

/// Resolve the pause hints only when the act actually paused for tool results,
/// so the session fetch happens under exactly the original condition.
async fn resolve_pause_hints<A: RuntimeHostAdapter>(
    adapter: &A,
    org_id: i64,
    session_id: SessionId,
    input_message_id: MessageId,
    outcome: ActOutcome,
) -> Result<InteractionPolicy> {
    if outcome.blocked || !outcome.waiting_for_tool_results {
        return Ok(InteractionPolicy::default());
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
            Ok(InteractionPolicy {
                setup_connection_hint_enabled: flag("setup_connection"),
                url_elicitation_hint_enabled: flag("url_elicitation"),
                ask_user_hint_enabled: flag("ask_user"),
                ..Default::default()
            })
        }
        _ => Ok(InteractionPolicy::default()),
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
                    .on_turn_end(harness_id, agent_id, turn_id, success)
                    .await;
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
fn pending_ask_user_calls_from_slice(
    client_tool_calls: &[everruns_contracts::tool_types::ToolCall],
) -> Vec<(String, serde_json::Value)> {
    client_tool_calls
        .iter()
        .filter(|call| call.name == everruns_contracts::ASK_USER_TOOL_NAME)
        .map(|call| (call.id.clone(), call.arguments.clone()))
        .collect()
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

/// Apply the same client policy for every tool batch.
pub async fn advance_after_act<A: RuntimeHostAdapter>(
    adapter: &A,
    execution: &mut TurnExecution,
    result: &crate::engine::ActResult,
) -> Result<TurnPlan> {
    let state = execution.state();
    let ask_user_calls = pending_ask_user_calls_from_slice(&result.client_tool_calls);
    let outcome = ActOutcome {
        blocked: result.blocked,
        issue_count: result.error_count,
        waiting_for_tool_results: result.waiting_for_tool_results,
        waiting_for_url_elicitation: result.waiting_for_url_elicitation,
        waiting_for_ask_user: !ask_user_calls.is_empty(),
        waiting_for_tool_approval: crate::engine::has_pending_tool_approval(
            &result.client_tool_calls,
        ),
        soft_approval_requested: soft_approval_requested(&result.results),
    };
    let mut policy = resolve_pause_hints(
        adapter,
        state.org_id,
        state.session_id,
        state.input_message_id,
        outcome,
    )
    .await?;
    policy.ask_user_calls = ask_user_calls;
    let transition = execution.after_act(outcome, Utc::now(), policy);
    apply_transition(adapter, execution, transition).await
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
