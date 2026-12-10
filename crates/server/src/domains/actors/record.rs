// Actor domain types
//
// Design Decision:
// - Actor is a first-class virtual principal, separate from Agent behavior.
// - It carries durable presentation + preference defaults and can be bound to Apps
//   and Sessions without implying every interactive turn acts as the identity.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use everruns_contracts::typed_id::ActorId;
use everruns_core::principal::PrincipalSummary;

use utoipa::ToSchema;

/// Actor lifecycle status.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum ActorStatus {
    /// Available for runtime execution.
    Active,
    /// Retained but unavailable for execution.
    Archived,
    /// Soft-deleted runtime account.
    Deleted,
}

impl std::fmt::Display for ActorStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ActorStatus::Active => write!(f, "active"),
            ActorStatus::Archived => write!(f, "archived"),
            ActorStatus::Deleted => write!(f, "deleted"),
        }
    }
}

impl From<&str> for ActorStatus {
    fn from(value: &str) -> Self {
        match value {
            "archived" => Self::Archived,
            "deleted" => Self::Deleted,
            _ => Self::Active,
        }
    }
}

/// Actor is a durable virtual principal.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ActorUsage {
    /// A person using agents within an organization.
    EndUser,
    #[default]
    /// An agent service account for unattended execution.
    Service,
}

impl std::fmt::Display for ActorUsage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::EndUser => "end_user",
            Self::Service => "service",
        })
    }
}

impl TryFrom<&str> for ActorUsage {
    type Error = &'static str;
    fn try_from(value: &str) -> Result<Self, Self::Error> {
        match value {
            "end_user" => Ok(Self::EndUser),
            "service" => Ok(Self::Service),
            _ => Err("Invalid actor usage"),
        }
    }
}

/// Organization-scoped runtime account with its own profile and connections.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct Actor {
    /// External identifier (identity_<32-hex>). Shown as `id` in API.
    #[serde(rename = "id")]
    #[schema(value_type = String, example = "identity_01933b5a000070008000000000000001")]
    pub id: ActorId,
    /// Organization that owns the runtime account.
    #[schema(example = "org_example")]
    pub organization_id: String,
    /// Immutable runtime account purpose.
    pub usage: ActorUsage,
    /// Display name used when the identity acts autonomously.
    pub name: String,
    /// Optional description shown in management UI.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Principal row representing this identity as a durable owner/executor.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub principal: Option<PrincipalSummary>,
    /// Effective human owner summary derived from the principal lineage.
    /// Only people have one: agent, application and organization identities
    /// hang off the organization principal.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effective_owner: Option<PrincipalSummary>,
    /// The person who created this identity by hand, when one did.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created_by: Option<PrincipalSummary>,
    /// Optional avatar URL for UI surfaces.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub avatar_url: Option<String>,
    /// Default locale for unattended runs.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub locale: Option<String>,
    /// Default timezone for unattended runs.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timezone: Option<String>,
    /// Lifecycle status.
    pub status: ActorStatus,
    /// Creation timestamp.
    pub created_at: DateTime<Utc>,
    /// Last update timestamp.
    pub updated_at: DateTime<Utc>,
    /// Archive timestamp.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub archived_at: Option<DateTime<Utc>>,
    /// Delete timestamp.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deleted_at: Option<DateTime<Utc>>,
}
