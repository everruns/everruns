// Budget domain — commands, queries, types.
//
// See knowledge/foundations/domains.md for the pattern.

use everruns_core::{Permission, Policy, Rule};

#[cfg(test)]
mod agent_subject_tests;
pub mod commands;
pub mod cost_commands;
#[cfg(test)]
mod cost_component_tests;
#[cfg(test)]
mod cost_policy_tests;
pub mod costs;
pub mod queries;
#[cfg(test)]
mod rate_rules_tests;
pub mod record;
#[cfg(test)]
mod refusal_traceability_tests;
#[cfg(test)]
mod retired_levels_tests;
#[cfg(test)]
mod sandbox_cost_tests;
pub mod service;
#[cfg(test)]
mod tests;
pub mod types;

pub use commands::*;
pub use cost_commands::*;
pub use service::*;

/// Policy: Manage budgets. Budgets control spending limits; treated as a
/// settings-level concern so only Owner/Admin can modify.
pub const BUDGET_MANAGE: Policy = Policy {
    id: "budget.manage",
    rules: &[Rule::UserHasPermission(Permission::OrgSettingsManage)],
};

/// Policy: View budgets. Any caller with settings view, which every role
/// receives today.
pub const BUDGET_VIEW: Policy = Policy {
    id: "budget.view",
    rules: &[Rule::UserHasPermission(Permission::OrgSettingsView)],
};
