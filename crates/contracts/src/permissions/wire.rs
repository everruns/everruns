//! Requests, grants, and what the runtime asks its control plane.

use super::{PermissionAccount, PermissionDetail, PermissionScope, PermissionTarget};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// One thing a person may choose to allow on a request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PermissionOption {
    /// The permission or group a yes allows.
    #[cfg_attr(feature = "openapi", schema(example = "github.pull_request.merge"))]
    pub permission: String,
    /// What a yes allows, as the button's label says it.
    #[cfg_attr(feature = "openapi", schema(example = "Merge pull requests"))]
    pub title: String,
    /// Every permission a yes covers; the permission itself for one action.
    #[cfg_attr(feature = "openapi", schema(example = json!(["github.pull_request.merge"])))]
    pub includes: Vec<String>,
    /// Limits a yes to this target; absent means any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<PermissionTarget>,
    /// How long it may be allowed for, shortest first.
    #[cfg_attr(feature = "openapi", schema(example = json!(["once", "chat"])))]
    pub scopes: Vec<PermissionScope>,
}

/// Who may answer a request.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PermissionApprovers {
    /// People holding one of these roles.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(example = json!(["Maintainer"])))]
    pub roles: Vec<String>,
    /// Exactly these people, by user id: the person whose account is used.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(example = json!(["01933b5a-0000-7000-8000-000000000001"])))]
    pub people: Vec<String>,
}

/// What a person is asked. Written by the platform, except `reason`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PermissionRequest {
    /// The permission the agent needs.
    #[cfg_attr(feature = "openapi", schema(example = "github.pull_request.merge"))]
    pub permission: String,
    /// What it wants to do.
    #[cfg_attr(feature = "openapi", schema(example = "Merge pull requests"))]
    pub title: String,
    /// What it wants to do it to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<PermissionTarget>,
    /// Whose account the agent uses for it.
    #[serde(default)]
    pub acts_as: PermissionAccount,
    /// The person the agent is working for, as a label.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(example = "Ann"))]
    pub requested_for: Option<String>,
    /// Facts from the capability.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub details: Vec<PermissionDetail>,
    /// Why, in the agent's own words. Plain text, never trusted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(
        feature = "openapi",
        schema(example = "The checks passed and you asked me to land it.")
    )]
    pub reason: Option<String>,
    /// What may be allowed. The first is the single action and the default.
    pub options: Vec<PermissionOption>,
    /// Who may allow it; empty means anyone who may use the agent.
    #[serde(default)]
    pub approvers: PermissionApprovers,
    /// What happens after a yes that the person should expect, such as
    /// `sign_in`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(example = "sign_in"))]
    pub then: Option<String>,
    /// True when the agent asked ahead of time and no call is held.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "openapi", schema(example = false))]
    pub ahead: bool,
}

impl PermissionRequest {
    /// The option and scope an answer picks. Without a choice it is the single
    /// action for the shortest time; anything the request did not offer is
    /// refused rather than narrowed, so nobody allows something else than
    /// they read.
    pub fn choose(
        &self,
        permission: Option<&str>,
        scope: Option<PermissionScope>,
    ) -> Result<(&PermissionOption, PermissionScope), String> {
        let option = match permission {
            None => self.options.first(),
            Some(name) => self.options.iter().find(|option| option.permission == name),
        }
        .ok_or("the request does not offer that permission")?;
        let scope = match scope {
            None => option.scopes.first().copied(),
            Some(scope) => option.scopes.iter().copied().find(|s| *s == scope),
        }
        .ok_or("the request does not offer that duration")?;
        Ok((option, scope))
    }
}

/// Something a person allowed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PermissionGrant {
    /// `grant_...`, or the storage key of a grant kept by the session itself.
    pub id: String,
    /// The permission or group that was allowed.
    pub permission: String,
    pub title: String,
    /// The permissions it covers, fixed when it was given.
    pub includes: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<PermissionTarget>,
    pub scope: PermissionScope,
    /// The user who allowed it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approved_by: Option<String>,
    /// Who it covers; absent when it covers the agent itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub granted_for: Option<String>,
    pub created_at: DateTime<Utc>,
}

impl PermissionGrant {
    /// Whether it covers `permission` on `target`.
    pub fn covers(&self, permission: &str, target: Option<&PermissionTarget>) -> bool {
        self.includes.iter().any(|name| name == permission)
            && (self.target.is_none() || self.target.as_ref() == target)
    }
}

/// A question about one permission, asked by the runtime of whoever keeps
/// grants and knows people: the control plane, or an embedding app.
///
/// The agent, its settings, the session and the person come from the
/// session's own records there, never from this question.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PermissionsQuery {
    pub permission: String,
    /// Groups it belongs to, by name, so a rule that names a group applies.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<String>,
    /// The tool being called.
    pub tool: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<PermissionTarget>,
    #[serde(default)]
    pub acts_as: PermissionAccount,
    pub request: PermissionsRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum PermissionsRequest {
    /// Is it already allowed, and if not, who may allow it?
    Check,
    /// A person said yes: may they, and record it.
    Authorize(Box<AuthorizePermission>),
}

/// A yes to verify and record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthorizePermission {
    /// The user who answered, as the host verified them. Absent when the
    /// surface does not know, which only a host without people accepts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approver: Option<String>,
    pub option: PermissionOption,
    pub scope: PermissionScope,
    /// Fingerprint of the exact call a `once` answer is for.
    pub fingerprint: String,
    /// Id of the answered request; one request records one grant.
    pub request_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PermissionsAnswer {
    /// Answer to `check`.
    Standing {
        /// The person may already do this by who they are, so nobody is asked.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        allowed: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        grant: Option<PermissionGrant>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        requested_for: Option<String>,
        #[serde(default)]
        approvers: PermissionApprovers,
        /// Longest anyone may allow it for here.
        longest: PermissionScope,
    },
    /// The yes counts.
    Granted { grant: PermissionGrant },
    /// The yes does not count; `reason` is said to the person.
    Refused { reason: String },
}
