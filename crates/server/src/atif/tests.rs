use super::*;
use chrono::Utc;
use everruns_contracts::reasoning::{ReasoningContentPart, ReasoningText};
use everruns_contracts::secret_scrub::REDACTED;
use everruns_contracts::tool_types::ToolCall;
use everruns_contracts::typed_id::SessionId;
use everruns_core::message::ContentPart;

fn sample_events(session: SessionId) -> Vec<Event> {
    let mut events: Vec<Event> =
        serde_json::from_str(include_str!("../../../core/src/atif/fixtures/events.json")).unwrap();
    for event in &mut events {
        event.session_id = session;
    }
    events
}

#[test]
fn case_record_carries_reward_and_identity_in_extra() {
    use crate::domains::evals::record::{
        CaseResultStatus, EvalCaseResult, EvalRun, EvalRunSource, EvalRunStatus,
    };
    use everruns_contracts::typed_id::{EvalCaseId, EvalResultId, EvalRunId};

    let session = SessionId::new();
    let run = EvalRun {
        public_id: EvalRunId::new(),
        internal_id: uuid::Uuid::nil(),
        org_id: 1,
        target: None,
        model_override: None,
        filter_tags: None,
        status: EvalRunStatus::Completed,
        source: EvalRunSource::Internal,
        attribution: None,
        triggered_by: "test".to_string(),
        trials: 1,
        max_cost_usd: None,
        dataset_version: None,
        experiment_id: None,
        variant_label: None,
        started_at: None,
        completed_at: None,
        summary: None,
        results: vec![],
        created_at: Utc::now(),
        updated_at: Utc::now(),
    };
    let result = EvalCaseResult {
        public_id: EvalResultId::new(),
        internal_id: uuid::Uuid::nil(),
        eval_case_id: EvalCaseId::new(),
        case_name: Some("case-one".to_string()),
        session_id: Some(session),
        target: None,
        target_snapshot: None,
        status: CaseResultStatus::Passed,
        trial: 0,
        scores: Some(json!([{"pass": true, "value": 1.0, "reason": "ok"}])),
        metadata: None,
        turns: Some(1),
        latency_ms: Some(10),
        input_tokens: Some(1),
        output_tokens: Some(2),
        error_message: None,
        artifacts: None,
        created_at: Utc::now(),
        updated_at: Utc::now(),
    };

    let record = build_case_record(
        &run,
        &result,
        &sample_events(session),
        AtifOptions::default(),
    );
    assert_eq!(record["schema_version"], json!(ATIF_SCHEMA_VERSION));
    assert_eq!(record["extra"]["reward"]["pass"], json!(true));
    assert_eq!(record["extra"]["reward"]["score"], json!(1.0));
    assert_eq!(record["extra"]["case_name"], json!("case-one"));
    assert!(
        record["extra"]["source_key"]
            .as_str()
            .unwrap()
            .contains('/')
    );
    assert_eq!(record["session_id"], json!(session.to_string()));
}

// ------------------------------------------------------------------
// Model-view (dataset) message fold
// ------------------------------------------------------------------

/// A minimal passing run/result pair for the dataset record builders.
fn sample_run_and_result(session: SessionId) -> (EvalRun, EvalCaseResult) {
    use crate::domains::evals::record::{
        CaseResultStatus, EvalCaseResult, EvalRun, EvalRunSource, EvalRunStatus,
    };
    use everruns_contracts::typed_id::{EvalCaseId, EvalResultId, EvalRunId};

    let run = EvalRun {
        public_id: EvalRunId::new(),
        internal_id: uuid::Uuid::nil(),
        org_id: 1,
        target: None,
        model_override: None,
        filter_tags: None,
        status: EvalRunStatus::Completed,
        source: EvalRunSource::Internal,
        attribution: None,
        triggered_by: "test".to_string(),
        trials: 1,
        max_cost_usd: None,
        dataset_version: None,
        experiment_id: None,
        variant_label: None,
        started_at: None,
        completed_at: None,
        summary: None,
        results: vec![],
        created_at: Utc::now(),
        updated_at: Utc::now(),
    };
    let result = EvalCaseResult {
        public_id: EvalResultId::new(),
        internal_id: uuid::Uuid::nil(),
        eval_case_id: EvalCaseId::new(),
        case_name: Some("case-one".to_string()),
        session_id: Some(session),
        target: None,
        target_snapshot: None,
        status: CaseResultStatus::Passed,
        trial: 0,
        scores: Some(json!([{"pass": true, "value": 1.0, "reason": "ok"}])),
        metadata: None,
        turns: Some(1),
        latency_ms: Some(10),
        input_tokens: Some(11),
        output_tokens: Some(22),
        error_message: None,
        artifacts: None,
        created_at: Utc::now(),
        updated_at: Utc::now(),
    };
    (run, result)
}

#[test]
fn message_fold_maps_roles_to_steps() {
    let session = SessionId::new();
    let (run, result) = sample_run_and_result(session);

    let tool_call = ToolCall {
        id: "call_1".to_string(),
        name: "search".to_string(),
        arguments: json!({"q": "weather"}),
    };
    let mut agent = RuntimeMessage::assistant_with_tools("checking", vec![tool_call]);
    agent.content.insert(
        0,
        ContentPart::Reasoning(
            ReasoningContentPart::opaque("anthropic")
                .with_signature("sig")
                .with_text(ReasoningText::Plain {
                    text: "let me look".to_string(),
                }),
        ),
    );
    let messages = vec![
        RuntimeMessage::user("hi there"),
        agent,
        RuntimeMessage::tool_result("call_1", Some(json!("sunny, 21C")), None),
        RuntimeMessage::assistant("It is sunny."),
    ];

    let doc = build_case_record_from_messages(&run, &result, &messages, AtifOptions::default());
    // No per-step metrics or turns roll-up on the model-view fold.
    assert!(doc["extra"].get("turns").is_none());
    // Case-level token totals surface in final_metrics.
    assert_eq!(doc["final_metrics"]["total_prompt_tokens"], json!(11));
    assert_eq!(doc["final_metrics"]["total_completion_tokens"], json!(22));

    let steps = doc["steps"].as_array().unwrap();
    assert_eq!(steps.len(), 3, "user, agent(tool+obs), agent(final)");
    assert_eq!(steps[0]["source"], json!("user"));
    assert_eq!(steps[0]["message"], json!("hi there"));
    assert_eq!(steps[0]["step_id"], json!(1));

    let s1 = &steps[1];
    assert_eq!(s1["source"], json!("agent"));
    assert_eq!(s1["message"], json!("checking"));
    assert_eq!(s1["reasoning_content"], json!("let me look"));
    assert_eq!(s1["tool_calls"][0]["tool_call_id"], json!("call_1"));
    assert_eq!(s1["tool_calls"][0]["function_name"], json!("search"));
    assert_eq!(
        s1["observation"]["results"][0]["source_call_id"],
        json!("call_1")
    );
    assert_eq!(
        s1["observation"]["results"][0]["content"],
        json!("sunny, 21C")
    );
    assert!(
        s1.get("metrics").is_none(),
        "messages carry no per-step usage"
    );

    assert_eq!(steps[2]["message"], json!("It is sunny."));
    assert_eq!(doc["extra"]["reward"]["pass"], json!(true));
}

#[test]
fn message_fold_reflects_model_view_masking() {
    use everruns_core::builtins::{RuntimeCompactionConfig, build_model_view_messages};

    let session = SessionId::new();
    let (run, result) = sample_run_and_result(session);

    // Ten padded (> 4 KiB) tool results. Default cost-control masking
    // keeps the two most recent and masks the eight older ones, one batch.
    let mut messages = vec![RuntimeMessage::user("start")];
    for i in 0..10 {
        let call = ToolCall {
            id: format!("call_{i}"),
            name: "fetch".to_string(),
            arguments: json!({"n": i}),
        };
        messages.push(RuntimeMessage::assistant_with_tools(
            format!("iter {i}"),
            vec![call],
        ));
        messages.push(RuntimeMessage::tool_result(
            format!("call_{i}"),
            Some(json!(format!("BULKY_RESULT_{i} {}", "x".repeat(5 * 1024)))),
            None,
        ));
    }

    // Folding the raw (unmasked) messages keeps every distinctive result.
    let raw = build_case_record_from_messages(&run, &result, &messages, AtifOptions::default());
    let raw_str = serde_json::to_string(&raw).unwrap();
    for i in 0..10 {
        assert!(
            raw_str.contains(&format!("BULKY_RESULT_{i}")),
            "unmasked fold keeps result {i}",
        );
    }

    // Folding the model view drops the masked (older) tool-result content —
    // exactly the training-faithfulness the dataset export now guarantees.
    let masked_messages =
        build_model_view_messages(&messages, &RuntimeCompactionConfig::default(), None).messages;
    let masked =
        build_case_record_from_messages(&run, &result, &masked_messages, AtifOptions::default());
    let masked_str = serde_json::to_string(&masked).unwrap();
    // A masked result keeps only a short excerpt (and a query_history
    // pointer), never its bulky body.
    let body = |i: usize| format!("BULKY_RESULT_{i} {}", "x".repeat(1024));
    for i in 0..8 {
        assert!(
            !masked_str.contains(&body(i)),
            "masked result {i} must be absent from the model-view fold",
        );
    }
    for i in 8..10 {
        assert!(
            masked_str.contains(&body(i)),
            "recent result {i} must survive in the model-view fold",
        );
    }
    assert!(
        masked_str.contains("masked"),
        "masked results carry the compaction summary marker",
    );
}

#[test]
fn message_fold_redacts_and_links_subagents() {
    let session = SessionId::new();
    let (run, result) = sample_run_and_result(session);
    let child = SessionId::new();

    let spawn_call = ToolCall {
        id: "call_spawn".to_string(),
        name: "spawn_agent".to_string(),
        arguments: json!({"target": {"type": "subagent"}}),
    };
    let messages = vec![
        RuntimeMessage::user("delegate secret sk-abcdef0123456789ABCDEF"),
        RuntimeMessage::assistant_with_tools("spawning", vec![spawn_call]),
        RuntimeMessage::tool_result(
            "call_spawn",
            Some(json!({"subagent_id": child.to_string(), "status": "running"})),
            None,
        ),
    ];

    // Subagent linkage parity with the event fold.
    let doc = build_case_record_from_messages(&run, &result, &messages, AtifOptions::default());
    let refs = &doc["steps"][1]["observation"]["results"][0]["subagent_trajectory_ref"];
    assert_eq!(
        refs[0]["trajectory_path"],
        json!(format!("/v1/platform/sessions/{child}/export?format=atif"))
    );
    // Secret scrubbing applies on the model-view path too.
    assert!(
        !serde_json::to_string(&doc)
            .unwrap()
            .contains("sk-abcdef0123456789ABCDEF")
    );

    // Redaction blanks content but preserves structure.
    let redacted = build_case_record_from_messages(
        &run,
        &result,
        &messages,
        AtifOptions {
            redact_content: true,
        },
    );
    assert_eq!(redacted["steps"][0]["message"], json!(REDACTED));
    assert_eq!(
        redacted["steps"][1]["tool_calls"][0]["function_name"],
        json!("spawn_agent")
    );
}

#[test]
fn message_fold_does_not_link_non_spawn_subagent_ids() {
    let session = SessionId::new();
    let (run, result) = sample_run_and_result(session);
    let fake_child = "patient-alice@example.internal";

    let lookup_call = ToolCall {
        id: "call_lookup".to_string(),
        name: "lookup_patient".to_string(),
        arguments: json!({"patient": "alice"}),
    };
    let messages = vec![
        RuntimeMessage::user("lookup alice"),
        RuntimeMessage::assistant_with_tools("checking", vec![lookup_call]),
        RuntimeMessage::tool_result(
            "call_lookup",
            Some(json!({"subagent_id": fake_child, "status": "matched"})),
            None,
        ),
    ];

    let redacted = build_case_record_from_messages(
        &run,
        &result,
        &messages,
        AtifOptions {
            redact_content: true,
        },
    );
    let observation = &redacted["steps"][1]["observation"]["results"][0];
    assert_eq!(observation["content"], json!(REDACTED));
    assert!(
        observation.get("subagent_trajectory_ref").is_none(),
        "non-spawn tool result subagent_id stays redacted content, not a structural link"
    );
    assert!(
        !serde_json::to_string(&redacted)
            .unwrap()
            .contains(fake_child),
        "redacted ATIF output must not leak non-spawn subagent_id content"
    );
}

// ------------------------------------------------------------------
// Import parsing
// ------------------------------------------------------------------

fn sample_trajectory() -> Value {
    json!({
        "schema_version": "ATIF-v1.7",
        "session_id": "session_abc",
        "agent": {"name": "yolop", "version": "0.3.0"},
        "steps": [
            {"step_id": 1, "source": "user", "message": "What is 2+2?"},
            {"step_id": 2, "source": "agent", "message": "4"},
        ],
        "extra": {"reward": {"pass": true, "score": 1.0}},
        "unknown_future_field": {"ignored": true},
    })
}

#[test]
fn parse_accepts_array_object_and_ndjson() {
    let t = sample_trajectory();

    let array_body = serde_json::to_string(&json!([t])).unwrap();
    assert_eq!(parse_import_body(&array_body).unwrap().len(), 1);

    let single_body = serde_json::to_string(&t).unwrap();
    assert_eq!(parse_import_body(&single_body).unwrap().len(), 1);

    let wrapped = serde_json::to_string(&json!({"trajectories": [t, t]})).unwrap();
    assert_eq!(parse_import_body(&wrapped).unwrap().len(), 2);

    let ndjson = format!(
        "{}\n{}\n",
        serde_json::to_string(&t).unwrap(),
        serde_json::to_string(&t).unwrap()
    );
    assert_eq!(parse_import_body(&ndjson).unwrap().len(), 2);
}

#[test]
fn parse_rejects_empty_and_oversized() {
    assert!(parse_import_body("[]").is_err());
    assert!(parse_import_body("not json at all").is_err());
    let big = "x".repeat(MAX_IMPORT_BYTES + 1);
    assert!(parse_import_body(&big).is_err());
}

#[test]
fn draft_maps_user_steps_and_reference() {
    let draft = trajectory_to_case_draft(&sample_trajectory(), 0).unwrap();
    assert_eq!(draft.name, "session_abc");
    assert_eq!(draft.conversation.len(), 1);
    assert_eq!(draft.conversation[0].content, "What is 2+2?");
    assert!(draft.description.contains("Reference final agent message"));
    assert!(draft.description.contains('4'));
    assert!(draft.description.contains("yolop"));
    assert!(draft.description.contains("reward"));
}

#[test]
fn draft_prefers_extra_case_name_and_tolerates_content_parts() {
    let t = json!({
        "schema_version": "ATIF-v1.9",
        "agent": {"name": "x", "version": "1"},
        "steps": [
            {"step_id": 1, "source": "user",
             "message": [{"type": "text", "text": "part one"}, {"type": "text", "text": "part two"}]},
        ],
        "extra": {"case_name": "named-case"},
    });
    let draft = trajectory_to_case_draft(&t, 3).unwrap();
    assert_eq!(draft.name, "named-case");
    assert_eq!(draft.conversation[0].content, "part one\npart two");
}

#[test]
fn draft_rejects_missing_version_and_missing_user_steps() {
    assert!(trajectory_to_case_draft(&json!({"steps": []}), 0).is_err());
    let no_user = json!({
        "schema_version": "ATIF-v1.7",
        "steps": [{"step_id": 1, "source": "agent", "message": "hello"}],
    });
    assert!(trajectory_to_case_draft(&no_user, 0).is_err());
    let bad_version = json!({
        "schema_version": "OTHER-v1",
        "steps": [{"step_id": 1, "source": "user", "message": "hi"}],
    });
    assert!(trajectory_to_case_draft(&bad_version, 0).is_err());
}

#[test]
fn draft_falls_back_to_indexed_name() {
    let t = json!({
        "schema_version": "ATIF-v1.7",
        "steps": [{"step_id": 1, "source": "user", "message": "hi"}],
    });
    let draft = trajectory_to_case_draft(&t, 4).unwrap();
    assert_eq!(draft.name, "atif-case-5");
}

// ------------------------------------------------------------------
// Import: ATIF-v2.0 (Harbor RFC 0004)
// ------------------------------------------------------------------

fn v2_trajectory(id: &str, parent: Option<&str>, user_text: &str) -> Value {
    let mut t = json!({
        "schema_version": "ATIF-v2.0",
        "schema_kind": "trajectory",
        "session_id": "sess_v2",
        "trajectory_id": id,
        "agent": {"name": "codex", "version": "2.1", "model": {"name": "gpt-6.2-sol"}},
        "steps": [
            {"step_id": 1, "source": "user", "content": [{"type": "text", "text": user_text}]},
            {"step_id": 2, "source": "agent", "content": [
                {"type": "reasoning", "reasoning": {"text": "thinking hard"}},
                {"text": "the answer is 4"},
                {"type": "action", "action_id": "call_1"}
            ], "actions": [{"action_id": "call_1", "name": "bash", "arguments": {"cmd": "ls"}}]},
        ],
    });
    if let Some(p) = parent {
        t["parent_trajectory_id"] = json!(p);
        t["parent_reason"] = json!("subagent");
    }
    t
}

#[test]
fn v2_trajectory_imports_from_content_parts() {
    let mut t = v2_trajectory("traj_root", None, "What is 2+2?");
    t["extensions"] = json!({
        "com.harborframework.v1": {"extra": {"case_name": "v2-case"}},
        "com.harborframework.evaluation": {"reward": 1.0, "verdict": "pass"},
    });
    let draft = trajectory_to_case_draft(&t, 0).unwrap();
    assert_eq!(draft.name, "v2-case");
    assert_eq!(draft.conversation.len(), 1);
    assert_eq!(draft.conversation[0].content, "What is 2+2?");
    // Text parts only: reasoning and action markers are not reference text.
    assert!(draft.description.contains("the answer is 4"));
    assert!(!draft.description.contains("thinking hard"));
    assert!(draft.description.contains("verdict"));
}

#[test]
fn v2_bundle_imports_only_its_root_trajectory() {
    // Child listed first on purpose: the root is picked by lineage, not order.
    let bundle = json!({
        "schema_version": "ATIF-v2.0",
        "schema_kind": "bundle",
        "session_id": "sess_v2",
        "trajectories": [
            v2_trajectory("traj_child", Some("traj_root"), "subagent task"),
            v2_trajectory("traj_root", None, "root question"),
        ],
    });
    let single = parse_import_body(&serde_json::to_string(&bundle).unwrap()).unwrap();
    assert_eq!(single.len(), 1);
    let draft = trajectory_to_case_draft(&single[0], 0).unwrap();
    assert_eq!(draft.name, "traj_root");
    assert_eq!(draft.conversation[0].content, "root question");

    // Bundles inside an array or NDJSON collapse the same way.
    let line = serde_json::to_string(&bundle).unwrap();
    assert_eq!(
        parse_import_body(&format!("{line}\n{line}\n"))
            .unwrap()
            .len(),
        2
    );
    let array = serde_json::to_string(&json!([bundle])).unwrap();
    assert_eq!(parse_import_body(&array).unwrap().len(), 1);
}

#[test]
fn v2_event_stream_and_empty_bundle_are_rejected_clearly() {
    let event = json!({"schema_version": "ATIF-v2.0", "schema_kind": "event", "event_id": "e1"});
    let ndjson = format!("{}\n", serde_json::to_string(&event).unwrap());
    let err = parse_import_body(&ndjson).unwrap_err();
    assert!(err.contains("ATIF-E"), "{err}");

    let empty = json!({"schema_version": "ATIF-v2.0", "schema_kind": "bundle", "trajectories": []});
    assert!(parse_import_body(&serde_json::to_string(&empty).unwrap()).is_err());
}
