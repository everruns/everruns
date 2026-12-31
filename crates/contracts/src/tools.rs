//! Tool outcomes shared by runtimes and provider services.

use crate::error_causes::{Causes, WithCauses};
use crate::tool_types::{
    ConnectionRequired, ConnectionRequiredSubject, ToolResult, ToolResultImage,
};
use serde_json::Value;
use tracing::error;

// ============================================================================
// Tool Execution Result - Error Handling Contract
// ============================================================================

/// Result of a tool execution.
///
/// This enum distinguishes between different outcomes:
/// - `Success`: Tool executed successfully, result is returned to LLM
/// - `SuccessWithImages`: Successful execution with JSON result plus images
/// - `ToolError`: Tool-level error that should be shown to the LLM
///   (e.g., "City not found", "Invalid date format")
/// - `InternalError`: System-level error that should NOT be exposed to the LLM
///   (e.g., database connection failure, API key issues)
///
/// # Security
///
/// Internal errors are logged but replaced with a generic message when
/// returned to the LLM. This prevents leaking sensitive information like
/// database errors, API keys, or internal system details.

#[derive(Debug)]
pub enum ToolExecutionResult {
    /// Successful execution with a JSON result
    Success(Value),

    /// Successful execution with a JSON result and images.
    /// Images are sent to the LLM as native image content blocks
    /// (not stringified JSON), enabling visual understanding.
    SuccessWithImages {
        result: Value,
        images: Vec<ToolResultImage>,
    },

    /// Tool-level error that is safe to show to the LLM
    ///
    /// Use this for expected error conditions that the LLM should know about,
    /// such as validation errors, resource not found, etc.
    ToolError(String),

    /// Internal/system error that should NOT be exposed to the LLM
    ///
    /// Use this for unexpected errors like network failures, database errors,
    /// or other internal issues. The error details will be logged but replaced
    /// with a generic message when returned to the LLM.
    InternalError(ToolInternalError),

    /// A connection is required to execute this tool.
    ///
    /// Instead of returning an error, this signals that the workflow should
    /// pause and ask the client to set up a connection for the given provider.
    /// The UI renders an inline setup prompt; once setup is confirmed (or
    /// skipped), a tool result is submitted and execution resumes.
    ConnectionRequired {
        /// Connection provider id (e.g. "daytona", "brave_search")
        provider: String,
        /// Whose grant is missing. Absent for provider-only integrations.
        subject: Option<ConnectionRequiredSubject>,
        /// Relative UI route where the missing grant can be configured.
        setup_url: Option<String>,
    },

    /// A policy gate settled the call without running it; record this outcome
    /// as is. It is a block, or a deferral whose structured result (a hosted
    /// approval request) the engine turns into a pause.
    ///
    /// For tools that dispatch another tool on the model's behalf
    /// (`spawn_background`): the nested call's gate outcome reaches the act
    /// phase exactly as it would for a direct call (EVE-1186).
    PolicyOutcome(Box<ToolResult>),
}

/// Sidecar key that carries [`ToolResult::details`] through a success value.
const DETAILS_SIDECAR_KEY: &str = "_details";
/// Carrier for a non-object success value that also has details.
const DETAILS_SCALAR_KEY: &str = "_details_scalar";

fn with_details_sidecar(mut value: Value, details: Value) -> Value {
    match value.as_object_mut() {
        Some(obj) if !obj.contains_key(DETAILS_SIDECAR_KEY) => {
            obj.insert(DETAILS_SIDECAR_KEY.to_string(), details);
            value
        }
        _ => serde_json::json!({
            DETAILS_SCALAR_KEY: value,
            DETAILS_SIDECAR_KEY: details,
        }),
    }
}

fn take_details_sidecar(value: &mut Value) -> Option<Value> {
    let obj = value.as_object_mut()?;
    let details = obj.remove(DETAILS_SIDECAR_KEY)?;
    if obj.len() == 1
        && let Some(inner) = obj.remove(DETAILS_SCALAR_KEY)
    {
        *value = inner;
    }
    Some(details)
}

impl ToolExecutionResult {
    /// Create a successful result
    pub fn success(value: impl Into<Value>) -> Self {
        ToolExecutionResult::Success(value.into())
    }

    /// Create a successful result with pre-truncation raw output for VFS persistence.
    /// The raw output is transferred to `ToolResult.raw_output` during `into_tool_result()`.
    pub fn success_with_raw_output(value: impl Into<Value>, raw_output: String) -> Self {
        let mut value = value.into();
        // Embed raw output in a sidecar key — extracted in into_tool_result().
        // Non-object values are wrapped in a scalar carrier so raw_output still
        // flows through; the carrier is unwrapped on extraction.
        match value.as_object_mut() {
            Some(obj)
                if !obj.contains_key("_raw_output") && !obj.contains_key("_raw_output_scalar") =>
            {
                obj.insert("_raw_output".to_string(), Value::String(raw_output));
            }
            _ => {
                // Wrap colliding object keys too: caller data must not be
                // overwritten or mistaken for our scalar carrier on extraction.
                value = serde_json::json!({
                    "_raw_output_scalar": value,
                    "_raw_output": raw_output,
                });
            }
        }
        ToolExecutionResult::Success(value)
    }

    /// Create a successful result with [`ToolResult::details`]: data for
    /// people reading the run (details view, Session Trace) that the model
    /// never sees. Carried in a sidecar key and lifted out in
    /// [`Self::into_tool_result`], like `_raw_output`.
    pub fn success_with_details(value: impl Into<Value>, details: Value) -> Self {
        ToolExecutionResult::Success(with_details_sidecar(value.into(), details))
    }

    /// [`Self::success_with_images`] that also carries
    /// [`ToolResult::details`].
    pub fn success_with_images_and_details(
        value: impl Into<Value>,
        images: Vec<ToolResultImage>,
        details: Value,
    ) -> Self {
        ToolExecutionResult::SuccessWithImages {
            result: with_details_sidecar(value.into(), details),
            images,
        }
    }

    /// Create a successful result with images
    pub fn success_with_images(value: impl Into<Value>, images: Vec<ToolResultImage>) -> Self {
        ToolExecutionResult::SuccessWithImages {
            result: value.into(),
            images,
        }
    }

    /// Create a tool-level error (safe to show to LLM)
    pub fn tool_error(message: impl Into<String>) -> Self {
        ToolExecutionResult::ToolError(message.into())
    }

    /// Create an internal error (will be hidden from LLM).
    ///
    /// Decision (2026-11-25): a host refusal ([`crate::error::AgentLoopError::Refused`]) is
    /// a normal result, not a fault, so it becomes a tool error the agent can
    /// read and act on. Before this, a scheduled coordinator refused by the
    /// permission check saw only "internal error", and so did we. Doing it
    /// here covers every capability that forwards host errors this way.
    pub fn internal_error(error: impl std::error::Error + Send + Sync + 'static) -> Self {
        let error: Box<dyn std::error::Error + Send + Sync> = Box::new(error);
        if let Some(crate::error::AgentLoopError::Refused(message)) =
            error.downcast_ref::<crate::error::AgentLoopError>()
        {
            return ToolExecutionResult::ToolError(message.clone());
        }
        ToolExecutionResult::InternalError(ToolInternalError {
            message: error.to_string(),
            source: Some(error),
        })
    }

    /// Create an internal error from a string message
    pub fn internal_error_msg(message: impl Into<String>) -> Self {
        ToolExecutionResult::InternalError(ToolInternalError::from_message(message))
    }

    /// A call that failed because `service` could not be reached from
    /// Everruns: a platform outage, not a missing connection
    /// ([`crate::dependency_outage`]).
    pub fn service_unreachable(service: &str) -> Self {
        ToolExecutionResult::ToolError(crate::dependency_outage::unreachable_message(service))
    }

    /// Signal a provider-only connection requirement.
    pub fn connection_required(provider: impl Into<String>) -> Self {
        ToolExecutionResult::ConnectionRequired {
            provider: provider.into(),
            subject: None,
            setup_url: None,
        }
    }

    /// Signal that a subject-specific connection is required before execution.
    pub fn connection_required_with_setup(
        provider: impl Into<String>,
        subject: ConnectionRequiredSubject,
        setup_url: impl Into<String>,
    ) -> Self {
        ToolExecutionResult::ConnectionRequired {
            provider: provider.into(),
            subject: Some(subject),
            setup_url: Some(setup_url.into()),
        }
    }

    /// Check if this is a successful result
    pub fn is_success(&self) -> bool {
        matches!(
            self,
            ToolExecutionResult::Success(_) | ToolExecutionResult::SuccessWithImages { .. }
        )
    }

    /// Check if this is an error (either tool error or internal error)
    pub fn is_error(&self) -> bool {
        matches!(
            self,
            ToolExecutionResult::ToolError(_) | ToolExecutionResult::InternalError(_)
        )
    }

    /// Check whether this requires connection setup.
    pub fn is_connection_required(&self) -> bool {
        matches!(self, ToolExecutionResult::ConnectionRequired { .. })
    }

    /// Convert to a ToolResult for the agent loop
    ///
    /// Both tool errors and internal errors are packaged as `{"error": "..."}` in the
    /// result field. This provides a consistent contract where the result field always
    /// contains the payload, and the agent loop continues the same way for all outcomes.
    ///
    /// Internal errors are logged but replaced with a generic message when returned.
    pub fn into_tool_result(self, tool_call_id: &str, tool_name: &str) -> ToolResult {
        match self {
            ToolExecutionResult::Success(mut value) => {
                let details = take_details_sidecar(&mut value);
                // Extract sidecar raw output if present (from success_with_raw_output)
                let raw_output = value
                    .as_object_mut()
                    .and_then(|obj| obj.remove("_raw_output"))
                    .and_then(|v| v.as_str().map(|s| s.to_string()));
                // Unwrap scalar carrier only when it matches the exact wrapper shape
                // set by success_with_raw_output for non-object inputs.
                let result_value = if let Some(obj) = value.as_object_mut() {
                    let is_scalar_carrier = raw_output.is_some()
                        && obj.len() == 1
                        && obj.contains_key("_raw_output_scalar");
                    if is_scalar_carrier {
                        obj.remove("_raw_output_scalar").unwrap_or(Value::Null)
                    } else {
                        value
                    }
                } else {
                    value
                };
                ToolResult {
                    details,
                    tool_call_id: tool_call_id.to_string(),
                    result: Some(result_value),
                    images: None,
                    error: None,
                    connection_required: None,
                    raw_output,
                }
            }
            ToolExecutionResult::SuccessWithImages { mut result, images } => ToolResult {
                details: take_details_sidecar(&mut result),
                tool_call_id: tool_call_id.to_string(),
                result: Some(result),
                images: if images.is_empty() {
                    None
                } else {
                    Some(images)
                },
                error: None,
                connection_required: None,
                raw_output: None,
            },
            ToolExecutionResult::ToolError(message) => ToolResult {
                details: None,
                tool_call_id: tool_call_id.to_string(),
                result: Some(serde_json::json!({ "error": &message })),
                images: None,
                error: Some(message),
                connection_required: None,
                raw_output: None,
            },
            ToolExecutionResult::InternalError(err) => {
                // Log the full error details for debugging
                error!(
                    tool_name = %tool_name,
                    tool_call_id = %tool_call_id,
                    error = %err.message,
                    error_chain = %err.chain_string(),
                    "Tool internal error (details hidden from LLM)"
                );

                // A service that could not be reached is a platform outage, not
                // a bug: say so, so the model does not keep working around it
                // (`crate::dependency_outage`). Anything else stays generic.
                let generic_msg =
                    if crate::dependency_outage::is_unreachable_chain(&err.chain_string()) {
                        crate::dependency_outage::unreachable_message("A service this tool needs")
                    } else {
                        "An internal error occurred while executing the tool".to_string()
                    };
                let generic_msg = generic_msg.as_str();
                ToolResult {
                    details: None,
                    tool_call_id: tool_call_id.to_string(),
                    result: Some(serde_json::json!({
                        "error": generic_msg
                    })),
                    images: None,
                    error: Some(generic_msg.to_string()),
                    connection_required: None,
                    raw_output: None,
                }
            }
            ToolExecutionResult::ConnectionRequired {
                provider,
                subject,
                setup_url,
            } => {
                let required = ConnectionRequired {
                    provider,
                    subject,
                    setup_url,
                };
                // A blocked call is a failure, not an empty success: the model
                // and every surface that reads `error` see that it did not run.
                let message = required.blocked_message();
                ToolResult {
                    details: None,
                    tool_call_id: tool_call_id.to_string(),
                    result: Some(serde_json::json!({
                        "connection_required": &required,
                        "error": &message,
                    })),
                    images: None,
                    error: Some(message),
                    connection_required: Some(required),
                    raw_output: None,
                }
            }
            ToolExecutionResult::PolicyOutcome(result) => ToolResult {
                tool_call_id: tool_call_id.to_string(),
                ..*result
            },
        }
    }
}

/// Internal error details (logged but not exposed to LLM)
#[derive(Debug)]
pub struct ToolInternalError {
    /// Error message for logging
    pub message: String,
    /// Optional source error
    pub source: Option<Box<dyn std::error::Error + Send + Sync>>,
}

impl ToolInternalError {
    /// Create from an error
    pub fn new(error: impl std::error::Error + Send + Sync + 'static) -> Self {
        Self {
            message: error.to_string(),
            source: Some(Box::new(error)),
        }
    }

    /// Create from a string message
    pub fn from_message(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            source: None,
        }
    }

    /// The message followed by its causes, for logs.
    pub fn chain_string(&self) -> String {
        self.with_causes().to_string()
    }
}

/// Helpers shared by several tools fail with the tool result itself.
impl WithCauses<ToolExecutionResult> for ToolExecutionResult {
    fn with_causes(&self) -> Causes<'_> {
        match self {
            Self::InternalError(error) => error.with_causes(),
            Self::ToolError(message) => message.with_causes(),
            other => Causes::text(format!("{other:?}")),
        }
    }
}

impl std::fmt::Display for ToolInternalError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for ToolInternalError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.source
            .as_ref()
            .map(|e| e.as_ref() as &(dyn std::error::Error + 'static))
    }
}
