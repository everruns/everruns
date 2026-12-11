// MCP server connection info.
//
// Spec: knowledge/integrations/mcp-servers.md (execution detail), knowledge/integrations/runtime-mcp.md (D5).
//
// The transport-agnostic MCP client (discovery, tools/call, SSE parsing, SSRF)
// now lives in the core MCP module. This module only carries the
// gRPC-resolved server descriptor (`McpServerInfo`) used by the worker's
// gRPC adapters; the previous worker-local JSON-RPC executor was removed to
// avoid duplicating that client (goal: no duplication).

use crate::worker_runtime::core::{
    McpConnectInChat, McpElicitationPolicy, McpProtocolMode, McpServerActsAs, McpServerAuthMode,
};
use std::collections::HashMap;

/// MCP server info resolved over gRPC, needed to contact a remote MCP server.
#[derive(Debug, Clone)]
pub struct McpServerInfo {
    pub id: uuid::Uuid,
    pub name: String,
    pub url: String,
    pub api_key: Option<String>,
    pub headers: HashMap<String, String>,
    pub auth_mode: McpServerAuthMode,
    /// Protocol-era adoption policy (`auto` negotiates every protocol era).
    pub protocol_mode: McpProtocolMode,
    /// Which elicitation modes the operator allows this server to use.
    pub elicitation_policy: McpElicitationPolicy,
    /// Configured `tools/call` timeout in milliseconds; `None` is the default.
    pub tool_timeout_ms: Option<u64>,
    pub oauth_provider_id: Option<String>,
    pub acts_as: McpServerActsAs,
    /// Whether a missing grant may pause the turn with an in-chat card.
    pub connect_in_chat: McpConnectInChat,
    pub secret_bindings: HashMap<String, Vec<crate::worker_runtime::mcp::McpSecretBinding>>,
}
