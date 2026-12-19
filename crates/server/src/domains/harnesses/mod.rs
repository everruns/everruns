// Harness domain — commands, queries, types.
//
// See knowledge/foundations/domains.md for the pattern.

use everruns_core::{Permission, Policy, Rule};

pub mod commands;
pub mod queries;
pub mod record;
pub mod types;

#[cfg(test)]
mod test_fixtures;

pub use commands::*;
#[cfg(test)]
pub use test_fixtures::CreateHarness;

/// Policy: View harnesses (read-only).
pub const HARNESS_VIEW: Policy = Policy {
    id: "harness.view",
    rules: &[Rule::UserHasPermission(Permission::OrgHarnessesView)],
};

/// Policy: manage runtime setup that sits beside harnesses (sandbox templates).
pub const HARNESS_MANAGE: Policy = Policy {
    id: "harness.manage",
    rules: &[Rule::UserHasPermission(Permission::OrgHarnessesManage)],
};
