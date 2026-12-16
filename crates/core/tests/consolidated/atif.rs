// Synthetic fixtures from the server converter at d08c940196a9a323ee6fa3a098fe82d0a17a837a.
// The original sample_events log uses fixed event timestamps and turn identity;
// only the package version is normalized in expected output.
use everruns_core::atif::{
    AtifOptions, build_segment, build_trajectory, build_trajectory_from_messages,
};
use everruns_core::events::Event;
use everruns_core::message::RuntimeMessage;
use serde_json::{Map, Value, json};

#[test]
fn event_log_export_and_segments_match_pre_extraction_server_fixture() {
    let events: Vec<Event> =
        serde_json::from_str(include_str!("../../src/atif/fixtures/events.json")).unwrap();
    let session = events[0].session_id.to_string();
    let mut whole =
        build_trajectory(Some(&session), &events, Map::new(), AtifOptions::default()).document;
    assert_eq!(whole["agent"]["version"], env!("CARGO_PKG_VERSION"));
    whole["agent"]["version"] = json!("<version>");
    let fixture: Value =
        serde_json::from_str(include_str!("../../src/atif/fixtures/server-export.json")).unwrap();
    assert_eq!(whole, fixture);
    let mut redacted = build_trajectory(
        Some(&session),
        &events,
        Map::new(),
        AtifOptions {
            redact_content: true,
        },
    )
    .document;
    redacted["agent"]["version"] = json!("<version>");
    let fixture: Value = serde_json::from_str(include_str!(
        "../../src/atif/fixtures/server-export-redacted.json"
    ))
    .unwrap();
    assert_eq!(redacted, fixture);
    let mut steps = Vec::new();
    let mut cursor = None;
    loop {
        let segment = build_segment(
            &session,
            &events,
            AtifOptions::default(),
            cursor.as_deref(),
            1200,
            &format!("/v1/platform/sessions/{session}/export"),
        )
        .unwrap();
        steps.extend(segment.document["steps"].as_array().unwrap().clone());
        cursor = segment.next_cursor;
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(Value::Array(steps), whole["steps"]);
}

#[test]
fn export_scrubs_provenance_and_redacts_content_without_replay_state() {
    let events: Vec<Event> =
        serde_json::from_str(include_str!("../../src/atif/fixtures/events.json")).unwrap();
    let extra = json!({"source": "synthetic", "nested": [{"api_key": "short-value"}], "note": "sk-abcdef0123456789ABCDEF"})
        .as_object().unwrap().clone();
    let built = build_trajectory(
        None,
        &events,
        extra,
        AtifOptions {
            redact_content: true,
        },
    );
    assert_eq!(
        built.document["extra"]["nested"][0]["api_key"],
        "[REDACTED]"
    );
    assert_eq!(built.document["extra"]["source"], "synthetic");
    assert_eq!(
        built.document["steps"][1]["tool_calls"][0]["arguments"],
        "[REDACTED]"
    );
    assert_eq!(
        built.document["steps"][1]["reasoning_content"],
        "[REDACTED]"
    );
    assert_eq!(
        built.document["steps"][1]["observation"]["results"][0]["content"],
        "[REDACTED]"
    );
    let serialized = serde_json::to_string(&built.document).unwrap();
    for private in [
        "short-value",
        "sk-abcdef0123456789ABCDEF",
        "let me look this up",
        "\"signature\"",
    ] {
        assert!(!serialized.contains(private), "leaked {private}");
    }
    let messages = vec![RuntimeMessage::user("sk-abcdef0123456789ABCDEF")];
    let built = build_trajectory_from_messages(None, &messages, Map::new(), AtifOptions::default());
    assert_eq!(built.document["steps"][0]["message"], "[REDACTED]");
    assert_eq!(built.document["final_metrics"], json!({"total_steps": 1}));
}
