//! Host-neutral per-turn MCP discovery. Identity travels in the verified
//! session context, never in this request body.

use serde::{Deserialize, Serialize};

use super::capabilities::injected::reject_session_token_servers;
use super::mcp_server::{McpServerTransportType, ScopedMcpServers};

/// The neutral MCP discovery operation. Its result text is `{"ok": servers}`.
pub const TURN_MCP_TOOL: &str = "turn_mcp_servers";
pub const MAX_TURN_MCP_SERVERS: usize = 128;
pub const MAX_TURN_MCP_CONTEXT_BYTES: usize = 256 * 1024;
pub const MAX_TURN_MCP_CAPABILITIES: usize = 256;

/// Context sampled by the session authority at the beginning of a turn.
/// Capability names are hints for discovery, never grants of authority.
/// A controller serving this hook still rederives its authorization policy.
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct TurnMcpContext {
    #[serde(default)]
    pub capabilities: Vec<String>,
    #[serde(default)]
    pub session_servers: ScopedMcpServers,
}

impl TurnMcpContext {
    pub fn validate(&self) -> Result<(), String> {
        if self.capabilities.len() > MAX_TURN_MCP_CAPABILITIES
            || self
                .capabilities
                .iter()
                .any(|id| id.is_empty() || id.len() > 128)
        {
            return Err("turn MCP capability context exceeds its limit".into());
        }
        validate_servers(&self.session_servers, false)?;
        if serde_json::to_vec(self)
            .map_err(|_| "invalid turn MCP context")?
            .len()
            > MAX_TURN_MCP_CONTEXT_BYTES
        {
            return Err("turn MCP context exceeds its byte limit".into());
        }
        Ok(())
    }
}

/// Validate a discovery answer without logging credentials it may contain.
/// A discovery service cannot create another session-token authority or spawn
/// an executor-local process. Normal MCP egress still validates each URL.
pub fn validate_discovered_servers(servers: &ScopedMcpServers) -> Result<(), String> {
    validate_servers(servers, true)?;
    if serde_json::to_vec(servers)
        .map_err(|_| "invalid turn MCP answer")?
        .len()
        > MAX_TURN_MCP_CONTEXT_BYTES
    {
        return Err("turn MCP answer exceeds its byte limit".into());
    }
    Ok(())
}

fn validate_servers(servers: &ScopedMcpServers, resolved: bool) -> Result<(), String> {
    if servers.len() > MAX_TURN_MCP_SERVERS
        || servers
            .keys()
            .any(|name| name.is_empty() || name.len() > 128)
    {
        return Err("turn MCP servers exceed their limit".into());
    }
    reject_session_token_servers(servers.iter())?;
    for server in servers.values() {
        if server.transport_type != McpServerTransportType::Http
            || server.command.is_some()
            || !server.args.is_empty()
            || !server.env.is_empty()
        {
            return Err("turn MCP discovery supports remote HTTP servers only".into());
        }
        if resolved || server.preset.is_none() {
            let url = url::Url::parse(&server.url).map_err(|_| "invalid discovered MCP URL")?;
            if !["https", "http"].contains(&url.scheme())
                || url.host_str().is_none()
                || !url.username().is_empty()
                || url.password().is_some()
                || url.fragment().is_some()
            {
                return Err("invalid discovered MCP URL".into());
            }
        }
        if resolved && server.preset.is_some() {
            return Err("turn MCP discovery must resolve catalog references".into());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn context_and_response_budgets_are_enforced() {
        let mut context = TurnMcpContext {
            capabilities: vec!["tools".into(); MAX_TURN_MCP_CAPABILITIES + 1],
            ..Default::default()
        };
        assert!(context.validate().is_err());
        context.capabilities.clear();
        context.session_servers = serde_json::from_value(json!({"docs": {"url": "https://example.com/mcp", "headers": {"Authorization": "x".repeat(MAX_TURN_MCP_CONTEXT_BYTES)}}})).unwrap();
        assert!(context.validate().is_err());
        assert!(validate_discovered_servers(&context.session_servers).is_err());
        let servers: ScopedMcpServers = (0..MAX_TURN_MCP_SERVERS + 1)
            .map(|index| (format!("tool{index}"), Default::default()))
            .collect();
        assert!(validate_discovered_servers(&servers).is_err());
    }

    #[test]
    fn unresolved_catalog_context_is_allowed_but_a_reply_must_be_concrete() {
        let context: TurnMcpContext =
            serde_json::from_value(json!({"session_servers": {"docs": {"use": "catalog:docs"}}}))
                .unwrap();
        assert!(context.validate().is_ok());
        assert!(validate_discovered_servers(&context.session_servers).is_err());
    }
}
