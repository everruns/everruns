use std::collections::HashMap;

use everruns_contracts::runtime::saved_scripts::ScriptRun;
use everruns_contracts::runtime::wake_check::WAKE_CHECK_METADATA_KEY;

use super::*;

const TOOLS: &[&str] = &["bash", "get_thread", "mcp_github__pull_request_read"];

fn script(on_output: bool, on_failure: bool) -> WakeCheck {
    WakeCheck {
        script: Some(ScriptRun {
            script: "scan".into(),
            input: None,
            wake_agent_on_failure: on_failure,
            wake_agent_on_output: on_output,
        }),
        ..WakeCheck::default()
    }
}

fn with_question(mut check: WakeCheck) -> WakeCheck {
    check.wake_if = Some(WakeIf {
        question: "Urgent?".into(),
        threshold: 0.5,
    });
    check
}

fn when(value: Value) -> WakeCheck {
    WakeCheck {
        wake_when: Some(serde_json::from_value(value).unwrap()),
        ..WakeCheck::default()
    }
}

fn asking(check: &WakeCheck) -> RuntimeMessage {
    let mut message = RuntimeMessage::user("New comment");
    message.metadata = Some(HashMap::from([(
        WAKE_CHECK_METADATA_KEY.to_string(),
        serde_json::to_value(check).unwrap(),
    )]));
    message
}

/// The step after the check's call returned `result`.
fn after_result(check: &WakeCheck, result: Value) -> Step {
    let message = asking(check);
    let Step::Call(call) = step(check, &message, &[], TOOLS, chrono::Utc::now()) else {
        panic!("the check makes a call first");
    };
    let id = call.id.clone();
    let after = [
        RuntimeMessage::assistant_with_tools("", vec![call]),
        RuntimeMessage::tool_result(id, Some(result), None),
    ];
    step(check, &message, &after, TOOLS, chrono::Utc::now())
}

fn printed(stdout: &str) -> Value {
    json!({"stdout": stdout, "exit_code": 0, "success": true})
}

#[test]
fn a_script_passes_only_on_output_and_breaks_loudly() {
    let check = script(true, true);
    assert!(matches!(
        after_result(&check, printed(" \n")),
        Step::Found(Found::Quiet(_))
    ));
    assert!(matches!(
        after_result(&check, printed("2 findings")),
        Step::Found(Found::Passed(_, Some(output))) if output == "2 findings"
    ));
    assert!(matches!(
        after_result(&check, json!({"stdout": "", "exit_code": 1})),
        Step::Found(Found::Broken(..))
    ));
    // JSON text reads as the JSON it is.
    assert!(matches!(
        after_result(&check, Value::String(printed("x").to_string())),
        Step::Found(Found::Passed(..))
    ));
}

#[test]
fn a_question_is_asked_after_a_silent_script_unless_output_is_required() {
    let asks = with_question(script(false, false));
    assert!(matches!(
        after_result(&asks, printed("")),
        Step::Found(Found::Passed(_, None))
    ));
    let needs_output = with_question(script(true, false));
    assert!(matches!(
        after_result(&needs_output, printed("")),
        Step::Found(Found::Quiet(_))
    ));
    // The question stays unanswered, so the agent wakes.
    assert!(matches!(
        after_result(&needs_output, json!({"exit_code": 3})),
        Step::Found(Found::Broken(..))
    ));
}

#[test]
fn a_missing_tool_breaks_the_check() {
    for check in [
        script(true, true),
        when(json!({"pull_request": "acme/api#12"})),
        when(json!({"thread_id": "session_01933b5a00007000800000000000001"})),
    ] {
        let message = asking(&check);
        assert!(matches!(
            step(&check, &message, &[], &["read_file"], chrono::Utc::now()),
            Step::Found(Found::Broken(..))
        ));
    }
}

#[test]
fn a_pull_request_passes_when_every_check_finished() {
    let check = when(json!({"pull_request": "acme/api#12"}));
    let message = asking(&check);
    let Step::Call(call) = step(&check, &message, &[], TOOLS, chrono::Utc::now()) else {
        panic!("a call");
    };
    assert_eq!(call.name, "mcp_github__pull_request_read");
    assert_eq!(call.arguments["owner"], "acme");
    assert_eq!(call.arguments["pullNumber"], 12);

    let runs = |total: usize, statuses: &[&str]| {
        let runs: Vec<_> = statuses.iter().map(|s| json!({"status": s})).collect();
        json!({"result": json!({"total_count": total, "check_runs": runs}).to_string()})
    };
    let quiet = |step| matches!(step, Step::Found(Found::Quiet(_)));
    assert!(quiet(after_result(&check, runs(0, &[]))));
    assert!(quiet(after_result(
        &check,
        runs(2, &["completed", "in_progress"])
    )));
    // More checks than one page: the unread ones are not known to be done.
    assert!(quiet(after_result(&check, runs(3, &["completed"; 2]))));
    assert!(matches!(
        after_result(&check, runs(2, &["completed"; 2])),
        Step::Found(Found::Passed(..))
    ));
    assert!(matches!(
        after_result(&check, json!({"result": "Not Found"})),
        Step::Found(Found::Broken(..))
    ));
}

#[test]
fn a_thread_passes_when_it_finished_or_went_silent() {
    let thread = "session_01933b5a00007000800000000000001";
    let state = |status: &str, minutes_ago: i64| {
        let at = chrono::Utc::now() - chrono::Duration::minutes(minutes_ago);
        json!({"status": status, "recent_messages": [
            {"created_at": "2020-01-01T00:00:00Z"},
            {"created_at": at.to_rfc3339()},
        ]})
    };
    let done = when(json!({"thread_id": thread}));
    assert!(matches!(
        after_result(&done, state("ready_for_review", 0)),
        Step::Found(Found::Passed(..))
    ));
    assert!(matches!(
        after_result(&done, state("working", 600)),
        Step::Found(Found::Quiet(_))
    ));
    let silent = when(json!({"thread_id": thread, "silent_minutes": 30}));
    assert!(matches!(
        after_result(&silent, state("working", 5)),
        Step::Found(Found::Quiet(_))
    ));
    assert!(matches!(
        after_result(&silent, state("working", 31)),
        Step::Found(Found::Passed(..))
    ));
    assert!(matches!(
        after_result(&silent, json!({"error": "gone"})),
        Step::Found(Found::Broken(..))
    ));
}

#[test]
fn a_check_counts_only_for_the_turns_own_newest_message() {
    let check = with_question(WakeCheck::default());
    let message = asking(&check);
    let own = [message.clone()];
    assert!(requested(&own, message.id).is_some());
    // Its turn's message is not in the history.
    assert!(requested(&own, MessageId::new()).is_none());
    // A person wrote meanwhile.
    let answered = [message.clone(), RuntimeMessage::user("hello")];
    assert!(requested(&answered, message.id).is_none());
    // Once the model answered, the check is behind the turn.
    assert_eq!(
        step(
            &check,
            &message,
            &[RuntimeMessage::assistant("On it")],
            TOOLS,
            chrono::Utc::now()
        ),
        Step::Woken
    );
}

#[test]
fn messages_that_arrive_together_are_each_checked() {
    let first = asking(&when(json!({"pull_request": "acme/api#1"})));
    let second = asking(&when(json!({"pull_request": "acme/api#2"})));
    let now = chrono::Utc::now();
    let Step::Call(call) = step(
        &when(json!({"pull_request": "acme/api#1"})),
        &first,
        std::slice::from_ref(&second),
        TOOLS,
        now,
    ) else {
        panic!("a call");
    };
    let history = [
        first.clone(),
        second.clone(),
        RuntimeMessage::assistant_with_tools("", vec![call.clone()]),
        RuntimeMessage::tool_result(
            call.id,
            Some(json!({"total_count": 1, "check_runs": [{"status": "in_progress"}]})),
            None,
        ),
    ];
    let (asked, after) = requested(&history, first.id).expect("both are checked");
    assert_eq!(asked.len(), 2);
    assert!(matches!(
        step(&asked[0].0, asked[0].1, after, TOOLS, now),
        Step::Found(Found::Quiet(_))
    ));
    assert!(matches!(
        step(&asked[1].0, asked[1].1, after, TOOLS, now),
        Step::Call(call) if call.arguments["pullNumber"] == 2
    ));
}

#[test]
fn the_question_carries_the_event_as_data_and_bounded() {
    let wake_if = WakeIf {
        question: "Urgent?".into(),
        threshold: 0.5,
    };
    let message = RuntimeMessage::user("é".repeat(MAX_MESSAGE_BYTES));
    let request = question(&wake_if, &message, Some("found it"));
    assert_eq!(request.len(), 1);
    let state = &request.state;
    assert!(state["message"].as_str().unwrap().len() < MAX_MESSAGE_BYTES + 32);
    assert_eq!(state["check_output"], "found it");
}
