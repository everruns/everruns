// User MCP servers capability (knowledge/integrations/user-mcp-servers.md, D2, D3).
//
// With `use` on (the default), the MCP servers the chatting person added for
// themselves join the agent's MCP servers for that person's turns. Which
// servers apply depends on who sent the message, so the hosted control plane
// resolves them per turn from the person's own list; `use` contributes no
// tools and no static servers.
//
// Unless `manage` is off, the agent also gets tools to list, add, remove, enable,
// disable and connect that person's servers. The tools act through two host
// seams from `everruns-core` (`UserMcpStore`, `McpLoginPrompter`), so the same
// tools run in the hosted control plane and in a terminal host.
//
// Decision: only the turn's verified initiating person counts, never the
// session owner or the agent's service account. Unattended runs (triggers,
// schedules) have no such person and get nothing, and sessions with several
// people get nothing, so one person's tools never appear in another's turn.
// An agent or capability server with the same name wins over a user server.
//
// Decision: adding a server is how a prompt injection would exfiltrate data,
// so `add` and `enable` need the permissions `mcp.server.add` and
// `mcp.server.enable`. `manage` says what applies: on allows them, left out
// asks the person each time until they allow more, off takes the tools away.
// Both also declare `requires_approval`, so a stricter `tool_approval` policy
// still holds what `manage` allows. Everything is the person's own, so only
// that person can answer.
//
// Decision: custom URLs are refused unless `allow_custom_urls` is on, and are
// a permission of their own that no group covers. The tool checks the setting
// it was built with, and the hosted store re-derives it from the agent's
// resolved configuration, so a forged call cannot skip it.

mod forwarding;
mod tools;

use super::{Capability, CapabilityLocalization, CapabilityStatus};
use async_trait::async_trait;
use everruns_contracts::permissions::PermissionMode;
use everruns_core::capabilities::SystemPromptContext;
use everruns_core::tools::Tool;
use serde_json::{Value, json};

pub use forwarding::{ForwardingUserMcpStore, UserMcpCallInvoker, install_user_mcp_store};
// Re-exported so hosts that forward calls (the worker) need no direct core
// dependency for the wire types.
pub use everruns_core::mcp::{
    UserMcpStoreCall, UserMcpStoreError, UserMcpStoreReply, UserMcpStoreResult,
};
pub use tools::{
    ADD_CUSTOM_PERMISSION, ADD_PERMISSION, AddUserMcpServerTool, ConnectMcpServerTool,
    ENABLE_PERMISSION, ListMcpCatalogTool, ListUserMcpServersTool, MANAGE_GROUP,
    McpLoginPrompterExt, RemoveUserMcpServerTool, SetUserMcpServerEnabledTool, UserMcpStoreExt,
};

pub const USER_MCP_CAPABILITY_ID: &str = everruns_core::mcp::USER_MCP_CAPABILITY_ID;

/// Tools that declare approval required under the shared approval policy.
pub const USER_MCP_APPROVAL_TOOLS: &[&str] = &[tools::ADD_TOOL, tools::ENABLE_TOOL];

/// Whether the person's own MCP servers join their turns (`use`, default on).
pub fn user_mcp_use_enabled(config: &Value) -> bool {
    config.get("use").and_then(Value::as_bool).unwrap_or(true)
}

/// What applies to changing the person's servers: `manage` on allows it, left
/// out asks the person, off (`None`) gives the agent no tools for it.
pub fn user_mcp_manage_mode(config: &Value) -> Option<PermissionMode> {
    match config.get("manage").and_then(Value::as_bool) {
        Some(true) => Some(PermissionMode::Allow),
        Some(false) => None,
        None => Some(PermissionMode::Ask),
    }
}

/// Whether the agent gets the manage tools.
pub fn user_mcp_manage_enabled(config: &Value) -> bool {
    user_mcp_manage_mode(config).is_some()
}

/// Whether the agent gets `connect_mcp_server`: with `manage`, or when the
/// host derived `connect` because one of the agent's own MCP servers signs in
/// as the person chatting (`actsAs` `user` or `user_or_service`).
pub fn user_mcp_connect_enabled(config: &Value) -> bool {
    user_mcp_manage_enabled(config)
        || config
            .get(everruns_core::mcp::USER_MCP_CONNECT_SETTING)
            .and_then(Value::as_bool)
            .unwrap_or(false)
}

/// Whether `add` may take a URL outside the catalog (`allow_custom_urls`,
/// default off). Means nothing with `manage` off.
pub fn user_mcp_custom_urls_allowed(config: &Value) -> bool {
    user_mcp_manage_enabled(config)
        && config
            .get("allow_custom_urls")
            .and_then(Value::as_bool)
            .unwrap_or(false)
}

const MANAGE_PROMPT: &str = "You can manage the MCP servers of the person you are talking to: \
list_user_mcp_servers, add_user_mcp_server, remove_user_mcp_server, enable_user_mcp_server, \
disable_user_mcp_server and connect_mcp_server. Before adding a catalog server, call list_mcp_catalog \
to find approved presets and use the exact returned name as catalog; follow next_cursor until null \
if needed. Catalog discovery is read-only and never connects or starts sign-in. Management changes only that person's own list, never \
the organization's. Adding or turning on a server may ask the person first: just call the tool, and the \
card appears. If they are about to change several, ask once for `mcp.manage` with request_permission. \
A server added or enabled now is usable from their next message. To add a server for this conversation only, \
pass scope \"chat\" to add_user_mcp_server; remove_user_mcp_server takes it away again. After \
adding a server that needs a sign-in, offer connect_mcp_server: it shows them a Connect card and you never see or handle their credentials.";

const CONNECT_PROMPT: &str = "Some of your MCP servers sign in as the person you are talking to. \
When one of them needs that person to connect their account, call connect_mcp_server with the \
server's name: it shows them a Connect card, and you never see or handle their credentials.";

/// The same prompt is used by native hosts and controller-owned injected
/// declarations. Selectors change presentation; the server rechecks policy.
pub fn prompt_for_config(config: &Value) -> Option<String> {
    if user_mcp_manage_enabled(config) {
        Some(MANAGE_PROMPT.into())
    } else {
        user_mcp_connect_enabled(config).then(|| CONNECT_PROMPT.into())
    }
}

/// Lets an agent use, and optionally manage, the MCP servers the chatting
/// person added for themselves.
pub struct UserMcpCapability;

#[async_trait]
impl Capability for UserMcpCapability {
    fn id(&self) -> &str {
        USER_MCP_CAPABILITY_ID
    }

    fn name(&self) -> &str {
        "User MCP Servers"
    }

    fn description(&self) -> &str {
        "Use the MCP servers the person chatting added for themselves in Settings, signed in as that person. The agent can add, remove and connect them in chat, asking first."
    }

    fn localizations(&self) -> Vec<CapabilityLocalization> {
        vec![CapabilityLocalization::text(
            "uk",
            "MCP-сервери користувача",
            "Використовуйте MCP-сервери, які людина в розмові додала для себе в Налаштуваннях, від імені цієї людини. За бажанням агент може додавати, вилучати й підключати їх у чаті.",
        )]
    }

    fn status(&self) -> CapabilityStatus {
        CapabilityStatus::Available
    }

    fn icon(&self) -> Option<&str> {
        Some("plug")
    }

    fn category(&self) -> Option<&str> {
        Some("Integrations")
    }

    fn tools(&self) -> Vec<Box<dyn Tool>> {
        // The catalog lists what `manage` adds; `tools_with_config` decides
        // what a given agent actually gets.
        tools::manage_tools(PermissionMode::Ask, true)
    }

    fn tools_with_config(&self, config: &Value) -> Vec<Box<dyn Tool>> {
        if let Some(mode) = user_mcp_manage_mode(config) {
            return tools::manage_tools(mode, user_mcp_custom_urls_allowed(config));
        }
        if user_mcp_connect_enabled(config) {
            return tools::connect_tools();
        }
        Vec::new()
    }

    fn tool_definitions_with_config(
        &self,
        config: &Value,
    ) -> Vec<everruns_contracts::tool_types::ToolDefinition> {
        self.tools_with_config(config)
            .iter()
            .map(|tool| tool.to_definition())
            .collect()
    }

    async fn system_prompt_contribution(
        &self,
        _ctx: &SystemPromptContext,
        config: &Value,
    ) -> Option<String> {
        prompt_for_config(config)
    }

    fn config_schema(&self) -> Option<Value> {
        Some(json!({
            "type": "object",
            "properties": {
                "use": {
                    "type": "boolean",
                    "title": "Use the person's MCP servers",
                    "description": "Add the enabled MCP servers of the person chatting to their turns.",
                    "default": true
                },
                "manage": {
                    "type": "boolean",
                    "title": "Let the agent manage them",
                    "description": "Tools to list, add, remove, enable, disable and connect the person's MCP servers. On: without asking. Off: not at all. Left out: the agent asks the person before it adds or turns on a server."
                },
                "allow_custom_urls": {
                    "type": "boolean",
                    "title": "Allow servers outside the catalog",
                    "description": "Let the agent add a server by URL instead of only from the organization's MCP catalog. It is always a question of its own, at most for one chat.",
                    "default": false
                }
            },
            "additionalProperties": false
        }))
    }

    fn validate_config(&self, config: &Value) -> Result<(), String> {
        if config.is_null() {
            return Ok(());
        }
        let Some(object) = config.as_object() else {
            return Err("user_mcp config must be an object".to_string());
        };
        for (key, value) in object {
            match key.as_str() {
                "use" | "manage" | "allow_custom_urls" | "connect" if value.is_boolean() => {}
                "use" | "manage" | "allow_custom_urls" | "connect" => {
                    return Err(format!("user_mcp.{key} must be a boolean"));
                }
                other => return Err(format!("Unknown user_mcp setting: {other}")),
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
