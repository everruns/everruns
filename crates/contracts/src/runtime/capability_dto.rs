// Capability DTO types
//
// These types are API/DTO types for capabilities with ToSchema support.
// Runtime types (CapabilityId, CapabilityStatus) are in capability_types.rs.

use serde::{Deserialize, Serialize};

#[cfg(feature = "openapi")]
use utoipa::ToSchema;

use crate::CapabilityId;
use crate::runtime::capabilities::RiskLevel;
use crate::runtime::capability_types::CapabilityStatus;
use crate::runtime::tool_types::ToolDefinition;

/// Public capability information (without internal details)
/// This is what gets returned from the API
/// Named CapabilityInfo to distinguish from the Capability trait
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(ToSchema))]
pub struct CapabilityInfo {
    /// Unique capability identifier
    #[cfg_attr(feature = "openapi", schema(value_type = String, example = "session_file_system"))]
    pub id: CapabilityId,
    /// Display name
    #[cfg_attr(feature = "openapi", schema(example = "Session File System"))]
    pub name: String,
    /// Description of what this capability provides
    #[cfg_attr(
        feature = "openapi",
        schema(
            example = "Read, write, edit, list, grep, delete, and stat files in the session workspace."
        )
    )]
    pub description: String,
    /// Current status
    #[cfg_attr(feature = "openapi", schema(value_type = String, example = "active"))]
    pub status: CapabilityStatus,
    /// Icon name (for UI rendering)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(example = "Folder"))]
    pub icon: Option<String>,
    /// Category for grouping in UI
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(example = "filesystem"))]
    pub category: Option<String>,
    /// System prompt addition contributed by this capability
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(
        feature = "openapi",
        schema(
            example = "You can read and write files in /workspace via the session_file_system tools."
        )
    )]
    pub system_prompt: Option<String>,
    /// Tool definitions provided by this capability
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    #[cfg_attr(
        feature = "openapi",
        schema(
            value_type = Vec<Object>,
            example = json!([
                {"name": "read_file", "description": "Read a file from the session workspace."},
                {"name": "write_file", "description": "Write or overwrite a file in the session workspace."}
            ])
        )
    )]
    pub tool_definitions: Vec<ToolDefinition>,
    /// Whether this is an MCP server capability (for UI badge)
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "openapi", schema(example = false))]
    pub is_mcp: bool,
    /// Whether this is an Agent Skill capability (for UI badge)
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "openapi", schema(example = false))]
    pub is_skill: bool,
    /// Whether this capability is a guardrail (constrains agent behavior
    /// rather than granting abilities). Used for UI grouping and filtering.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "openapi", schema(example = false))]
    pub is_guardrail: bool,
    /// IDs of capabilities that this capability depends on.
    /// When this capability is selected, its dependencies are automatically included.
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    #[cfg_attr(feature = "openapi", schema(example = json!(["approval"])))]
    pub dependencies: Vec<String>,
    /// UI feature strings this capability contributes to.
    /// Multiple capabilities can contribute the same feature.
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    #[cfg_attr(feature = "openapi", schema(example = json!(["file_browser"])))]
    pub features: Vec<String>,
    /// JSON Schema for capability-specific per-agent config.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(
        feature = "openapi",
        schema(
            value_type = Object,
            example = json!({
                "type": "object",
                "properties": {"max_file_bytes": {"type": "integer", "default": 1048576}}
            })
        )
    )]
    pub config_schema: Option<serde_json::Value>,
    /// react-jsonschema-form uiSchema hints for rendering config_schema.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(
        feature = "openapi",
        schema(
            value_type = Object,
            example = json!({"max_file_bytes": {"ui:widget": "updown"}})
        )
    )]
    pub config_ui_schema: Option<serde_json::Value>,
    /// TM-AGENT-005: Risk level. High-risk capabilities require admin approval.
    #[serde(skip_serializing_if = "is_low_risk", default = "default_risk_level")]
    #[cfg_attr(feature = "openapi", schema(example = "low"))]
    pub risk_level: RiskLevel,
    /// Number of active agents referencing this capability in the org.
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    #[cfg_attr(feature = "openapi", schema(example = 42u64))]
    pub agent_count: u64,
    /// Number of active harnesses referencing this capability in the org.
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    #[cfg_attr(feature = "openapi", schema(example = 7u64))]
    pub harness_count: u64,
    /// Slug under the [capability documentation](https://everruns.com/docs/capabilities/) when public docs exist.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(example = "session_file_system"))]
    pub docs_slug: Option<String>,
    /// Rollout flag that gates this capability, when one is required.
    /// Present whether or not the flag is on, so a management screen can name
    /// an attached capability and avoid offering it for new selection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(example = "skills"))]
    pub feature_flag: Option<String>,
    /// Localized display strings keyed by lowercase language tag (e.g. "uk").
    /// The "en" entry carries only `config_description`, since the base
    /// name/description/config_schema strings are already English.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    #[cfg_attr(
        feature = "openapi",
        schema(
            example = json!({
                "uk": {"name": "Пам'ять", "description": "Монтує спільні файли пам'яті в сесії."}
            })
        )
    )]
    pub localizations: std::collections::BTreeMap<String, CapabilityLocalizationInfo>,
    /// `system` for loop behaviour every harness supplies (compaction, tool
    /// search, repair): kept out of capability pickers and edited in an
    /// agent's Advanced, Runtime section. Absent for capabilities people add.
    #[serde(default, skip_serializing_if = "CapabilityTier::is_agent")]
    #[cfg_attr(feature = "openapi", schema(example = "system"))]
    pub tier: CapabilityTier,
    /// System capability the loop cannot run without: shown, never switched off.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "openapi", schema(example = false))]
    pub locked: bool,
    /// System capability the model profile turns on or off; read-only per agent.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "openapi", schema(example = false))]
    pub follows_model: bool,
}

/// Who chooses a capability.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum CapabilityTier {
    /// Added on an agent by a person, a plugin or a harness preset.
    #[default]
    Agent,
    /// Supplied by every harness; hidden from pickers.
    System,
}

impl CapabilityTier {
    /// The tier of a capability id.
    pub fn of(id: &str) -> Self {
        if crate::capability::is_system_capability(id) {
            Self::System
        } else {
            Self::Agent
        }
    }

    fn is_agent(&self) -> bool {
        *self == Self::Agent
    }
}

/// Localized display strings for one locale of a capability.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(ToSchema))]
pub struct CapabilityLocalizationInfo {
    /// Localized display name; absent means fall back to `name`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Localized description; absent means fall back to `description`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// One-line summary of what this capability's config controls.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_description: Option<String>,
    /// Overlay merged into `config_schema` before rendering: mirrors the
    /// schema property tree with `title`/`description`/`enum_labels` leaves.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(value_type = Object))]
    pub config_overlay: Option<serde_json::Value>,
}

fn is_low_risk(r: &RiskLevel) -> bool {
    *r == RiskLevel::Low
}
fn default_risk_level() -> RiskLevel {
    RiskLevel::Low
}
fn is_zero_u64(v: &u64) -> bool {
    *v == 0
}

/// Mapping from built-in capability ID to its docs slug under
/// [capability documentation](https://everruns.com/docs/capabilities/). Returns None for IDs that
/// have no published documentation page.
pub fn builtin_capability_docs_slug(id: &str) -> Option<&'static str> {
    match id {
        "agent_instructions" => Some("agent-instructions"),
        "skills" => Some("agent-skills"),
        "browserless" => Some("browserless"),
        "browser_use" => Some("browser-use"),
        "computer_use" => Some("computer-use"),
        "sandbox_desktop" => Some("computer-use"),
        "budgeting" => Some("budgeting"),
        "current_time" => Some("current-time"),
        "daytona" => Some("daytona"),
        "sandbox_fleet" => Some("sandbox-fleet"),
        "github" => Some("github"),
        "github_scout" => Some("github-scout"),
        "repositories" => Some("repositories"),
        "session_file_system" => Some("file-system"),
        "infinity_context" => Some("infinity-context"),
        "image_generation" => Some("image-generation"),
        "video_generation" => Some("video-generation"),
        "native_async_tools" => Some("native-async-tools"),
        "openai_tool_search" => Some("tool-search"),
        "tool_search" => Some("tool-search"),
        "auto_tool_search" => Some("tool-search"),
        "platform_management" => Some("platform-management"),
        "prompt_canary_guardrail" => Some("prompt-canary-guardrail"),
        "self_budget" => Some("self-budget"),
        "session_schedule" => Some("session-schedules"),
        "session_storage" => Some("session-storage"),
        "session" => Some("session"),
        "automatic_session_titles" => Some("automatic-session-titles"),
        "session_sql_database" => Some("sql-database"),
        "slack" => Some("slack"),
        "spawn_agents" => Some("spawn-agents"),
        "threads" => Some("threads"),
        "coordinator" => Some("coordinator"),
        "sibling_communication" => Some("sibling-communication"),
        "stateless_todo_list" => Some("task-management"),
        "bashkit_shell" => Some("bashkit-shell"),
        "shell_code_mode" => Some("shell-code-mode"),
        "web_fetch" => Some("web-fetch"),
        "web_search" => Some("web-search"),
        "ask_user" => Some("ask-user"),
        "citation_retrieval" => Some("citation-retrieval"),
        "citation_web" => Some("citation-web"),
        "citation_verification" => Some("citation-verification"),
        "claude_tool_search" => Some("tool-search"),
        "claude_message_threads" => Some("claude-message-threads"),
        "guardrails" => Some("guardrails"),
        "roles" => Some("roles"),
        "permissions" => Some("permissions"),
        "host_shell" => Some("host-shell"),
        "message_metadata" => Some("message-metadata"),
        "openai_server_tools" => Some("openai-server-tools"),
        "openrouter_server_tools" => Some("openrouter-server-tools"),
        "parallel_tool_calls" => Some("parallel-tool-calls"),
        "output_truncation" => Some("output-truncation"),
        "platform" => Some("platform"),
        "dry_run" => Some("dry-run"),
        "tool_approval" => Some("tool-approval"),
        "tool_call_repair" => Some("tool-call-repair"),
        "usage_limit_auto_continue" => Some("usage-limit-auto-continue"),
        "user_hooks" => Some("user-hooks"),
        "user_mcp" => Some("user-mcp-servers"),
        "self_setup" => Some("self-setup"),
        "personal_browser" => Some("personal-browser"),
        "plugins" => Some("plugins"),
        "poppy_client" => Some("poppy-personal-agent"),
        "agent_memory" => Some("memory"),
        "knowledge" => Some("knowledge"),
        "knowledge_base" => Some("knowledge-base"),
        "lsp" | "ast_grep" | "ast_edit" | "repo_map" => Some("code-navigation"),
        "knowledge_index" => Some("knowledge-index"),
        "data_knowledge" => Some("data-knowledge"),
        "soft_approval" => Some("soft-approval"),
        "a2a_agent_delegation" => Some("a2a-agent-delegation"),
        "loop_detection" => Some("loop-detection"),
        "prompt_caching" => Some("prompt-caching"),
        "completion_requirements" => Some("completion-requirements"),
        "gemini_stateless" => Some("gemini-stateless"),
        // Kept complete by scripts/check_docs_catalogs.py: every capability
        // the docs index links to a page must map to that page here.
        _ => None,
    }
}

impl CapabilityInfo {
    /// Case-insensitive search across name, description, category, and ID.
    pub fn matches_search(&self, query: &str) -> bool {
        let q = query.to_lowercase();
        self.name.to_lowercase().contains(&q)
            || self.description.to_lowercase().contains(&q)
            || self.id.as_str().to_lowercase().contains(&q)
            || self
                .category
                .as_deref()
                .is_some_and(|cat| cat.to_lowercase().contains(&q))
    }

    /// Create a CapabilityInfo DTO from a core Capability trait object
    pub fn from_core(cap: &dyn crate::runtime::capabilities::Capability) -> Self {
        // Check if this is an MCP or skill capability by checking the ID prefix
        let id_str = cap.id();
        let is_mcp = id_str.starts_with("mcp:");
        let is_skill =
            id_str.starts_with("skill:") || id_str == "skills" || cap.category() == Some("Skills");

        Self {
            id: CapabilityId::new(id_str),
            name: cap.name().to_string(),
            description: cap.description().to_string(),
            status: cap.status(),
            icon: cap.icon().map(|s| s.to_string()),
            category: cap.category().map(|s| s.to_string()),
            system_prompt: cap.system_prompt_preview(),
            tool_definitions: cap.tool_definitions(),
            is_mcp,
            is_skill,
            is_guardrail: cap.is_guardrail(),
            dependencies: cap.dependencies().iter().map(|s| s.to_string()).collect(),
            features: cap.features().iter().map(|s| s.to_string()).collect(),
            config_schema: cap.config_schema(),
            config_ui_schema: cap.config_ui_schema(),
            risk_level: cap.risk_level(),
            agent_count: 0,
            harness_count: 0,
            docs_slug: builtin_capability_docs_slug(id_str).map(|s| s.to_string()),
            feature_flag: None,
            localizations: cap
                .localizations()
                .into_iter()
                .map(|entry| {
                    (
                        entry.locale.to_lowercase(),
                        CapabilityLocalizationInfo {
                            name: entry.name.map(str::to_string),
                            description: entry.description.map(str::to_string),
                            config_description: entry.config_description.map(str::to_string),
                            config_overlay: entry.config_overlay,
                        },
                    )
                })
                .collect(),
            tier: CapabilityTier::of(id_str),
            locked: crate::capability::is_locked_capability(id_str),
            follows_model: crate::capability::MODEL_SYSTEM_CAPABILITIES.contains(&id_str),
        }
    }
}

/// Agent capability assignment with ordering
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(ToSchema))]
pub struct AgentCapability {
    /// The capability ID
    #[cfg_attr(feature = "openapi", schema(value_type = String))]
    pub capability_id: CapabilityId,
    /// Position in the chain (lower = earlier)
    pub position: i32,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn capability_info() -> CapabilityInfo {
        CapabilityInfo {
            id: CapabilityId::new("web_fetch"),
            name: "Web Fetch".into(),
            description: "Fetch content from URLs".into(),
            status: CapabilityStatus::Available,
            icon: None,
            category: None,
            system_prompt: None,
            tool_definitions: vec![],
            is_mcp: false,
            is_skill: false,
            is_guardrail: false,
            dependencies: vec![],
            features: vec![],
            config_schema: None,
            config_ui_schema: None,
            risk_level: RiskLevel::Low,
            agent_count: 0,
            harness_count: 0,
            docs_slug: None,
            feature_flag: None,
            localizations: Default::default(),
            tier: Default::default(),
            locked: false,
            follows_model: false,
        }
    }

    #[test]
    fn capability_info_omits_optional_defaults() {
        let expected = json!({"id": "web_fetch", "name": "Web Fetch", "description": "Fetch content from URLs", "status": "available"});
        assert_eq!(serde_json::to_value(capability_info()).unwrap(), expected);
        let parsed: CapabilityInfo = serde_json::from_value(expected).unwrap();
        assert_eq!(parsed.risk_level, RiskLevel::Low);
        assert!(!parsed.is_mcp && !parsed.is_skill && !parsed.is_guardrail);
        assert!(parsed.dependencies.is_empty() && parsed.features.is_empty());
    }

    #[test]
    fn capability_info_serializes_nondefault_metadata() {
        let mut cap = capability_info();
        cap.icon = Some("search".into());
        cap.category = Some("AI".into());
        cap.system_prompt = Some("Research carefully.".into());
        cap.is_mcp = true;
        cap.is_skill = true;
        cap.is_guardrail = true;
        cap.dependencies = vec!["session_file_system".into()];
        cap.features = vec!["secrets".into(), "key_value".into()];
        cap.agent_count = 3;
        cap.harness_count = 2;
        for (risk, wire) in [(RiskLevel::Medium, "medium"), (RiskLevel::High, "high")] {
            cap.risk_level = risk;
            let expected = json!({
                "id": "web_fetch", "name": "Web Fetch", "description": "Fetch content from URLs", "status": "available",
                "icon": "search", "category": "AI", "system_prompt": "Research carefully.",
                "is_mcp": true, "is_skill": true, "is_guardrail": true,
                "dependencies": ["session_file_system"], "features": ["secrets", "key_value"],
                "risk_level": wire, "agent_count": 3, "harness_count": 2,
            });
            assert_eq!(serde_json::to_value(&cap).unwrap(), expected);
        }
    }

    #[test]
    fn test_matches_search() {
        let mut cap = capability_info();
        cap.id = CapabilityId::new("unique_identifier");
        cap.name = "Display Label".into();
        cap.description = "Fetch content from URLs".into();
        cap.category = Some("Network".into());
        for query in ["dIsPlAy", "URLS", "UNIQUE_IDENTIFIER", "nEtWoRk"] {
            assert!(cap.matches_search(query), "{query}");
        }
        assert!(!cap.matches_search("zzz_nonexistent"));
        cap.category = None;
        assert!(!cap.matches_search("network"));
    }
}
