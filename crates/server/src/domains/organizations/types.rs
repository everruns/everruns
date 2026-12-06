// Organizations domain types.
//
// Decision: request/response DTOs are defined here, not in the HTTP layer, so
// the domain never imports `api`. The `api` module re-exports them, keeping
// OpenAPI schema names and JSON shapes unchanged.

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

pub const DEFAULT_MONTHLY_SESSION_LIMIT: i32 = 10_000;
pub const MAX_MONTHLY_SESSION_LIMIT: i32 = 100_000;
pub const DEFAULT_MONTHLY_AGENT_LIMIT: i32 = 500;
pub const MAX_MONTHLY_AGENT_LIMIT: i32 = 100_000;

pub type ListOrganizationsResponse = crate::common_dto::ListResponse<OrganizationResponse>;

/// Response for organization operations
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct OrganizationResponse {
    /// Opt-in system-managed compaction monitoring. Disabled by default.
    pub quality_monitoring: crate::domains::observers::system::QualityMonitoringPolicy,
    /// External identifier (org_<32-hex-chars>)
    #[schema(example = "org_00000000000000000000000000000001")]
    pub id: String,
    /// Display name
    #[schema(example = "Acme Corporation")]
    pub name: String,
    /// Default LLM model for the organization.
    #[schema(value_type = Option<String>, example = "model_01933b5a00007000800000000000001")]
    pub default_model_id: Option<everruns_contracts::typed_id::ModelId>,
    /// Default for the built-in Everruns Chat. None inherits the agents/sessions default.
    #[schema(value_type = Option<String>, example = "model_01933b5a00007000800000000000001")]
    pub chat_model_id: Option<everruns_contracts::typed_id::ModelId>,
    /// Optional small chat model, independent of the main chat and decision defaults.
    #[schema(value_type = Option<String>, example = "model_01933b5a00007000800000000000001")]
    pub small_model_id: Option<everruns_contracts::typed_id::ModelId>,
    /// Research model: the org's strongest model for hard reasoning and long
    /// research. None means Automatic.
    #[schema(value_type = Option<String>, example = "model_01933b5a00007000800000000000001")]
    pub research_model_id: Option<everruns_contracts::typed_id::ModelId>,
    /// The model the research model resolves to now: the selection, else the
    /// Automatic pick (Anthropic's recommended research model, then OpenAI's,
    /// then another provider's), else the default model.
    #[schema(value_type = Option<String>, example = "model_01933b5a00007000800000000000001")]
    pub effective_research_model_id: Option<everruns_contracts::typed_id::ModelId>,
    /// Default for coding work: coding-harness agents and `coding` helpers.
    /// None falls back to the default model.
    #[schema(value_type = Option<String>, example = "model_01933b5a00007000800000000000001")]
    pub coding_model_id: Option<everruns_contracts::typed_id::ModelId>,
    /// Low-precedence request defaults for the default model job.
    pub default_model_request_defaults: everruns_contracts::ModelRequestDefaults,
    /// Low-precedence request defaults for the small model job.
    pub small_model_request_defaults: everruns_contracts::ModelRequestDefaults,
    /// Low-precedence request defaults for the coding model job.
    pub coding_model_request_defaults: everruns_contracts::ModelRequestDefaults,
    /// Low-precedence request defaults for the research model job.
    pub research_model_request_defaults: everruns_contracts::ModelRequestDefaults,
    /// Default harness to preselect in the UI.
    #[schema(value_type = Option<String>, example = "harness_01933b5a00007000800000000000001")]
    pub default_harness_id: Option<everruns_contracts::typed_id::HarnessId>,
    /// Base harness used when session creation omits harness_id.
    #[schema(value_type = Option<String>, example = "harness_01933b5a00007000800000000000001")]
    pub base_harness_id: Option<everruns_contracts::typed_id::HarnessId>,
    /// Org-level default provider per service (EVE-569), keyed by service kind.
    /// Empty when no org defaults are configured.
    #[schema(value_type = std::collections::HashMap<String, String>)]
    pub default_provider_per_service: std::collections::HashMap<
        everruns_contracts::driver_registry::ServiceKind,
        everruns_contracts::typed_id::ProviderId,
    >,
    /// Who answers deployment-owned decision checks: `deployment` (default)
    /// or `organization` (the org's default decision model).
    pub system_decisions: crate::storage::SystemDecisions,
    /// How many agents one AgentID owner may sign in; null means the platform
    /// default.
    #[schema(example = 5)]
    pub agentid_agents_per_owner: Option<i32>,
    /// Web search defaults: the provider agents on "Organization default"
    /// use, the Automatic order, whether model provider search is allowed,
    /// the fallback, results per search and blocked domains. Built-in
    /// defaults (Automatic) when the organization never set any.
    pub web_search_defaults: everruns_contracts::runtime::web_search::WebSearchDefaults,
    /// Limits on unattended background work (Settings → Limits): schedule
    /// lifetime and run cap for agent-created schedules, the default and
    /// largest schedule budget, and the daily unattended spend cap. Code
    /// defaults when the organization never set any.
    pub background_limits: everruns_contracts::runtime::session_schedule::BackgroundLimits,
    /// Maximum sessions this organization can create per UTC calendar month.
    #[schema(minimum = 1, maximum = 100000, example = 10000)]
    pub monthly_session_limit: i32,
    /// Maximum agents this organization can create per UTC calendar month.
    /// Built-in agents do not count; archiving or deleting never refunds.
    #[schema(minimum = 1, maximum = 100000, example = 500)]
    pub monthly_agent_limit: i32,
    /// What Everruns does on its own when a finding opens (Settings →
    /// Limits): pause a repeating schedule automatically, and whether the
    /// Inspector suggests changes to agents. Code defaults when the
    /// organization never set any.
    pub self_healing: crate::domains::health_issues::self_healing::SelfHealingPolicy,
    /// Tool approval policy (Settings → Approvals): which approval modes
    /// people and agents may use, rules for every agent, and the trust notes
    /// the auto reviewer reads. Empty when the organization set no limits.
    pub tool_approval_policy: everruns_contracts::tool_approval_policy::OrgToolApprovalPolicy,
    /// When the organization was created
    #[schema(example = "2026-11-01T12:00:00Z")]
    pub created_at: chrono::DateTime<chrono::Utc>,
    /// When the organization was last updated
    #[schema(example = "2026-11-01T12:00:00Z")]
    pub updated_at: chrono::DateTime<chrono::Utc>,
    /// When the org's creator finished or skipped the setup wizard. `null` means
    /// onboarding is still incomplete, which the UI uses to resume the user at
    /// `/orgs/{id}/setup`. Seeded/default and externally-synced orgs are complete.
    #[schema(example = "2026-11-01T12:05:00Z")]
    pub onboarding_completed_at: Option<chrono::DateTime<chrono::Utc>>,
}

/// Response body for the `resolve_org` operation.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct ResolveOrgResponse {
    /// Public ID of the organization that owns the resource.
    #[schema(example = "org_00000000000000000000000000000001")]
    pub org_id: String,
    /// Organization name (for UX messaging).
    #[schema(example = "Acme Corporation")]
    pub org_name: String,
}

/// Request to update an organization
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct UpdateOrganizationRequest {
    /// Replaces the monitoring policy. Enabling paid checks requires a model
    /// and a positive daily budget; zero permits mechanical checks only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quality_monitoring: Option<crate::domains::observers::system::QualityMonitoringPolicy>,
    /// The display name of the organization.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "Acme Corporation")]
    pub name: Option<String>,
    /// Maximum sessions this organization can create per UTC calendar month.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(minimum = 1, maximum = 100000)]
    pub monthly_session_limit: Option<i32>,
    /// Maximum agents this organization can create per UTC calendar month.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(minimum = 1, maximum = 100000)]
    pub monthly_agent_limit: Option<i32>,
    /// Default LLM model for this organization. Must be enabled; pass null to use the platform
    /// default.
    #[serde(default, deserialize_with = "double_option")]
    #[schema(value_type = Option<String>, example = "model_01933b5a00007000800000000000001")]
    pub default_model_id: Option<Option<everruns_contracts::typed_id::ModelId>>,
    /// Independent model for the built-in Everruns Chat. Omit to preserve; null inherits
    /// the agents/sessions default. Must be an available shared chat model with tools.
    #[serde(default, deserialize_with = "double_option")]
    #[schema(value_type = Option<String>)]
    pub chat_model_id: Option<Option<everruns_contracts::typed_id::ModelId>>,
    /// Shared small chat model for lightweight work. Omit to preserve the selection;
    /// pass null to clear it. Does not change the main chat or decision default.
    #[serde(default, deserialize_with = "double_option")]
    #[schema(value_type = Option<String>)]
    pub small_model_id: Option<Option<everruns_contracts::typed_id::ModelId>>,
    /// Research model for agents set to "Organization research model". Omit to
    /// preserve; null returns to Automatic. Must be an enabled shared chat model.
    #[serde(default, deserialize_with = "double_option")]
    #[schema(value_type = Option<String>)]
    pub research_model_id: Option<Option<everruns_contracts::typed_id::ModelId>>,
    /// Default model for coding work (coding-harness agents and `coding` helpers).
    /// Omit to preserve; null falls back to the default model.
    #[serde(default, deserialize_with = "double_option")]
    #[schema(value_type = Option<String>)]
    pub coding_model_id: Option<Option<everruns_contracts::typed_id::ModelId>>,
    /// Request defaults for the default model job. Omit to preserve; null clears.
    #[serde(default, deserialize_with = "double_option")]
    pub default_model_request_defaults: Option<Option<everruns_contracts::ModelRequestDefaults>>,
    /// Request defaults for the small model job. Omit to preserve; null clears.
    #[serde(default, deserialize_with = "double_option")]
    pub small_model_request_defaults: Option<Option<everruns_contracts::ModelRequestDefaults>>,
    /// Request defaults for the coding model job. Omit to preserve; null clears.
    #[serde(default, deserialize_with = "double_option")]
    pub coding_model_request_defaults: Option<Option<everruns_contracts::ModelRequestDefaults>>,
    /// Request defaults for the research model job. Omit to preserve; null clears.
    #[serde(default, deserialize_with = "double_option")]
    pub research_model_request_defaults: Option<Option<everruns_contracts::ModelRequestDefaults>>,
    /// Default harness to preselect in the UI for new sessions.
    /// Mutually exclusive with `default_harness_name`.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<String>, example = "harness_01933b5a000070008000000000000602")]
    #[serde(default, deserialize_with = "double_option")]
    pub default_harness_id: Option<Option<everruns_contracts::typed_id::HarnessId>>,
    /// Alternative to `default_harness_id` — looked up by stable name within the org.
    /// Mutually exclusive with `default_harness_id`.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "conversation")]
    pub default_harness_name: Option<String>,
    /// Base harness to use when a session is started without an explicit harness_id.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<String>, example = "harness_01933b5a000070008000000000000601")]
    #[serde(default, deserialize_with = "double_option")]
    pub base_harness_id: Option<Option<everruns_contracts::typed_id::HarnessId>>,
    /// Org-level default provider per service (EVE-569). Maps a service kind
    /// (`chat`, `embeddings`, `realtime`, `images`, `rerank`) to the provider id
    /// used as that service's default, consulted after an explicit binding and
    /// before the single-active-provider fallback. When present it **replaces**
    /// the whole map; each referenced provider must exist in the org.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<std::collections::HashMap<String, String>>)]
    pub default_provider_per_service: Option<
        std::collections::HashMap<
            everruns_contracts::driver_registry::ServiceKind,
            everruns_contracts::typed_id::ProviderId,
        >,
    >,
    /// Who answers deployment-owned decision checks (guardrail `jev` checks
    /// and the Slack relevance check). `organization` uses the org's default
    /// decision model (`PUT /v1/platform/models/decision-default`) on its own provider
    /// account; when that model is missing or failing, guardrail checks fail
    /// open and Slack stays silent, never falling back to the deployment.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub system_decisions: Option<crate::storage::SystemDecisions>,
    /// How many agents one AgentID owner may sign in to this organization's
    /// Public Chat channels. Pass null to use the platform default (5).
    #[serde(default, deserialize_with = "double_option")]
    #[schema(value_type = Option<i32>, example = 5, minimum = 0)]
    pub agentid_agents_per_owner: Option<Option<i32>>,
    /// Web search defaults; replaces the stored defaults as a whole. Omitted
    /// fields take their built-in default. `provider` cannot be
    /// `org_default`, `account_id` and `automatic_order` entries must name
    /// this organization's search accounts, free search is always last in
    /// the Automatic order, and `results_per_search` is 1 to 20.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub web_search_defaults: Option<everruns_contracts::runtime::web_search::WebSearchDefaults>,
    /// Limits on unattended background work; replaces the stored limits as a
    /// whole. Omitted fields take the code default. Lifetime is 1 to 7 days,
    /// runs 1 to 96, budgets positive with the default not above the largest,
    /// and `org_unattended_daily_usd` positive or null for no daily cap.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background_limits: Option<everruns_contracts::runtime::session_schedule::BackgroundLimits>,
    /// Self-healing policy; replaces the stored policy as a whole. Omitted
    /// fields take the code default. `agent_fixes` cannot be `auto`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub self_healing: Option<crate::domains::health_issues::self_healing::SelfHealingPolicy>,
    /// Tool approval policy; replaces the stored policy as a whole. Modes are
    /// `off`, `auto`, `normal` and `protective` (empty allows all), at most 50
    /// rules and 20 trust notes of up to 1000 bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_approval_policy:
        Option<everruns_contracts::tool_approval_policy::OrgToolApprovalPolicy>,
}

fn double_option<'de, T, D>(de: D) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    Option::<T>::deserialize(de).map(Some)
}
