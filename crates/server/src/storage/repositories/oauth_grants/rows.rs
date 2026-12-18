// Rows the MCP OAuth grants repository reads and writes.

use chrono::{DateTime, Utc};
use sqlx::FromRow;
use uuid::Uuid;

/// One user's approval of one MCP OAuth client (`oauth_grants`).
#[derive(Debug, Clone, FromRow, everruns_server_macros::Columns)]
pub struct OAuthGrantRow {
    pub id: Uuid,
    pub client_id: String,
    pub user_id: Uuid,
    /// `read_and_run` or `read_only`. Only `read_and_run` is written today.
    pub access: String,
    /// `None` means every organization the user belongs to.
    pub allowed_org_ids: Option<Vec<i64>>,
    pub created_at: DateTime<Utc>,
    pub last_used_at: Option<DateTime<Utc>>,
    pub revoked_at: Option<DateTime<Utc>>,
    /// Set for a grant an identity provider gave (ID-JAG): it is limited to
    /// that provider's organization and the person cannot widen it.
    pub identity_provider_id: Option<Uuid>,
}

/// An active grant joined with the client it was given to, for the user's
/// "Connected AI clients" list.
#[derive(Debug, Clone, FromRow)]
pub struct OAuthGrantWithClientRow {
    pub id: Uuid,
    pub client_id: String,
    pub client_name: String,
    pub redirect_uris: serde_json::Value,
    pub client_source: String,
    pub client_uri: Option<String>,
    pub logo_data_url: Option<String>,
    pub access: String,
    pub allowed_org_ids: Option<Vec<i64>>,
    pub created_at: DateTime<Utc>,
    pub last_used_at: Option<DateTime<Utc>>,
    /// The identity provider that manages this grant (ID-JAG), if any.
    pub identity_provider_name: Option<String>,
}

/// One organization rule about a connected AI client
/// (`org_mcp_client_rules`), with the client's display fields when the
/// client is known to this server.
#[derive(Debug, Clone, FromRow)]
pub struct OrgMcpClientRuleRow {
    pub id: Uuid,
    pub client_id: String,
    /// `None`: the rule covers every member.
    pub user_id: Option<Uuid>,
    /// `allow` or `block`.
    pub decision: String,
    pub created_by: Option<Uuid>,
    pub created_at: DateTime<Utc>,
    pub client_name: Option<String>,
    pub client_source: Option<String>,
    pub logo_data_url: Option<String>,
}

/// An active grant that may act in one organization, with its client and
/// the member who approved it, for the organization's AI clients page.
#[derive(Debug, Clone, FromRow)]
pub struct OrgConnectedClientRow {
    pub id: Uuid,
    pub client_id: String,
    pub client_name: String,
    pub redirect_uris: serde_json::Value,
    pub client_source: String,
    pub client_uri: Option<String>,
    pub logo_data_url: Option<String>,
    pub access: String,
    pub created_at: DateTime<Utc>,
    pub last_used_at: Option<DateTime<Utc>>,
    pub user_id: Uuid,
    pub user_name: String,
    pub user_email: String,
    /// The identity provider that manages this grant (ID-JAG), if any.
    pub identity_provider_name: Option<String>,
}

/// Why an organization refuses a client (`mcp_client_org_refusals`).
#[derive(Debug, Clone, FromRow)]
pub struct McpClientOrgRefusalRow {
    pub org_id: i64,
    /// `removed`, `blocked`, `not_verified` or `not_approved`.
    pub reason: String,
}

/// An identity provider an organization trusts for ID-JAG
/// (`org_identity_providers`).
#[derive(Debug, Clone, FromRow, everruns_server_macros::Columns)]
pub struct OrgIdentityProviderRow {
    pub id: Uuid,
    pub org_id: i64,
    pub name: String,
    pub issuer: String,
    pub tenant: Option<String>,
    pub jwks_uri: Option<String>,
    /// `read_only` or `read_and_run`.
    pub max_access: String,
    pub created_by: Option<Uuid>,
    pub created_at: DateTime<Utc>,
}

/// A provider with how many members it has matched, for the admin page.
#[derive(Debug, Clone, FromRow)]
pub struct OrgIdentityProviderListRow {
    pub id: Uuid,
    pub name: String,
    pub issuer: String,
    pub tenant: Option<String>,
    pub jwks_uri: Option<String>,
    pub max_access: String,
    pub created_at: DateTime<Utc>,
    pub created_by_name: Option<String>,
    pub linked_people: i64,
}
