//! Offline proof through the same public session API an embedding host uses.
#![cfg(feature = "builtins")]
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use everruns::approval::{ApprovalDecision, ToolApprover, async_trait};
use everruns::hosting::services::HostServices;
use everruns::{
    Agent, CapabilityRef, FunctionTool, InMemoryEngine, LlmSimConfig, Model, SessionEventKind,
    ToolArgumentValidation, ToolCall,
};
use serde_json::{Value, json};

#[derive(Clone)]
struct Reject;

#[async_trait]
impl ToolApprover for Reject {
    async fn approve(
        &self,
        _session: everruns::SessionId,
        _call: &ToolCall,
        _definition: &everruns::ToolDefinition,
    ) -> ApprovalDecision {
        ApprovalDecision::Reject
    }
}

async fn run(arguments: Value, enabled: bool, approval: bool) -> (usize, bool, Value) {
    run_with_repair(arguments, enabled, approval, false).await
}

async fn run_with_repair(
    arguments: Value,
    enabled: bool,
    approval: bool,
    repair: bool,
) -> (usize, bool, Value) {
    let invoked = Arc::new(AtomicUsize::new(0));
    let calls = invoked.clone();
    let mut tool = FunctionTool::new(
        "count_items",
        "Count items.",
        json!({"type": "object", "properties": {"count": {"type": "integer"}}, "required": ["count"], "additionalProperties": false}),
        move |_arguments: Value| {
            let calls = calls.clone();
            async move {
                calls.fetch_add(1, Ordering::SeqCst);
                Ok::<_, String>(json!({"ok": true}))
            }
        },
    );
    if approval {
        tool = tool.always_needs_approval();
    }
    let mut builder = Agent::builder()
        .instructions("Count items.")
        .model(Model::simulated_with_config(
            LlmSimConfig::fixed("Done.").with_tool_call_sequence(vec![
                vec![ToolCall {
                    id: "call_1".into(),
                    name: "count_items".into(),
                    arguments,
                }],
                vec![],
            ]),
        ))
        .tool(tool)
        .host_services(HostServices::new().register(ToolArgumentValidation))
        .capability(CapabilityRef::new("tool_search").config(json!({"threshold": 1})))
        .approver(Reject);
    if enabled {
        builder = builder.capability("tool_argument_validation");
    }
    if repair {
        builder = builder.capability("tool_call_repair");
    }
    let session = InMemoryEngine::new().create(builder.build().unwrap());
    let context = session.inspect().await.unwrap();
    let offered = context
        .tools
        .iter()
        .find(|tool| tool.name == "count_items")
        .unwrap();
    assert!(
        offered.parameters.pointer("/properties/count").is_none(),
        "fixture must advertise the deferred stub"
    );
    let mut stream = session.events();
    let turn = session.run("Count items.").await.unwrap();
    assert!(turn.success, "{:?}", turn.error);
    while let Some(event) = stream.try_recv().unwrap() {
        if let SessionEventKind::ToolCompleted { success, .. } = &event.kind {
            return (
                invoked.load(Ordering::SeqCst),
                *success,
                event.canonical_json().clone(),
            );
        }
    }
    panic!("tool completion must be emitted");
}

#[tokio::test]
async fn opt_in_blocks_invalid_input_before_invocation_without_value_in_diagnostic() {
    let (invoked, success, event) = run(json!({"count": "private-value"}), true, false).await;
    assert_eq!(invoked, 0);
    assert!(!success);
    let error = event["data"]["error"].as_str().unwrap();
    assert!(error.contains("invalid_tool_arguments"));
    assert!(!error.contains("private-value"));
}

#[tokio::test]
async fn valid_input_invokes_the_tool() {
    let (invoked, success, _) = run(json!({"count": 3}), true, false).await;
    assert_eq!(invoked, 1);
    assert!(success);
}

#[tokio::test]
async fn registration_preserves_existing_registry_validation() {
    let (invoked, success, event) = run(json!({"count": "value"}), false, false).await;
    assert_eq!(invoked, 0);
    assert!(!success);
    let error = event["data"]["error"].as_str().unwrap();
    assert!(!error.starts_with("blocked by pre_tool_use hook:"));
    let diagnostic: Value = serde_json::from_str(error).unwrap();
    assert_eq!(diagnostic["code"], "invalid_tool_arguments");
}

#[tokio::test]
async fn valid_schema_does_not_grant_tool_approval() {
    let (invoked, success, _) = run(json!({"count": 3}), true, true).await;
    assert_eq!(invoked, 0);
    assert!(!success);
}

#[tokio::test]
async fn malformed_json_repair_still_runs_before_schema_validation() {
    let (invoked, success, _) = run_with_repair(json!("{\"count\": 3,}"), true, false, true).await;
    assert_eq!(invoked, 1);
    assert!(success);
}
