// Roles domain: role sets, roles, assignments and rules for virtual users.
//
// Spec: knowledge/runtime-resources/roles.md. Roles never touch org
// membership: they say what a person may ask an agent to do, not what they
// may do in the console.

use everruns_core::organization::OrgRole;
use everruns_core::{Permission, Policy, Rule};

pub mod commands;
pub mod steer;
pub mod store;
pub mod types;
pub mod worker;

pub use commands::*;

pub const ROLE_VIEW: Policy = Policy {
    id: "role.view",
    rules: &[Rule::UserHasPermission(Permission::OrgVirtualUsersView)],
};

// Members hold OrgVirtualUsersManage, so that permission alone would let any
// member grant themselves a role that releases held calls. Managing role sets
// and assignments through the API takes an org admin; holders assign within
// their `can_assign` through the agent's tools.
pub const ROLE_MANAGE: Policy = Policy {
    id: "role.manage",
    rules: &[
        Rule::UserHasPermission(Permission::OrgVirtualUsersManage),
        Rule::UserHasRole(OrgRole::Admin),
    ],
};

#[cfg(test)]
mod tests;
