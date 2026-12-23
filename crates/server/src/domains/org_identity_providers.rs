// Organization identity providers for enterprise sign-in of AI clients
// (Identity Assertion JWT Authorization Grants, ID-JAG).
//
// Spec: knowledge/integrations/mcp-connected-clients.md, "Enterprise sign-in
// (ID-JAG)". The token side is auth/mcp_oauth/id_jag.rs.
//
// Decision: admin-only REST, not a domain command, like the organization's AI
// clients page: trusting a provider hands out credentials, so it must not be
// reachable from the MCP surface those credentials use.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::domains::connected_clients::ConnectedClientAccess;
use crate::storage::{
    CreateOrgIdentityProvider, OAUTH_GRANT_ACCESS_READ_AND_RUN, OAUTH_GRANT_ACCESS_READ_ONLY,
    OrgIdentityProviderListRow, StorageBackend,
};

/// An identity provider the organization trusts.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct OrgIdentityProvider {
    /// Identity provider id. Pass it to the remove endpoint.
    pub id: Uuid,
    /// Display name the admin gave the provider.
    #[schema(example = "Acme Okta")]
    pub name: String,
    /// The `iss` of the provider's assertions.
    #[schema(example = "https://acme.okta.com")]
    pub issuer: String,
    /// The `tenant` claim assertions must carry, if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "acme")]
    pub tenant: Option<String>,
    /// Where the provider's keys are; from its OpenID configuration when
    /// absent.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "https://acme.okta.com/oauth2/v1/keys")]
    pub jwks_uri: Option<String>,
    /// The most access a connection from this provider gets.
    pub max_access: ConnectedClientAccess,
    /// Members matched to a provider identity so far.
    #[schema(example = 12)]
    pub linked_people: i64,
    /// When an admin added the provider.
    pub created_at: DateTime<Utc>,
    /// Name of the admin who added it, if known.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "Alice Admin")]
    pub created_by_name: Option<String>,
}

impl From<OrgIdentityProviderListRow> for OrgIdentityProvider {
    fn from(row: OrgIdentityProviderListRow) -> Self {
        Self {
            id: row.id,
            name: row.name,
            issuer: row.issuer,
            tenant: row.tenant,
            jwks_uri: row.jwks_uri,
            max_access: ConnectedClientAccess::from_stored(&row.max_access),
            linked_people: row.linked_people,
            created_at: row.created_at,
            created_by_name: row.created_by_name,
        }
    }
}

/// List response.
#[derive(Debug, Serialize, ToSchema)]
pub struct OrgIdentityProvidersResponse {
    /// The organization's trusted providers, oldest first.
    pub data: Vec<OrgIdentityProvider>,
}

/// Add an identity provider.
#[derive(Debug, Deserialize, ToSchema)]
pub struct CreateOrgIdentityProviderRequest {
    /// Display name shown to admins and members (1 to 100 characters).
    #[schema(example = "Acme Okta")]
    pub name: String,
    /// HTTPS issuer URL, exactly as the provider writes `iss`.
    #[schema(example = "https://acme.okta.com")]
    pub issuer: String,
    /// The `tenant` claim the provider's assertions carry, for providers that issue for many tenants under one issuer.
    #[serde(default)]
    #[schema(example = "acme")]
    pub tenant: Option<String>,
    /// HTTPS URL of the provider's keys. Omit to use its OpenID configuration.
    #[serde(default)]
    #[schema(example = "https://acme.okta.com/oauth2/v1/keys")]
    pub jwks_uri: Option<String>,
    /// Defaults to `read_and_run`.
    #[serde(default)]
    pub max_access: Option<ConnectedClientAccess>,
}

/// Why adding a provider was refused.
#[derive(Debug)]
pub enum CreateError {
    Invalid(&'static str),
    /// Another active provider (in any organization) has this issuer and tenant.
    Taken,
    Storage(anyhow::Error),
}

fn https_url(value: &str) -> bool {
    url::Url::parse(value).is_ok_and(|url| url.scheme() == "https" && url.host_str().is_some())
}

fn trimmed(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|v| !v.is_empty())
}

/// A request's cleaned fields.
#[derive(Debug, PartialEq)]
struct Validated<'a> {
    name: &'a str,
    issuer: &'a str,
    tenant: Option<&'a str>,
    jwks_uri: Option<&'a str>,
}

/// Check a request and clean its fields.
fn validate(request: &CreateOrgIdentityProviderRequest) -> Result<Validated<'_>, CreateError> {
    let name = request.name.trim();
    if name.is_empty() || name.chars().count() > 100 {
        return Err(CreateError::Invalid("Name must be 1 to 100 characters"));
    }
    let issuer = request.issuer.trim();
    if !https_url(issuer) || issuer.len() > 500 {
        return Err(CreateError::Invalid("Issuer must be an HTTPS URL"));
    }
    let tenant = trimmed(request.tenant.as_deref());
    if tenant.is_some_and(|t| t.len() > 200) {
        return Err(CreateError::Invalid("Tenant is too long"));
    }
    let jwks_uri = trimmed(request.jwks_uri.as_deref());
    if jwks_uri.is_some_and(|u| !https_url(u) || u.len() > 500) {
        return Err(CreateError::Invalid("Keys URL must be an HTTPS URL"));
    }
    Ok(Validated {
        name,
        issuer,
        tenant,
        jwks_uri,
    })
}

pub async fn list(
    db: &StorageBackend,
    org_id: i64,
) -> anyhow::Result<OrgIdentityProvidersResponse> {
    Ok(OrgIdentityProvidersResponse {
        data: db
            .list_org_identity_providers(org_id)
            .await?
            .into_iter()
            .map(Into::into)
            .collect(),
    })
}

/// Trust a provider for the organization. Returns its id.
pub async fn create(
    db: &StorageBackend,
    org_id: i64,
    request: &CreateOrgIdentityProviderRequest,
    by: Uuid,
) -> Result<Uuid, CreateError> {
    let Validated {
        name,
        issuer,
        tenant,
        jwks_uri,
    } = validate(request)?;
    let max_access = match request.max_access {
        Some(ConnectedClientAccess::ReadOnly) => OAUTH_GRANT_ACCESS_READ_ONLY,
        _ => OAUTH_GRANT_ACCESS_READ_AND_RUN,
    };
    db.create_org_identity_provider(CreateOrgIdentityProvider {
        org_id,
        name,
        issuer,
        tenant,
        jwks_uri,
        max_access,
        created_by: by,
    })
    .await
    .map_err(CreateError::Storage)?
    .map(|row| row.id)
    .ok_or(CreateError::Taken)
}

/// Stop trusting a provider: its connections are revoked. Returns the revoked
/// grant ids, or `None` when it is not the organization's.
pub async fn remove(
    db: &StorageBackend,
    org_id: i64,
    id: Uuid,
    by: Uuid,
) -> anyhow::Result<Option<Vec<Uuid>>> {
    db.remove_org_identity_provider(org_id, id, by).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(issuer: &str, jwks_uri: Option<&str>) -> CreateOrgIdentityProviderRequest {
        CreateOrgIdentityProviderRequest {
            name: " Acme Okta ".into(),
            issuer: issuer.into(),
            tenant: Some("  ".into()),
            jwks_uri: jwks_uri.map(Into::into),
            max_access: None,
        }
    }

    #[test]
    fn issuer_and_keys_must_be_https() {
        let ok = request("https://acme.okta.com", None);
        assert_eq!(
            validate(&ok).unwrap(),
            Validated {
                name: "Acme Okta",
                issuer: "https://acme.okta.com",
                tenant: None,
                jwks_uri: None,
            }
        );
        assert!(validate(&request("http://acme.okta.com", None)).is_err());
        assert!(validate(&request("acme", None)).is_err());
        assert!(validate(&request("https://acme.okta.com", Some("http://x/keys"))).is_err());
    }
}
