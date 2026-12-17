use super::*;
use crate::runtime::typed_id::SessionId;
use crate::runtime::user_hook_types::HookId;
use crate::runtime::user_hook_types::PortableHookHandler;
use std::sync::Mutex;

/// The published 1.1.0 hooks schema; every event object we produce must
/// validate against its producer definition.
const HOOKS_SCHEMA: &str =
    include_str!("../../../core/src/plugins/schemas/1.1.0/hooks.schema.json");

fn assert_conforms(definition: &str, value: &Value) {
    let schema: Value = serde_json::from_str(HOOKS_SCHEMA).unwrap();
    let wrapper = json!({
        "$schema": schema["$schema"],
        "$ref": format!("#/$defs/{definition}"),
        "$defs": schema["$defs"],
    });
    let validator = jsonschema::validator_for(&wrapper).unwrap();
    let errors: Vec<String> = validator
        .iter_errors(value)
        .map(|error| error.to_string())
        .collect();
    assert!(
        errors.is_empty(),
        "{definition} rejected {value}: {errors:?}"
    );
}

fn payload(event: HookEvent, data: Value) -> HookPayload {
    HookPayload {
        event,
        hook_id: HookId("capability:plugin:demo:pre_tool_use_0".into()),
        session_id: SessionId::from_seed(7),
        turn_id: Some("turn_1".into()),
        org_id: None,
        agent_id: None,
        ts: "2026-12-17T00:00:00Z".into(),
        data,
    }
}

fn out(exit_code: i32, stdout: &str) -> BashExecOutput {
    BashExecOutput {
        exit_code,
        stdout: stdout.into(),
        stderr: String::new(),
    }
}

#[test]
fn expands_plugin_placeholders_once() {
    assert_eq!(
        expand_portable_arg("${PLUGIN_ROOT}/x:${PLUGIN_DATA}", "/r", "/d"),
        "/r/x:/d"
    );
    // Single pass: an expansion that yields a placeholder is not re-expanded.
    assert_eq!(
        expand_portable_arg("${PLUGIN_ROOT}", "${PLUGIN_DATA}", "/d"),
        "${PLUGIN_DATA}"
    );
    assert_eq!(
        expand_portable_arg("${PLUGIN_OTHER} $HOME", "/r", "/d"),
        "${PLUGIN_OTHER} $HOME"
    );
}

#[test]
fn session_start_and_stop_inputs_conform() {
    let start = portable_hook_input(&payload(HookEvent::SessionStart, json!({}))).unwrap();
    assert_conforms("sessionStartInput", &start);
    assert_eq!(start["cwd"], AGENT_CWD);

    let stop = portable_hook_input(&payload(
        HookEvent::Stop,
        json!({"continuation_active": true}),
    ))
    .unwrap();
    assert_conforms("stopInput", &stop);
    assert_eq!(stop["continuation_active"], true);
}

#[test]
fn prompt_input_conforms() {
    let input = portable_hook_input(&payload(
        HookEvent::UserPromptSubmit,
        json!({"message": "deploy it", "extra": 1}),
    ))
    .unwrap();
    assert_conforms("userPromptSubmitInput", &input);
    assert_eq!(input["prompt"], "deploy it");
}

#[test]
fn everruns_only_events_have_no_input() {
    assert!(portable_hook_input(&payload(HookEvent::TurnEnd, json!({}))).is_none());
    assert!(portable_hook_input(&payload(HookEvent::SessionEnd, json!({}))).is_none());
}

#[test]
fn pre_tool_inputs_conform_for_every_profile() {
    let cases = [
        ("bash", json!({"command": "ls"}), Some("shell")),
        (
            "read_file",
            json!({"path": "src/lib.rs"}),
            Some("file.read"),
        ),
        (
            "write_file",
            json!({"path": "/workspace/a", "content": "x"}),
            Some("file.modify"),
        ),
        ("edit_file", json!({"path": "a"}), Some("file.modify")),
        ("delete_file", json!({"path": "a"}), Some("file.modify")),
        (
            "web_fetch",
            json!({"url": "https://example.com"}),
            Some("web.fetch"),
        ),
        ("web_search", json!({"query": "rust"}), Some("web.search")),
        (
            "mcp_github__create_issue",
            json!({"title": "t"}),
            Some("mcp"),
        ),
        ("spawn_agent", json!({"task": "t"}), None),
    ];
    for (tool, args, profile) in cases {
        let input = portable_hook_input(&payload(
            HookEvent::PreToolUse,
            json!({"tool_name": tool, "tool_call_id": "call_1", "arguments": args}),
        ))
        .unwrap();
        assert_conforms("preToolUseInput", &input);
        assert_eq!(
            input
                .get("tool_profile")
                .map(|p| p["name"].as_str().unwrap()),
            profile,
            "{tool}"
        );
    }
}

#[test]
fn read_file_profile_uses_absolute_paths() {
    let profile = tool_profile("read_file", &json!({"path": "./src/a.rs"}), None).unwrap();
    assert_eq!(profile["input"]["path"], "/workspace/src/a.rs");
}

#[test]
fn mcp_profile_uses_the_server_tool_name() {
    let profile = tool_profile("mcp_github__create_issue", &json!({}), None).unwrap();
    assert_eq!(profile["input"]["name"], "create_issue");
}

#[test]
fn post_tool_inputs_conform() {
    let cases = [
        (
            "bash",
            json!({"command": "ls"}),
            json!({"result": {"stdout": "a\n", "stderr": "", "exit_code": 0}}),
            Some("shell"),
        ),
        (
            "read_file",
            json!({"path": "a"}),
            json!({"result": {"content": "hi"}}),
            Some("file.read"),
        ),
        (
            "read_file",
            json!({"path": "a"}),
            json!({"error": "not found"}),
            Some("file.read"),
        ),
        (
            "write_file",
            json!({"path": "a"}),
            json!({"result": {"ok": true}}),
            Some("file.modify"),
        ),
        (
            "web_fetch",
            json!({"url": "https://example.com"}),
            json!({"result": {"status_code": 200, "content": "page"}}),
            Some("web.fetch"),
        ),
        (
            "web_search",
            json!({"query": "rust"}),
            json!({"result": {"results": [{"url": "https://r.rs", "title": "Rust", "snippet": "s"}]}}),
            Some("web.search"),
        ),
        (
            "mcp_github__create_issue",
            json!({}),
            json!({"result": {"content": [{"type": "text", "text": "ok"}]}}),
            Some("mcp"),
        ),
        // A result we cannot project drops the whole profile.
        (
            "mcp_github__create_issue",
            json!({}),
            json!({"result": "plain"}),
            None,
        ),
        (
            "bash",
            json!({"command": "ls"}),
            json!({"error": "sandbox unavailable"}),
            None,
        ),
    ];
    for (tool, args, outcome, profile) in cases {
        let mut data = json!({"tool_name": tool, "tool_call_id": "call_1", "arguments": args});
        for (key, value) in outcome.as_object().unwrap() {
            data[key] = value.clone();
        }
        let input = portable_hook_input(&payload(HookEvent::PostToolUse, data)).unwrap();
        assert_conforms("postToolUseInput", &input);
        assert_eq!(
            input
                .get("tool_profile")
                .map(|p| p["name"].as_str().unwrap()),
            profile,
            "{tool} {outcome}"
        );
    }
}

#[test]
fn empty_output_is_no_opinion() {
    for event in [
        HookEvent::SessionStart,
        HookEvent::UserPromptSubmit,
        HookEvent::PreToolUse,
        HookEvent::PostToolUse,
        HookEvent::Stop,
    ] {
        assert!(matches!(
            parse_portable_output(event, &out(0, " \n")),
            HookOutcome::Allow
        ));
    }
}

#[test]
fn parses_each_event_contract() {
    assert!(matches!(
        parse_portable_output(HookEvent::SessionStart, &out(0, r#"{"additional_context":"ctx"}"#)),
        HookOutcome::Context { additional_context } if additional_context == "ctx"
    ));
    assert!(matches!(
        parse_portable_output(HookEvent::UserPromptSubmit, &out(0, r#"{"decision":"deny","reason":"no"}"#)),
        HookOutcome::Block { reason, .. } if reason == "no"
    ));
    assert!(matches!(
        parse_portable_output(
            HookEvent::UserPromptSubmit,
            &out(0, r#"{"additional_context":"c"}"#)
        ),
        HookOutcome::Context { .. }
    ));
    assert!(matches!(
        parse_portable_output(HookEvent::PreToolUse, &out(0, r#"{"decision":"allow"}"#)),
        HookOutcome::Allow
    ));
    assert!(matches!(
        parse_portable_output(
            HookEvent::PreToolUse,
            &out(0, r#"{"decision":"deny","reason":"r"}"#)
        ),
        HookOutcome::Block { .. }
    ));
    assert!(matches!(
        parse_portable_output(
            HookEvent::PostToolUse,
            &out(0, r#"{"additional_context":"c"}"#)
        ),
        HookOutcome::Context { .. }
    ));
    assert!(matches!(
        parse_portable_output(HookEvent::Stop, &out(0, r#"{"decision":"continue","reason":"tests fail"}"#)),
        HookOutcome::Continue { reason } if reason == "tests fail"
    ));
}

#[test]
fn rejects_outputs_outside_the_contract() {
    let invalid = [
        (HookEvent::SessionStart, "{}"),
        (HookEvent::SessionStart, r#"{"additional_context":""}"#),
        (
            HookEvent::SessionStart,
            r#"{"additional_context":"c","x":1}"#,
        ),
        (HookEvent::UserPromptSubmit, r#"{"decision":"deny"}"#),
        (HookEvent::UserPromptSubmit, r#"{"decision":"allow"}"#),
        (
            HookEvent::PreToolUse,
            r#"{"decision":"allow","reason":"r"}"#,
        ),
        (HookEvent::PreToolUse, r#"{"additional_context":"c"}"#),
        (
            HookEvent::PostToolUse,
            r#"{"decision":"deny","reason":"r"}"#,
        ),
        (HookEvent::Stop, r#"{"decision":"continue"}"#),
        (HookEvent::Stop, "not json"),
        (
            HookEvent::Stop,
            r#"{"decision":"continue","reason":"a"} {}"#,
        ),
        (HookEvent::PreToolUse, "[]"),
    ];
    for (event, stdout) in invalid {
        assert!(
            matches!(
                parse_portable_output(event, &out(0, stdout)),
                HookOutcome::Error { .. }
            ),
            "{event:?} {stdout}"
        );
    }
}

#[test]
fn nonzero_exit_is_failure_even_with_valid_output() {
    assert!(matches!(
        parse_portable_output(
            HookEvent::PreToolUse,
            &out(2, r#"{"decision":"deny","reason":"r"}"#)
        ),
        HookOutcome::Error { .. }
    ));
}

struct Recording {
    seen: Mutex<Vec<(Vec<String>, String, String)>>,
    reply: BashExecOutput,
}

#[async_trait]
impl BashHookDispatcher for Recording {
    async fn dispatch(
        &self,
        _payload: &HookPayload,
        _command: &str,
        _env: &std::collections::BTreeMap<String, String>,
        _opts: &ExecutorOpts,
    ) -> Result<BashExecOutput, String> {
        Err("bash not expected".into())
    }

    async fn dispatch_portable(
        &self,
        run: &PortableHookRun<'_>,
        _opts: &ExecutorOpts,
    ) -> Result<BashExecOutput, String> {
        self.seen
            .lock()
            .unwrap()
            .push((run.args.clone(), run.root.clone(), run.stdin.clone()));
        Ok(self.reply.clone())
    }
}

#[tokio::test]
async fn executor_expands_args_and_sends_the_event() {
    let dispatcher = Arc::new(Recording {
        seen: Mutex::new(Vec::new()),
        reply: out(0, r#"{"decision":"deny","reason":"blocked by policy"}"#),
    });
    let executor = PortableHookExecutor {
        handler: PortableHookHandler {
            plugin: "guard".into(),
            command: "./bin/check".into(),
            args: vec!["--root=${PLUGIN_ROOT}".into()],
            files: Vec::new(),
        },
        dispatcher: dispatcher.clone(),
    };
    let outcome = executor
        .run(
            payload(
                HookEvent::PreToolUse,
                json!({"tool_name": "bash", "tool_call_id": "c1", "arguments": {"command": "rm -rf /"}}),
            ),
            &ExecutorOpts::default(),
        )
        .await;
    assert!(matches!(outcome, HookOutcome::Block { reason, .. } if reason == "blocked by policy"));
    let seen = dispatcher.seen.lock().unwrap();
    assert_eq!(seen[0].0, vec!["--root=/.plugins/guard".to_string()]);
    assert_eq!(seen[0].1, "/.plugins/guard");
    let stdin: Value = serde_json::from_str(&seen[0].2).unwrap();
    assert_eq!(stdin["tool_profile"]["input"]["command"], "rm -rf /");
}
