//! Host-opt-in schema validation at the pre-tool policy boundary.
//!
//! Provider schemas may be permissive projections. Validate the authoritative
//! schema after argument transforms, independently of malformed-JSON repair.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use jsonschema::{Validator, error::ValidationErrorKind};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::Capability;
use crate::builtins::capabilities::CapabilityStatus;
use crate::tool_context::ToolContext;
use crate::tool_hooks::{BeforeToolDecision, BeforeToolHook, PolicyGate};
use crate::tool_types::{ToolCall, ToolDefinition};

pub const TOOL_ARGUMENT_VALIDATION_CAPABILITY_ID: &str = "tool_argument_validation";
const VALIDATOR_CACHE_LIMIT: usize = 128;

/// Host-installed validation of final tool arguments.
///
/// This execution policy is outside the default capability bundles. The host
/// registers it, then activates its ID; registration alone does not enable it.
pub struct ToolArgumentValidationCapability;

#[async_trait]
impl Capability for ToolArgumentValidationCapability {
    fn id(&self) -> &str {
        TOOL_ARGUMENT_VALIDATION_CAPABILITY_ID
    }

    fn name(&self) -> &str {
        "Tool Argument Validation"
    }

    fn description(&self) -> &str {
        "Validates tool arguments against their full JSON Schema before invocation."
    }

    fn status(&self) -> CapabilityStatus {
        CapabilityStatus::Available
    }

    fn category(&self) -> Option<&str> {
        Some("Guardrails")
    }

    fn is_guardrail(&self) -> bool {
        true
    }

    fn before_tool_hooks(&self, _config: &serde_json::Value) -> Vec<Arc<dyn BeforeToolHook>> {
        // Like approval, validation must see the arguments after all rewrites.
        vec![Arc::new(PolicyGate(ToolArgumentValidationHook::default()))]
    }
}

#[derive(Default)]
struct ToolArgumentValidationHook {
    validators: Mutex<HashMap<[u8; 32], Arc<Validator>>>,
}

impl ToolArgumentValidationHook {
    fn validator(&self, schema: &Value) -> Option<Arc<Validator>> {
        let key: [u8; 32] = Sha256::digest(schema.to_string().as_bytes()).into();
        let mut cache = self.validators.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(validator) = cache.get(&key) {
            return Some(validator.clone());
        }
        // References within the schema work, but validation must never perform
        // network or filesystem retrieval, even if another crate enables it.
        let validator = Arc::new(jsonschema::options().offline().build(schema).ok()?);
        if cache.len() < VALIDATOR_CACHE_LIMIT {
            cache.insert(key, validator.clone());
        }
        Some(validator)
    }
}

#[async_trait]
impl BeforeToolHook for ToolArgumentValidationHook {
    async fn before_exec(
        &self,
        tool_call: ToolCall,
        tool_def: &ToolDefinition,
        context: &ToolContext,
    ) -> BeforeToolDecision {
        let validator = (tool_call.name == tool_def.name())
            .then(|| self.validator(tool_def.full_parameters()))
            .flatten();
        let Some(validator) = validator else {
            // A schema configuration fault must not silently disable the gate.
            // Compiler errors may contain schema data: never render them here.
            return BeforeToolDecision::Block {
                tool_call,
                reason: json!({
                    "error": "invalid_tool_schema",
                    "message": "The host must provide a valid, self-contained tool schema.",
                    "retryable": false
                })
                .to_string(),
                user_message: None,
            };
        };
        // Match the registry's execution view without rewriting the authorized
        // call: narration is reserved, and registered tools may accept retired
        // argument forms through their existing upgrade hook.
        let arguments = tool_call.execution_arguments();
        let arguments = match context
            .tool_registry
            .as_ref()
            .and_then(|r| r.get(&tool_call.name))
        {
            Some(tool) => tool.upgrade_arguments(arguments),
            None => arguments,
        };
        let Some(error) = validator.iter_errors(&arguments).next() else {
            return BeforeToolDecision::Continue(tool_call);
        };
        // THREAT[TM-TOOL-070]: validator Display, instance paths and unknown
        // property names can contain argument values. Emit only a fixed message
        // and a bounded path into the registered schema, never the instance.
        let message = match error.kind() {
            ValidationErrorKind::Required { .. } => "A required argument is missing.",
            ValidationErrorKind::Type { .. } => "An argument has the wrong JSON type.",
            ValidationErrorKind::AdditionalProperties { .. } => "An argument is unsupported.",
            ValidationErrorKind::Enum { .. } => "An argument is outside the allowed values.",
            _ => "The arguments do not match the tool schema.",
        };
        let reason = json!({
            "error": "invalid_tool_arguments",
            "message": message,
            "schema_path": error.schema_path().as_str().chars().take(512).collect::<String>(),
            "retryable": true,
            "correction": "Correct the arguments using the full tool schema and call the tool again."
        }).to_string();
        BeforeToolDecision::Block {
            tool_call,
            reason,
            user_message: None,
        }
    }
}

#[cfg(test)]
#[path = "tool_argument_validation_tests.rs"]
mod tests;
