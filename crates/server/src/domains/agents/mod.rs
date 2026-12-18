// Agent domain — commands, queries, types.
//
// See knowledge/foundations/domains.md for the pattern.

use everruns_core::{Permission, Policy, Rule};

pub mod analysis;
pub mod avatar;
pub mod avatar_commands;
pub mod avatar_presets;
pub mod avatar_slack;
mod branding_slack;
pub mod check_rules;
pub mod checks;
mod command_validation;
pub mod commands;
pub mod cost_plan;
pub mod credentials;
pub mod draft;
pub mod draft_resources;
pub mod examples;
pub mod failures;
pub mod github;
pub mod health_check;
pub mod helper_connections;
mod lifecycle;
mod managed;
pub mod max_output_tokens;
pub mod mcp_attachments;
pub(crate) mod package_requirements;
pub(crate) mod package_scripts;
pub mod package_setup;
pub(crate) mod package_triggers;
pub mod packages;
pub mod preview;
pub mod queries;
pub mod record;
pub(crate) mod sandbox_policy;
pub mod source;
pub mod types;
pub(crate) mod view_publication;
pub mod views;

pub use avatar_commands::{GenerateAgentAvatar, ListAvatarPresets, SetAgentAvatar};
pub use commands::*;
pub use draft::DraftAgent;
pub use examples::{AdoptAgentExample, ListAgentExamples};
pub use health_check::{AgentHealthCheckService, HealthCheckRunContext};
pub(crate) use managed::check_high_risk_dependencies;
pub use packages::{DiffAgentPackage, ExportAgent, ImportAgent, ValidateAgentPackage};
pub use preview::*;

/// Reduce utility-provider failures to the shared actionable error taxonomy.
/// Raw provider text is for server logs only: it can contain request context or
/// credential-adjacent details and must never reach agent-check API responses.
pub(crate) fn safe_agent_check_error(
    error: &str,
) -> everruns_contracts::user_facing_error::UserFacingError {
    everruns_contracts::user_facing_error::classify_runtime_error_message(
        error,
        &everruns_contracts::user_facing_error::UserFacingErrorContext::default(),
    )
}

/// Policy: View agents (read-only).
pub const AGENT_VIEW: Policy = Policy {
    id: "agent.view",
    rules: &[Rule::UserHasPermission(Permission::OrgAgentsManage)],
};

/// Policy: Manage agents (create, update, copy, delete).
pub const AGENT_MANAGE: Policy = Policy {
    id: "agent.manage",
    rules: &[Rule::UserHasPermission(Permission::OrgAgentsManage)],
};

/// Policy: Run agent health checks.
///
/// Health checks create real sessions and messages in the background, so require
/// the same session-execution boundary as eval runs.
pub const AGENT_HEALTH_CHECK_RUN: Policy = Policy {
    id: "agent.health_check.run",
    rules: &[
        Rule::UserHasPermission(Permission::OrgAgentsManage),
        Rule::UserHasPermission(Permission::OrgSessionsManage),
    ],
};

pub const AGENT_DANGEROUS: Policy = Policy {
    id: "agent.dangerous",
    rules: &[
        Rule::UserHasPermission(Permission::OrgAgentsManage),
        Rule::UserHasPermission(Permission::OrgAgentsDangerous),
    ],
};
