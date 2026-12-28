use super::*;
use serde_json::json;

fn definition(triggers: Value) -> Value {
    json!({ "schema_version": 1, "name": "hk", "instructions": "x", "triggers": triggers })
}

fn daily() -> Value {
    json!({
        "type": "schedule",
        "channel": "slack",
        "config": {
            "cron_expression": "0 0 8 * * * *",
            "timezone": "America/Chicago",
            "session_mode": "shared_session",
            "message": "Daily run"
        }
    })
}

fn config_with(package: Value, marks: BTreeMap<String, Mark>) -> crate::control::OrgConfig {
    let mut config = crate::control::OrgConfig::default();
    config.agents.insert(
        "hk".into(),
        crate::dp::AgentDefinition {
            agent_id: "hk".into(),
            revision: 1,
            format: 1,
            package,
            card: None,
        },
    );
    config.group = Some(crate::group::Group {
        trigger_marks: marks,
        ..Default::default()
    });
    config
}

fn ms(rfc3339: &str) -> i64 {
    DateTime::parse_from_rfc3339(rfc3339)
        .unwrap()
        .timestamp_millis()
}

#[test]
fn schedule_triggers_are_read_and_others_left_to_the_controller() {
    let found = schedule_triggers(&definition(json!({
        "daily-run": daily(),
        "pr-review": { "type": "github", "config": { "events": ["pull_request"] } },
        "off": { "type": "schedule", "enabled": false, "config": {} },
    })))
    .unwrap();
    assert_eq!(found.len(), 1);
    let daily = &found[0];
    assert_eq!(daily.name, "daily-run");
    assert!(daily.shared);
    assert_eq!(daily.timezone, chrono_tz::America::Chicago);
    assert_eq!(daily.message, "Daily run");
    assert!(
        schedule_triggers(&json!({ "name": "no-triggers" }))
            .unwrap()
            .is_empty()
    );
}

#[test]
fn a_trigger_agentd_cannot_run_is_refused() {
    let bad = |config: Value| {
        schedule_triggers(&definition(
            json!({ "t": { "type": "schedule", "config": config } }),
        ))
        .unwrap_err()
    };
    assert!(bad(json!({ "message": "m" })).contains("cron_expression"));
    assert!(bad(json!({ "cron_expression": "nope", "message": "m" })).contains("cron"));
    assert!(
        bad(json!({ "cron_expression": "0 8 * * *", "timezone": "Mars/Base", "message": "m" }))
            .contains("timezone")
    );
    assert!(bad(json!({ "cron_expression": "0 8 * * *" })).contains("message"));
    assert!(
        bad(json!({ "cron_expression": "0 8 * * *", "message": "m", "session_mode": "per_user" }))
            .contains("session_mode")
    );
    assert!(
        bad(json!({ "cron_expression": "0 8 * * *", "message": "m", "script": { "name": "s" } }))
            .contains("script")
    );
}

#[test]
fn latest_due_honours_the_timezone_and_fires_a_missed_run_once() {
    let trigger = &schedule_triggers(&definition(json!({ "daily-run": daily() }))).unwrap()[0];
    // 8:00 in Chicago is 14:00 UTC in December.
    let armed = ms("2026-12-27T12:00:00Z");
    assert_eq!(trigger.latest_due(armed, ms("2026-12-27T13:59:59Z")), None);
    assert_eq!(
        trigger.latest_due(armed, ms("2026-12-27T14:00:00Z")),
        Some(ms("2026-12-27T14:00:00Z"))
    );
    // Down for three days: only the latest time fires.
    assert_eq!(
        trigger.latest_due(armed, ms("2026-12-30T15:00:00Z")),
        Some(ms("2026-12-30T14:00:00Z"))
    );
    // Marked at that time: nothing is due until the next one.
    assert_eq!(
        trigger.latest_due(ms("2026-12-30T14:00:00Z"), ms("2026-12-30T15:00:00Z")),
        None
    );
}

#[test]
fn plan_arms_new_triggers_fires_due_ones_and_forgets_removed_ones() {
    let now = ms("2026-12-27T15:00:00Z");
    let package = definition(json!({ "daily-run": daily() }));
    // First seen: armed at now, nothing fired for a time before it existed.
    let first = plan(&config_with(package.clone(), BTreeMap::new()), now);
    assert!(first.fire.is_empty());
    let mark = first.arm.get("hk/daily-run").unwrap();
    assert_eq!(mark.at_ms, now);

    // Armed yesterday: today's 8:00 fires.
    let armed = Mark {
        at_ms: ms("2026-12-26T15:00:00Z"),
        spec: mark.spec.clone(),
    };
    let due = plan(
        &config_with(
            package.clone(),
            BTreeMap::from([("hk/daily-run".into(), armed.clone())]),
        ),
        now,
    );
    assert_eq!(due.fire.len(), 1);
    assert_eq!(due.fire[0].2, ms("2026-12-27T14:00:00Z"));
    assert!(due.arm.is_empty() && due.forget.is_empty());

    // A changed schedule arms again instead of firing.
    let moved = definition(json!({ "daily-run": {
        "type": "schedule",
        "config": { "cron_expression": "0 9 * * *", "message": "m" }
    }}));
    let rearmed = plan(
        &config_with(
            moved,
            BTreeMap::from([("hk/daily-run".into(), armed.clone())]),
        ),
        now,
    );
    assert!(rearmed.fire.is_empty());
    assert_eq!(rearmed.arm["hk/daily-run"].at_ms, now);

    // Removed from the definition: its mark is forgotten.
    let gone = plan(
        &config_with(
            definition(json!({})),
            BTreeMap::from([("hk/daily-run".into(), armed)]),
        ),
        now,
    );
    assert_eq!(gone.forget, vec!["hk/daily-run".to_owned()]);
}

#[test]
fn fire_ids_are_fixed_by_the_scheduled_time() {
    let triggers = schedule_triggers(&definition(json!({
        "shared": daily(),
        "each": { "type": "schedule", "config": { "cron_expression": "0 8 * * *", "message": "m" } },
    })))
    .unwrap();
    let named = |n: &str| triggers.iter().find(|t| t.name == n).unwrap();
    let (each, shared) = (named("each"), named("shared"));
    let a = session_id("ns", "hk", each, 1);
    assert_eq!(a, session_id("ns", "hk", each, 1));
    assert_ne!(a, session_id("ns", "hk", each, 2));
    assert_ne!(a, session_id("other", "hk", each, 1));
    // Shared: one session, a message per time.
    let s = session_id("ns", "hk", shared, 1);
    assert_eq!(s, session_id("ns", "hk", shared, 2));
    assert_eq!(message_id(s, shared, 1), message_id(s, shared, 1));
    assert_ne!(message_id(s, shared, 1), message_id(s, shared, 2));
}

#[test]
fn marks_never_move_back_on_the_same_schedule() {
    let mut orgs = crate::control::Orgs::default();
    let mark = |at_ms: i64, spec: &str| Mark {
        at_ms,
        spec: spec.into(),
    };
    let apply =
        |orgs: &mut crate::control::Orgs, set: BTreeMap<String, Mark>, forget: Vec<String>| {
            crate::group::apply(
                orgs,
                "ns",
                crate::group::GroupOp::Triggers { set, forget },
                0,
            )
        };
    let marks = |orgs: &crate::control::Orgs| {
        orgs.orgs["ns"]
            .group
            .as_ref()
            .unwrap()
            .trigger_marks
            .clone()
    };
    apply(
        &mut orgs,
        BTreeMap::from([("a/t".into(), mark(20, "x"))]),
        vec![],
    );
    apply(
        &mut orgs,
        BTreeMap::from([("a/t".into(), mark(10, "x"))]),
        vec![],
    );
    assert_eq!(marks(&orgs)["a/t"].at_ms, 20);
    // A new schedule replaces it, earlier or not.
    apply(
        &mut orgs,
        BTreeMap::from([("a/t".into(), mark(5, "y"))]),
        vec![],
    );
    assert_eq!(marks(&orgs)["a/t"], mark(5, "y"));
    apply(&mut orgs, BTreeMap::new(), vec!["a/t".into()]);
    assert!(marks(&orgs).is_empty());
}

#[test]
fn trigger_marks_need_protocol_6() {
    let command = Command::Group {
        org: "ns".into(),
        change: crate::group::GroupOp::Triggers {
            set: BTreeMap::new(),
            forget: vec![],
        },
        now_ms: 0,
    };
    let decoded: Command = serde_json::from_value(serde_json::to_value(&command).unwrap()).unwrap();
    assert_eq!(decoded.minimum_write_protocol(), 6);
}
