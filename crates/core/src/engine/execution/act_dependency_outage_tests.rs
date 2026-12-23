//! Dec 22 replay: one organization's sessions hit a GitHub outage. After the
//! first few failures the rest are answered by the breaker without running
//! (`crate::engine::dependency_outage`), and ordinary tool errors never trip it.

use crate::ToolExecutionResult;
use crate::engine::execution::{ActAtom, ActInput, ExecutionContext};
use crate::engine::test_fixtures::NoopEventEmitter;
use crate::engine::tool_types::{ToolCall, ToolDefinition, ToolHints};
use crate::engine::tools::ToolRegistry;
use crate::engine::typed_id::{AgentId, HarnessId, MessageId, SessionId, TurnId};
use async_trait::async_trait;
use everruns_contracts::BuiltinTool;
use serde_json::json;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

struct Failing {
    name: String,
    runs: Arc<AtomicUsize>,
    outcome: fn() -> ToolExecutionResult,
}

#[async_trait]
impl crate::engine::tools::Tool for Failing {
    fn name(&self) -> &str {
        &self.name
    }

    fn description(&self) -> &str {
        "fails"
    }

    fn parameters_schema(&self) -> serde_json::Value {
        json!({"type": "object"})
    }

    async fn execute(&self, _arguments: serde_json::Value) -> ToolExecutionResult {
        self.runs.fetch_add(1, Ordering::SeqCst);
        (self.outcome)()
    }
}

fn definition(name: &str, capability: &str) -> ToolDefinition {
    ToolDefinition::Builtin(BuiltinTool {
        name: name.to_string(),
        display_name: None,
        description: "fails".to_string(),
        parameters: json!({"type": "object"}),
        policy: Default::default(),
        category: None,
        deferrable: Default::default(),
        hints: ToolHints {
            capability_id: Some(capability.to_string()),
            capability_name: Some("GitHub".to_string()),
            ..ToolHints::default()
        },
        full_parameters: None,
    })
}

/// One call in a fresh session; returns its error text.
async fn call(
    name: &str,
    capability: &str,
    outcome: fn() -> ToolExecutionResult,
    runs: &Arc<AtomicUsize>,
) -> String {
    let mut executor = ToolRegistry::with_defaults();
    executor.register(Failing {
        name: name.to_string(),
        runs: runs.clone(),
        outcome,
    });
    let atom = ActAtom::new(executor, NoopEventEmitter);
    let input = ActInput {
        org_id: Some(1),
        context: ExecutionContext::new(SessionId::new(), TurnId::new(), MessageId::new()),
        harness_id: HarnessId::from_seed(1),
        agent_id: Some(AgentId::new()),
        tool_calls: vec![ToolCall {
            id: "call_1".to_string(),
            name: name.to_string(),
            arguments: json!({}),
        }],
        tool_definitions: vec![definition(name, capability)],
        locale: None,
        blueprint_id: None,
        network_access: None,
        parallel_tool_calls: None,
    };
    let result = atom.execute(input).await.unwrap();
    let call = &result.results[0];
    assert!(!call.success);
    call.result.error.clone().unwrap_or_default()
}

#[tokio::test]
async fn an_outage_is_answered_by_the_breaker_after_three_failures() {
    // Unique capability: the process's breakers are shared by parallel tests.
    let capability = format!("github-{}", uuid::Uuid::now_v7());
    let runs = Arc::new(AtomicUsize::new(0));
    let unreachable = || ToolExecutionResult::service_unreachable("GitHub");
    for _ in 0..3 {
        let error = call("get_github_pull_request", &capability, unreachable, &runs).await;
        assert!(
            error.contains("could not be reached (platform outage)"),
            "{error}"
        );
        assert!(
            !error.contains("has to connect"),
            "an outage must not ask to connect: {error}"
        );
    }
    // Another session of the same org: refused without running.
    let error = call("upsert_github_comment", &capability, unreachable, &runs).await;
    assert_eq!(runs.load(Ordering::SeqCst), 3);
    assert!(
        error.contains("has been unreachable from Everruns since"),
        "{error}"
    );
    assert!(
        error.contains("calls failed in this organization"),
        "{error}"
    );
}

#[tokio::test]
async fn ordinary_tool_errors_never_trip_the_breaker() {
    let capability = format!("web_fetch-{}", uuid::Uuid::now_v7());
    let runs = Arc::new(AtomicUsize::new(0));
    let timeout = || ToolExecutionResult::tool_error("Request timed out waiting for the server");
    for _ in 0..6 {
        call("web_fetch", &capability, timeout, &runs).await;
    }
    assert_eq!(runs.load(Ordering::SeqCst), 6);
}

#[tokio::test]
async fn an_unreachable_internal_error_reads_as_an_outage() {
    let capability = format!("slack-{}", uuid::Uuid::now_v7());
    let runs = Arc::new(AtomicUsize::new(0));
    let blocked = || {
        ToolExecutionResult::internal_error_msg(
            "send failed: error sending request for url (https://slack.com/api/chat.postMessage)",
        )
    };
    let error = call("send_message", &capability, blocked, &runs).await;
    assert!(error.contains("(platform outage)"), "{error}");
    assert!(
        !error.contains("slack.com"),
        "internal details stay hidden: {error}"
    );
    let bug = || ToolExecutionResult::internal_error_msg("row not found");
    let error = call("send_message", &format!("{capability}-bug"), bug, &runs).await;
    assert_eq!(error, "An internal error occurred while executing the tool");
}
