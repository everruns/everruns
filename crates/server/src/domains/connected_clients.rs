// Connected AI clients: the external MCP clients (Claude, ChatGPT, Cursor, ...)
// a person approved to act as them on `/mcp`, and revoking them.
//
// Spec: knowledge/integrations/mcp-connected-clients.md (phases 1 and 3,
// "Organization control").
//
// Decision: user-scoped, not a domain command. A grant spans every
// organization the person belongs to, and like personal access tokens it is a
// credential: it must not be listable or revocable from the MCP surface it
// governs (commands are exposed over MCP `execute`), so the REST routes call
// this module directly and only for the signed-in person's own grants.

use chrono::{DateTime, Utc};
use serde::Serialize;
use std::collections::BTreeSet;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::domains::organizations::record::OrgMembership;
use crate::storage::{
    OAUTH_GRANT_ACCESS_READ_AND_RUN, OAUTH_GRANT_ACCESS_READ_ONLY, OAuthGrantWithClientRow,
    StorageBackend,
};

/// What a connected client may do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ConnectedClientAccess {
    /// Read-only tools and commands.
    ReadOnly,
    /// Everything the person can do, including running agents.
    ReadAndRun,
}

impl ConnectedClientAccess {
    fn stored(self) -> &'static str {
        match self {
            Self::ReadOnly => OAUTH_GRANT_ACCESS_READ_ONLY,
            Self::ReadAndRun => OAUTH_GRANT_ACCESS_READ_AND_RUN,
        }
    }

    pub(crate) fn from_stored(access: &str) -> Self {
        if access == OAUTH_GRANT_ACCESS_READ_ONLY {
            Self::ReadOnly
        } else {
            Self::ReadAndRun
        }
    }
}

/// One of the person's organizations, as it applies to a connected client.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct ConnectedClientOrganization {
    /// Organization public id.
    #[schema(example = "org_0123456789abcdef0123456789abcdef")]
    pub id: String,
    /// Organization name.
    pub name: String,
    /// Whether the person lets the client act here (always true when the
    /// client may use all of the person's organizations).
    pub selected: bool,
    /// Why the organization refuses the client, when it does.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refused_because: Option<String>,
}

/// An external MCP client the person approved.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct ConnectedClient {
    /// Grant id. Pass it to the revoke endpoint.
    pub id: Uuid,
    /// Name the client registered with. Self-declared: show it with the
    /// redirect hosts, which tell a real client apart from a lookalike.
    pub client_name: String,
    /// Hosts the client's registered redirect URIs point at.
    pub redirect_hosts: Vec<String>,
    /// Host of the client's metadata document, for clients identified by a
    /// Client ID Metadata Document (an HTTPS URL as `client_id`). Unlike the
    /// name, this is verified: the document is served from that host.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "claude.ai")]
    pub metadata_document_host: Option<String>,
    /// The client's logo as a `data:` image URL, fetched once from the URL
    /// the client declared, so the page never loads a third-party image.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "data:image/png;base64,iVBORw0KGgo=")]
    pub logo: Option<String>,
    /// The client's home page (HTTPS).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "https://claude.ai/")]
    pub client_uri: Option<String>,
    /// What the client may do.
    pub access: ConnectedClientAccess,
    /// True when the client may act in every organization the person belongs to.
    pub all_organizations: bool,
    /// Every organization the person belongs to, with whether the client
    /// may act there and why an organization refuses it.
    pub organizations: Vec<ConnectedClientOrganization>,
    /// When the person approved the client.
    pub created_at: DateTime<Utc>,
    /// Last request the client made on `/mcp`. Updated at most every few
    /// minutes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_used_at: Option<DateTime<Utc>>,
    /// Name of the organization's identity provider when the connection came
    /// from enterprise sign-in (ID-JAG). Such a connection is limited to that
    /// organization and cannot be changed in Manage, only disconnected.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "Acme Okta")]
    pub managed_by: Option<String>,
}

/// List response for connected clients.
#[derive(Debug, Serialize, ToSchema)]
pub struct ConnectedClientsResponse {
    /// Connected clients, most recently used first.
    pub data: Vec<ConnectedClient>,
}

/// Unique hosts of the registered redirect URIs, in registration order of
/// first appearance. Custom schemes (`cursor://anysphere.cursor-retrieval/...`)
/// carry their authority as the host; a URI without one is shown as is.
fn redirect_hosts(redirect_uris: &serde_json::Value) -> Vec<String> {
    let uris: Vec<String> = serde_json::from_value(redirect_uris.clone()).unwrap_or_default();
    let mut seen = BTreeSet::new();
    uris.iter()
        .map(|uri| {
            url::Url::parse(uri)
                .ok()
                .and_then(|url| url.host_str().map(str::to_string))
                .unwrap_or_else(|| uri.clone())
        })
        .filter(|host| seen.insert(host.clone()))
        .collect()
}

impl From<OAuthGrantWithClientRow> for ConnectedClient {
    fn from(row: OAuthGrantWithClientRow) -> Self {
        Self {
            organizations: Vec::new(),
            id: row.id,
            redirect_hosts: redirect_hosts(&row.redirect_uris),
            metadata_document_host: (row.client_source == "metadata_document")
                .then(|| {
                    url::Url::parse(&row.client_id)
                        .ok()
                        .and_then(|url| url.host_str().map(str::to_string))
                })
                .flatten(),
            logo: row
                .logo_data_url
                .filter(|url| url.starts_with("data:image/")),
            client_uri: row.client_uri,
            client_name: row.client_name,
            access: ConnectedClientAccess::from_stored(&row.access),
            all_organizations: row.allowed_org_ids.is_none(),
            created_at: row.created_at,
            last_used_at: row.last_used_at,
            managed_by: row.identity_provider_name,
        }
    }
}

/// The person's connected clients, most recently used first, with the
/// organizations each may act in and the ones that refuse it.
pub async fn list(
    db: &StorageBackend,
    user_id: Uuid,
    memberships: &[OrgMembership],
) -> anyhow::Result<Vec<ConnectedClient>> {
    let rows = db.list_active_oauth_grants_for_user(user_id).await?;
    let org_ids: Vec<i64> = memberships.iter().map(|org| org.org_id).collect();
    let mut clients = Vec::with_capacity(rows.len());
    for row in rows {
        let refusals = db
            .mcp_client_org_refusals(user_id, &row.client_id, &row.client_source, &org_ids)
            .await?;
        let selected = row.allowed_org_ids.clone();
        let mut client = ConnectedClient::from(row);
        client.organizations = memberships
            .iter()
            .map(|org| {
                let refusal = refusals.iter().find(|r| r.org_id == org.org_id);
                ConnectedClientOrganization {
                    id: org.public_id.clone(),
                    name: org.name.clone(),
                    selected: selected
                        .as_ref()
                        .is_none_or(|ids| ids.contains(&org.org_id)),
                    refused_because: refusal.map(|r| {
                        crate::auth::mcp_client_policy::org_refusal_text(&r.reason).to_string()
                    }),
                }
            })
            .collect();
        clients.push(client);
    }
    Ok(clients)
}

/// Manage: new access and organizations for one of the person's clients.
#[derive(Debug, serde::Deserialize, ToSchema)]
pub struct UpdateConnectedClientRequest {
    /// New access level.
    pub access: ConnectedClientAccess,
    /// Organization public ids the client may act in. Omit (or `null`) for
    /// all of the person's organizations.
    #[serde(default)]
    pub organization_ids: Option<Vec<String>>,
}

/// Why a Manage change was refused.
#[derive(Debug)]
pub enum UpdateError {
    NotFound,
    /// A selected organization is not one of the person's, or none selected.
    InvalidOrganizations(&'static str),
    Storage(anyhow::Error),
}

/// Change the access and organizations of one of the person's connected
/// clients. `/mcp` applies it within the grant cache window (about 30
/// seconds), to tokens already issued too. A connection an identity provider
/// manages is not found here: its provider decides its access.
pub async fn update(
    db: &StorageBackend,
    user_id: Uuid,
    memberships: &[OrgMembership],
    grant_id: Uuid,
    request: &UpdateConnectedClientRequest,
) -> Result<String, UpdateError> {
    let allowed = match &request.organization_ids {
        None => None,
        Some(ids) => {
            let mut allowed = Vec::new();
            for id in ids {
                let org = memberships.iter().find(|org| &org.public_id == id).ok_or(
                    UpdateError::InvalidOrganizations(
                        "You are not a member of a selected organization",
                    ),
                )?;
                if !allowed.contains(&org.org_id) {
                    allowed.push(org.org_id);
                }
            }
            if allowed.is_empty() {
                return Err(UpdateError::InvalidOrganizations(
                    "Select at least one organization, or all of them",
                ));
            }
            Some(allowed)
        }
    };
    db.update_oauth_grant_permissions(
        grant_id,
        user_id,
        request.access.stored(),
        allowed.as_deref(),
    )
    .await
    .map_err(UpdateError::Storage)?
    .map(|grant| grant.client_id)
    .ok_or(UpdateError::NotFound)
}

/// Revoke one of the person's connected clients: the grant is marked revoked,
/// its refresh tokens are deleted, and `/mcp` rejects its access tokens.
/// Returns the client id, or `None` when the grant is not the person's or is
/// already revoked.
pub async fn revoke(
    db: &StorageBackend,
    user_id: Uuid,
    grant_id: Uuid,
) -> anyhow::Result<Option<String>> {
    Ok(db
        .revoke_oauth_grant(grant_id, user_id)
        .await?
        .map(|grant| grant.client_id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redirect_hosts_dedupe_and_keep_custom_scheme_authority() {
        let hosts = redirect_hosts(&serde_json::json!([
            "https://claude.ai/api/mcp/auth_callback",
            "https://claude.ai/other",
            "http://127.0.0.1:6274/callback",
            "cursor://anysphere.cursor-retrieval/oauth/user-everruns/callback",
        ]));
        assert_eq!(
            hosts,
            vec!["claude.ai", "127.0.0.1", "anysphere.cursor-retrieval"]
        );
    }

    #[test]
    fn redirect_hosts_tolerate_bad_data() {
        assert!(redirect_hosts(&serde_json::json!({"not": "a list"})).is_empty());
        assert_eq!(
            redirect_hosts(&serde_json::json!(["not a url"])),
            vec!["not a url"]
        );
    }
}
