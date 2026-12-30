// Which of a role set's roles may allow a permission, and for how long.

use everruns_contracts::permissions::{PermissionScope, PermissionsQuery};
use everruns_contracts::roles::{RoleApproval, holds_any};
use everruns_core::builtins::roles::RolesConfig;

/// Whether an agent's permission settings let `permission` run without a
/// person: `allow`, or a reviewer that decides.
pub fn allowed_by_setting(
    configs: &[everruns_contracts::CapabilityRef],
    permission: &str,
    groups: &[&str],
) -> bool {
    use everruns_contracts::permissions::{PERMISSIONS_CAPABILITY_ID, PermissionMode};
    configs
        .iter()
        .find(|config| config.capability_id() == PERMISSIONS_CAPABILITY_ID)
        .and_then(|config| {
            everruns_core::builtins::permissions::PermissionsConfig::from_value(
                config.config_value(),
            )
            .ok()
        })
        .and_then(|config| {
            config
                .permissions
                .lookup(permission, groups.iter().copied())
        })
        .is_some_and(|s| matches!(s.mode, PermissionMode::Allow | PermissionMode::Auto))
}

/// What an agent's role set says about one question.
pub struct RoleRules {
    pub config: RolesConfig,
    /// Every active role of the set with what its holders may approve.
    pub roles: Vec<(String, Vec<RoleApproval>)>,
}

impl RoleRules {
    /// Longest any of the roles `held` may allow the permission for; several
    /// roles count together, so the longest wins.
    ///
    /// Decision: a role that `restrict` already trusts to run a tool may also
    /// allow that call for someone else, once. That is what a held call has
    /// always meant, so role sets from before `can_approve` keep working.
    pub fn longest(
        &self,
        held: &[String],
        query: &PermissionsQuery,
        permission: &str,
    ) -> Option<PermissionScope> {
        let groups = || query.groups.iter().map(String::as_str);
        let approved = self
            .roles
            .iter()
            .filter(|(name, _)| holds_any(held, std::slice::from_ref(name)))
            .flat_map(|(_, approvals)| approvals)
            .filter(|approval| approval.names(permission, groups()))
            .map(|approval| approval.up_to)
            .max();
        let mut names = vec![query.tool.as_str(), permission];
        names.extend(groups());
        let trusted = self
            .config
            .restriction_for(&names)
            .filter(|(roles, _)| holds_any(held, roles))
            .map(|_| PermissionScope::Once);
        approved.max(trusted)
    }

    /// The roles whose holders may answer, and the longest any of them may.
    pub fn approvers(&self, query: &PermissionsQuery) -> Option<(Vec<String>, PermissionScope)> {
        let able: Vec<(String, PermissionScope)> = self
            .roles
            .iter()
            .filter_map(|(name, _)| {
                self.longest(std::slice::from_ref(name), query, &query.permission)
                    .map(|scope| (name.clone(), scope))
            })
            .collect();
        let longest = able.iter().map(|(_, scope)| *scope).max()?;
        Some((able.into_iter().map(|(name, _)| name).collect(), longest))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use everruns_contracts::permissions::{PermissionAccount, PermissionsRequest};
    use serde_json::json;

    fn query(permission: &str, groups: &[&str]) -> PermissionsQuery {
        PermissionsQuery {
            permission: permission.into(),
            groups: groups.iter().map(|g| g.to_string()).collect(),
            tool: "github_merge".into(),
            target: None,
            acts_as: PermissionAccount::Agent,
            request: PermissionsRequest::Check,
        }
    }

    fn rules(restrict: serde_json::Value) -> RoleRules {
        let approval = |permission: &str, up_to| RoleApproval {
            permission: permission.into(),
            up_to,
        };
        RoleRules {
            config: RolesConfig::from_value(&json!({"role_set": "S", "restrict": restrict}))
                .unwrap(),
            roles: vec![
                (
                    "Maintainer".into(),
                    vec![approval("github.*", PermissionScope::Chat)],
                ),
                (
                    "Tools".into(),
                    vec![approval("mcp.manage", PermissionScope::Always)],
                ),
                ("Contributor".into(), vec![]),
            ],
        }
    }

    #[test]
    fn roles_answer_for_what_they_name_and_no_longer_than_they_may() {
        let rules = rules(json!([]));
        assert_eq!(
            rules.approvers(&query("github.pull_request.merge", &[])),
            Some((vec!["Maintainer".into()], PermissionScope::Chat))
        );
        // A group a role names covers its members.
        assert_eq!(
            rules.approvers(&query("mcp.server.add", &["mcp.manage"])),
            Some((vec!["Tools".into()], PermissionScope::Always))
        );
        assert_eq!(rules.approvers(&query("mcp.server.add_custom", &[])), None);
        // Several roles: the longest counts, and holding none counts for nothing.
        let q = query("github.pull_request.merge", &[]);
        let held = ["contributor".to_string(), "maintainer".to_string()];
        assert_eq!(
            rules.longest(&held, &q, &q.permission),
            Some(PermissionScope::Chat)
        );
        assert_eq!(rules.longest(&[], &q, &q.permission), None);
    }

    #[test]
    fn a_role_trusted_with_a_tool_may_allow_one_call_of_it() {
        for named in ["github_merge", "deploy.run"] {
            let rules = rules(json!([{"tools": [named], "roles": ["Contributor"]}]));
            assert_eq!(
                rules.approvers(&query("deploy.run", &[])),
                Some((vec!["Contributor".into()], PermissionScope::Once))
            );
        }
    }
}
