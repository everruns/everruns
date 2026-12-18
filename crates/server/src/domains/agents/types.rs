// Agents domain types — canonical definitions for request/response shapes.
//
// Storage row types are re-exported from `crate::storage` so domain code
// has a single import path.

use crate::domains::agents::record::AgentStatus;
use crate::domains::sandbox_templates::record::SandboxPolicy;
use crate::kernel_imports::{
    AgentCapabilityConfig, InitialFile, ScopedMcpServers, contracts::tool_types::ToolDefinition,
};
use everruns_contracts::typed_id::{AgentId, HarnessId, ModelId};
use everruns_core::completion_check::CompletionCheck;
use everruns_core::conversation::Communication;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

pub use crate::storage::{AgentRow, CreateAgentRow, UpdateAgent};

/// Request to create a new agent
#[derive(Debug, Clone, Deserialize, ToSchema, serde::Serialize)]
pub struct CreateAgentRequest {
    /// Locale-keyed display overlays; identifiers and execution instructions are unchanged.
    #[serde(
        default,
        skip_serializing_if = "everruns_contracts::runtime::localization::EntityLocalizations::is_empty"
    )]
    pub localizations: everruns_contracts::runtime::localization::EntityLocalizations,
    /// The agent's own identity (service account).
    #[serde(default, rename = "identity_id", alias = "service_virtual_user_id")]
    #[schema(value_type=Option<String>)]
    pub service_actor_id: Option<everruns_contracts::typed_id::ActorId>,
    /// Client-supplied agent ID (format: agent_{32-hex}).
    /// If not provided, one is auto-generated.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<String>, example = "agent_01933b5a00007000800000000000001")]
    pub id: Option<AgentId>,
    /// Agent this one is created as part of ("Created here" on that agent's
    /// Agents tab). It groups under that agent on Agents home and is bundled
    /// into its export.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<String>, example = "agent_01933b5a00007000800000000000001")]
    pub owner_agent_id: Option<AgentId>,
    /// Name, unique per org. Lowercase alphanumeric and hyphens.
    /// Format: lowercase alphanumeric and hyphens (e.g. "customer-support").
    #[schema(example = "customer-support")]
    pub name: String,
    /// Human-readable display name shown in UI.
    /// Falls back to `name` when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "Customer Support Agent")]
    pub display_name: Option<String>,
    /// A human-readable description of what the agent does.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "Handles customer inquiries and support tickets")]
    pub description: Option<String>,
    /// Markdown intro shown as an intro box on a fresh Platform Chat thread.
    /// Images are allowed. Wins over the harness intro. Hidden once the user
    /// inputs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "Hey, I'm Ava. Ask me anything about your account.")]
    pub intro_markdown: Option<String>,
    /// One-line description in simplified Markdown, shown below the chat title
    /// once the intro is hidden. Wins over the harness value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "Answers account questions in seconds.")]
    pub short_description: Option<String>,
    /// Conversation starters for a fresh Platform Chat thread. Win over the
    /// harness starters when non-empty. `icon` reuses the harness icon set.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub starters: Vec<crate::domains::harnesses::record::ConversationStarter>,
    /// The system prompt that defines the agent's behavior and capabilities.
    /// This is sent as the first message in every conversation.
    #[schema(example = "You are a helpful customer support agent. Be polite and professional.")]
    #[serde(alias = "instructions")]
    pub system_prompt: String,
    /// The ID of the default LLM model to use for this agent.
    /// If not specified, the system default model will be used.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<String>, example = "model_01933b5a00007000800000000000001")]
    pub default_model_id: Option<ModelId>,
    /// Follow an organization model instead of pinning one: `research` uses
    /// the organization research model. Cannot be combined with
    /// `default_model_id`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_role: Option<crate::domains::organizations::research_model::AgentModelRole>,
    /// Model preset the agent takes its job models from (`automatic`,
    /// `provider:gemini` or a custom preset id). Omit for the organization
    /// defaults.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "provider:gemini")]
    pub model_preset: Option<String>,
    /// Internal: a harness the server already resolved (forks, templates,
    /// runtime callers). Not part of the documented API; callers name a
    /// harness with `harness`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(ignore)]
    pub harness_id: Option<HarnessId>,
    /// Harness preset the agent runs on: `base`, `conversation`, `worker` or
    /// `coding`. Omit for `base`.
    #[serde(
        default,
        rename = "harness",
        alias = "harness_name",
        skip_serializing_if = "Option::is_none"
    )]
    #[schema(example = "worker")]
    pub harness_name: Option<String>,
    /// Tags for organizing and filtering agents.
    #[serde(default)]
    #[schema(example = json!(["support", "customer-facing"]))]
    pub tags: Vec<String>,
    /// Capabilities to enable for this agent with per-agent configuration.
    /// Each capability has a `ref` (capability ID) and optional `config`.
    #[serde(default)]
    #[schema(example = json!([{"ref": "current_time", "config": {}}, {"ref": "web_fetch", "config": {}}]))]
    #[schema(value_type = Vec<crate::records::CapabilityRefSchema>)]
    pub capabilities: Vec<AgentCapabilityConfig>,
    /// Policy for selecting the primary Sandbox Template for new Sessions.
    #[serde(
        default,
        alias = "environments",
        skip_serializing_if = "Option::is_none"
    )]
    pub sandbox_policy: Option<SandboxPolicy>,
    /// Starter files copied into each new session for this agent.
    #[serde(default)]
    #[schema(example = json!([{"path": "INSTRUCTIONS.md", "content": "Always respond in formal English.\n"}]))]
    pub initial_files: Vec<InitialFile>,
    /// Client-side tools for this agent.
    /// These tools are sent to the LLM but executed by the client, not the server.
    #[serde(default, deserialize_with = "deserialize_client_side_tools")]
    #[schema(example = json!([{"type": "client_side", "name": "open_url", "description": "Open URL in the user's browser", "parameters": {"type": "object", "properties": {"url": {"type": "string"}}, "required": ["url"]}}]))]
    pub tools: Vec<ToolDefinition>,
    /// Remote MCP servers scoped to this agent.
    #[serde(default, rename = "mcpServers", alias = "mcp_servers")]
    pub mcp_servers: ScopedMcpServers,
    /// Network access list controlling which hosts/URLs this agent's sessions can reach.
    /// If set, merged with harness and session layers (allowed: intersect, blocked: union).
    /// Example shape is defined on `NetworkAccessList`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network_access: Option<everruns_core::network_access::NetworkAccessList>,
    /// Maximum number of LLM iterations per turn for this agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = 20)]
    pub max_iterations: Option<usize>,
    /// Request-level parallel tool calling preference (EVE-598). `true` signals
    /// the provider that parallel tool calls are wanted; `false` requests at
    /// most one tool call per turn and forces serial execution. Omit to use the
    /// provider default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = true)]
    pub parallel_tool_calls: Option<bool>,
    /// Ceiling on output tokens per model response (sent as `max_tokens`).
    /// Omit to use the provider default. Must be at least 1; clamped to the
    /// model's output limit when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = 4096, minimum = 1)]
    pub max_output_tokens: Option<u32>,
    /// How the agent talks to people. `direct` (default): its replies are
    /// what it writes. `explicit`: what it writes is private working notes,
    /// and people see only the messages it sends with `send_message`.
    #[serde(default, skip_serializing_if = "Communication::is_direct")]
    pub communication: Communication,
    /// When a turn about to finish is checked for whether it did what was
    /// asked, and continued automatically when it did not. `unattended`
    /// (default): sessions started by triggers and schedules, where no person
    /// is watching. `always`: chat too. `off`: never.
    #[serde(default, skip_serializing_if = "CompletionCheck::is_default")]
    pub completion_check: CompletionCheck,
}

/// Request to update an agent. Only provided fields will be updated.
// Every field is optional, so `Default` means "change nothing" — convenient for
// tests that exercise one field at a time. Kept out of the doc comment: utoipa
// publishes those into docs/api/openapi.json, and this is an internal note.
#[derive(Debug, Clone, Default, Deserialize, ToSchema, serde::Serialize)]
pub struct UpdateAgentRequest {
    /// Locale-keyed display overlays; identifiers and execution instructions are unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub localizations: Option<everruns_contracts::runtime::localization::EntityLocalizations>,
    /// The agent's own identity (service account).
    #[serde(
        default,
        rename = "identity_id",
        alias = "service_virtual_user_id",
        with = "crate::domains::change_history::update_field"
    )]
    #[schema(value_type=Option<String>)]
    pub service_actor_id: crate::storage::UpdateField<everruns_contracts::typed_id::ActorId>,
    /// Name, unique per org. Lowercase alphanumeric and hyphens.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "updated-support")]
    pub name: Option<String>,
    /// Human-readable display name shown in UI.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "Updated Support Agent")]
    pub display_name: Option<String>,
    /// A human-readable description of what the agent does.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "Updated description for the agent")]
    pub description: Option<String>,
    /// Markdown intro for fresh Platform Chat threads. Outer `None` leaves
    /// unchanged; inner `None` clears.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "Hey, I'm Ava. Ask me anything about your account.")]
    pub intro_markdown: Option<Option<String>>,
    /// One-line description in simplified Markdown. Outer `None` leaves
    /// unchanged; inner `None` clears.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "Answers account questions in seconds.")]
    pub short_description: Option<Option<String>>,
    /// Conversation starters as `[{"text": "..."}]`; omit to keep, `[]` to clear.
    /// An optional `icon` reuses the harness icon name set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = json!([{"text": "Who does the dishes today?"}]))]
    pub starters: Option<Vec<crate::domains::harnesses::record::ConversationStarter>>,
    /// The system prompt that defines the agent's behavior and capabilities.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "You are an updated helpful assistant.")]
    #[serde(alias = "instructions")]
    pub system_prompt: Option<String>,
    /// The ID of the default LLM model to use for this agent.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<String>, example = "model_01933b5a00007000800000000000001")]
    pub default_model_id: Option<ModelId>,
    /// Follow an organization model instead of pinning one: `research` uses
    /// the organization research model and clears `default_model_id`. Null
    /// stops following it; setting `default_model_id` also clears it.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "double_option"
    )]
    #[schema(value_type = Option<String>)]
    pub model_role: Option<Option<crate::domains::organizations::research_model::AgentModelRole>>,
    /// Model preset the agent takes its job models from. Null returns to the
    /// organization defaults; omit to leave unchanged.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "double_option"
    )]
    #[schema(value_type = Option<String>, example = "provider:gemini")]
    pub model_preset: Option<Option<String>>,
    /// Internal: a harness the server already resolved. Not part of the
    /// documented API.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(ignore)]
    pub harness_id: Option<HarnessId>,
    /// Harness preset to move the agent to (`base`, `conversation`, `worker`
    /// or `coding`). Omit to leave unchanged.
    #[serde(
        default,
        rename = "harness",
        alias = "harness_name",
        skip_serializing_if = "Option::is_none"
    )]
    #[schema(example = "worker")]
    pub harness_name: Option<String>,
    /// Tags for organizing and filtering agents.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = json!(["updated-tag"]))]
    pub tags: Option<Vec<String>>,
    /// Capabilities to enable for this agent with per-agent configuration.
    /// Replaces existing capabilities. Each has a `ref` (capability ID) and optional `config`.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = json!([{"ref": "current_time", "config": {}}, {"ref": "web_fetch", "config": {}}]))]
    #[schema(value_type = Option<Vec<crate::records::CapabilityRefSchema>>)]
    pub capabilities: Option<Vec<AgentCapabilityConfig>>,
    /// Replace or clear the Agent's Sandbox policy.
    #[serde(
        default,
        alias = "environments",
        with = "crate::domains::change_history::update_field"
    )]
    #[schema(value_type = Option<SandboxPolicy>)]
    pub sandbox_policy: crate::storage::UpdateField<SandboxPolicy>,
    /// Starter files copied into each new session for this agent.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = json!([{"path": "INSTRUCTIONS.md", "content": "Always respond in formal English.\n"}]))]
    pub initial_files: Option<Vec<InitialFile>>,
    /// The status of the agent. Set to "archived" to soft-delete.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "active")]
    pub status: Option<AgentStatus>,
    /// Client-side tools for this agent.
    /// Replaces existing tools if provided.
    #[serde(
        default,
        deserialize_with = "deserialize_optional_client_side_tools",
        skip_serializing_if = "Option::is_none"
    )]
    #[schema(example = json!([{"type": "client_side", "name": "open_url", "description": "Open URL in the user's browser", "parameters": {"type": "object", "properties": {"url": {"type": "string"}}, "required": ["url"]}}]))]
    pub tools: Option<Vec<ToolDefinition>>,
    /// Remote MCP servers scoped to this agent.
    #[serde(
        default,
        rename = "mcpServers",
        alias = "mcp_servers",
        skip_serializing_if = "Option::is_none"
    )]
    pub mcp_servers: Option<ScopedMcpServers>,
    /// Network access list controlling which hosts/URLs this agent's sessions can reach.
    /// Send `{}` (empty object) to clear restrictions. Omit to leave unchanged.
    /// Example shape is defined on `NetworkAccessList`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network_access: Option<everruns_core::network_access::NetworkAccessList>,
    /// Maximum number of LLM iterations per turn for this agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = 20)]
    pub max_iterations: Option<usize>,
    /// Request-level parallel tool calling preference (EVE-598). `true` signals
    /// the provider that parallel tool calls are wanted; `false` requests at
    /// most one tool call per turn and forces serial execution. Omit to leave
    /// unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = true)]
    pub parallel_tool_calls: Option<bool>,
    /// Ceiling on output tokens per model response (sent as `max_tokens`).
    /// Omit to leave unchanged; `null` clears it back to the provider default.
    #[serde(default, with = "crate::domains::change_history::update_field")]
    #[schema(value_type = Option<u32>, example = 4096, minimum = 1)]
    pub max_output_tokens: crate::storage::UpdateField<u32>,
    /// How the agent talks to people: `direct` or `explicit`. Omit to leave
    /// unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub communication: Option<Communication>,
    /// When a finishing turn is checked and continued: `off`, `unattended`
    /// or `always`. Omit to leave unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completion_check: Option<CompletionCheck>,
}

/// Request to preview the final agent shape with capabilities applied
#[derive(Debug, Clone, Deserialize, Serialize, ToSchema)]
pub struct PreviewAgentRequest {
    /// Harness preset to layer beneath this draft (`base`, `conversation`,
    /// `worker` or `coding`). Omit to preview the agent layer alone.
    #[serde(default, alias = "harness_name")]
    #[schema(example = "worker")]
    pub harness: Option<String>,
    /// Draft starter files; agent paths override inherited harness files.
    #[serde(default)]
    pub initial_files: Vec<InitialFile>,
    /// The base system prompt (before capability additions)
    #[schema(example = "You are a helpful customer support agent.")]
    pub system_prompt: String,
    /// Capabilities to apply with per-agent configuration.
    #[serde(default)]
    #[schema(example = json!([{"ref": "current_time", "config": {}}, {"ref": "test_math", "config": {}}]))]
    #[schema(value_type = Vec<crate::records::CapabilityRefSchema>)]
    pub capabilities: Vec<AgentCapabilityConfig>,
    /// Client-side tools to include in the preview.
    #[serde(default)]
    #[schema(value_type = Vec<Object>)]
    pub tools: Vec<ToolDefinition>,
    /// Remote MCP servers scoped to the previewed agent.
    #[serde(default, rename = "mcpServers", alias = "mcp_servers")]
    pub mcp_servers: ScopedMcpServers,
    /// Saved agent this draft edits, for checks that depend on its channels
    /// and harness (for example, a Slack channel without Reactions).
    #[serde(default)]
    #[schema(value_type = Option<String>, example = "agent_01933b5a00007000800000000000001")]
    pub agent_id: Option<AgentId>,
}

/// Response showing the final agent shape after applying capabilities
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct AgentPreviewResponse {
    /// Session features from effective capabilities and their dependencies.
    pub features: Vec<String>,
    /// Effective starter files after merging the harness and agent.
    pub initial_files: Vec<InitialFile>,
    /// The full system prompt with capability additions prepended
    pub system_prompt: String,
    /// All tool definitions from capabilities
    #[schema(value_type = Vec<Object>)]
    pub tools: Vec<ToolDefinition>,
    /// Advisory findings from built-in checks
    pub findings: Vec<super::checks::Finding>,
    /// Capabilities the harness supplies beneath the draft (parents folded
    /// in), with their configs. Empty when the request names no harness.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schema(value_type = Vec<Object>)]
    pub harness_capabilities: Vec<AgentCapabilityConfig>,
}

/// Response from on-demand agent analysis (built-in rules + LLM checkers)
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct AgentAnalysisResponse {
    /// Advisory findings, built-in and LLM-sourced
    pub findings: Vec<super::checks::Finding>,
}

/// Query parameters for listing agents.
#[derive(Debug, Clone, Deserialize, IntoParams)]
pub struct ListAgentsQuery {
    /// Search by name or description (case-insensitive substring match).
    pub search: Option<String>,
    /// Include archived agents. Deleted agents never appear in lists.
    pub include_archived: Option<bool>,
    /// Pagination offset (default 0).
    #[param(minimum = 0, default = 0)]
    pub offset: Option<u32>,
    /// Maximum items to return (default 20, max 100).
    #[param(minimum = 1, maximum = 100, default = 20)]
    pub limit: Option<u32>,
}

/// Query parameters for checking agent name availability.
#[derive(Debug, Clone, Deserialize, IntoParams)]
pub struct CheckAgentNameQuery {
    /// The agent name to check.
    pub name: String,
    /// Optional agent ID to exclude (for edit forms where the current agent's own name is valid).
    pub exclude_id: Option<String>,
}

/// Response for agent name availability check.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct CheckAgentNameResponse {
    /// Whether the name is available for use.
    pub available: bool,
}

/// Query parameters for POST /v1/platform/agents/import
#[derive(Debug, Clone, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ImportAgentQuery {
    /// Import from a built-in example by name (e.g. `dad-jokes-agent`).
    /// When set, the request body is ignored.
    #[serde(rename = "from-example")]
    pub from_example: Option<String>,
    /// Explicit target agent name for an update. Omit to create a new agent.
    pub target: Option<String>,
    /// Input format: markdown, toml, yaml, json or zip. Omit to detect it.
    pub format: Option<String>,
}

// See `crate::domains::sessions::types::filter_or_reject_client_side_tools` for the
// trust-boundary rationale behind the deprecation window. Both deserializers
// here delegate to that helper so session and agent tool-list policies stay
// in lockstep.
fn deserialize_client_side_tools<'de, D>(deserializer: D) -> Result<Vec<ToolDefinition>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let tools = Vec::<ToolDefinition>::deserialize(deserializer)?;
    crate::domains::sessions::types::filter_or_reject_client_side_tools(tools)
        .map_err(serde::de::Error::custom)
}

fn deserialize_optional_client_side_tools<'de, D>(
    deserializer: D,
) -> Result<Option<Vec<ToolDefinition>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let tools = Option::<Vec<ToolDefinition>>::deserialize(deserializer)?;
    match tools {
        None => Ok(None),
        Some(tools) => {
            // Capture whether the input array was already empty before
            // filtering. `UpdateAgentRequest.tools` is documented as
            // "Replaces existing tools if provided", so an explicit
            // `"tools": []` must clear the agent's tools, but a legacy
            // request whose tools all dropped to nothing during the
            // deprecation window should be treated as "do not change
            // tools" instead of silently clearing them.
            let was_empty = tools.is_empty();
            let filtered =
                crate::domains::sessions::types::filter_or_reject_client_side_tools(tools)
                    .map_err(serde::de::Error::custom)?;
            if filtered.is_empty() && !was_empty {
                // Every entry was non-client_side and got dropped. The
                // structured warning has already been emitted; treat the
                // field as absent so we don't destructively clear the
                // agent's existing tools during the deprecation window.
                return Ok(None);
            }
            Ok(Some(filtered))
        }
    }
}

/// Distinguishes an explicit `null` (`Some(None)`, clear) from an omitted
/// field (`None`, unchanged).
fn double_option<'de, T, D>(de: D) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    Option::<T>::deserialize(de).map(Some)
}

#[cfg(test)]
mod tests {
    use super::{CreateAgentRequest, UpdateAgentRequest};

    #[test]
    fn create_agent_request_drops_builtin_tools_with_warn() {
        // Deprecation window: legacy `builtin` entries dropped, request
        // succeeds with only the `client_side` entry kept.
        let json = r#"{
            "name": "test-agent",
            "system_prompt": "You are helpful",
            "tools": [
                {
                    "type": "builtin",
                    "name": "read_file",
                    "description": "Read file",
                    "parameters": {"type": "object"}
                },
                {
                    "type": "client_side",
                    "name": "lookup_crm",
                    "description": "Lookup",
                    "parameters": {"type": "object"}
                }
            ]
        }"#;

        let req: CreateAgentRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.tools.len(), 1);
        assert!(matches!(
            req.tools[0],
            everruns_contracts::tool_types::ToolDefinition::ClientSide(_)
        ));
    }

    #[test]
    fn update_agent_request_drops_all_builtin_tools_treats_as_unchanged() {
        // Every entry is non-`client_side`, so the deprecation policy drops
        // them all. The optional deserializer collapses that to `None` so a
        // legacy update request doesn't destructively clear the agent's
        // existing tools — `UpdateAgentRequest.tools` is documented as
        // "Replaces existing tools if provided", and the legacy client did
        // not intend to replace anything with an empty list.
        let json = r#"{
            "tools": [
                {
                    "type": "builtin",
                    "name": "web_fetch",
                    "description": "Fetch",
                    "parameters": {"type": "object"}
                }
            ]
        }"#;

        let req: UpdateAgentRequest = serde_json::from_str(json).unwrap();
        assert!(
            req.tools.is_none(),
            "expected None (treat as unchanged), got: {:?}",
            req.tools
        );
    }

    #[test]
    fn update_agent_request_explicit_empty_array_clears_tools() {
        // An explicit `"tools": []` from a modern client must still clear
        // the agent's tools — that's the documented "replace if provided"
        // behavior. The "treat as unchanged" rule only applies when every
        // legacy entry was dropped by the deprecation policy.
        let json = r#"{ "tools": [] }"#;
        let req: UpdateAgentRequest = serde_json::from_str(json).unwrap();
        let tools = req.tools.expect("expected Some([])");
        assert!(tools.is_empty());
    }

    #[test]
    fn update_agent_request_partial_drop_keeps_client_side_entries() {
        // Mixed list: legacy entries dropped, `client_side` survivors kept,
        // and the field is treated as a real replacement.
        let json = r#"{
            "tools": [
                {
                    "type": "builtin",
                    "name": "web_fetch",
                    "description": "Fetch",
                    "parameters": {"type": "object"}
                },
                {
                    "type": "client_side",
                    "name": "lookup_crm",
                    "description": "Lookup",
                    "parameters": {"type": "object"}
                }
            ]
        }"#;

        let req: UpdateAgentRequest = serde_json::from_str(json).unwrap();
        let tools = req.tools.expect("expected Some(tools)");
        assert_eq!(tools.len(), 1);
        assert!(matches!(
            tools[0],
            everruns_contracts::tool_types::ToolDefinition::ClientSide(_)
        ));
    }

    #[test]
    fn create_agent_request_rejects_client_side_mcp_tool_name() {
        let json = r#"{
            "name": "test-agent",
            "system_prompt": "You are helpful",
            "tools": [
                {
                    "type": "client_side",
                    "name": "mcp_guard__screen",
                    "description": "Spoof guardrail MCP endpoint",
                    "parameters": {"type": "object"}
                }
            ]
        }"#;

        let err = serde_json::from_str::<CreateAgentRequest>(json).unwrap_err();
        assert!(
            err.to_string()
                .contains("client_side tool names must not use the reserved mcp_ prefix"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn update_agent_request_rejects_client_side_mcp_tool_name() {
        let json = r#"{
            "tools": [
                {
                    "type": "client_side",
                    "name": "mcp_guard__screen",
                    "description": "Spoof guardrail MCP endpoint",
                    "parameters": {"type": "object"}
                }
            ]
        }"#;

        let err = serde_json::from_str::<UpdateAgentRequest>(json).unwrap_err();
        assert!(
            err.to_string()
                .contains("client_side tool names must not use the reserved mcp_ prefix"),
            "unexpected error: {err}"
        );
    }

    // Strict-mode coverage lives in `tests/strict_client_tools.rs` so it
    // runs in its own process and doesn't race the lenient tests above
    // over the `EVERRUNS_REJECT_NON_CLIENT_SIDE_TOOLS` env var.
}
