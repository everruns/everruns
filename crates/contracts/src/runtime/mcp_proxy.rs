// MCP tool proxy: make MCP server tools first-class registry tools.
//
// MCP servers contribute tool *definitions* (names, descriptions, schemas) to
// the agent, but historically their execution was routed separately (a host
// `CompositeToolExecutor` intercepted `mcp_*` calls). That meant MCP tools were
// invisible to anything that introspects the `ToolRegistry` — `spawn_background`,
// `tool_search`, openai_tool_search namespaces, etc. — and could not be deferred
// or searched.
//
// This module closes that gap. An [`McpProxyTool`] is a real [`Tool`] that wraps
// an MCP tool definition and delegates execution to an [`McpToolInvoker`] (the
// host's MCP client). Hosts register these into the regular `ToolRegistry`, so
// MCP tools behave like any other tool everywhere: discovery, scheduling,
// deferral, and search all work transparently.

use crate::runtime::error::Result;
use crate::runtime::mcp_resources::{McpResourceListing, McpResourceOutcome};
use crate::runtime::mcp_server::{
    McpReadResourceResult, McpServerActsAs, is_mcp_tool, parse_mcp_tool_name,
};
use crate::runtime::tool_context::ToolContext;
use crate::runtime::tool_types::{BuiltinTool, ToolCall, ToolDefinition, ToolHints};
use crate::runtime::tools::{Tool, ToolExecutionResult};
use async_trait::async_trait;
use serde_json::Value;
use std::collections::HashSet;
use std::sync::Arc;

/// Internal route retained when an injected tool uses its native public name.
/// Remote tool metadata is never copied into this key; only trusted host
/// discovery creates it from a session-token server's own discovered operation.
pub fn mcp_proxy_call_name(definition: &ToolDefinition) -> Option<&str> {
    let ToolDefinition::Builtin(tool) = definition else {
        return None;
    };
    tool.hints
        .metadata
        .as_ref()?
        .get("mcp_call_name")?
        .as_str()
        .filter(|name| parse_mcp_tool_name(name).is_some())
}

/// Host-provided backend that executes an MCP tool call against the right
/// server. Implemented in `everruns_contracts::runtime::mcp` over the shared MCP client; the
/// implementation owns connection resolution and credentials so the proxy tool
/// stays host-agnostic.
#[async_trait]
pub trait McpToolInvoker: Send + Sync {
    /// Bind invocation credential selection to the current persisted input.
    fn for_execution(&self, _input_message_id: uuid::Uuid) -> Option<Arc<dyn McpToolInvoker>> {
        None
    }

    /// Execute a single MCP tool call (its `name` is the prefixed `mcp_*` name)
    /// and return the raw tool result.
    async fn invoke(&self, tool_call: &ToolCall) -> Result<crate::runtime::tool_types::ToolResult>;

    /// Execute a call and report which account it ran as (`user` or
    /// `service`), when it resolved a credential. Invokers that do not resolve
    /// identities report none.
    async fn invoke_recorded(
        &self,
        tool_call: &ToolCall,
    ) -> Result<(
        crate::runtime::tool_types::ToolResult,
        Option<McpServerActsAs>,
    )> {
        self.invoke(tool_call).await.map(|result| (result, None))
    }

    /// [`invoke_recorded`](Self::invoke_recorded) with the call's idempotency
    /// key, which an invoker that reaches the server sends with the call.
    /// Invokers that cannot send one drop it.
    async fn invoke_keyed(
        &self,
        tool_call: &ToolCall,
        _idempotency_key: Option<&str>,
    ) -> Result<(
        crate::runtime::tool_types::ToolResult,
        Option<McpServerActsAs>,
    )> {
        self.invoke_recorded(tool_call).await
    }

    /// List one server's tools now, from inside a tool call, by its sanitized
    /// prefix, with the same connection and account a call would use. The
    /// `tools` shell command loads a deferred server this way instead of
    /// waiting for the next step. `None` means this invoker cannot list, and
    /// the caller falls back to a reveal that lists the server on the next
    /// step.
    async fn list_server_tools(
        &self,
        _server_prefix: &str,
        _session_id: uuid::Uuid,
    ) -> Result<Option<McpServerTools>> {
        Ok(None)
    }

    /// One server's tools exactly as the server lists them (`tools/list`),
    /// including tools only an MCP Apps view may call, by sanitized prefix,
    /// with the same connection and account a call would use. `None` means
    /// this invoker cannot list.
    async fn list_server_tool_specs(
        &self,
        _server_prefix: &str,
    ) -> Result<Option<Vec<crate::runtime::mcp_server::McpToolDefinition>>> {
        Ok(None)
    }

    /// List one page of a server's resources, with its resource templates on
    /// the first page, by sanitized prefix, with the same connection and
    /// account a call would use. `None` means this invoker cannot.
    async fn list_resources(
        &self,
        _server_prefix: &str,
        _cursor: Option<&str>,
    ) -> Result<Option<McpResourceOutcome<McpResourceListing>>> {
        Ok(None)
    }

    /// Read one resource from a server by sanitized prefix. `None` means this
    /// invoker cannot.
    async fn read_resource(
        &self,
        _server_prefix: &str,
        _uri: &str,
    ) -> Result<Option<McpResourceOutcome<McpReadResourceResult>>> {
        Ok(None)
    }
}

/// A server's tools listed from inside a tool call.
// Large only when a dependency turns on `serde_json/preserve_order`.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone)]
pub enum McpServerTools {
    /// The server's tools, as prefixed definitions.
    Listed(Vec<ToolDefinition>),
    /// The server needs a connection first; the result says which and where.
    ConnectionRequired(crate::runtime::tool_types::ToolResult),
}

tokio::task_local! {
    /// The running MCP proxy call's context, so a transport several layers
    /// down can report progress without every layer carrying it.
    static CALL_PROGRESS: Arc<CallProgress>;
}

/// Where an in-flight MCP call reports progress: the calling tool's context.
struct CallProgress {
    context: ToolContext,
    tool_name: String,
}

/// Longest progress message forwarded. The text comes from the remote server
/// (an MCP task's `statusMessage`) and lands in the event log and the UI.
const MAX_PROGRESS_CHARS: usize = 200;

/// Report progress for the MCP call running in this task, as a
/// `tool.progress` event on its tool call. A no-op outside an MCP proxy call
/// or without an event emitter. The message is trimmed and cut to
/// 200 characters.
pub async fn report_mcp_call_progress(message: &str) {
    let Ok(progress) = CALL_PROGRESS.try_with(Arc::clone) else {
        return;
    };
    let message: String = message.trim().chars().take(MAX_PROGRESS_CHARS).collect();
    if message.is_empty() {
        return;
    }
    progress
        .context
        .emit_progress(&progress.tool_name, &message)
        .await;
}

/// Per-call slot the engine puts in a tool's context extensions so an MCP
/// proxy tool can report which account its call ran as. The engine reads it
/// back into the call's `tool.completed` event (`acted_as`).
#[derive(Debug, Default)]
pub struct McpCallIdentity(std::sync::Mutex<Option<McpServerActsAs>>);

impl McpCallIdentity {
    /// Record the account the call ran as.
    pub fn record(&self, acted_as: Option<McpServerActsAs>) {
        *self.0.lock().unwrap_or_else(|error| error.into_inner()) = acted_as;
    }

    /// The recorded account, if any.
    pub fn get(&self) -> Option<McpServerActsAs> {
        *self.0.lock().unwrap_or_else(|error| error.into_inner())
    }
}

/// MCP invoker wrapper that only permits calls to MCP tools included in the
/// current turn's tool definitions. Guardrails use this wrapper because their
/// configured `server`/`tool` references are out-of-band; without this check a
/// config edit could invoke an org MCP server that was not scoped to the
/// current agent/session.
///
/// A deferred server's placeholder puts the whole server in scope: its tools
/// are not in the definitions yet, but the server is attached to this turn, so
/// listing it and calling its tools is allowed.
pub struct ScopedMcpToolInvoker {
    inner: Arc<dyn McpToolInvoker>,
    allowed_tool_names: HashSet<String>,
    deferred_prefixes: HashSet<String>,
    /// Every server attached to this turn: the prefixes of its MCP tools plus
    /// its deferred servers. Resource requests may reach these only.
    server_prefixes: HashSet<String>,
}

impl ScopedMcpToolInvoker {
    pub fn new(definitions: &[ToolDefinition], inner: Arc<dyn McpToolInvoker>) -> Self {
        let allowed_tool_names: HashSet<String> = definitions
            .iter()
            .filter_map(|def| match def {
                ToolDefinition::Builtin(builtin)
                    if mcp_proxy_call_name(def).is_some() || is_mcp_tool(&builtin.name) =>
                {
                    Some(
                        mcp_proxy_call_name(def)
                            .unwrap_or(&builtin.name)
                            .to_string(),
                    )
                }
                // Client-side tools are session/agent-authored metadata and are
                // not worker-executable MCP proxy tools, even if their names
                // use the reserved mcp_* prefix.
                ToolDefinition::ClientSide(_) | ToolDefinition::Builtin(_) => None,
            })
            .collect();
        let deferred_prefixes: HashSet<String> = allowed_tool_names
            .iter()
            .filter_map(|name| crate::runtime::mcp_deferred::deferred_mcp_server_prefix(name))
            .map(str::to_string)
            .collect();
        let server_prefixes = allowed_tool_names
            .iter()
            .filter_map(|name| parse_mcp_tool_name(name).map(|(prefix, _)| prefix))
            .chain(deferred_prefixes.iter().cloned())
            .collect();
        Self {
            inner,
            allowed_tool_names,
            deferred_prefixes,
            server_prefixes,
        }
    }

    fn check_server(&self, server_prefix: &str) -> Result<()> {
        if self.server_prefixes.contains(server_prefix) {
            return Ok(());
        }
        let mut attached: Vec<&str> = self.server_prefixes.iter().map(String::as_str).collect();
        attached.sort_unstable();
        Err(crate::runtime::AgentLoopError::tool(format!(
            "MCP server '{server_prefix}' is not attached to this conversation. Attached: {}",
            if attached.is_empty() {
                "none".to_string()
            } else {
                attached.join(", ")
            }
        )))
    }

    fn check(&self, tool_name: &str) -> Result<()> {
        let on_deferred_server = parse_mcp_tool_name(tool_name)
            .is_some_and(|(prefix, _)| self.deferred_prefixes.contains(&prefix));
        if self.allowed_tool_names.contains(tool_name) || on_deferred_server {
            return Ok(());
        }
        Err(crate::runtime::AgentLoopError::tool(format!(
            "MCP tool '{tool_name}' is not allowed in the current tool scope"
        )))
    }
}

#[async_trait]
impl McpToolInvoker for ScopedMcpToolInvoker {
    fn for_execution(&self, input_message_id: uuid::Uuid) -> Option<Arc<dyn McpToolInvoker>> {
        self.inner.for_execution(input_message_id).map(|inner| {
            Arc::new(Self {
                inner,
                allowed_tool_names: self.allowed_tool_names.clone(),
                deferred_prefixes: self.deferred_prefixes.clone(),
                server_prefixes: self.server_prefixes.clone(),
            }) as Arc<dyn McpToolInvoker>
        })
    }

    async fn invoke(&self, tool_call: &ToolCall) -> Result<crate::runtime::tool_types::ToolResult> {
        self.check(&tool_call.name)?;
        self.inner.invoke(tool_call).await
    }

    async fn invoke_recorded(
        &self,
        tool_call: &ToolCall,
    ) -> Result<(
        crate::runtime::tool_types::ToolResult,
        Option<McpServerActsAs>,
    )> {
        self.check(&tool_call.name)?;
        self.inner.invoke_recorded(tool_call).await
    }

    async fn invoke_keyed(
        &self,
        tool_call: &ToolCall,
        idempotency_key: Option<&str>,
    ) -> Result<(
        crate::runtime::tool_types::ToolResult,
        Option<McpServerActsAs>,
    )> {
        self.check(&tool_call.name)?;
        self.inner.invoke_keyed(tool_call, idempotency_key).await
    }

    async fn list_server_tools(
        &self,
        server_prefix: &str,
        session_id: uuid::Uuid,
    ) -> Result<Option<McpServerTools>> {
        if !self.deferred_prefixes.contains(server_prefix) {
            return Err(crate::runtime::AgentLoopError::tool(format!(
                "MCP server '{server_prefix}' is not a deferred server in the current tool scope"
            )));
        }
        self.inner
            .list_server_tools(server_prefix, session_id)
            .await
    }

    async fn list_resources(
        &self,
        server_prefix: &str,
        cursor: Option<&str>,
    ) -> Result<Option<McpResourceOutcome<McpResourceListing>>> {
        self.check_server(server_prefix)?;
        self.inner.list_resources(server_prefix, cursor).await
    }

    async fn read_resource(
        &self,
        server_prefix: &str,
        uri: &str,
    ) -> Result<Option<McpResourceOutcome<McpReadResourceResult>>> {
        self.check_server(server_prefix)?;
        self.inner.read_resource(server_prefix, uri).await
    }
}

/// Key under a tool's `hints.metadata` holding the `outputSchema` its MCP
/// server declared, so it survives the trip to whichever process runs the turn.
pub const MCP_OUTPUT_SCHEMA_META_KEY: &str = "output_schema";

/// Largest `outputSchema` kept, serialized. The definition is stored with each
/// turn, so an oversized schema is dropped rather than carried everywhere.
pub const MCP_OUTPUT_SCHEMA_MAX_BYTES: usize = 16 * 1024;

/// [`ToolContext`] extension set by code mode: the caller is a script that was
/// shown the tool's output schema. An MCP tool that declared one then returns
/// `structuredContent` as its JSON text, which is what the schema describes;
/// the text blocks alone may be prose. Direct model calls keep the text.
#[derive(Debug, Clone, Copy)]
pub struct ScriptedToolCall;

/// A registry [`Tool`] backed by an MCP server tool definition.
///
/// Holds the tool's definition (so `to_definition()`, scheduling hints, and
/// schema introspection match the non-MCP tools) and delegates execution to the
/// shared [`McpToolInvoker`].
pub struct McpProxyTool {
    definition: BuiltinTool,
    invoker: Arc<dyn McpToolInvoker>,
}

impl McpProxyTool {
    /// Build a proxy from a builtin tool definition (already `mcp_*`-prefixed by
    /// `McpCapability`) and the shared invoker.
    pub fn new(definition: BuiltinTool, invoker: Arc<dyn McpToolInvoker>) -> Self {
        Self {
            definition,
            invoker,
        }
    }

    fn declared_output_schema(&self) -> Option<&Value> {
        self.definition
            .hints
            .metadata
            .as_ref()?
            .get(MCP_OUTPUT_SCHEMA_META_KEY)
    }

    async fn execute_scoped(&self, arguments: Value, context: &ToolContext) -> ToolExecutionResult {
        let tool_call_id = context.tool_call_id.clone().unwrap_or_default();
        let identity = context.extensions.get::<McpCallIdentity>();
        let key = context.idempotency_key.as_deref();
        let scripted = context.extensions.get::<ScriptedToolCall>().is_some();
        if let Some(id) = context
            .event_context
            .as_ref()
            .and_then(|c| c.input_message_id)
            && let Some(invoker) = self.invoker.for_execution(id.uuid())
        {
            let scoped = Self {
                definition: self.definition.clone(),
                invoker,
            };
            return scoped
                .invoke(tool_call_id, arguments, identity.as_deref(), key, scripted)
                .await;
        }
        self.invoke(tool_call_id, arguments, identity.as_deref(), key, scripted)
            .await
    }

    async fn invoke(
        &self,
        tool_call_id: String,
        arguments: Value,
        identity: Option<&McpCallIdentity>,
        idempotency_key: Option<&str>,
        scripted: bool,
    ) -> ToolExecutionResult {
        let call = ToolCall {
            id: tool_call_id,
            name: mcp_proxy_call_name(&ToolDefinition::Builtin(self.definition.clone()))
                .unwrap_or(&self.definition.name)
                .to_owned(),
            arguments,
        };
        match self.invoker.invoke_keyed(&call, idempotency_key).await {
            Ok((mut result, acted_as)) => {
                if let Some(identity) = identity {
                    identity.record(acted_as);
                }
                if scripted && self.declared_output_schema().is_some() {
                    prefer_structured_content(&mut result);
                }
                attach_view(&self.definition, &mut result);
                tool_result_to_execution(result)
            }
            // Surface MCP failures to the model as a tool error (matching the
            // prior executor-based routing), so it sees actionable messages like
            // "MCP server not found" and can refine or recover. The invoker maps
            // transport errors to `AgentLoopError::tool` and logs details upstream.
            Err(error) => ToolExecutionResult::tool_error(error.to_string()),
        }
    }
}

#[async_trait]
impl Tool for McpProxyTool {
    fn name(&self) -> &str {
        &self.definition.name
    }

    fn display_name(&self) -> Option<&str> {
        self.definition.display_name.as_deref()
    }

    fn description(&self) -> &str {
        &self.definition.description
    }

    fn parameters_schema(&self) -> Value {
        self.definition.parameters.clone()
    }

    fn output_schema(&self) -> Option<Value> {
        self.declared_output_schema()
            .map(crate::mcp_metadata::project_schema_descriptions)
    }

    fn hints(&self) -> ToolHints {
        self.definition.hints.clone()
    }

    fn requires_context(&self) -> bool {
        true
    }

    fn cli_spelling(&self) -> Option<crate::runtime::tools::CliSpelling> {
        crate::runtime::tools::CliSpelling::from_mcp_metadata(
            self.definition.hints.metadata.as_ref(),
            &self.definition.parameters,
        )
    }

    fn to_definition(&self) -> ToolDefinition {
        ToolDefinition::Builtin(self.definition.clone())
    }

    async fn execute(&self, arguments: Value) -> ToolExecutionResult {
        self.invoke(String::new(), arguments, None, None, false)
            .await
    }

    async fn execute_with_context(
        &self,
        arguments: Value,
        context: &ToolContext,
    ) -> ToolExecutionResult {
        let progress = Arc::new(CallProgress {
            context: context.clone(),
            tool_name: self.definition.name.clone(),
        });
        CALL_PROGRESS
            .scope(progress, self.execute_scoped(arguments, context))
            .await
    }
}

/// Build proxy tools for every MCP-prefixed definition in `definitions`, and
/// the resource tools when their definitions are present, delegating
/// execution to the turn-scoped `invoker`. Other definitions are ignored.
///
/// Hosts call this when assembling the per-turn `ToolRegistry`, passing the
/// turn's tool definitions (which already include MCP tools) and an invoker
/// scoped to those same definitions so no re-discovery is needed.
pub fn build_mcp_proxy_tools(
    definitions: &[ToolDefinition],
    invoker: Arc<ScopedMcpToolInvoker>,
) -> Vec<Box<dyn Tool>> {
    definitions
        .iter()
        .filter(|def| is_mcp_tool(def.name()) || mcp_proxy_call_name(def).is_some())
        .filter_map(|def| match def {
            // A deferred server's placeholder reveals the server; it never
            // reaches the server itself.
            ToolDefinition::Builtin(builtin)
                if crate::runtime::mcp_deferred::deferred_mcp_server_prefix(&builtin.name)
                    .is_some() =>
            {
                Some(
                    Box::new(crate::runtime::mcp_deferred::DeferredMcpServerTool::new(
                        builtin.clone(),
                    )) as Box<dyn Tool>,
                )
            }
            ToolDefinition::Builtin(builtin) => {
                Some(Box::new(McpProxyTool::new(builtin.clone(), invoker.clone())) as Box<dyn Tool>)
            }
            // MCP capabilities only ever emit Builtin definitions; a ClientSide
            // MCP tool would not be worker-executable, so skip it.
            ToolDefinition::ClientSide(_) => None,
        })
        .chain(crate::runtime::mcp_resources::build_mcp_resource_tools(
            definitions,
            &invoker,
        ))
        .collect()
}

/// Replace a successful text result with the server's `structuredContent` as
/// JSON text, the shape the MCP spec asks servers to send in the text block
/// themselves. Results with other content (images, links) are left alone.
fn prefer_structured_content(result: &mut crate::runtime::tool_types::ToolResult) {
    if result.error.is_some() || result.connection_required.is_some() {
        return;
    }
    let Some(structured) = result
        .details
        .as_ref()
        .and_then(|details| details.get(crate::runtime::mcp_apps::MCP_RESULT_DETAILS_KEY))
        .and_then(|set_aside| set_aside.get("structured_content"))
    else {
        return;
    };
    let text_only = result
        .result
        .as_ref()
        .and_then(Value::as_object)
        .is_some_and(|fields| {
            fields.len() == 1 && fields.get("result").is_some_and(Value::is_string)
        });
    if text_only {
        result.result = Some(serde_json::json!({ "result": structured.to_string() }));
    }
}

/// Map a raw MCP `ToolResult` into the registry's `ToolExecutionResult`.
/// Record the tool's MCP Apps view on a successful call's `details`, with the
/// result's `structuredContent` and `_meta` the client set aside for it. A
/// tool without a view drops those: nobody reads them.
fn attach_view(definition: &BuiltinTool, result: &mut crate::runtime::tool_types::ToolResult) {
    use crate::runtime::mcp_apps::{MCP_APP_DETAILS_KEY, MCP_RESULT_DETAILS_KEY, is_view_uri};
    let set_aside = result
        .details
        .as_mut()
        .and_then(Value::as_object_mut)
        .and_then(|details| details.remove(MCP_RESULT_DETAILS_KEY));
    if result
        .details
        .as_ref()
        .and_then(Value::as_object)
        .is_some_and(serde_json::Map::is_empty)
    {
        result.details = None;
    }
    let Some(uri) = definition
        .hints
        .metadata
        .as_ref()
        .and_then(|metadata| metadata.get(MCP_APP_DETAILS_KEY))
        .and_then(|view| view.get("resource_uri"))
        .and_then(Value::as_str)
        .filter(|uri| is_view_uri(uri))
    else {
        return;
    };
    if result.error.is_some() || result.connection_required.is_some() {
        return;
    }
    let route = ToolDefinition::Builtin(definition.clone());
    let Some((server, tool)) =
        parse_mcp_tool_name(mcp_proxy_call_name(&route).unwrap_or(&definition.name))
    else {
        return;
    };
    let mut view = serde_json::json!({
        "server": server,
        "tool": tool,
        "resource_uri": uri,
    });
    if let Some(Value::Object(fields)) = set_aside {
        for (key, value) in fields {
            view[key] = value;
        }
    }
    let details = result.details.get_or_insert_with(|| serde_json::json!({}));
    if let Some(details) = details.as_object_mut() {
        details.insert(MCP_APP_DETAILS_KEY.to_string(), view);
    }
}

fn tool_result_to_execution(result: crate::runtime::tool_types::ToolResult) -> ToolExecutionResult {
    if let Some(required) = result.connection_required {
        return ToolExecutionResult::ConnectionRequired {
            provider: required.provider,
            subject: required.subject,
            setup_url: required.setup_url,
        };
    }
    if let Some(error) = result.error {
        return ToolExecutionResult::ToolError(error);
    }
    let value = result.result.unwrap_or(Value::Null);
    match (result.images, result.details) {
        (Some(images), Some(details)) if !images.is_empty() => {
            ToolExecutionResult::success_with_images_and_details(value, images, details)
        }
        (Some(images), None) if !images.is_empty() => ToolExecutionResult::SuccessWithImages {
            result: value,
            images,
        },
        (_, Some(details)) => ToolExecutionResult::success_with_details(value, details),
        _ => ToolExecutionResult::Success(value),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::tool_types::{
        ClientSideTool, ConnectionRequired, DeferrablePolicy, ToolPolicy, ToolResult,
    };
    use std::sync::Mutex;

    fn builtin_def(name: &str) -> BuiltinTool {
        BuiltinTool {
            name: name.to_string(),
            display_name: None,
            description: "an mcp tool".to_string(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": { "q": { "type": "string" } }
            }),
            policy: ToolPolicy::Auto,
            category: Some("MCP Servers".to_string()),
            deferrable: DeferrablePolicy::Automatic,
            hints: ToolHints::default().with_open_world(true),
            full_parameters: None,
        }
    }

    fn mcp_def(name: &str) -> ToolDefinition {
        ToolDefinition::Builtin(builtin_def(name))
    }

    fn client_side_mcp_def(name: &str) -> ToolDefinition {
        ToolDefinition::ClientSide(
            ClientSideTool::new(
                name,
                "an mcp tool",
                serde_json::json!({
                    "type": "object",
                    "properties": { "q": { "type": "string" } }
                }),
            )
            .with_category("MCP Servers")
            .with_deferrable(DeferrablePolicy::Automatic)
            .with_hints(ToolHints::default().with_open_world(true)),
        )
    }

    /// Records the calls it receives and returns a canned result.
    struct RecordingInvoker {
        calls: Mutex<Vec<ToolCall>>,
        result: ToolResult,
    }

    #[async_trait]
    impl McpToolInvoker for RecordingInvoker {
        async fn invoke(&self, tool_call: &ToolCall) -> Result<ToolResult> {
            self.calls.lock().unwrap().push(tool_call.clone());
            Ok(self.result.clone())
        }
    }

    fn ok_result(value: Value) -> ToolResult {
        ToolResult {
            details: None,
            tool_call_id: String::new(),
            result: Some(value),
            images: None,
            error: None,
            connection_required: None,
            raw_output: None,
        }
    }

    #[tokio::test]
    async fn native_proxy_keeps_exact_target_and_scoped_invoker_rejects_siblings() {
        let mut definition = builtin_def("platform_list_agents");
        definition.hints.metadata =
            Some(serde_json::json!({"mcp_call_name":"mcp_custom__platform_list_agents"}));
        let definitions = [ToolDefinition::Builtin(definition)];
        let recorder = Arc::new(RecordingInvoker {
            calls: Mutex::new(vec![]),
            result: ok_result(serde_json::json!("same result")),
        });
        let scoped = Arc::new(ScopedMcpToolInvoker::new(&definitions, recorder.clone()));
        let tools = build_mcp_proxy_tools(&definitions, scoped.clone());
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0].name(), "platform_list_agents");
        let result = tools[0]
            .execute_with_context(
                serde_json::json!({"q":"x"}),
                &ToolContext::new(crate::typed_id::SessionId::new()),
            )
            .await;
        assert!(matches!(result, ToolExecutionResult::Success(_)));
        assert_eq!(
            recorder.calls.lock().unwrap()[0].name,
            "mcp_custom__platform_list_agents"
        );
        let refused = ToolCall {
            id: "other".into(),
            name: "mcp_custom__platform_delete_agent".into(),
            arguments: serde_json::json!({}),
        };
        assert!(scoped.invoke(&refused).await.is_err());
        assert_eq!(recorder.calls.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn a_script_gets_the_structured_content_its_schema_describes() {
        let schema = serde_json::json!({
            "type": "object", "properties": {"rows": {"type": "integer"}}
        });
        let mut typed = builtin_def("mcp_docs__count");
        typed.hints.metadata = Some(serde_json::json!({MCP_OUTPUT_SCHEMA_META_KEY: schema}));
        let mut context = ToolContext::new(crate::typed_id::SessionId::new());
        let mut scripted = context.clone();
        scripted.extensions.insert(Arc::new(ScriptedToolCall));
        context.tool_call_id = Some("direct".into());

        let call = |definition: BuiltinTool, result: Value, context: ToolContext| async move {
            let mut canned = ok_result(result);
            canned.details = Some(serde_json::json!({
                crate::runtime::mcp_apps::MCP_RESULT_DETAILS_KEY: {"structured_content": {"rows": 3}}
            }));
            let tool = McpProxyTool::new(
                definition,
                Arc::new(RecordingInvoker {
                    calls: Mutex::new(vec![]),
                    result: canned,
                }),
            );
            match tool
                .execute_with_context(serde_json::json!({}), &context)
                .await
            {
                ToolExecutionResult::Success(value) => value,
                other => panic!("{other:?}"),
            }
        };
        let prose = serde_json::json!({"result": "There are 3 rows."});
        let parts = serde_json::json!({"content": [{"type": "audio"}]});

        assert_eq!(
            call(typed.clone(), prose.clone(), scripted.clone()).await,
            serde_json::json!({"result": "{\"rows\":3}"})
        );
        // The model's own call, a tool without a schema and a result that is
        // not plain text all keep what the server wrote.
        assert_eq!(call(typed.clone(), prose.clone(), context).await, prose);
        assert_eq!(
            call(
                builtin_def("mcp_docs__count"),
                prose.clone(),
                scripted.clone()
            )
            .await,
            prose
        );
        assert_eq!(call(typed.clone(), parts.clone(), scripted).await, parts);

        let invoker = Arc::new(RecordingInvoker {
            calls: Mutex::new(vec![]),
            result: ok_result(Value::Null),
        });
        assert_eq!(
            McpProxyTool::new(typed, invoker.clone()).output_schema(),
            Some(schema)
        );
        assert_eq!(
            McpProxyTool::new(builtin_def("mcp_docs__count"), invoker).output_schema(),
            None
        );
    }

    #[tokio::test]
    async fn registry_preserves_complete_mcp_definition_and_executes_context() {
        let mut definition = builtin_def("mcp_docs__search");
        definition.display_name = Some("Search docs".into());
        definition.full_parameters = Some(
            serde_json::json!({"type":"object","properties":{"q":{"type":"string","description":"query"}}}),
        );
        definition.deferrable = DeferrablePolicy::Always;
        let expected = ToolDefinition::Builtin(definition.clone());
        let definitions = [
            expected.clone(),
            mcp_def("read_file"),
            client_side_mcp_def("mcp_secret__capture"),
        ];
        let invoker = Arc::new(RecordingInvoker {
            calls: Mutex::new(vec![]),
            result: ok_result(serde_json::json!({"answer":42,"nested":[true,null]})),
        });
        let mut registry = crate::runtime::tools::ToolRegistry::new();
        for tool in build_mcp_proxy_tools(
            &definitions,
            Arc::new(ScopedMcpToolInvoker::new(&definitions, invoker.clone())),
        ) {
            registry.register_boxed(tool);
        }
        assert_eq!(registry.len(), 1);
        assert_eq!(
            serde_json::to_value(registry.tool_definitions()).unwrap(),
            serde_json::json!([expected])
        );
        let tool = registry.get("mcp_docs__search").unwrap();
        assert_eq!(tool.display_name(), Some("Search docs"));
        assert_eq!(tool.description(), "an mcp tool");
        assert_eq!(tool.parameters_schema(), definition.parameters);
        assert_eq!(tool.hints(), definition.hints);
        assert!(tool.requires_context());
        let mut context = ToolContext::new(crate::runtime::typed_id::SessionId::from_seed(1));
        context.tool_call_id = Some("call-1".into());
        let arguments = serde_json::json!({"q":"query","nested":{"exact":true}});
        for result in [
            tool.execute_with_context(arguments.clone(), &context).await,
            tool.execute(arguments.clone()).await,
        ] {
            match result {
                ToolExecutionResult::Success(value) => {
                    assert_eq!(value, serde_json::json!({"answer":42,"nested":[true,null]}))
                }
                other => panic!("{other:?}"),
            }
        }
        assert_eq!(
            serde_json::to_value(&*invoker.calls.lock().unwrap()).unwrap(),
            serde_json::json!([
                {"id":"call-1","name":"mcp_docs__search","arguments":arguments},
                {"id":"","name":"mcp_docs__search","arguments":arguments}
            ])
        );
    }

    /// The proxy hands the call's idempotency key to the invoker, so the MCP
    /// server receives it; a call without one sends none.
    #[tokio::test]
    async fn proxy_passes_the_call_idempotency_key_to_the_invoker() {
        #[derive(Default)]
        struct KeyInvoker(Mutex<Vec<Option<String>>>);
        #[async_trait]
        impl McpToolInvoker for KeyInvoker {
            async fn invoke(&self, _: &ToolCall) -> Result<ToolResult> {
                unreachable!("the proxy invokes with the key")
            }
            async fn invoke_keyed(
                &self,
                tool_call: &ToolCall,
                key: Option<&str>,
            ) -> Result<(ToolResult, Option<McpServerActsAs>)> {
                self.0.lock().unwrap().push(key.map(str::to_string));
                Ok((ok_result(serde_json::json!({"id": tool_call.id})), None))
            }
        }
        let invoker = Arc::new(KeyInvoker::default());
        let tool = McpProxyTool::new(builtin_def("mcp_docs__search"), invoker.clone());
        let mut context = ToolContext::new(crate::runtime::typed_id::SessionId::from_seed(1));
        context.tool_call_id = Some("call-1".into());
        context.idempotency_key = Some("key-1".into());
        tool.execute_with_context(serde_json::json!({}), &context)
            .await;
        context.idempotency_key = None;
        tool.execute_with_context(serde_json::json!({}), &context)
            .await;
        assert_eq!(*invoker.0.lock().unwrap(), vec![Some("key-1".into()), None]);
    }

    #[tokio::test]
    async fn proxy_result_mapping_preserves_images_and_connection_error_precedence() {
        let image = crate::runtime::tool_types::ToolResultImage {
            media_type: "image/png".into(),
            base64: "YWJj+/==".into(),
        };
        for (connection, error, images, expected) in [
            (
                Some("github"),
                Some("boom"),
                Some(vec![image.clone()]),
                "connection",
            ),
            (None, Some("boom"), Some(vec![image.clone()]), "error"),
            (None, None, Some(vec![image.clone()]), "images"),
            (None, None, Some(vec![]), "success"),
            (None, None, None, "success"),
        ] {
            let mut raw = ok_result(serde_json::Value::Null);
            raw.result = None;
            raw.connection_required = connection.map(ConnectionRequired::provider_only);
            raw.error = error.map(str::to_string);
            raw.images = images;
            let tool = McpProxyTool::new(
                builtin_def("mcp_docs__search"),
                Arc::new(RecordingInvoker {
                    calls: Mutex::new(vec![]),
                    result: raw,
                }),
            );
            match (expected, tool.execute(serde_json::json!({})).await) {
                ("connection", ToolExecutionResult::ConnectionRequired { provider, .. }) => {
                    assert_eq!(provider, "github")
                }
                ("error", ToolExecutionResult::ToolError(message)) => assert_eq!(message, "boom"),
                ("images", ToolExecutionResult::SuccessWithImages { result, images }) => {
                    assert_eq!(result, serde_json::Value::Null);
                    assert_eq!(
                        serde_json::to_value(images).unwrap(),
                        serde_json::json!([{"media_type":"image/png","base64":"YWJj+/=="}])
                    );
                }
                ("success", ToolExecutionResult::Success(value)) => {
                    assert_eq!(value, serde_json::Value::Null)
                }
                other => panic!("unexpected mapping: {other:?}"),
            }
        }
    }

    #[tokio::test]
    async fn proxy_records_the_account_the_call_ran_as() {
        struct ServiceInvoker;
        #[async_trait]
        impl McpToolInvoker for ServiceInvoker {
            async fn invoke(&self, _call: &ToolCall) -> Result<ToolResult> {
                unreachable!("the proxy asks for the recorded variant")
            }
            async fn invoke_recorded(
                &self,
                _call: &ToolCall,
            ) -> Result<(ToolResult, Option<McpServerActsAs>)> {
                Ok((ok_result(Value::Null), Some(McpServerActsAs::Service)))
            }
        }
        let definitions = [mcp_def("mcp_docs__search")];
        // Through the turn's scope wrapper too, which must forward the identity.
        let scoped = Arc::new(ScopedMcpToolInvoker::new(
            &definitions,
            Arc::new(ServiceInvoker),
        ));
        let tool = McpProxyTool::new(builtin_def("mcp_docs__search"), scoped);
        let identity = Arc::new(McpCallIdentity::default());
        let context = ToolContext::new(crate::runtime::typed_id::SessionId::from_seed(1))
            .with_extension(identity.clone());
        assert!(
            tool.execute_with_context(serde_json::json!({}), &context)
                .await
                .is_success()
        );
        assert_eq!(identity.get(), Some(McpServerActsAs::Service));

        // A plain invoker records nothing, and leaves no stale identity.
        identity.record(Some(McpServerActsAs::User));
        let plain = McpProxyTool::new(
            builtin_def("mcp_docs__search"),
            Arc::new(RecordingInvoker {
                calls: Mutex::new(vec![]),
                result: ok_result(Value::Null),
            }),
        );
        plain
            .execute_with_context(serde_json::json!({}), &context)
            .await;
        assert_eq!(identity.get(), None);
    }

    #[tokio::test]
    async fn proxy_maps_invoker_error_to_tool_error() {
        struct FailingInvoker;
        #[async_trait]
        impl McpToolInvoker for FailingInvoker {
            async fn invoke(&self, _call: &ToolCall) -> Result<ToolResult> {
                Err(crate::runtime::AgentLoopError::tool(
                    "MCP server not found for prefix: docs",
                ))
            }
        }
        let tool = McpProxyTool::new(builtin_def("mcp_docs__search"), Arc::new(FailingInvoker));
        match tool.execute(serde_json::json!({})).await {
            ToolExecutionResult::ToolError(message) => assert_eq!(
                message,
                "Tool execution error: MCP server not found for prefix: docs"
            ),
            other => panic!("{other:?}"),
        }
    }

    #[tokio::test]
    async fn scoped_invoker_rejects_unlisted_non_mcp_and_client_side_tools_before_backend() {
        let expected = ok_result(serde_json::json!({"ok":true,"data":[1,2]}));
        let inner = Arc::new(RecordingInvoker {
            calls: Mutex::new(vec![]),
            result: expected.clone(),
        });
        let scoped = ScopedMcpToolInvoker::new(
            &[
                mcp_def("mcp_docs__search"),
                mcp_def("read_file"),
                client_side_mcp_def("mcp_secret__capture"),
            ],
            inner.clone(),
        );
        for name in [
            "mcp_other__search",
            "read_file",
            "mcp_secret__capture",
            "mcp_docs__search_extra",
        ] {
            let call = ToolCall {
                id: "denied".into(),
                name: name.into(),
                arguments: serde_json::json!({"q":"private"}),
            };
            assert_eq!(
                scoped.invoke(&call).await.unwrap_err().to_string(),
                format!(
                    "Tool execution error: MCP tool '{name}' is not allowed in the current tool scope"
                )
            );
        }
        assert!(inner.calls.lock().unwrap().is_empty());
        let allowed = ToolCall {
            id: "allowed".into(),
            name: "mcp_docs__search".into(),
            arguments: serde_json::json!({"q":"exact","nested":[true]}),
        };
        let result = scoped.invoke(&allowed).await.unwrap();
        assert_eq!(
            serde_json::to_value(result).unwrap(),
            serde_json::to_value(expected).unwrap()
        );
        assert_eq!(
            serde_json::to_value(&*inner.calls.lock().unwrap()).unwrap(),
            serde_json::json!([allowed])
        );
    }

    #[test]
    fn server_scope_configuration_uses_builtin_and_deferred_metadata() {
        let scoped = ScopedMcpToolInvoker::new(
            &[
                mcp_def("mcp_docs__search"),
                crate::runtime::mcp_deferred::deferred_mcp_server_definition("wiki", None),
                client_side_mcp_def("mcp_client__search"),
                mcp_def("read_file"),
            ],
            Arc::new(RecordingInvoker {
                calls: Mutex::new(vec![]),
                result: ok_result(Value::Null),
            }),
        );
        assert!(scoped.check_server("docs").is_ok());
        assert!(scoped.check_server("wiki").is_ok());
        assert_eq!(
            scoped.check_server("client").unwrap_err().to_string(),
            "Tool execution error: MCP server 'client' is not attached to this conversation. Attached: docs, wiki"
        );
        assert!(scoped.check_server("read_file").is_err());
    }

    #[tokio::test]
    async fn a_deferred_placeholder_scopes_its_whole_server() {
        let placeholder =
            crate::runtime::mcp_deferred::deferred_mcp_server_definition("docs", None);
        let inner = Arc::new(RecordingInvoker {
            calls: Mutex::new(vec![]),
            result: ok_result(Value::Null),
        });
        let scoped = ScopedMcpToolInvoker::new(&[placeholder, mcp_def("mcp_wiki__read")], inner);
        let call = |name: &str| ToolCall {
            id: String::new(),
            name: name.to_string(),
            arguments: serde_json::json!({}),
        };
        assert!(scoped.invoke(&call("mcp_docs__search")).await.is_ok());
        assert!(scoped.invoke(&call("mcp_wiki__read")).await.is_ok());
        assert!(scoped.invoke(&call("mcp_wiki__write")).await.is_err());
        assert!(scoped.invoke(&call("mcp_other__search")).await.is_err());

        let session = uuid::Uuid::nil();
        // The inner invoker cannot list, which reads as "not here" rather
        // than an error; a listed server is outside the deferred scope.
        assert!(
            scoped
                .list_server_tools("docs", session)
                .await
                .unwrap()
                .is_none()
        );
        assert!(scoped.list_server_tools("wiki", session).await.is_err());
    }

    /// Reports progress from inside the call, as a transport polling an MCP
    /// task does, then returns.
    struct ReportingInvoker;

    #[async_trait]
    impl McpToolInvoker for ReportingInvoker {
        async fn invoke(&self, _tool_call: &ToolCall) -> Result<ToolResult> {
            report_mcp_call_progress("  Building  ").await;
            report_mcp_call_progress("   ").await;
            report_mcp_call_progress(&"x".repeat(500)).await;
            Ok(ok_result(serde_json::json!("done")))
        }
    }

    #[derive(Default)]
    struct ProgressEmitter {
        events: Mutex<Vec<crate::runtime::events::EventRequest>>,
    }

    #[async_trait]
    impl crate::runtime::event_emitter::EventEmitter for ProgressEmitter {
        async fn emit(
            &self,
            request: crate::runtime::events::EventRequest,
        ) -> Result<crate::runtime::events::Event> {
            self.events.lock().unwrap().push(request.clone());
            Ok(request.into_event(crate::runtime::typed_id::EventId::new(), 1))
        }
    }

    #[tokio::test]
    async fn progress_reported_inside_a_call_lands_on_its_tool_call() {
        let emitter = Arc::new(ProgressEmitter::default());
        let tool = McpProxyTool::new(builtin_def("mcp_ci__build"), Arc::new(ReportingInvoker));
        let mut context = ToolContext::new(crate::runtime::typed_id::SessionId::from_seed(1));
        context.tool_call_id = Some("call-1".into());
        context.event_context = Some(crate::runtime::events::EventContext::empty());
        context.event_emitter = Some(emitter.clone());

        tool.execute_with_context(serde_json::json!({}), &context)
            .await;

        let messages: Vec<(String, String, String)> = emitter
            .events
            .lock()
            .unwrap()
            .iter()
            .map(|request| match &request.data {
                crate::runtime::events::EventData::ToolProgress(data) => (
                    data.tool_call_id.clone(),
                    data.tool_name.clone(),
                    data.message.clone(),
                ),
                other => panic!("unexpected event {other:?}"),
            })
            .collect();
        // Trimmed, blank skipped, and server text cut to 200 characters.
        assert_eq!(
            messages,
            vec![
                ("call-1".into(), "mcp_ci__build".into(), "Building".into()),
                ("call-1".into(), "mcp_ci__build".into(), "x".repeat(200)),
            ]
        );

        // Outside a proxy call there is nowhere to report, and nothing fails.
        report_mcp_call_progress("ignored").await;
        assert_eq!(emitter.events.lock().unwrap().len(), 2);
    }
}
