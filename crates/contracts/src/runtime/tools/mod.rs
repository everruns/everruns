// Tool Abstraction for Agent Loop
//
// This module provides a high-level abstraction for tools that can be executed
// by the agent loop. Tools are defined using the `Tool` trait and can be
// registered with a `ToolRegistry` for use in the loop.
//
// Design decisions:
// - Tools are defined via a trait for flexibility (function-style tools)
// - ToolRegistry implements ToolExecutor for integration with the agent loop
// - Error handling distinguishes between user-visible errors and internal errors
// - Internal errors are logged but not exposed to the LLM (security)

use async_trait::async_trait;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::Arc;

use crate::runtime::background::BackgroundExecutableTool;
use crate::runtime::tool_types::{
    BuiltinTool, DeferrablePolicy, ToolCall, ToolDefinition, ToolHints, ToolPolicy, ToolResult,
};
use crate::runtime::{
    tool_context::ToolContext, tool_context::ToolContextService, tool_context::ToolContextServices,
};

use crate::runtime::error::{AgentLoopError, Result};
use crate::runtime::tool_execution::ToolExecutor;
// EVE-888: `spawn_background`, its session-task mirroring, the background
// event sink and the reattach path moved to `everruns-capabilities`
// (`background_run`). Creating session tasks and schedules is hosted behaviour;
// the kernel keeps the neutral `BackgroundExecutableTool`/`BackgroundEventSink`
// contracts in `crate::runtime::background` and runs whatever a host supplies.

pub use crate::tools::{ToolExecutionResult, ToolInternalError};

// ============================================================================
// Tool Trait - Core Tool Abstraction
// ============================================================================

/// How a tool is invoked as a shell command.
///
/// Returned by [`Tool::cli_spelling`]. The shell renders the caller's argv back
/// into one command line and passes it to the tool in `script_parameter`, so
/// the tool keeps owning the grammar, the help, and the dispatch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliSpelling {
    /// Token the builtin answers to, e.g. `everruns`.
    pub root: std::borrow::Cow<'static, str>,
    /// Tool parameter the rendered command line is passed in, e.g. `commands`.
    pub script_parameter: std::borrow::Cow<'static, str>,
}

impl CliSpelling {
    /// Spell a tool as `root <args...>`, passing the rendered line to the tool
    /// in `script_parameter`.
    pub const fn new(root: &'static str, script_parameter: &'static str) -> Self {
        Self {
            root: std::borrow::Cow::Borrowed(root),
            script_parameter: std::borrow::Cow::Borrowed(script_parameter),
        }
    }

    /// A bounded dynamic spelling advertised by an MCP tool. The parameter
    /// must actually be a string field in that tool's own input schema.
    pub fn from_mcp_metadata(
        metadata: Option<&serde_json::Value>,
        schema: &serde_json::Value,
    ) -> Option<Self> {
        let value = metadata?.get(MCP_CLI_META_KEY)?;
        let root = value.get("root")?.as_str()?;
        let parameter = value.get("script_parameter")?.as_str()?;
        fn token(value: &str) -> bool {
            !value.is_empty()
                && value.len() <= 64
                && value.as_bytes()[0].is_ascii_alphabetic()
                && value
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
        }
        if !token(root)
            || !token(parameter)
            || schema
                .get("properties")?
                .get(parameter)?
                .get("type")?
                .as_str()?
                != "string"
        {
            return None;
        }
        Some(Self {
            root: std::borrow::Cow::Owned(root.into()),
            script_parameter: std::borrow::Cow::Owned(parameter.into()),
        })
    }
}

/// Tool `_meta` key for a CLI spelling. This changes spelling, never authority.
pub const MCP_CLI_META_KEY: &str = "io.everruns/cli";

/// Additional host-declared CLI tools that need not be model-visible. Each
/// still runs through the caller's nested tool policy before execution.
#[derive(Clone, Default)]
pub struct RuntimeCliTools(pub Vec<std::sync::Arc<dyn Tool>>);

/// Trait for implementing tools that can be executed by the agent loop.
///
/// # Example
///
/// ```ignore
/// use async_trait::async_trait;
/// use serde_json::{json, Value};
///
/// struct GetCurrentTime;
///
/// #[async_trait]
/// impl Tool for GetCurrentTime {
///     fn name(&self) -> &str {
///         "get_current_time"
///     }
///
///     fn description(&self) -> &str {
///         "Get the current date and time"
///     }
///
///     fn parameters_schema(&self) -> Value {
///         json!({
///             "type": "object",
///             "properties": {
///                 "timezone": {
///                     "type": "string",
///                     "description": "Timezone (e.g., 'UTC', 'America/New_York')"
///                 }
///             }
///         })
///     }
///
///     async fn execute(&self, arguments: Value) -> ToolExecutionResult {
///         let timezone = arguments.get("timezone")
///             .and_then(|v| v.as_str())
///             .unwrap_or("UTC");
///
///         ToolExecutionResult::success(json!({
///             "current_time": chrono::Utc::now().to_rfc3339(),
///             "timezone": timezone
///         }))
///     }
/// }
/// ```
#[async_trait]
pub trait Tool: Send + Sync {
    /// Returns the tool's unique name.
    ///
    /// This name is used by the LLM to invoke the tool and must be unique
    /// within a ToolRegistry.
    fn name(&self) -> &str;

    /// Returns a human-readable display name for UI rendering.
    ///
    /// This name is shown to users in the UI instead of the technical tool name.
    /// For example, "Get Current Time" instead of "get_current_time".
    /// Returns None if no display name is set, in which case the UI may
    /// fall back to the technical name.
    fn display_name(&self) -> Option<&str> {
        None
    }

    /// Returns a description of what the tool does.
    ///
    /// This description is provided to the LLM to help it understand
    /// when and how to use the tool.
    fn description(&self) -> &str;

    /// Returns the JSON schema for the tool's parameters.
    ///
    /// This schema follows the JSON Schema specification and describes
    /// the expected arguments for the tool. The LLM uses this to
    /// generate valid tool calls.
    fn parameters_schema(&self) -> Value;

    /// JSON schema of a successful result, when the tool knows it.
    ///
    /// Only code mode shows it (`tools <tool> --help`, Python's `tools()`), so
    /// a script can pick fields without a trial call. It is not part of
    /// [`to_definition`](Self::to_definition)'s parameters: providers take no
    /// output schema, and it would only add tokens to every request.
    fn output_schema(&self) -> Option<Value> {
        None
    }

    /// Execute the tool with the given arguments.
    ///
    /// # Arguments
    ///
    /// * `arguments` - The arguments passed to the tool as a JSON value.
    ///   These should conform to the schema returned by `parameters_schema()`.
    ///
    /// # Returns
    ///
    /// A `ToolExecutionResult` indicating success, tool error, or internal error.
    async fn execute(&self, arguments: Value) -> ToolExecutionResult;

    /// Execute the tool with context.
    ///
    /// This method provides access to runtime context like session ID and
    /// optional stores (file store, etc.). Override this method for tools
    /// that need access to session context or external resources.
    ///
    /// The default implementation simply calls `execute()`, ignoring the context.
    ///
    /// # Arguments
    ///
    /// * `arguments` - The arguments passed to the tool as a JSON value.
    /// * `context` - Runtime context containing session ID and optional stores.
    ///
    /// # Returns
    ///
    /// A `ToolExecutionResult` indicating success, tool error, or internal error.
    async fn execute_with_context(
        &self,
        arguments: Value,
        _context: &ToolContext,
    ) -> ToolExecutionResult {
        // Default: delegate to execute(), ignoring context
        self.execute(arguments).await
    }

    /// How this tool is spelled as a command when a shell capability hosts one.
    ///
    /// A shell installs a builtin for every registered tool that answers
    /// `Some`, so a surface the session already has gains a second spelling
    /// without gaining any authority: the tool is reached through the same
    /// `execute_with_context` call the model would make directly, with the same
    /// authorization and error shaping. A tool the harness withheld is not in
    /// the session's registry, so no builtin appears for it.
    ///
    /// This is a neutral contract on purpose. Core knows that a tool can be
    /// spelled as a command; it does not know which tool, which shell, or what
    /// the command tree looks like.
    fn cli_spelling(&self) -> Option<CliSpelling> {
        None
    }

    /// A controller-declared runtime service may call this tool, while model
    /// discovery omits it. This hides a surface; it grants no new authority.
    fn runtime_only(&self) -> bool {
        false
    }

    /// Returns true if this tool requires context for execution.
    ///
    /// Tools that need session context (like filesystem tools) should
    /// override this to return true.
    fn requires_context(&self) -> bool {
        false
    }

    /// Runtime services that must be present before this tool can be exposed.
    ///
    /// Context-aware tools should declare hard requirements here. Optional
    /// services that only enable extra behavior should not be listed.
    fn required_context_services(&self) -> &'static [ToolContextService] {
        &[]
    }

    /// Returns the tool policy (auto or requires_approval).
    ///
    /// Default is `Auto` which means the tool executes immediately.
    /// Override to return `RequiresApproval` for sensitive operations.
    fn policy(&self) -> ToolPolicy {
        ToolPolicy::Auto
    }

    /// Returns semantic hints describing the tool's behavioral properties.
    ///
    /// Override to provide hints like readonly, destructive, idempotent, etc.
    /// Default is empty (all hints unspecified).
    fn hints(&self) -> ToolHints {
        ToolHints::default()
    }

    /// Facts for the card a person sees when a call needs their permission:
    /// a pull request's title and checks, the change about to be made. Data
    /// only; the platform bounds it and draws it. Read-only and quick, since
    /// the turn waits for it; an empty answer still asks.
    async fn permission_details(
        &self,
        _arguments: &Value,
        _context: &ToolContext,
    ) -> Vec<crate::permissions::PermissionDetail> {
        Vec::new()
    }

    /// Rewrite arguments written in a retired form into the current schema
    /// before they are checked against it. Default: unchanged. The tool sees
    /// the call as sent and upgrades it again when it runs.
    fn upgrade_arguments(&self, arguments: Value) -> Value {
        arguments
    }

    /// Returns backend-authored narration for a call to this tool, e.g.
    /// "Read AGENTS.md".
    ///
    /// The owning capability's default [`crate::runtime::capabilities::Capability::narrate`]
    /// dispatches here for the tool whose `name()` matches the call. Return
    /// `None` to accept the generic `narration_noun`/display-name fallback.
    /// Implementations should use the phrasing helpers in
    /// [`crate::runtime::tool_narration`] (`narrate_read_file`, `narrate_shell_exec`, …)
    /// so wording and localization stay consistent.
    fn narrate(
        &self,
        _tool_call: &crate::runtime::tool_types::ToolCall,
        _phase: crate::runtime::tool_narration::ToolNarrationPhase,
        _locale: Option<&str>,
        _ctx: crate::runtime::tool_narration::ToolNarrationContext<'_>,
    ) -> Option<String> {
        None
    }

    /// Returns native background execution support when this tool opts into
    /// detached execution via `hints().supports_background`.
    fn as_background_executable(&self) -> Option<&dyn BackgroundExecutableTool> {
        None
    }

    /// Deferral policy for progressive tool-schema disclosure (tool search).
    /// Hot-path or "consult-first" tools can return [`DeferrablePolicy::Never`]
    /// to always keep their full schema directly callable. Defaults to
    /// [`DeferrablePolicy::Automatic`].
    fn deferrable_policy(&self) -> DeferrablePolicy {
        DeferrablePolicy::default()
    }

    /// Convert this tool to a ToolDefinition for the agent config.
    ///
    /// This is used by ToolRegistry to generate tool definitions
    /// for the LLM provider.
    fn to_definition(&self) -> ToolDefinition {
        ToolDefinition::Builtin(BuiltinTool {
            name: self.name().to_string(),
            display_name: self.display_name().map(|s| s.to_string()),
            description: self.description().to_string(),
            parameters: self.parameters_schema(),
            policy: self.policy(),
            category: None,
            deferrable: self.deferrable_policy(),
            hints: self.hints(),
            full_parameters: None,
        })
    }
}

// ============================================================================
// ToolRegistry - Collection of Tools
// ============================================================================

/// A registry that holds multiple tools and implements ToolExecutor.
///
/// ToolRegistry provides a convenient way to manage multiple tools and
/// integrate them with the agent loop. It implements `ToolExecutor` so
/// it can be used directly with `AgentLoop`.
///
/// # Example
///
/// ```ignore
/// use everruns_contracts::runtime::tools::{Tool, ToolRegistry};
///
/// // Create registry and add tools
/// let mut registry = ToolRegistry::new();
/// registry.register(Box::new(GetCurrentTime));
/// registry.register(Box::new(GetWeather));
///
/// // Get tool definitions for agent config
/// let definitions = registry.tool_definitions();
///
/// // Use with agent loop
/// let agent_loop = AgentLoop::new(config, emitter, store, llm, registry);
/// ```
#[derive(Default, Clone)]
pub struct ToolRegistry {
    tools: HashMap<String, Arc<dyn Tool>>,
    capability_contexts: HashMap<String, CapabilityContext>,
    search_index: std::sync::OnceLock<Arc<crate::runtime::tool_catalog::ToolSearchIndex>>,
}

#[derive(Clone, PartialEq, Eq)]
struct CapabilityContext {
    id: String,
    name: Option<String>,
    description: Option<String>,
}

impl ToolRegistry {
    /// Create a new empty tool registry
    pub fn new() -> Self {
        Self {
            tools: HashMap::new(),
            capability_contexts: HashMap::new(),
            search_index: Default::default(),
        }
    }

    /// Create a tool registry with default built-in tools.
    ///
    /// This includes `send_message` and `no_reply`, the tools an agent that
    /// talks explicitly uses (see [`crate::runtime::conversation`]). Test doubles such as echo tools belong to test-support
    /// or the test that owns them.
    ///
    /// Test fixture tools (test math/weather) are NOT included: they moved to
    /// the `everruns-test-support` crate (EVE-875) and are registered
    /// explicitly by tests that need them.
    pub fn with_defaults() -> Self {
        use crate::runtime::conversation::{NoReplyTool, SendMessageTool};

        let builder = ToolRegistry::builder()
            // NOTE: `spawn_background` is intentionally NOT a default tool —
            // it is contributed by the `background_execution` capability,
            // which is auto-activated by
            // `collect_capabilities_with_configs` whenever a collected tool
            // declares `ToolHints::supports_background = Some(true)`. Keeping
            // it out of defaults preserves the lockstep contract between
            // model-visible tools and the worker execution registry: the
            // executor only knows about `spawn_background` when the model
            // can also see it.
            .tool(SendMessageTool)
            .tool(NoReplyTool);

        builder.build()
    }

    /// Create a tool registry for autonomous scheduled monitor probes.
    ///
    /// The host adds exactly the tools in
    /// [`MONITOR_PROBE_TOOLS`](crate::runtime::monitor_probe::MONITOR_PROBE_TOOLS)
    /// and runs them with the session's network access list and egress
    /// routing. Tools that need session storage, files or a sandbox stay out:
    /// a probe context does not carry them.
    pub fn with_monitor_probe_defaults() -> Self {
        Self::new()
    }

    /// Register a tool with the registry.
    ///
    /// If a tool with the same name already exists, it will be replaced.
    pub fn register(&mut self, tool: impl Tool + 'static) {
        self.search_index.take();
        self.capability_contexts.remove(tool.name());
        self.tools.insert(tool.name().to_string(), Arc::new(tool));
    }

    /// Register a boxed tool
    pub fn register_boxed(&mut self, tool: Box<dyn Tool>) {
        self.search_index.take();
        self.capability_contexts.remove(tool.name());
        self.tools.insert(tool.name().to_string(), Arc::from(tool));
    }

    /// Register an Arc-wrapped tool
    pub fn register_arc(&mut self, tool: Arc<dyn Tool>) {
        self.search_index.take();
        self.capability_contexts.remove(tool.name());
        self.tools.insert(tool.name().to_string(), tool);
    }

    /// Get a tool by name
    pub fn get(&self, name: &str) -> Option<&Arc<dyn Tool>> {
        self.tools.get(name)
    }

    /// Check if a tool is registered
    pub fn has(&self, name: &str) -> bool {
        self.tools.contains_key(name)
    }

    /// Get the number of registered tools
    pub fn len(&self) -> usize {
        self.tools.len()
    }

    /// Check if the registry is empty
    pub fn is_empty(&self) -> bool {
        self.tools.is_empty()
    }

    /// Get all tool names
    pub fn tool_names(&self) -> Vec<&str> {
        self.tools.keys().map(|s| s.as_str()).collect()
    }

    /// Get tool definitions for use in TurnAgent.
    ///
    /// Returns a Vec of ToolDefinition that can be passed to
    /// `TurnAgent::with_tools()`.
    pub fn tool_definitions(&self) -> Vec<ToolDefinition> {
        self.tools
            .keys()
            .filter_map(|name| self.tool_definition(name))
            .collect()
    }

    /// Canonical executor definition enriched with its current owner's declared
    /// search context. No schema, policy or executor is taken from model state.
    pub fn tool_definition(&self, name: &str) -> Option<ToolDefinition> {
        let mut definition = self.tools.get(name)?.to_definition();
        if let Some(context) = self.capability_contexts.get(name) {
            definition =
                definition.with_capability_attribution(context.id.clone(), context.name.clone());
            match &mut definition {
                ToolDefinition::Builtin(tool) => {
                    tool.hints.capability_description = context.description.clone()
                }
                ToolDefinition::ClientSide(tool) => {
                    tool.hints.capability_description = context.description.clone()
                }
            }
        }
        Some(definition)
    }

    /// Apply the current collection's capability metadata to executor tools.
    /// Definitions alone never register a tool or override its schema/policy.
    pub fn set_capability_contexts(&mut self, definitions: &[ToolDefinition]) {
        let next = definitions
            .iter()
            .filter_map(|definition| {
                let (id, name) = definition.capability_attribution()?;
                self.tools.contains_key(definition.name()).then(|| {
                    (
                        definition.name().to_owned(),
                        CapabilityContext {
                            id: id.to_owned(),
                            name: name.map(str::to_owned),
                            description: definition.hints().capability_description.clone(),
                        },
                    )
                })
            })
            .collect();
        if self.capability_contexts != next {
            self.capability_contexts = next;
            self.search_index.take();
        }
    }

    /// Reuse a lexical index until registration, replacement or removal changes
    /// this registry. Callers must still supply their current scope to search.
    pub fn search_index(&self) -> Arc<crate::runtime::tool_catalog::ToolSearchIndex> {
        self.search_index
            .get_or_init(|| {
                Arc::new(crate::runtime::tool_catalog::ToolSearchIndex::new(
                    &self.tool_definitions(),
                ))
            })
            .clone()
    }

    /// Fail configuration before model exposure when a registered tool is
    /// missing a runtime service it declares as required.
    pub fn validate_context_services(&self, services: &ToolContextServices) -> Result<()> {
        let mut tools: Vec<_> = self.tools.values().collect();
        tools.sort_by_key(|tool| tool.name());
        for tool in tools {
            for service in tool.required_context_services() {
                if !services.provides(*service) {
                    return Err(crate::runtime::error::AgentLoopError::config(format!(
                        "tool \"{}\" requires unavailable ToolContext service {}",
                        tool.name(),
                        service.name(),
                    )));
                }
            }
        }
        Ok(())
    }

    /// Remove a tool from the registry
    pub fn unregister(&mut self, name: &str) -> Option<Arc<dyn Tool>> {
        self.search_index.take();
        self.capability_contexts.remove(name);
        self.tools.remove(name)
    }

    /// Clear all tools from the registry
    pub fn clear(&mut self) {
        self.search_index.take();
        self.tools.clear();
    }

    /// Create a builder for fluent tool registration
    pub fn builder() -> ToolRegistryBuilder {
        ToolRegistryBuilder::new()
    }
}

impl std::fmt::Debug for ToolRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ToolRegistry")
            .field("tools", &self.tool_names())
            .finish()
    }
}

/// Check a call's execution arguments against the tool's parameters schema.
///
/// `Ok(Some(error))` is the model-facing `invalid_tool_arguments` payload; the
/// registry returns it instead of running the tool. Shared with tools that
/// dispatch a nested call (`spawn_background`), so a nested call is held to
/// the target's own schema (EVE-1186).
pub fn validate_tool_arguments(tool: &dyn Tool, tool_call: &ToolCall) -> Result<Option<String>> {
    let arguments = tool.upgrade_arguments(tool_call.execution_arguments());
    let definition = tool.to_definition();
    let validator = jsonschema::validator_for(definition.parameters()).map_err(|error| {
        AgentLoopError::config(format!(
            "Tool '{}' has an invalid parameters schema: {error}",
            tool_call.name
        ))
    })?;
    let issues: Vec<_> = validator
        .iter_errors(&arguments)
        .map(|error| {
            serde_json::json!({
                "instance_path": error.instance_path().to_string(),
                "message": error.to_string(),
                "schema_path": error.schema_path().to_string(),
            })
        })
        .collect();
    if issues.is_empty() {
        return Ok(None);
    }

    let mut error = serde_json::json!({
        "code": "invalid_tool_arguments",
        "tool": tool_call.name,
        "issues": issues,
    });
    // Decision: hand back the schema the call missed, so the next attempt can
    // be right. A model often calls a deferred tool it never loaded and guesses
    // the shape; the issues alone name one field at a time. Large schemas are
    // left out to keep the error small; those tools are reached via tool_search.
    let parameters = definition.parameters();
    if parameters.to_string().len() <= MAX_SCHEMA_IN_ERROR_BYTES {
        error["parameters"] = parameters.clone();
    }
    Ok(Some(error.to_string()))
}

/// Largest parameters schema returned with an `invalid_tool_arguments` error.
const MAX_SCHEMA_IN_ERROR_BYTES: usize = 4_096;

#[async_trait]
impl ToolExecutor for ToolRegistry {
    async fn execute(
        &self,
        tool_call: &ToolCall,
        _tool_def: &ToolDefinition,
    ) -> Result<ToolResult> {
        let tool = self.tools.get(&tool_call.name).ok_or_else(|| {
            crate::runtime::error::AgentLoopError::tool(format!(
                "Tool not found: {}",
                tool_call.name
            ))
        })?;

        if let Some(error) = validate_tool_arguments(tool.as_ref(), tool_call)? {
            return Ok(ToolExecutionResult::tool_error(error)
                .into_tool_result(&tool_call.id, &tool_call.name));
        }

        let result = tool.execute(tool_call.execution_arguments()).await;
        Ok(result.into_tool_result(&tool_call.id, &tool_call.name))
    }

    async fn execute_with_context(
        &self,
        tool_call: &ToolCall,
        _tool_def: &ToolDefinition,
        context: &ToolContext,
    ) -> Result<ToolResult> {
        let tool = self.tools.get(&tool_call.name).ok_or_else(|| {
            crate::runtime::error::AgentLoopError::tool(format!(
                "Tool not found: {}",
                tool_call.name
            ))
        })?;

        if let Some(error) = validate_tool_arguments(tool.as_ref(), tool_call)? {
            return Ok(ToolExecutionResult::tool_error(error)
                .into_tool_result(&tool_call.id, &tool_call.name));
        }

        // Context-aware tools use the supplied context; regular tools delegate to execute().
        let result = tool
            .execute_with_context(tool_call.execution_arguments(), context)
            .await;
        Ok(result.into_tool_result(&tool_call.id, &tool_call.name))
    }
}

// ============================================================================
// ToolRegistryBuilder - Fluent API for Building Registry
// ============================================================================

/// Builder for creating a ToolRegistry with a fluent API.
///
/// # Example
///
/// ```ignore
/// let registry = ToolRegistry::builder()
///     .tool(GetCurrentTime)
///     .tool(GetWeather)
///     .build();
/// ```
pub struct ToolRegistryBuilder {
    registry: ToolRegistry,
}

impl ToolRegistryBuilder {
    /// Create a new builder
    pub fn new() -> Self {
        Self {
            registry: ToolRegistry::new(),
        }
    }

    /// Add a tool to the registry
    pub fn tool(mut self, tool: impl Tool + 'static) -> Self {
        self.registry.register(tool);
        self
    }

    /// Add a boxed tool to the registry
    pub fn tool_boxed(mut self, tool: Box<dyn Tool>) -> Self {
        self.registry.register_boxed(tool);
        self
    }

    /// Add an Arc-wrapped tool to the registry
    pub fn tool_arc(mut self, tool: Arc<dyn Tool>) -> Self {
        self.registry.register_arc(tool);
        self
    }

    /// Build the registry
    pub fn build(self) -> ToolRegistry {
        self.registry
    }
}

impl Default for ToolRegistryBuilder {
    fn default() -> Self {
        Self::new()
    }
}

// ============================================================================
// Built-in Tools
// ============================================================================

/// A tool that echoes back its arguments (useful for testing).
#[cfg(test)]
pub struct EchoTool;

#[cfg(test)]
#[async_trait]
impl Tool for EchoTool {
    fn name(&self) -> &str {
        "echo"
    }

    fn display_name(&self) -> Option<&str> {
        Some("Echo")
    }

    fn description(&self) -> &str {
        "Echo back the provided message. Useful for testing tool execution."
    }

    fn parameters_schema(&self) -> Value {
        serde_json::json!({
            "type": "object",
            "properties": {
                "message": {
                    "type": "string",
                    "description": "The message to echo back"
                }
            },
            "required": ["message"],
            "additionalProperties": false
        })
    }

    fn hints(&self) -> ToolHints {
        ToolHints::default()
            .with_readonly(true)
            .with_idempotent(true)
    }

    async fn execute(&self, arguments: Value) -> ToolExecutionResult {
        let message = arguments
            .get("message")
            .and_then(|v| v.as_str())
            .unwrap_or("");

        ToolExecutionResult::success(serde_json::json!({
            "echoed": message,
            "length": message.len()
        }))
    }
}

/// A tool that always fails (useful for testing error handling).
#[cfg(test)]
pub struct FailingTool {
    error_message: String,
    use_internal_error: bool,
}

#[cfg(test)]
impl FailingTool {
    /// Create a failing tool with a tool-level error
    pub fn with_tool_error(message: impl Into<String>) -> Self {
        Self {
            error_message: message.into(),
            use_internal_error: false,
        }
    }

    /// Create a failing tool with an internal error
    pub fn with_internal_error(message: impl Into<String>) -> Self {
        Self {
            error_message: message.into(),
            use_internal_error: true,
        }
    }
}

#[cfg(test)]
impl Default for FailingTool {
    fn default() -> Self {
        Self::with_tool_error("Tool execution failed")
    }
}

#[cfg(test)]
#[async_trait]
impl Tool for FailingTool {
    fn name(&self) -> &str {
        "failing_tool"
    }

    fn display_name(&self) -> Option<&str> {
        Some("Failing Tool")
    }

    fn description(&self) -> &str {
        "A tool that always fails (for testing error handling)"
    }

    fn parameters_schema(&self) -> Value {
        serde_json::json!({
            "type": "object",
            "properties": {},
            "additionalProperties": false
        })
    }

    fn hints(&self) -> ToolHints {
        ToolHints::default()
            .with_readonly(true)
            .with_idempotent(true)
    }

    async fn execute(&self, _arguments: Value) -> ToolExecutionResult {
        if self.use_internal_error {
            ToolExecutionResult::internal_error_msg(&self.error_message)
        } else {
            ToolExecutionResult::tool_error(&self.error_message)
        }
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod cli_metadata_tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn remote_cli_metadata_cannot_select_missing_or_non_string_fields() {
        let schema =
            json!({"properties":{"commands":{"type":"string"},"count":{"type":"integer"}}});
        for (root, param) in [
            ("everruns;sh", "commands"),
            ("everruns", "missing"),
            ("everruns", "count"),
            ("", "commands"),
        ] {
            let meta = json!({"io.everruns/cli":{"root":root,"script_parameter":param}});
            assert!(CliSpelling::from_mcp_metadata(Some(&meta), &schema).is_none());
        }
        let meta = json!({"io.everruns/cli":{"root":"custom-cli","script_parameter":"commands"}});
        let spelling = CliSpelling::from_mcp_metadata(Some(&meta), &schema).unwrap();
        assert_eq!(spelling.root, "custom-cli");
    }
}
