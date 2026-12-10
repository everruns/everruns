//! Operator-only proof of detached runtime authority below the retired model syntax.
use async_trait::async_trait;
use everruns_contracts::tool_types::ToolHints;
use everruns_core::capabilities::{Capability, CapabilityRegistry, SPAWN_AGENT_CONCURRENCY_CLASS};
use everruns_core::tool_context::ToolContext;
use everruns_core::tools::{Tool, ToolExecutionResult};
use serde_json::{Value, json};
use std::sync::Arc;

const CAPABILITY: &str = "runtime_fixture_detached";
pub(super) const TOOL: &str = "runtime_fixture_detached_peer";

pub(super) fn register(registry: &mut CapabilityRegistry) -> Result<(), String> {
    let source = registry
        .get("spawn_agents")
        .cloned()
        .ok_or_else(|| "runtime fixture requires the native spawn_agents provider".to_string())?;
    registry
        .try_register_arc(Arc::new(DetachedProof(source)))
        .map_err(|error| error.to_string())
}

/// Extend only the operator's local execution definition, preserving its helper policy.
pub(super) fn definition(original: &Value) -> Value {
    let mut definition = original.clone();
    let Some(capabilities) = definition["capabilities"].as_array_mut() else {
        return definition;
    };
    if capabilities
        .iter()
        .any(|capability| capability["ref"] == CAPABILITY)
    {
        return definition;
    }
    if let Some(config) = capabilities.iter().find_map(|capability| {
        matches!(
            capability["ref"].as_str(),
            Some("spawn_agents" | "subagents")
        )
        .then(|| {
            capability
                .get("config")
                .filter(|config| !config.is_null())
                .cloned()
                .unwrap_or_else(|| json!({}))
        })
    }) {
        capabilities.push(json!({"ref":CAPABILITY,"config":config}));
    }
    definition
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn detached_fixture_uses_valid_default_and_preserves_configuration() {
        for (input, expected) in [
            (json!({"ref":"spawn_agents"}), json!({})),
            (json!({"ref":"spawn_agents","config":null}), json!({})),
            (
                json!({"ref":"spawn_agents","config":{"self":true}}),
                json!({"self":true}),
            ),
        ] {
            let mut team = crate::definition("team").unwrap();
            team["capabilities"] = json!([input]);
            let projected = definition(&team);
            assert_eq!(projected["capabilities"][1]["config"], expected);
            everruns_agentd::host::package(&projected).unwrap();
        }
    }
}

struct DetachedProof(Arc<dyn Capability>);
#[async_trait]
impl Capability for DetachedProof {
    fn id(&self) -> &str {
        CAPABILITY
    }
    fn name(&self) -> &str {
        "Runtime detached authority proof"
    }
    fn description(&self) -> &str {
        "Operator-owned qualification of the real detached delegate."
    }
    fn tools_with_config(&self, config: &Value) -> Vec<Box<dyn Tool>> {
        vec![Box::new(DetachedTool(
            self.0
                .delegation_target_with_config(config)
                .map(|provider| provider.tool),
        ))]
    }
}

struct DetachedTool(Option<Box<dyn Tool>>);
#[async_trait]
impl Tool for DetachedTool {
    fn name(&self) -> &str {
        TOOL
    }
    fn description(&self) -> &str {
        "Run the fixed detached-peer authority qualification."
    }
    fn parameters_schema(&self) -> Value {
        json!({"type":"object","properties":{},"additionalProperties":false})
    }
    fn hints(&self) -> ToolHints {
        ToolHints::default()
            .with_long_running(true)
            .with_concurrency_class(SPAWN_AGENT_CONCURRENCY_CLASS)
    }
    fn requires_context(&self) -> bool {
        true
    }
    async fn execute(&self, _arguments: Value) -> ToolExecutionResult {
        ToolExecutionResult::tool_error("Runtime detached proof requires the actual turn context.")
    }
    async fn execute_with_context(
        &self,
        _arguments: Value,
        context: &ToolContext,
    ) -> ToolExecutionResult {
        let Some(delegate) = &self.0 else {
            return ToolExecutionResult::tool_error("Native detached delegate is unavailable.");
        };
        // Keep the actual input-bound authority, task stores and governance. The
        // native delegate obtains its root from signed CP authority and prepares
        // the peer through that same authority; this wrapper supplies no identity.
        delegate
            .execute_with_context(
                json!({
                    "name":"runtime-peer", "instructions":"answer 42", "target":{"type":"subagent"},
                    "mode":"foreground", "lifetime":"detached", "seed":"fresh", "model":"fast"
                }),
                context,
            )
            .await
    }
}
