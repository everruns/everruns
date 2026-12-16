//! The log fold and the rerun rule of [`super`].

use crate::events::{OutputMessageCompletedData, TurnCancelledData, TurnStartedData};
use crate::message::RuntimeMessage;

use super::*;

fn call(id: &str) -> ToolCall {
    ToolCall {
        id: id.into(),
        name: "share".into(),
        arguments: serde_json::json!({ "to": id }),
    }
}

/// A turn that asked for `calls`, of which `settled` finished, and that
/// was cancelled when `cancelled`.
fn turn_log(calls: &[&str], settled: &[&str], cancelled: bool) -> (TurnId, Vec<Event>) {
    let session_id = SessionId::new();
    let turn_id = TurnId::new();
    let input_message_id = MessageId::new();
    let context = EventContext::turn(turn_id, input_message_id);
    let mut events = vec![
        Event::new(
            session_id,
            context.clone(),
            TurnStartedData {
                turn_id,
                input_message_id,
                input_content: None,
                agent_id: None,
                agent_name: None,
                agent_description: None,
                origin: None,
            },
        ),
        Event::new(
            session_id,
            context.clone(),
            OutputMessageCompletedData::new(RuntimeMessage::assistant_with_tools(
                "",
                calls.iter().map(|id| call(id)).collect(),
            )),
        ),
    ];
    for id in settled {
        events.push(Event::new(
            session_id,
            context.clone(),
            ToolCompletedData::success(id.to_string(), "share".into(), Vec::new(), None),
        ));
    }
    if cancelled {
        events.push(Event::new(
            session_id,
            context,
            TurnCancelledData {
                turn_id,
                reason: None,
                usage: None,
            },
        ));
    }
    (turn_id, events)
}

fn fold(events: Vec<Event>) -> Option<(TurnId, Vec<ToolCall>)> {
    TurnLogFold::from_events(events)
        .filter(|turn| !turn.is_answered())
        .map(|turn| (turn.turn_id(), turn.unfinished_calls()))
}

#[test]
fn a_turn_without_an_end_reports_its_unfinished_calls() {
    let (turn_id, events) = turn_log(&["a", "b"], &["a"], false);
    assert_eq!(fold(events), Some((turn_id, vec![call("b")])));
}

#[test]
fn an_ended_turn_is_not_interrupted() {
    assert_eq!(fold(turn_log(&["a"], &[], true).1), None);
}

#[test]
fn a_settled_act_without_an_end_reasons_again() {
    let (turn_id, events) = turn_log(&["a"], &["a"], false);
    assert_eq!(fold(events), Some((turn_id, vec![])));
}

#[test]
fn an_answered_turn_without_an_end_is_not_resumed() {
    assert_eq!(fold(turn_log(&[], &[], false).1), None);
}

#[test]
fn async_response_accounting_survives_loss_of_reason_completed() {
    let (turn_id, mut events) = turn_log(&["first"], &[], false);
    let session = events[0].session_id;
    let context = events[0].context.clone();
    let output = |id: &str, tokens| {
        let mut message = RuntimeMessage::assistant_with_tools("", vec![call(id)]);
        message.metadata = Some(std::collections::HashMap::from([
            (
                "everruns.async_tools_turn".into(),
                serde_json::json!(turn_id),
            ),
            (
                "everruns.async_tools_pending".into(),
                serde_json::json!(true),
            ),
        ]));
        OutputMessageCompletedData::new(message).with_usage(TokenUsage {
            input_tokens: tokens,
            ..Default::default()
        })
    };
    events[1] = Event::new(session, context.clone(), output("first", 7));
    events.push(Event::new(
        session,
        context.clone(),
        crate::events::ReasonCompletedData::success(
            "",
            true,
            1,
            None,
            Some(TokenUsage {
                input_tokens: 7,
                ..Default::default()
            }),
        ),
    ));
    events.push(Event::new(
        session,
        context.clone(),
        crate::events::ReasonStartedData {
            harness_id: everruns_contracts::typed_id::HarnessId::new(),
            agent_id: None,
            metadata: None,
        },
    ));
    let accepted = Event::new(session, context, output("second", 11));
    events.push(accepted.clone());
    events.push(accepted); // A replayed canonical event cannot charge twice.
    let turn = TurnLogFold::from_events(events).unwrap();
    assert_eq!(turn.reasons(), 2);
    assert_eq!(turn.tool_call_count(), 2);
    assert_eq!(turn.usage().unwrap().input_tokens, 18);
    assert_eq!(turn.completed_data(Utc::now()).llm_call_count, Some(2));
    assert_eq!(
        turn.completed_data(Utc::now()).usage.unwrap().input_tokens,
        18
    );
}

#[test]
fn async_reply_does_not_finish_before_terminal_output_was_consumed() {
    let (turn_id, mut events) = turn_log(&["slow"], &[], false);
    let session = events[0].session_id;
    let context = events[0].context.clone();
    let mark = |mut message: RuntimeMessage, pending: bool| {
        message.metadata = Some(std::collections::HashMap::from([
            (
                "everruns.async_tools_turn".into(),
                serde_json::json!(turn_id),
            ),
            (
                "everruns.async_tools_pending".into(),
                serde_json::json!(pending),
            ),
        ]));
        message
    };
    if let EventData::OutputMessageCompleted(data) = &mut events[1].data {
        data.message = mark(data.message.clone(), true);
    }
    events.push(Event::new(
        session,
        context.clone(),
        OutputMessageCompletedData::new(mark(
            RuntimeMessage::assistant("Answering a question while the tool runs."),
            true,
        )),
    ));
    let open = TurnLogFold::from_events(events.clone()).expect("open turn");
    assert!(!open.is_answered());
    assert_eq!(open.unfinished_calls(), vec![call("slow")]);
    events.push(Event::new(
        session,
        context.clone(),
        ToolCompletedData::success("slow".into(), "share".into(), vec![], None),
    ));
    // The execution finished while a response was in flight. That response
    // cannot be a receipt for output that its request never contained.
    events.push(Event::new(
        session,
        context.clone(),
        OutputMessageCompletedData::new(mark(
            RuntimeMessage::assistant("The question is answered."),
            true,
        )),
    ));
    assert!(
        !TurnLogFold::from_events(events.clone())
            .expect("open turn")
            .is_answered()
    );
    events.push(Event::new(
        session,
        context,
        OutputMessageCompletedData::new(mark(
            RuntimeMessage::assistant("The late result is now consumed."),
            false,
        )),
    ));
    assert!(
        TurnLogFold::from_events(events)
            .expect("open turn")
            .is_answered()
    );
}

fn reason_started(session_id: SessionId, context: &EventContext) -> Event {
    Event::new(
        session_id,
        context.clone(),
        crate::events::ReasonStartedData {
            harness_id: everruns_contracts::typed_id::HarnessId::new(),
            agent_id: None,
            metadata: None,
        },
    )
}

fn steering(session_id: SessionId) -> Event {
    Event::new(
        session_id,
        EventContext::empty(),
        crate::events::InputMessageData::new(RuntimeMessage::user("Also this.")),
    )
}

// EVE-1279: steering that reached the turn after its answering reason started
// was never read by it (the holder took it for one more reason and died), so
// the turn is not answered and resume reasons again. Whether the steering
// landed before or after the answer, and whether the next reason's start was
// stored, does not matter.
#[test]
fn steering_after_the_answering_reason_started_leaves_the_turn_unanswered() {
    for steer_before_answer in [true, false] {
        for next_reason_started in [false, true] {
            let (_, mut events) = turn_log(&[], &[], false);
            let session_id = events[0].session_id;
            let context = events[0].context.clone();
            events.insert(1, reason_started(session_id, &context));
            if steer_before_answer {
                events.insert(2, steering(session_id));
            } else {
                events.push(steering(session_id));
            }
            if next_reason_started {
                events.push(reason_started(session_id, &context));
            }
            let turn = TurnLogFold::from_events(events).expect("open turn");
            assert!(
                !turn.is_answered(),
                "steer_before_answer={steer_before_answer} next_reason_started={next_reason_started}"
            );
        }
    }
}

#[test]
fn steering_the_answering_reason_read_keeps_the_turn_answered() {
    let (_, mut events) = turn_log(&[], &[], false);
    let session_id = events[0].session_id;
    let context = events[0].context.clone();
    events.insert(1, steering(session_id));
    events.insert(2, reason_started(session_id, &context));
    assert!(
        TurnLogFold::from_events(events)
            .expect("open turn")
            .is_answered()
    );
}

#[test]
fn only_the_last_turn_counts() {
    let (_, mut events) = turn_log(&["a"], &[], false);
    let (last, later) = turn_log(&["b"], &["b"], false);
    events.extend(later);
    assert_eq!(fold(events), Some((last, vec![])));
}

#[test]
fn failed_calls_count_as_issues_the_resumed_turn_carries() {
    let (turn_id, mut events) = turn_log(&["a", "b", "c"], &["a"], false);
    let context = events[0].context.clone();
    let session_id = events[0].session_id;
    events.push(Event::new(
        session_id,
        context,
        ToolCompletedData::failure(
            "b".into(),
            "share".into(),
            "error".into(),
            "boom".into(),
            None,
        ),
    ));
    let turn = TurnLogFold::from_events(events).expect("open turn");
    assert_eq!(turn.turn_id(), turn_id);
    assert_eq!(turn.projection.issue_count, 1);
    assert_eq!(turn.unfinished_calls(), vec![call("c")]);
}

fn tool(policy: ToolPolicy, class: Option<SideEffectClass>) -> ToolDefinition {
    let mut hints = everruns_contracts::tool_types::ToolHints::default();
    if let Some(class) = class {
        hints = hints.with_side_effect_class(class);
    }
    ToolDefinition::Builtin(everruns_contracts::tool_types::BuiltinTool {
        name: "share".into(),
        display_name: None,
        description: String::new(),
        parameters: serde_json::json!({}),
        policy,
        category: None,
        deferrable: Default::default(),
        hints,
        full_parameters: None,
    })
}

#[test]
fn only_calls_safe_to_run_twice_rerun() {
    let share = call("a");
    let auto = tool(ToolPolicy::Auto, None);
    assert!(
        !reruns(&share, Some(&auto), None),
        "at most once by default"
    );
    assert!(!reruns(&share, None, None), "a tool that is gone");
    for class in [SideEffectClass::Pure, SideEffectClass::Idempotent] {
        assert!(reruns(
            &share,
            Some(&tool(ToolPolicy::Auto, Some(class))),
            None
        ));
    }
    for policy in [ToolPolicy::ClientSide, ToolPolicy::RequiresApproval] {
        assert!(reruns(&share, Some(&tool(policy, None)), None));
    }
    let ask = ToolCall {
        name: ASK_USER_TOOL_NAME.into(),
        ..share.clone()
    };
    assert!(reruns(&ask, Some(&auto), None));
    let gated = |call: &ToolCall| call.arguments["to"] == "a";
    assert!(reruns(&share, Some(&auto), Some(&gated)));
    assert!(!reruns(&call("b"), Some(&auto), Some(&gated)));
}

#[test]
fn only_calls_with_a_tool_started_may_have_run() {
    let (turn_id, mut events) = turn_log(&["a", "b"], &[], false);
    let session_id = events[0].session_id;
    let context = events[0].context.clone();
    let started = |id: &str| {
        Event::new(
            session_id,
            context.clone(),
            crate::events::ToolStartedData {
                tool_call: call(id),
                tool_call_fingerprint: None,
                display_name: None,
                narration: None,
                side_effect_class: Some(SideEffectClass::AtMostOnce),
            },
        )
    };
    events.push(started("a"));
    let turn = TurnLogFold::from_events(events.clone()).expect("open turn");
    assert_eq!(turn.turn_id(), turn_id);
    assert!(turn.may_have_run("a"));
    assert!(!turn.may_have_run("b"), "no tool.started: it never ran");

    // A later agent message starts a new act: earlier starts no longer count.
    events.push(Event::new(
        session_id,
        context.clone(),
        OutputMessageCompletedData::new(RuntimeMessage::assistant_with_tools("", vec![call("a")])),
    ));
    let turn = TurnLogFold::from_events(events).expect("open turn");
    assert!(!turn.may_have_run("a"));
}

#[test]
fn a_tail_from_the_last_turn_started_folds_like_the_whole_log() {
    let (_, mut events) = turn_log(&["a"], &[], true);
    let (last, later) = turn_log(&["b", "c"], &["b"], false);
    let tail_start = events.len();
    events.extend(later);
    let tail = events[tail_start..].to_vec();
    assert_eq!(fold(tail), Some((last, vec![call("c")])));
    assert_eq!(fold(events.clone()), Some((last, vec![call("c")])));
    // A tail cut after its `turn.started` holds no open turn.
    assert_eq!(fold(events[tail_start + 1..].to_vec()), None);
}

struct RestartedShellStore {
    turn_id: TurnId,
    call_id: String,
}

#[async_trait::async_trait]
impl crate::durability::DurableToolResultStore for RestartedShellStore {
    async fn try_claim_tool_call(
        &self,
        _: &str,
        _: &str,
        _: &str,
        _: &str,
    ) -> Result<crate::durability::ToolCallClaimResult> {
        panic!("recovery must not claim an at-most-once call")
    }

    async fn settle_tool_call(
        &self,
        _: &str,
        _: &str,
        _: serde_json::Value,
        _: &str,
        _: uuid::Uuid,
    ) -> Result<bool> {
        panic!("recovery must not overwrite a durable result")
    }

    async fn get_tool_call_status(
        &self,
        turn_id: &str,
        call_id: &str,
    ) -> Result<Option<crate::durability::DurableToolCallStatus>> {
        assert_eq!(turn_id, self.turn_id.to_string());
        assert_eq!(call_id, self.call_id);
        Ok(Some(crate::durability::DurableToolCallStatus::Settled {
            result_json: serde_json::json!({
                "tool_call_id": call_id,
                "result": { "stdout": "test output", "stderr": "", "exit_code": 7 },
                "error": null
            }),
        }))
    }
}

#[tokio::test]
async fn shell_result_committed_before_restart_is_recovered_without_running_again() {
    let turn_id = TurnId::new();
    let call = ToolCall {
        id: "call_shell".to_string(),
        name: "bash".to_string(),
        arguments: serde_json::json!({"command": "printf 'test output'; exit 7"}),
    };
    let store = RestartedShellStore {
        turn_id,
        call_id: call.id.clone(),
    };
    let recovered = interrupted_completion(Some(&store), turn_id, &call)
        .await
        .unwrap();
    let event = serde_json::to_value(recovered).unwrap();
    assert_eq!(event["status"], "success");
    assert_eq!(
        event["command_outcome"],
        serde_json::json!({"exit_code": 7, "success": false})
    );
    assert!(
        event["result"][0]["text"]
            .as_str()
            .unwrap()
            .contains("test output")
    );

    let unknown = interrupted_completion(None, turn_id, &call).await.unwrap();
    assert_eq!(unknown.status, "interrupted");
    assert!(unknown.command_outcome.is_none());
}
