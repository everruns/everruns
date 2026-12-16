#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]
//! Pure turn-planner unit tests (EVE-840).
//!
//! These drive the engine as table tests over values — no adapter, store,
//! provider, or clock. They cover the branch outcomes the runtime host relies
//! on (unknown tool, parallel tool batch, completion, failure, cancellation,
//! max-iteration, act pause/continue) plus a serialize → deserialize → plan
//! round-trip proving determinism.

use chrono::{DateTime, Utc};
use everruns_contracts::tool_types::ToolCall;
use everruns_contracts::turn::TurnStopReason;
use everruns_contracts::typed_id::{HarnessId, MessageId, SessionId, TurnId, WorkspaceId};
use everruns_core::engine::{
    ActOutcome, InteractionPolicy, ReasonResult, TurnLifecycleEffect, TurnPlan, TurnState,
    plan_after_act, plan_after_reason,
};
use everruns_core::events::TokenUsage;
use serde_json::json;
use uuid::Uuid;

fn fixed_now() -> DateTime<Utc> {
    DateTime::<Utc>::from_timestamp(1_700_000_000, 0).expect("valid timestamp")
}

fn turn_state() -> TurnState {
    TurnState {
        org_id: 1,
        session_id: SessionId::from_uuid(Uuid::now_v7()),
        harness_id: HarnessId::from_uuid(Uuid::now_v7()),
        agent_id: None,
        input_message_id: MessageId::from_uuid(Uuid::now_v7()),
        turn_id: Some(TurnId::from_uuid(Uuid::now_v7())),
        previous_response_id: None,
        iteration: 1,
        request_id: None,
        started_at: None,
        projection: Default::default(),
        time_to_first_token_ms: None,
        final_message_id: None,
        final_answer_preview: None,
    }
}

fn reason_result() -> ReasonResult {
    ReasonResult {
        workspace_id: None,
        blueprint_id: None,
        native_counts: None,
        async_tools_pending: false,
        success: true,
        text: String::new(),
        commentary: false,
        tool_calls: vec![],
        has_tool_calls: false,
        tool_definitions: vec![],
        max_iterations: 8,
        error: None,
        user_facing_error: None,
        error_disclosure: None,
        usage: None,
        output_message_id: None,
        time_to_first_token_ms: None,
        response_id: None,
        finish_reason: Some("stop".into()),
        locale: None,
        network_access: None,
        parallel_tool_calls: None,
        waiting_for_tool_results: false,
        continuation: Default::default(),
    }
}

fn tool_call(id: &str, name: &str) -> ToolCall {
    ToolCall {
        id: id.into(),
        name: name.into(),
        arguments: json!({}),
    }
}

/// A reason outcome that requests a tool call (even one the executor may not
/// know) schedules an act phase carrying the calls, with the host-resolved
/// blueprint + workspace and no lifecycle effects.
#[test]
fn reason_with_tool_call_schedules_act() {
    let state = turn_state();
    let workspace_id = WorkspaceId::from_uuid(Uuid::now_v7());
    let result = ReasonResult {
        text: "calling an unknown tool".into(),
        blueprint_id: Some("blueprint.private".into()),
        workspace_id: Some(workspace_id),
        tool_calls: vec![tool_call("call_1", "mystery_tool")],
        has_tool_calls: true,
        response_id: Some("resp_1".into()),
        finish_reason: Some("tool_calls".into()),
        parallel_tool_calls: Some(true),
        ..reason_result()
    };

    let (plan, effects) = plan_after_reason(&state, result, 0, fixed_now());
    assert!(effects.is_empty());
    match plan {
        TurnPlan::ScheduleAct(act) => {
            assert_eq!(act.input.tool_calls.len(), 1);
            assert_eq!(act.input.tool_calls[0].name, "mystery_tool");
            assert_eq!(act.input.blueprint_id.as_deref(), Some("blueprint.private"));
            assert_eq!(act.input.context.workspace_id, Some(workspace_id));
            assert_eq!(act.previous_response_id.as_deref(), Some("resp_1"));
            assert_eq!(act.iteration, 1);
            assert_eq!(act.input.parallel_tool_calls, Some(true));
        }
        other => panic!("expected ScheduleAct, got {other:?}"),
    }
}

/// A parallel batch of tool calls threads through into one act phase intact.
#[test]
fn reason_with_parallel_tool_batch_schedules_single_act() {
    let state = turn_state();
    let result = ReasonResult {
        text: "parallel work".into(),
        tool_calls: vec![
            tool_call("call_a", "search"),
            tool_call("call_b", "read"),
            tool_call("call_c", "write"),
        ],
        has_tool_calls: true,
        finish_reason: Some("tool_calls".into()),
        ..reason_result()
    };

    let (plan, effects) = plan_after_reason(&state, result, 0, fixed_now());
    assert!(effects.is_empty());
    match plan {
        TurnPlan::ScheduleAct(act) => {
            assert_eq!(act.input.tool_calls.len(), 3);
            // Facts absent -> no blueprint/workspace attached.
            assert_eq!(act.input.blueprint_id, None);
            assert_eq!(act.input.context.workspace_id, None);
        }
        other => panic!("expected ScheduleAct, got {other:?}"),
    }
}

/// A successful reason with no tool calls and no pending steering completes the
/// turn and returns the completion lifecycle effects in order.
#[test]
fn reason_success_completes_turn_with_effects() {
    let mut state = turn_state();
    state.started_at = Some(fixed_now() - chrono::Duration::milliseconds(1_234));
    let final_message_id = MessageId::from_uuid(Uuid::now_v7());
    let result = ReasonResult {
        text: "the final answer".into(),
        usage: Some(TokenUsage::new(20, 8)),
        output_message_id: Some(final_message_id),
        time_to_first_token_ms: Some(50),
        finish_reason: Some("stop".into()),
        ..reason_result()
    };

    let (plan, effects) = plan_after_reason(&state, result, 0, fixed_now());
    assert!(matches!(
        plan,
        TurnPlan::Complete {
            stop_reason: TurnStopReason::EndTurn,
            error: None,
        }
    ));
    assert_eq!(effects.len(), 3);
    match &effects[0] {
        TurnLifecycleEffect::TurnCompleted {
            input_message_id,
            data,
        } => {
            assert_eq!(*input_message_id, state.input_message_id);
            assert_eq!(data.final_message_id, Some(final_message_id));
            assert_eq!(
                data.final_answer_preview.as_deref(),
                Some("the final answer")
            );
            assert_eq!(data.llm_call_count, Some(1));
            assert_eq!(data.duration_ms, Some(1_234));
            let usage = data.usage.as_ref().expect("usage aggregated");
            assert_eq!(usage.input_tokens, 20);
            assert_eq!(usage.output_tokens, 8);
        }
        other => panic!("expected TurnCompleted first, got {other:?}"),
    }
    assert!(matches!(
        effects[1],
        TurnLifecycleEffect::SessionIdled { .. }
    ));
    assert!(matches!(
        effects[2],
        TurnLifecycleEffect::FireTurnEndHooks { success: true, .. }
    ));
}

/// A failed reason completes with an error stop reason and returns the
/// turn-failed + turn-end-hook effects (no completion/idle pair).
#[test]
fn reason_failure_completes_with_failure_effect() {
    let state = turn_state();
    let result = ReasonResult {
        native_counts: None,
        success: false,
        text: "budget exhausted".into(),
        has_tool_calls: false,
        error: Some("Budget exhausted".into()),
        finish_reason: None,
        ..reason_result()
    };

    let (plan, effects) = plan_after_reason(&state, result, 0, fixed_now());
    match plan {
        TurnPlan::Complete { stop_reason, error } => {
            assert_eq!(stop_reason, TurnStopReason::Error);
            assert_eq!(error.as_deref(), Some("Budget exhausted"));
        }
        other => panic!("expected Complete, got {other:?}"),
    }
    assert_eq!(effects.len(), 2);
    match &effects[0] {
        TurnLifecycleEffect::TurnFailedWithDisclosure { text, .. } => {
            assert_eq!(text, "budget exhausted");
        }
        other => panic!("expected TurnFailedWithDisclosure, got {other:?}"),
    }
    assert!(matches!(
        effects[1],
        TurnLifecycleEffect::FireTurnEndHooks { success: false, .. }
    ));
}

/// A tool call that failed and went back to the model is an issue, not an
/// error: the turn carries on and completes, and `turn.completed` reports how
/// many issues it absorbed (EVE-1236).
#[test]
fn recovered_tool_failure_completes_the_turn_with_an_issue_count() {
    let state = turn_state();
    let (plan, _) = plan_after_act(
        &state,
        fixed_now(),
        ActOutcome {
            issue_count: 1,
            ..ActOutcome::default()
        },
        InteractionPolicy::default(),
    );
    let next = match plan {
        TurnPlan::ScheduleReason(next) => next,
        other => panic!("a recovered tool failure must not stop the turn, got {other:?}"),
    };
    assert_eq!(next.projection.issue_count, 1);

    // Issues survive a durable round trip of the turn state.
    let next: TurnState =
        serde_json::from_str(&serde_json::to_string(&next).unwrap()).expect("round trip");
    let result = ReasonResult {
        text: "done despite the failed lookup".into(),
        ..reason_result()
    };
    let (plan, effects) = plan_after_reason(&next, result, 0, fixed_now());
    assert!(matches!(
        plan,
        TurnPlan::Complete {
            stop_reason: TurnStopReason::EndTurn,
            error: None,
        }
    ));
    match &effects[0] {
        TurnLifecycleEffect::TurnCompleted { data, .. } => {
            assert_eq!(data.issue_count, Some(1));
            assert_eq!(data.status.as_deref(), Some("completed"));
        }
        other => panic!("expected TurnCompleted, got {other:?}"),
    }
    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, TurnLifecycleEffect::TurnFailedWithDisclosure { .. })),
        "a recovered issue must not fail the turn"
    );
}

/// A turn that stops on a failure is an error, whatever issues preceded it:
/// it emits `turn.failed`, never a `turn.completed` with an issue count.
#[test]
fn fatal_turn_failure_after_issues_is_an_error() {
    let mut state = turn_state();
    state.projection.issue_count = 2;
    let result = ReasonResult {
        success: false,
        text: "provider unavailable".into(),
        error: Some("Provider unavailable".into()),
        ..reason_result()
    };
    let (plan, effects) = plan_after_reason(&state, result, 0, fixed_now());
    assert!(matches!(
        plan,
        TurnPlan::Complete {
            stop_reason: TurnStopReason::Error,
            ..
        }
    ));
    assert!(matches!(
        effects[0],
        TurnLifecycleEffect::TurnFailedWithDisclosure { .. }
    ));
    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, TurnLifecycleEffect::TurnCompleted { .. }))
    );
}

/// A blocked act (host-side cancellation / dependency block) ends the turn with
/// no effects.
#[test]
fn act_blocked_completes_end_turn() {
    let state = turn_state();
    let (plan, effects) = plan_after_act(
        &state,
        fixed_now(),
        ActOutcome {
            issue_count: 0,
            blocked: true,
            soft_approval_requested: false,
            waiting_for_tool_results: false,
            waiting_for_url_elicitation: false,
            waiting_for_ask_user: false,
            waiting_for_tool_approval: false,
        },
        InteractionPolicy::default(),
    );
    assert!(effects.is_empty());
    assert!(matches!(
        plan,
        TurnPlan::Complete {
            stop_reason: TurnStopReason::EndTurn,
            error: None,
        }
    ));
}

#[test]
fn soft_approval_request_ends_the_turn_before_the_model_can_ask_again() {
    let state = turn_state();
    let (plan, effects) = plan_after_act(
        &state,
        fixed_now(),
        ActOutcome {
            soft_approval_requested: true,
            ..ActOutcome::default()
        },
        InteractionPolicy::default(),
    );
    assert!(matches!(plan, TurnPlan::Complete { .. }));
    assert!(matches!(
        effects.as_slice(),
        [
            TurnLifecycleEffect::TurnCompleted { .. },
            TurnLifecycleEffect::SessionIdled { .. },
            TurnLifecycleEffect::FireTurnEndHooks { success: true, .. }
        ]
    ));
}

/// When the iteration budget is already spent, a reason that still wants tools
/// surfaces `MaxTurnRequests` instead of scheduling another act.
#[test]
fn reason_at_max_iterations_surfaces_max_turn_requests() {
    let state = turn_state(); // iteration = 1
    let result = ReasonResult {
        text: "still calling tools".into(),
        tool_calls: vec![tool_call("call_x", "multiply")],
        has_tool_calls: true,
        max_iterations: 1, // reached
        finish_reason: Some("tool_calls".into()),
        ..reason_result()
    };

    let (plan, effects) = plan_after_reason(&state, result, 0, fixed_now());
    assert!(matches!(
        plan,
        TurnPlan::Complete {
            stop_reason: TurnStopReason::MaxTurnRequests,
            error: None,
        }
    ));
    // Terminal: completion + idle + turn-end-hook effects.
    assert_eq!(effects.len(), 3);
}

/// A remote tool loop that paused on a tool call (EVE-1124) parks the turn,
/// even at the iteration cap and with a steering message queued: the provider
/// still holds the call open, so only the pause's answer may advance it.
#[test]
fn reason_waiting_for_tool_results_parks_the_turn() {
    let state = turn_state();
    let result = ReasonResult {
        waiting_for_tool_results: true,
        max_iterations: 1,
        ..reason_result()
    };
    let (plan, effects) = plan_after_reason(&state, result, 1, fixed_now());
    match plan {
        TurnPlan::WaitForToolResults { resume } => {
            assert_eq!(resume.iteration, state.iteration + 1);
        }
        other => panic!("expected WaitForToolResults, got {other:?}"),
    }
    assert!(matches!(
        effects.as_slice(),
        [TurnLifecycleEffect::WaitingForToolResults]
    ));

    // A failed reason never parks.
    let failed = ReasonResult {
        success: false,
        waiting_for_tool_results: true,
        error: Some("boom".into()),
        ..reason_result()
    };
    let (plan, _) = plan_after_reason(&state, failed, 0, fixed_now());
    assert!(matches!(plan, TurnPlan::Complete { .. }));
}

/// An act awaiting tool results pauses only when the setup_connection hint is
/// enabled, emitting the waiting effect and bumping the iteration.
#[test]
fn act_waiting_pauses_when_hint_enabled() {
    let state = turn_state();
    let (plan, effects) = plan_after_act(
        &state,
        fixed_now(),
        ActOutcome {
            issue_count: 0,
            blocked: false,
            soft_approval_requested: false,
            waiting_for_tool_results: true,
            waiting_for_url_elicitation: false,
            waiting_for_ask_user: false,
            waiting_for_tool_approval: false,
        },
        InteractionPolicy {
            setup_connection_hint_enabled: true,
            ..Default::default()
        },
    );
    match plan {
        TurnPlan::WaitForToolResults { resume } => {
            assert_eq!(resume.iteration, 2);
            assert_eq!(resume.turn_id, state.turn_id);
        }
        other => panic!("expected WaitForToolResults, got {other:?}"),
    }
    assert_eq!(effects.len(), 1);
    assert!(matches!(
        effects[0],
        TurnLifecycleEffect::WaitingForToolResults
    ));
}

/// Without the hint, an act awaiting tool results continues to reason instead.
#[test]
fn act_waiting_continues_when_hint_absent() {
    let state = turn_state();
    let (plan, effects) = plan_after_act(
        &state,
        fixed_now(),
        ActOutcome {
            issue_count: 0,
            blocked: false,
            soft_approval_requested: false,
            waiting_for_tool_results: true,
            waiting_for_url_elicitation: false,
            waiting_for_ask_user: false,
            waiting_for_tool_approval: false,
        },
        InteractionPolicy::default(),
    );
    assert!(effects.is_empty());
    match plan {
        TurnPlan::ScheduleReason(next) => assert_eq!(next.iteration, 2),
        other => panic!("expected ScheduleReason, got {other:?}"),
    }
}

/// A URL elicitation consent card is only worth pausing for when the client
/// said it can render one. The `setup_connection` hint does not stand in for
/// that: a client that renders connection cards need not render this one.
#[test]
fn act_waiting_on_a_url_elicitation_pauses_only_on_its_own_hint() {
    let state = turn_state();
    let outcome = ActOutcome {
        issue_count: 0,
        blocked: false,
        soft_approval_requested: false,
        waiting_for_tool_results: true,
        waiting_for_url_elicitation: true,
        waiting_for_ask_user: false,
        waiting_for_tool_approval: false,
    };

    let (plan, effects) = plan_after_act(
        &state,
        fixed_now(),
        outcome,
        InteractionPolicy {
            url_elicitation_hint_enabled: true,
            ..Default::default()
        },
    );
    assert!(matches!(plan, TurnPlan::WaitForToolResults { .. }));
    assert_eq!(effects.len(), 1);

    // No hint for it: the elicitation reaches the user as an ordinary tool
    // result instead of stalling the turn on a card nobody draws.
    let (plan, effects) =
        plan_after_act(&state, fixed_now(), outcome, InteractionPolicy::default());
    assert!(matches!(plan, TurnPlan::ScheduleReason(_)));
    assert!(effects.is_empty());
}

/// EVE-1057: a question nobody can render must not hold the turn.
///
/// Burning a 300-second timeout waiting for a human who structurally is not
/// there — a cron run, a trigger, an SDK caller — is the obvious failure mode
/// of a timed question, so the pause needs a client that declared it can draw
/// one.
#[test]
fn an_ask_user_pause_without_the_hint_continues_the_turn() {
    let state = turn_state();
    let outcome = ActOutcome {
        issue_count: 0,
        blocked: false,
        soft_approval_requested: false,
        waiting_for_tool_results: true,
        waiting_for_url_elicitation: false,
        waiting_for_ask_user: true,
        waiting_for_tool_approval: false,
    };
    let calls = vec![(
        "toolu_ask_1".to_string(),
        serde_json::json!({"questions": [{
            "id": "target", "header": "Target", "question": "Where?",
            "options": [
                {"label": "Staging", "description": "Safe.", "default": true},
                {"label": "Production", "description": "Live."}
            ]
        }]}),
    )];

    // setup_connection is on, which is enough for any other client-side tool.
    // It must not be enough for a question: a client can finish a connection
    // setup and still have no way to render one.
    let (plan, effects) = plan_after_act(
        &state,
        fixed_now(),
        outcome,
        InteractionPolicy {
            setup_connection_hint_enabled: true,
            url_elicitation_hint_enabled: true,
            ask_user_calls: calls,
            ..Default::default()
        },
    );
    match plan {
        TurnPlan::ScheduleReason(_) => {}
        other => panic!("expected the turn to continue, got {other:?}"),
    }
    match effects.as_slice() {
        [TurnLifecycleEffect::ResolveAskUserUnattended { calls, .. }] => {
            assert_eq!(calls.len(), 1);
            assert_eq!(calls[0].0, "toolu_ask_1");
        }
        other => panic!("expected an unattended resolution, got {other:?}"),
    }
}

#[test]
fn an_ask_user_pause_with_the_hint_parks_as_usual() {
    let state = turn_state();
    let outcome = ActOutcome {
        issue_count: 0,
        blocked: false,
        soft_approval_requested: false,
        waiting_for_tool_results: true,
        waiting_for_url_elicitation: false,
        waiting_for_ask_user: true,
        waiting_for_tool_approval: false,
    };
    let calls = vec![(
        "toolu_ask_1".to_string(),
        serde_json::json!({"questions": []}),
    )];

    // The hint is the only thing on, so it is the hint doing the work.
    let (plan, effects) = plan_after_act(
        &state,
        fixed_now(),
        outcome,
        InteractionPolicy {
            ask_user_hint_enabled: true,
            ask_user_calls: calls,
            ..Default::default()
        },
    );
    match plan {
        TurnPlan::WaitForToolResults { .. } => {}
        other => panic!("expected the turn to park, got {other:?}"),
    }
    assert!(
        matches!(
            effects.as_slice(),
            [TurnLifecycleEffect::WaitingForToolResults]
        ),
        "a parked question is answered by the client, not by defaults: {effects:?}"
    );
}

/// The gate is per-pause-kind. A URL elicitation keeps its own behaviour when
/// only the `ask_user` hint is declared.
#[test]
fn the_ask_user_hint_does_not_speak_for_a_url_elicitation() {
    let state = turn_state();
    let outcome = ActOutcome {
        issue_count: 0,
        blocked: false,
        soft_approval_requested: false,
        waiting_for_tool_results: true,
        waiting_for_url_elicitation: true,
        waiting_for_ask_user: false,
        waiting_for_tool_approval: false,
    };
    let (plan, effects) = plan_after_act(
        &state,
        fixed_now(),
        outcome,
        InteractionPolicy {
            ask_user_hint_enabled: true,
            ..Default::default()
        },
    );
    match plan {
        TurnPlan::ScheduleReason(_) => {}
        other => panic!("expected the turn to continue, got {other:?}"),
    }
    assert!(
        effects.is_empty(),
        "no defaults for a URL card: {effects:?}"
    );
}

/// EVE-1140: a hard tool-approval request parks the turn whatever the client
/// declared. The gated call already failed closed; continuing would only throw
/// away the chance for a person to approve it through the API.
#[test]
fn a_tool_approval_pause_holds_without_any_hint() {
    let state = turn_state();
    let outcome = ActOutcome {
        issue_count: 0,
        blocked: false,
        soft_approval_requested: false,
        waiting_for_tool_results: true,
        waiting_for_url_elicitation: false,
        waiting_for_ask_user: false,
        waiting_for_tool_approval: true,
    };
    let (plan, effects) =
        plan_after_act(&state, fixed_now(), outcome, InteractionPolicy::default());
    assert!(matches!(plan, TurnPlan::WaitForToolResults { .. }));
    assert!(matches!(
        effects.as_slice(),
        [TurnLifecycleEffect::WaitingForToolResults]
    ));

    // An `ask_user` call in the same batch rides the same pause rather than
    // being answered unattended underneath a pending approval.
    let outcome = ActOutcome {
        waiting_for_ask_user: true,
        ..outcome
    };
    let calls = vec![(
        "toolu_ask_1".to_string(),
        serde_json::json!({"questions": []}),
    )];
    let (plan, _) = plan_after_act(
        &state,
        fixed_now(),
        outcome,
        InteractionPolicy {
            ask_user_calls: calls,
            ..Default::default()
        },
    );
    assert!(matches!(plan, TurnPlan::WaitForToolResults { .. }));
}

/// `turn.completed` names how the final generation ended, so a turn that ran
/// out of output budget (`length`) is not indistinguishable from one the model
/// finished. No provider reason leaves it unset rather than guessed.
#[test]
fn turn_completed_carries_the_final_generation_stop_reason() {
    for (finish, expected) in [
        (Some("length"), Some("length")),
        (Some("stop"), Some("stop")),
        (None, None),
    ] {
        let result = ReasonResult {
            finish_reason: finish.map(str::to_string),
            ..reason_result()
        };
        let (_, effects) = plan_after_reason(&turn_state(), result, 0, fixed_now());
        let data = effects
            .iter()
            .find_map(|effect| match effect {
                TurnLifecycleEffect::TurnCompleted { data, .. } => Some(data),
                _ => None,
            })
            .expect("turn completes");
        assert_eq!(data.stop_reason.as_deref(), expected, "{finish:?}");
        let json = serde_json::to_value(data).unwrap();
        assert_eq!(json.get("stop_reason").is_some(), expected.is_some());
    }
}

/// A generation that lost its tool calls to truncation, under the `continue`
/// policy, has nothing runnable but still schedules another reason step: the
/// model was told its calls did not run. The retry does not chain onto the
/// cut-off response.
#[test]
fn truncation_retry_without_calls_schedules_another_reason() {
    let mut state = turn_state();
    state.previous_response_id = Some("resp_before".into());
    let result = ReasonResult {
        text: "partial".into(),
        finish_reason: Some("length".into()),
        continuation: everruns_core::engine::StepContinuation::Retry,
        ..reason_result()
    };
    let (plan, effects) = plan_after_reason(&state, result, 0, fixed_now());
    let TurnPlan::ScheduleReason(next) = plan else {
        panic!("expected another reason step, got {plan:?}");
    };
    assert_eq!(next.iteration, 2);
    assert_eq!(next.previous_response_id, None);
    assert!(effects.is_empty());
}

/// An explicit agent that answered a person only in notes reasons once more,
/// with the reminder note in a full (unchained) request.
#[test]
fn send_reminder_schedules_another_reason() {
    let state = turn_state();
    let result = ReasonResult {
        text: "notes the person never saw".into(),
        commentary: true,
        continuation: everruns_core::engine::StepContinuation::FollowUp,
        ..reason_result()
    };
    let (plan, effects) = plan_after_reason(&state, result, 0, fixed_now());
    let TurnPlan::ScheduleReason(next) = plan else {
        panic!("expected another reason step, got {plan:?}");
    };
    assert_eq!(next.iteration, 2);
    assert!(effects.is_empty());
}

/// The reminder never goes past the iteration budget: the turn completes and
/// the channel shows its "finished without a reply" notice.
#[test]
fn send_reminder_at_max_iterations_completes_the_turn() {
    let result = ReasonResult {
        max_iterations: 1,
        commentary: true,
        continuation: everruns_core::engine::StepContinuation::FollowUp,
        ..reason_result()
    };
    let (plan, _) = plan_after_reason(&turn_state(), result, 0, fixed_now());
    assert!(matches!(
        plan,
        TurnPlan::Complete {
            stop_reason: TurnStopReason::EndTurn,
            error: None,
        }
    ));
}

/// Calls that survived the cut run first; the retry happens after the act.
#[test]
fn truncation_retry_with_surviving_calls_schedules_act() {
    let state = turn_state();
    let result = ReasonResult {
        tool_calls: vec![tool_call("call_ok", "read_file")],
        has_tool_calls: true,
        finish_reason: Some("length".into()),
        continuation: everruns_core::engine::StepContinuation::Retry,
        ..reason_result()
    };
    let (plan, _) = plan_after_reason(&state, result, 0, fixed_now());
    let TurnPlan::ScheduleAct(act) = plan else {
        panic!("expected act, got {plan:?}");
    };
    assert_eq!(act.input.tool_calls.len(), 1);
    assert_eq!(act.previous_response_id, None);
}

/// The iteration budget still bounds retries.
#[test]
fn truncation_retry_at_max_iterations_surfaces_max_turn_requests() {
    let state = turn_state(); // iteration = 1
    let result = ReasonResult {
        max_iterations: 1,
        finish_reason: Some("length".into()),
        continuation: everruns_core::engine::StepContinuation::Retry,
        ..reason_result()
    };
    let (plan, _) = plan_after_reason(&state, result, 0, fixed_now());
    assert!(matches!(
        plan,
        TurnPlan::Complete {
            stop_reason: TurnStopReason::MaxTurnRequests,
            error: None,
        }
    ));
}

/// Without the retry flag (`off` policy, or nothing lost) a cut-off answer
/// completes the turn as before, reporting `MaxTokens`.
#[test]
fn truncated_answer_without_retry_completes_the_turn() {
    let result = ReasonResult {
        finish_reason: Some("length".into()),
        ..reason_result()
    };
    let (plan, _) = plan_after_reason(&turn_state(), result, 0, fixed_now());
    assert!(matches!(
        plan,
        TurnPlan::Complete {
            stop_reason: TurnStopReason::MaxTokens,
            error: None,
        }
    ));
}

/// Prod 2026-12-01: one turn ran four hours. A turn past
/// `MAX_TURN_DURATION` that still wants tools ends with `MaxTurnRequests`.
#[test]
fn reason_past_the_turn_time_limit_surfaces_max_turn_requests() {
    let now = fixed_now();
    let result = ReasonResult {
        tool_calls: vec![tool_call("call_x", "multiply")],
        has_tool_calls: true,
        finish_reason: Some("tool_calls".into()),
        ..reason_result()
    };
    let fresh = TurnState {
        started_at: Some(now - chrono::TimeDelta::minutes(5)),
        ..turn_state()
    };
    let (plan, _) = plan_after_reason(&fresh, result.clone(), 0, now);
    assert!(matches!(plan, TurnPlan::ScheduleAct(_)));

    let stale = TurnState {
        started_at: Some(now - everruns_core::engine::MAX_TURN_DURATION),
        ..turn_state()
    };
    let (plan, effects) = plan_after_reason(&stale, result, 0, now);
    assert!(matches!(
        plan,
        TurnPlan::Complete {
            stop_reason: TurnStopReason::MaxTurnRequests,
            error: None,
        }
    ));
    assert_eq!(effects.len(), 3);
}

/// One reason step can make several provider calls (native tool loops);
/// every model call counts against `max_iterations`.
#[test]
fn model_calls_count_against_max_iterations() {
    let state = TurnState {
        iteration: 2,
        projection: everruns_core::engine::TurnProjection {
            llm_call_count: 6,
            ..Default::default()
        },
        ..turn_state()
    };
    let result = ReasonResult {
        tool_calls: vec![tool_call("call_x", "multiply")],
        has_tool_calls: true,
        finish_reason: Some("tool_calls".into()),
        native_counts: Some(everruns_core::engine::NativeExecutionCounts {
            llm_calls: 2,
            tool_calls: 1,
        }),
        ..reason_result() // max_iterations: 8
    };
    let (plan, _) = plan_after_reason(&state, result, 0, fixed_now());
    assert!(matches!(
        plan,
        TurnPlan::Complete {
            stop_reason: TurnStopReason::MaxTurnRequests,
            ..
        }
    ));
}

#[test]
fn intermediate_reply_with_pending_async_delivery_keeps_reasoning() {
    let state = turn_state();
    let result = ReasonResult {
        text: "Answer to the quick question".into(),
        async_tools_pending: true,
        ..reason_result()
    };
    let (plan, effects) = plan_after_reason(&state, result, 0, fixed_now());
    assert!(matches!(plan, TurnPlan::ScheduleReason(_)));
    assert!(
        effects.is_empty(),
        "no turn completion while original-call delivery remains"
    );
}

#[test]
fn replayed_native_receipt_preserves_the_last_request_for_delivery() {
    let state = TurnState {
        iteration: 4,
        projection: everruns_core::engine::TurnProjection {
            llm_call_count: 3,
            ..Default::default()
        },
        ..turn_state()
    };
    let result = ReasonResult {
        native_counts: Some(everruns_core::engine::NativeExecutionCounts {
            llm_calls: 0,
            tool_calls: 0,
        }),
        max_iterations: 4,
        async_tools_pending: true,
        ..reason_result()
    };
    let (plan, effects) = plan_after_reason(&state, result, 0, fixed_now());
    let TurnPlan::ScheduleReason(next) = plan else {
        panic!("receipt replay spent the final request: {plan:?}");
    };
    assert_eq!(next.iteration, 4);
    assert_eq!(next.projection.llm_call_count, 3);
    assert!(effects.is_empty());
}

#[test]
fn hard_approval_holds_a_mixed_batch_before_question_defaults() {
    let outcome = ActOutcome {
        waiting_for_tool_results: true,
        waiting_for_ask_user: true,
        waiting_for_tool_approval: true,
        soft_approval_requested: true,
        ..ActOutcome::default()
    };
    let (plan, effects) = plan_after_act(
        &turn_state(),
        fixed_now(),
        outcome,
        InteractionPolicy {
            ask_user_calls: vec![("question".into(), json!({}))],
            ..Default::default()
        },
    );
    assert!(matches!(plan, TurnPlan::WaitForToolResults { .. }));
    assert!(matches!(
        effects.as_slice(),
        [TurnLifecycleEffect::WaitingForToolResults]
    ));
}

#[test]
fn terminal_checkpoint_counts_native_calls_once_and_matches_completion() {
    use everruns_core::engine::{NativeExecutionCounts, TurnExecution};
    let mut execution = TurnExecution::new(TurnState {
        iteration: 2,
        projection: everruns_core::engine::TurnProjection {
            llm_call_count: 1,
            ..Default::default()
        },
        ..turn_state()
    });
    let reason = ReasonResult {
        native_counts: Some(NativeExecutionCounts {
            llm_calls: 3,
            tool_calls: 2,
        }),
        max_iterations: 4,
        continuation: everruns_core::engine::StepContinuation::Retry,
        ..reason_result()
    };
    let transition = execution.after_reason(reason, 1, fixed_now());
    assert!(matches!(
        transition.plan,
        TurnPlan::Complete {
            stop_reason: TurnStopReason::MaxTurnRequests,
            ..
        }
    ));
    let TurnLifecycleEffect::TurnCompleted { data, .. } = &transition.effects[0] else {
        panic!("expected turn completion");
    };
    let checkpoint = execution.into_state();
    assert_eq!(checkpoint.iteration, 4);
    assert_eq!(checkpoint.projection.llm_call_count, 4);
    assert_eq!(checkpoint.projection.tool_call_count, 2);
    assert_eq!(data.iterations, checkpoint.iteration);
    assert_eq!(
        data.llm_call_count,
        Some(checkpoint.projection.llm_call_count)
    );
    assert_eq!(
        data.tool_call_count,
        Some(checkpoint.projection.tool_call_count)
    );
}

#[test]
fn persisted_receipts_and_turn_checkpoints_keep_their_flat_wire_format() {
    use everruns_core::engine::StepContinuation;
    let mut receipt = serde_json::to_value(reason_result()).unwrap();
    receipt["has_completion_requirements"] = true.into();
    receipt["review_tool_free_answers"] = true.into();
    let reviewed: ReasonResult = serde_json::from_value(receipt.clone()).unwrap();
    assert_eq!(reviewed.continuation, StepContinuation::Review);
    receipt["truncation_retry"] = true.into();
    let retry: ReasonResult = serde_json::from_value(receipt).unwrap();
    assert_eq!(retry.continuation, StepContinuation::Retry);
    assert_eq!(
        serde_json::to_value(retry).unwrap()["truncation_retry"],
        true
    );
    let mut state = turn_state();
    state.projection.llm_call_count = 7;
    let saved = serde_json::to_value(state).unwrap();
    assert_eq!(saved["llm_call_count"], 7);
    assert!(saved.get("projection").is_none());
    assert_eq!(
        serde_json::from_value::<TurnState>(saved)
            .unwrap()
            .projection
            .llm_call_count,
        7
    );
}
