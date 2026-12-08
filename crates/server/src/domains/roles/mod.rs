// Roles domain: role sets, roles, assignments and rules for virtual users.
//
// Spec: knowledge/runtime-resources/roles.md. Roles never touch org
// membership: they say what a person may ask an agent to do, not what they
// may do in the console.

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

pub const ROLE_MANAGE: Policy = Policy {
    id: "role.manage",
    rules: &[Rule::UserHasPermission(Permission::OrgVirtualUsersManage)],
};

#[cfg(test)]
mod tests;
