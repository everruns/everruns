// Role set wire types.

use chrono::{DateTime, Utc};
use everruns_contracts::permissions::validate_name;
use everruns_contracts::roles::{MAX_ROLE_NAME_LEN, RoleApproval};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::domains::common::CommandError;

/// Most roles in one set.
pub const MAX_ROLES: usize = 32;
/// Most rules on one role.
pub const MAX_RULES: usize = 16;
/// Most approvals on one role.
pub const MAX_APPROVALS: usize = 64;
/// Longest description.
pub const MAX_DESCRIPTION_LEN: usize = 500;

/// A rule that gives a role to everyone with an active binding of this
/// provider and realm: `slack` + a workspace's team id, `everruns` + the org
/// id for console members, `github` + an owner.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct RoleRule {
    /// Binding provider, e.g. `slack`.
    #[schema(example = "slack")]
    pub provider: String,
    /// Binding realm, e.g. a Slack team id.
    #[schema(example = "T024BE7LD")]
    pub realm: String,
}

/// One role of a set.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct RoleDefinition {
    /// Role name, unique in its set (any case).
    #[schema(example = "Maintainer")]
    pub name: String,
    /// What the role is for, shown to people and to the agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Whether holders may give the agent work (start turns).
    #[serde(default = "default_true")]
    pub can_steer: bool,
    /// Roles of the same set that holders may assign and remove.
    #[serde(default)]
    pub can_assign: Vec<String>,
    /// What holders may allow when the agent asks, and for how long. A yes
    /// covers the person who asked, not their role.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub can_approve: Vec<RoleApproval>,
    /// Rules that give the role without an assignment.
    #[serde(default)]
    pub rules: Vec<RoleRule>,
}

fn default_true() -> bool {
    true
}

/// A named set of roles an agent picks through its `roles` capability.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RoleSet {
    /// Prefixed public identifier (`roleset_...`).
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Whether people holding no role of the set may give the agent work.
    pub everyone_steers: bool,
    pub roles: Vec<RoleDefinition>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archived_at: Option<DateTime<Utc>>,
}

/// The fields of a role set a create or an update writes.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RoleSetInput {
    /// Set name, unique in the org (any case).
    #[schema(example = "Repository")]
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    /// Whether people holding no role of the set may give the agent work.
    #[serde(default = "default_true")]
    pub everyone_steers: bool,
    /// The set's roles. On update, the full list: a role left out is
    /// archived and its assignments stop counting.
    #[serde(default)]
    pub roles: Vec<RoleDefinition>,
}

fn check_name(what: &str, name: &str) -> Result<(), CommandError> {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed.chars().count() > MAX_ROLE_NAME_LEN {
        return Err(CommandError::bad_request(format!(
            "{what} must be 1 to {MAX_ROLE_NAME_LEN} characters"
        )));
    }
    if trimmed.contains('|') || trimmed.chars().any(char::is_control) {
        return Err(CommandError::bad_request(format!(
            "{what} cannot contain `|` or control characters"
        )));
    }
    Ok(())
}

fn check_description(description: Option<&str>) -> Result<(), CommandError> {
    if description.is_some_and(|d| d.chars().count() > MAX_DESCRIPTION_LEN) {
        return Err(CommandError::bad_request(format!(
            "Descriptions are at most {MAX_DESCRIPTION_LEN} characters"
        )));
    }
    Ok(())
}

impl RoleSetInput {
    /// Reject what the database would, with a message a person can act on.
    pub fn validate(&self) -> Result<(), CommandError> {
        check_name("A role set name", &self.name)?;
        check_description(self.description.as_deref())?;
        if self.roles.len() > MAX_ROLES {
            return Err(CommandError::bad_request(format!(
                "A role set has at most {MAX_ROLES} roles"
            )));
        }
        let mut seen: Vec<String> = Vec::new();
        for role in &self.roles {
            check_name("A role name", &role.name)?;
            check_description(role.description.as_deref())?;
            let key = role.name.trim().to_lowercase();
            if seen.contains(&key) {
                return Err(CommandError::bad_request(format!(
                    "Role `{}` is listed twice",
                    role.name.trim()
                )));
            }
            seen.push(key);
            if role.rules.len() > MAX_RULES {
                return Err(CommandError::bad_request(format!(
                    "A role has at most {MAX_RULES} rules"
                )));
            }
            if role.can_approve.len() > MAX_APPROVALS {
                return Err(CommandError::bad_request(format!(
                    "A role approves at most {MAX_APPROVALS} permissions"
                )));
            }
            for approval in &role.can_approve {
                let name = approval.permission.as_str();
                validate_name(name.strip_suffix(".*").unwrap_or(name)).map_err(|error| {
                    CommandError::bad_request(format!(
                        "Role `{}` can approve `{name}`, which {error}",
                        role.name.trim()
                    ))
                })?;
            }
            for rule in &role.rules {
                let provider = rule.provider.trim();
                let realm = rule.realm.trim();
                if provider.is_empty()
                    || provider.len() > 64
                    || realm.is_empty()
                    || realm.len() > 256
                {
                    return Err(CommandError::bad_request(
                        "A rule needs a provider (1 to 64 characters) and a realm (1 to 256)",
                    ));
                }
            }
        }
        for role in &self.roles {
            for assignable in &role.can_assign {
                if !seen.contains(&assignable.trim().to_lowercase()) {
                    return Err(CommandError::bad_request(format!(
                        "Role `{}` can assign `{}`, which is not a role of this set",
                        role.name.trim(),
                        assignable.trim()
                    )));
                }
            }
        }
        Ok(())
    }
}

/// A role an actor or an agent holds.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[schema(as = HeldRole)]
pub struct HeldRoleView {
    /// The role set's id (`roleset_...`).
    pub role_set_id: String,
    pub role_set: String,
    pub role: String,
    /// `assigned`, or the rule that gives it (`rule:slack/T024BE7LD`).
    pub source: String,
}

/// Who holds one role of a set by assignment.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RoleHoldersView {
    /// Role name.
    pub role: String,
    /// Actors and agents the role is assigned to. Holders a rule gives the
    /// role to are not listed: the role's `rules` say who they are.
    pub holders: Vec<RoleHolderView>,
}

/// One assigned holder of a role.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RoleHolderView {
    /// An actor (`identity_...`) or an agent (`agent_...`).
    pub id: String,
    /// Display name.
    pub name: String,
    /// `actor` or `agent`.
    pub kind: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn role(name: &str, can_assign: &[&str]) -> RoleDefinition {
        RoleDefinition {
            name: name.into(),
            description: None,
            can_steer: true,
            can_assign: can_assign.iter().map(|s| s.to_string()).collect(),
            can_approve: Vec::new(),
            rules: Vec::new(),
        }
    }

    fn set(roles: Vec<RoleDefinition>) -> RoleSetInput {
        RoleSetInput {
            name: "Repository".into(),
            description: None,
            everyone_steers: true,
            roles,
        }
    }

    #[test]
    fn a_role_can_assign_only_roles_of_its_own_set() {
        assert!(
            set(vec![
                role("Owner", &["Maintainer"]),
                role("Maintainer", &[])
            ])
            .validate()
            .is_ok()
        );
        assert!(set(vec![role("Owner", &["Admin"])]).validate().is_err());
    }

    #[test]
    fn names_are_unique_in_a_set_and_cannot_hide_a_separator() {
        assert!(
            set(vec![role("Owner", &[]), role("owner", &[])])
                .validate()
                .is_err()
        );
        assert!(set(vec![role("Owner|Admin", &[])]).validate().is_err());
        assert!(set(vec![role("  ", &[])]).validate().is_err());
    }

    #[test]
    fn a_role_approves_named_permissions_once_unless_it_says_longer() {
        let parsed: RoleDefinition = serde_json::from_str(
            r#"{"name":"M","can_approve":[{"permission":"github.*"},{"permission":"mcp.manage","up_to":"always"}]}"#,
        )
        .unwrap();
        use everruns_contracts::permissions::PermissionScope;
        assert_eq!(parsed.can_approve[0].up_to, PermissionScope::Once);
        assert_eq!(parsed.can_approve[1].up_to, PermissionScope::Always);
        assert!(set(vec![parsed.clone()]).validate().is_ok());
        // Everything at once is not something a role may say.
        let mut all = parsed;
        all.can_approve[0].permission = "*".into();
        assert!(set(vec![all]).validate().is_err());
    }

    #[test]
    fn steering_defaults_to_allowed() {
        let parsed: RoleDefinition = serde_json::from_str(r#"{"name":"Reader"}"#).unwrap();
        assert!(parsed.can_steer);
        let parsed: RoleSetInput = serde_json::from_str(r#"{"name":"S"}"#).unwrap();
        assert!(parsed.everyone_steers);
    }
}
