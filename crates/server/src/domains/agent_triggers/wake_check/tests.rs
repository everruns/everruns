use super::*;
use serde_json::json;

fn script(value: serde_json::Value) -> ScriptRun {
    serde_json::from_value(value).unwrap()
}

fn question() -> WakeIf {
    serde_json::from_value(json!({ "question": "Urgent?" })).unwrap()
}

#[test]
fn only_a_question_or_a_conversation_makes_a_check() {
    let sensor = || {
        Some(script(
            json!({ "script": "look", "wake_agent_on_output": true }),
        ))
    };
    // A plain script trigger keeps running instead of the model.
    assert_eq!(check(sensor(), None, false), None);
    assert_eq!(check(None, None, true), None);
    let asked = check(sensor(), Some(&question()), false).unwrap();
    assert!(!asked.hand_off && asked.script.is_some() && asked.wake_if.is_some());
    assert!(check(sensor(), None, true).unwrap().hand_off);
}

#[test]
fn an_update_keeps_replaces_or_clears_the_question() {
    let stored = || Some(question());
    assert_eq!(updated(None, stored()).unwrap(), stored());
    let mut next = question();
    next.question = "  Is CI red? ".into();
    let replaced = updated(Some(next), stored()).unwrap().unwrap();
    assert_eq!(replaced.question, "Is CI red?");
    let mut empty = question();
    empty.question = " ".into();
    assert_eq!(updated(Some(empty), stored()).unwrap(), None);
    let mut bad = question();
    bad.threshold = 2.0;
    assert!(updated(Some(bad), stored()).is_err());
}

#[test]
fn a_passed_on_message_says_what_the_check_found() {
    let result = |value| serde_json::from_value::<WakeCheckedData>(value).unwrap();
    let woke = result(json!({ "outcome": "woke", "reason": "r" }));
    assert_eq!(message("New alert", Some(&woke)), "New alert");
    let printed = result(json!({ "outcome": "woke", "reason": "r", "output": "CVE-1" }));
    assert_eq!(
        message("New alert", Some(&printed)),
        "New alert\n\nThe check's script printed:\nCVE-1"
    );
    let broken = result(json!({ "outcome": "failed", "reason": "no decision model" }));
    assert!(message("New alert", Some(&broken)).contains("broke: no decision model"));
    assert!(message("New alert", None).contains("did not finish"));
}
