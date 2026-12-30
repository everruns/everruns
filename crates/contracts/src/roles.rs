//! Roles for actors, as the runtime sees them.
//!
//! See the [roles capability](https://everruns.com/docs/capabilities/roles/).
//!
//! Decisions:
//!
//! - **A turn acts for one person.** Its authority is the roles of the person
//!   whose message started it, or of the agent's own service identity when
//!   nobody did (a schedule). Other speakers in the thread grant nothing.
//! - **The control plane answers, the runtime asks.** A turn's authority and
//!   every role change go through one [`RolesRequest`] over the credential
//!   lookup the turn already has, so v1 workers and data plane v2 cells ask
//!   the same way and the answer is computed where the records live.
//! - **Roles are read live.** A turn asks when it needs to know, so an
//!   assignment or a removal counts from the next check, mid-turn included.
//! - **Held calls name their roles in `risk`** (`role:Maintainer|Owner`), the
//!   way credential captures name their ticket, so the approval answer path
//!   can check who answers without a new field on the parked request.

use crate::permissions::PermissionScope;
use serde::{Deserialize, Serialize};

/// The capability that gives an agent roles.
pub const ROLES_CAPABILITY_ID: &str = "roles";

/// The permission of giving someone a role from a chat.
pub const ROLES_ASSIGN_PERMISSION: &str = "roles.assign";

/// `risk` prefix of a call held for someone holding a role.
pub const ROLE_HOLD_RISK_PREFIX: &str = "role:";

/// Longest role or role set name.
pub const MAX_ROLE_NAME_LEN: usize = 64;

/// The `risk` of a call held until someone with one of `roles` approves it.
pub fn role_hold_risk(roles: &[String]) -> String {
    format!("{ROLE_HOLD_RISK_PREFIX}{}", roles.join("|"))
}

/// The roles a held call's `risk` names; `None` when it was not held for a role.
pub fn roles_from_risk(risk: &str) -> Option<Vec<String>> {
    risk.strip_prefix(ROLE_HOLD_RISK_PREFIX).map(|rest| {
        rest.split('|')
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_string)
            .collect()
    })
}

/// Something holders of a role may allow when an agent asks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct RoleApproval {
    /// A permission, a group of permissions, or a pattern ending in `.*`.
    #[cfg_attr(feature = "openapi", schema(example = "github.*"))]
    pub permission: String,
    /// The longest they may allow it for.
    #[serde(default = "once")]
    pub up_to: PermissionScope,
}

fn once() -> PermissionScope {
    PermissionScope::Once
}

impl RoleApproval {
    /// Whether it names `permission`, or one of the `groups` it belongs to.
    pub fn names<'a>(&self, permission: &str, groups: impl IntoIterator<Item = &'a str>) -> bool {
        crate::permissions::pattern_matches(&self.permission, permission)
            || groups.into_iter().any(|group| group == self.permission)
    }
}

/// Whether `held` (role names, any case) contains one of `wanted`.
pub fn holds_any(held: &[String], wanted: &[String]) -> bool {
    wanted
        .iter()
        .any(|want| held.iter().any(|have| have.eq_ignore_ascii_case(want)))
}

/// What the person a turn acts for may do, under the agent's role set.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct TurnAuthority {
    /// The agent's role set; `None` when the agent uses none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role_set: Option<String>,
    /// Who the turn acts for, as a label (`Ann (slack)`, `Housekeeping (agent)`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor: Option<String>,
    /// Roles they hold in the set.
    #[serde(default)]
    pub roles: Vec<String>,
    /// Whether they may start turns.
    #[serde(default = "default_true")]
    pub can_steer: bool,
    /// Roles they may assign or remove.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub can_assign: Vec<String>,
}

fn default_true() -> bool {
    true
}

impl TurnAuthority {
    /// Whether the actor holds one of `roles`.
    pub fn holds_any(&self, roles: &[String]) -> bool {
        holds_any(&self.roles, roles)
    }
}

/// One holder of a role, as the `roles` tools list them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct RoleHolder {
    /// The holder's actor id (`identity_...`).
    pub user: String,
    /// Display name.
    pub name: String,
    /// `assigned`, or the rule that gives it (`rule:slack/T123`).
    pub source: String,
}

/// A role of the agent's set and who holds it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct RoleSummary {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub can_steer: bool,
    #[serde(default)]
    pub can_assign: Vec<String>,
    /// What holders may allow when the agent asks.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub can_approve: Vec<RoleApproval>,
    #[serde(default)]
    pub holders: Vec<RoleHolder>,
    /// Rules that give the role to everyone with a binding (`slack/T123`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rules: Vec<String>,
}

/// What a turn asks the control plane about roles.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum RolesRequest {
    /// The turn's own authority.
    Authority,
    /// The agent's role set: its roles and their holders.
    List,
    /// The authority of the person who answered a held call (a user id the
    /// host verified and recorded on the answer), answered as `Authority`.
    Approver { user_id: String },
    /// Give `role` to `user`, as the turn's person.
    Assign {
        role: String,
        /// `identity_...`, or `<provider>:<subject>` (`slack:U07ABC`).
        user: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    /// Take `role` from `user`, as the turn's person.
    Remove {
        role: String,
        user: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
}

/// A [`RolesRequest`] under the role set the agent's `roles` capability names.
///
/// The set comes from the agent's configuration, which only the agent's
/// managers change; the person is always the turn's own, never named here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RolesQuery {
    pub role_set: String,
    pub request: RolesRequest,
}

/// The control plane's answer to a [`RolesRequest`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RolesResponse {
    Authority(TurnAuthority),
    List {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        role_set: Option<String>,
        everyone_steers: bool,
        roles: Vec<RoleSummary>,
    },
    /// An assign or remove went through; `changed` is false when there was
    /// nothing to do (already held, or not held).
    Changed {
        role: String,
        user: String,
        changed: bool,
    },
    /// The request was refused; `reason` is said to the person.
    Refused {
        reason: String,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn held_roles_round_trip_through_risk() {
        let risk = role_hold_risk(&["Maintainer".into(), "Owner".into()]);
        assert_eq!(risk, "role:Maintainer|Owner");
        assert_eq!(
            roles_from_risk(&risk),
            Some(vec!["Maintainer".to_string(), "Owner".to_string()])
        );
        assert_eq!(roles_from_risk("destructive"), None);
    }

    #[test]
    fn role_names_compare_without_case() {
        assert!(holds_any(&["maintainer".into()], &["Maintainer".into()]));
        assert!(!holds_any(&["Contributor".into()], &["Maintainer".into()]));
        assert!(!holds_any(&[], &["Maintainer".into()]));
    }

    #[test]
    fn requests_and_answers_have_a_stable_wire_shape() {
        let request: RolesRequest =
            serde_json::from_str(r#"{"op":"assign","role":"Contributor","user":"slack:U1"}"#)
                .unwrap();
        assert_eq!(
            request,
            RolesRequest::Assign {
                role: "Contributor".into(),
                user: "slack:U1".into(),
                reason: None
            }
        );
        let answer =
            serde_json::to_value(RolesResponse::Authority(TurnAuthority::default())).unwrap();
        assert_eq!(answer["kind"], "authority");
        // An authority from before `can_steer` existed still lets a turn run.
        let old: TurnAuthority = serde_json::from_str(r#"{"roles":[]}"#).unwrap();
        assert!(old.can_steer);
    }
}
