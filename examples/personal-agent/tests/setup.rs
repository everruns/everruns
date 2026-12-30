#![allow(clippy::unwrap_used)]
//! The setup itself, offline. The model is simulated here and only here.

use std::path::Path;
use std::sync::Arc;

use chrono::{DateTime, Utc};
use everruns::permissions::{Answer, Approver, PermissionRequest, PermissionScope, async_trait};
use everruns::{Engine, LlmSimConfig, Model, SessionId, ToolCall};
use everruns_personal_agent::{Chat, Days, Person, Schedule, agent_for};
use serde_json::{Value, json};

struct Reply(bool);

#[async_trait]
impl Approver for Reply {
    async fn ask(&self, _: SessionId, _: &PermissionRequest, _: &ToolCall) -> Answer {
        if self.0 {
            Answer::allow(PermissionScope::Once)
        } else {
            Answer::deny_with("no")
        }
    }
}

/// `name` sends one message, and the model answers it with these calls.
async fn chat(people: &Path, name: &str, allow: bool, calls: &[(&str, Value)]) -> Chat {
    let calls = calls
        .iter()
        .enumerate()
        .map(|(n, (tool, arguments))| {
            vec![ToolCall {
                id: format!("call_{n}"),
                name: (*tool).into(),
                arguments: arguments.clone(),
            }]
        })
        .chain([vec![]])
        .collect();
    let model =
        Model::simulated_with_config(LlmSimConfig::fixed("Done.").with_tool_call_sequence(calls));
    let person = Arc::new(Person::open(people, name).unwrap());
    let agent = agent_for(&person, model, Reply(allow)).unwrap();
    let mut chat = Chat::start(&Engine::new(), person, agent);
    chat.connect().await.unwrap();
    chat.session.send_and_wait("hello").await.unwrap();
    chat
}

fn additions() -> Vec<(&'static str, Value)> {
    vec![
        (
            "add_instruction",
            json!({"instruction": "Two lines at most."}),
        ),
        (
            "add_mcp_server",
            json!({"name": "wiki", "url": "https://wiki.example.com/mcp"}),
        ),
        (
            "add_schedule",
            json!({"name": "news", "task": "Read the news.", "time": "08:00",
                   "days": "weekdays", "timezone": "America/Chicago"}),
        ),
    ]
}

#[tokio::test]
async fn what_one_person_adds_lasts_and_stays_theirs() {
    let people = tempfile::tempdir().unwrap();
    let ann = chat(people.path(), "Ann", true, &additions()).await;
    assert_eq!(ann.person.setup().instructions, ["Two lines at most."]);

    let again = Person::open(people.path(), "ann").unwrap().setup();
    assert_eq!(again, ann.person.setup());
    assert_eq!(again.mcp_servers[0].name, "wiki");
    assert_eq!(again.schedules[0].days, Days::Weekdays);
    let bob = Person::open(people.path(), "Bob").unwrap().setup();
    assert_eq!(bob, Default::default());
}

#[tokio::test]
async fn nothing_is_added_when_the_person_says_no() {
    let people = tempfile::tempdir().unwrap();
    let ann = chat(people.path(), "Ann", false, &additions()).await;
    assert_eq!(ann.person.setup(), Default::default());
}

#[tokio::test]
async fn bad_additions_are_refused() {
    let people = tempfile::tempdir().unwrap();
    let ann = chat(
        people.path(),
        "Ann",
        true,
        &[
            ("add_instruction", json!({"instruction": " "})),
            (
                "add_mcp_server",
                json!({"name": "wiki", "url": "http://wiki.example.com"}),
            ),
            (
                "add_mcp_server",
                json!({"name": "My Wiki", "url": "https://wiki.example.com"}),
            ),
            (
                "add_schedule",
                json!({"name": "news", "task": "x", "time": "8am",
                       "days": "weekdays", "timezone": "America/Chicago"}),
            ),
            (
                "add_schedule",
                json!({"name": "news", "task": "x", "time": "08:00",
                       "days": "weekdays", "timezone": "Austin"}),
            ),
        ],
    )
    .await;
    assert_eq!(ann.person.setup(), Default::default());
}

#[tokio::test]
async fn servers_join_and_leave_a_running_chat() {
    let people = tempfile::tempdir().unwrap();
    let mut ann = chat(people.path(), "Ann", true, &additions()).await;
    ann.connect().await.unwrap();
    ann.person
        .change(|setup| {
            setup.mcp_servers.clear();
            Ok(())
        })
        .unwrap();
    ann.connect().await.unwrap();
    // Refused, since the chat no longer has it.
    assert!(ann.session.remove_mcp_server("wiki").await.is_err());
}

#[test]
fn a_name_never_leaves_the_people_folder() {
    let people = tempfile::tempdir().unwrap();
    for name in ["", "..", "../ann", "a/b"] {
        assert!(Person::open(people.path(), name).is_err(), "{name}");
    }
}

#[test]
fn schedules_follow_local_time() {
    let schedule = |days| Schedule {
        name: "news".into(),
        task: "Read the news.".into(),
        time: "08:00".into(),
        days,
        timezone: chrono_tz::America::Chicago,
    };
    let at = |time: &str| time.parse::<DateTime<Utc>>().unwrap();
    // 08:00 in Chicago is 14:00 UTC in winter and 13:00 UTC in summer.
    for (days, from, to, due) in [
        (
            Days::Weekdays,
            "2027-01-04T13:59:50Z",
            "2027-01-04T14:00:05Z",
            true,
        ),
        (
            Days::Weekdays,
            "2027-01-04T14:00:05Z",
            "2027-01-04T14:00:20Z",
            false,
        ),
        (
            Days::Weekdays,
            "2027-07-05T12:59:50Z",
            "2027-07-05T13:00:00Z",
            true,
        ),
        (
            Days::Weekdays,
            "2027-01-02T13:59:50Z",
            "2027-01-02T14:00:05Z",
            false,
        ),
        (
            Days::EveryDay,
            "2027-01-02T13:59:50Z",
            "2027-01-02T14:00:05Z",
            true,
        ),
    ] {
        assert_eq!(schedule(days).due(at(from), at(to)), due, "{from}");
    }
}
