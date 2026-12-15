//! Outbound Workload Authorization Grant (draft-carleton-workload-authz-grant-02)
//! for the experimental MCP workload identity federation extension.
//!
//! Install this provider on a dedicated, host-owned MCP client. The host owns
//! the verified execution context, issuer registration, and attachment policy.
//! No workload secrets or authority are read from portable MCP configuration.
//!
//! Enable the `mcp-wag` feature. Use the same scoped egress for exchange and
//! transport. The host supplies a policy bound to the verified execution.
//!
//! ```
//! use everruns_core::{EgressService, mcp::{McpClient, oauth::wag::{
//!     WorkloadAuthProvider, WorkloadPolicy,
//! }}};
//! use std::sync::Arc;
//!
//! async fn discover(
//!     session: uuid::Uuid,
//!     egress: Arc<dyn EgressService>,
//!     policy: Arc<dyn WorkloadPolicy>,
//! ) -> anyhow::Result<()> {
//!     let auth = Arc::new(WorkloadAuthProvider::new(egress.clone(), policy));
//!     let client = McpClient::new(egress, auth).for_session(session);
//!     let server = WorkloadAuthProvider::connection("tickets", "https://tickets.example/mcp");
//!     let tools = client.discover(&server).await?;
//!     Ok(())
//! }
//! ```

use super::{OAuthClient, TokenResponse, well_known};
use crate::egress::{EgressRequestKind, EgressService};
use crate::mcp::{McpAuthProvider, McpAuthRequest, McpConnection, McpCredential, McpEndpoint};
use crate::{McpServerActsAs, McpServerAuthMode};
use anyhow::{Result, anyhow, ensure};
use async_trait::async_trait;
use chrono::Utc;
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode, jwk::Jwk};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::Arc;
use url::Url;
use uuid::Uuid;

const GRANT: &str = "urn:ietf:params:oauth:grant-type:jwt-bearer";
const PROFILE: &str = "urn:ietf:params:oauth:grant-profile:wag";

/// A workload issuer key. Keep this in the trusted host, separate from
/// session-token and login keys. Publish only the public JWK.
pub struct WorkloadIssuer {
    issuer: String,
    key: EncodingKey,
    public: Jwk,
}

impl WorkloadIssuer {
    /// Load an ES256 signing key from PKCS#8 DER.
    pub fn new(issuer: String, kid: String, pkcs8: &[u8]) -> Result<Self> {
        https(&issuer)?;
        ensure!(!kid.trim().is_empty(), "missing workload key ID");
        let key = EncodingKey::from_ec_der(pkcs8);
        let mut public = Jwk::from_encoding_key(&key, Algorithm::ES256)
            .map_err(|_| anyhow!("invalid workload signing key"))?;
        public.common.key_id = Some(kid);
        Ok(Self {
            issuer,
            key,
            public,
        })
    }

    /// The host can include overlapping keys in its issuer-specific JWKS.
    pub fn public_jwk(&self) -> &Jwk {
        &self.public
    }

    fn sign(&self, binding: &WorkloadBinding, scope: &str) -> Result<String> {
        let mut header = Header::new(Algorithm::ES256);
        header.typ = Some("oauth-wag+jwt".into());
        header.kid = self.public.common.key_id.clone();
        let now = Utc::now().timestamp();
        let claims = Grant {
            iss: &self.issuer,
            sub: &binding.subject,
            aud: &binding.authorization_server,
            aud_tenant: binding.target_account.as_deref(),
            scope,
            iat: now,
            exp: now + 45,
            jti: Uuid::new_v4(),
        };
        encode(&header, &claims, &self.key).map_err(|_| anyhow!("workload signing failed"))
    }
}

#[derive(Serialize)]
struct Grant<'a> {
    iss: &'a str,
    sub: &'a str,
    aud: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    aud_tenant: Option<&'a str>,
    scope: &'a str,
    iat: i64,
    exp: i64,
    jti: Uuid,
}

/// Trusted, administrator-approved destination and agent. For this profile
/// the canonical resource must equal the exact HTTP MCP endpoint.
pub struct WorkloadBinding {
    pub issuer: Arc<WorkloadIssuer>,
    pub subject: String,
    pub resource: String,
    pub authorization_server: String,
    pub token_endpoint: String,
    pub target_account: Option<String>,
    pub scopes: Vec<String>,
}

impl WorkloadBinding {
    /// Validate the configured destination and scope ceiling without making network requests.
    pub fn validate(&self) -> Result<()> {
        https(&self.resource)?;
        https(&self.authorization_server)?;
        https(&self.token_endpoint)?;
        ensure!(
            !self.subject.trim().is_empty()
                && self
                    .target_account
                    .as_ref()
                    .is_none_or(|id| !id.trim().is_empty()),
            "missing workload identity"
        );
        // RFC 6749 scope-token. Require an explicit, non-empty ceiling.
        ensure!(
            !self.scopes.is_empty()
                && self.scopes.iter().all(|s| !s.is_empty()
                    && s.bytes()
                        .all(|c| matches!(c, 0x21 | 0x23..=0x5b | 0x5d..=0x7e))),
            "invalid workload scopes"
        );

        Ok(())
    }
}

/// Called on each logical operation, including discovery. Resolve from the
/// active, verified agent and published attachment in the host's own context.
/// Deny revoked, missing or ambiguous bindings. Never authorize by name alone.
#[async_trait]
pub trait WorkloadPolicy: Send + Sync {
    /// Record issuance before the signed grant leaves the host.
    async fn grant_signed(&self) -> Result<()> {
        Ok(())
    }

    async fn authorize(&self, session: Uuid, server_name: &str) -> Result<Arc<WorkloadBinding>>;
}

/// An opt-in credential provider for a dedicated MCP client. Use a scoped
/// egress service that enforces DNS pinning and refuses redirects.
pub struct WorkloadAuthProvider {
    egress: Arc<dyn EgressService>,
    policy: Arc<dyn WorkloadPolicy>,
}

impl WorkloadAuthProvider {
    /// Build a service-only connection for use with this provider. The host
    /// must supply the approved URL. Policy checks it again on every call.
    pub fn connection(name: &str, resource: &str) -> McpConnection {
        let mut connection = McpConnection::http(name, resource);
        connection.acted_as = Some(McpServerActsAs::Service);
        connection
    }

    pub fn new(egress: Arc<dyn EgressService>, policy: Arc<dyn WorkloadPolicy>) -> Self {
        Self { egress, policy }
    }
}

// Deliberately separate from interactive metadata. WAG requires a real
// issuer and both advertisements, and has no browser authorization step.
#[derive(Deserialize)]
struct Metadata {
    issuer: String,
    token_endpoint: String,
    grant_types_supported: Vec<String>,
    authorization_grant_profiles_supported: Vec<String>,
}

fn https(raw: &str) -> Result<Url> {
    let url = Url::parse(raw).map_err(|_| anyhow!("invalid workload URL"))?;
    ensure!(
        raw.starts_with("https://")
            && url.has_host()
            && url.username().is_empty()
            && url.password().is_none()
            && url.fragment().is_none()
            && url.query().is_none()
            && !raw.contains('@')
            && !raw.contains(['\\', '\r', '\n', '\t', ' ']),
        "expected a secure workload URL without credentials, query or fragment"
    );
    Ok(url)
}

#[async_trait]
impl McpAuthProvider for WorkloadAuthProvider {
    fn validate_connection(&self, connection: &McpConnection) -> Result<()> {
        ensure!(
            connection.acted_as == Some(McpServerActsAs::Service)
                && connection.secret_bindings.is_empty()
                && connection.pending_oauth_provider.is_none()
                && matches!(&connection.endpoint, McpEndpoint::Http { headers, .. } if headers.is_empty()),
            "workload access requires a dedicated service connection"
        );
        Ok(())
    }

    async fn authorization(&self, request: &McpAuthRequest<'_>) -> Result<Option<McpCredential>> {
        // The dedicated provider owns authentication. Never replace a
        // configured OAuth, session-token or API-key credential.
        ensure!(
            request.auth_mode == McpServerAuthMode::None && request.oauth_provider_id.is_none(),
            "conflicting workload authentication"
        );
        let session = request
            .session_id
            .ok_or_else(|| anyhow!("workload session required"))?;
        let binding = self
            .policy
            .authorize(session, request.server_name)
            .await
            .map_err(|_| anyhow!("workload access denied"))?;
        ensure!(
            request.server_url == Some(&binding.resource),
            "workload resource mismatch"
        );
        binding.validate()?;
        let issuer = https(&binding.authorization_server)?;
        let client = OAuthClient::new(self.egress.as_ref(), EgressRequestKind::Mcp);
        let resource = client
            .discover_protected_resource(&binding.resource)
            .await?
            .ok_or_else(|| anyhow!("missing workload resource metadata"))?;
        ensure!(
            resource.resource.as_ref() == Some(&binding.resource)
                && resource
                    .authorization_servers
                    .contains(&binding.authorization_server),
            "unapproved workload authorization server or resource"
        );
        // THREAT[TM-MCP-017]: discovery may confirm an approved destination, never select a new one.
        let document = well_known(&issuer, "oauth-authorization-server");
        let metadata = client
            .get_json::<Metadata>(&document, "workload discovery")
            .await?
            .ok_or_else(|| anyhow!("missing workload authorization server metadata"))?;
        ensure!(
            metadata.issuer == binding.authorization_server
                && metadata.token_endpoint == binding.token_endpoint
                && metadata.grant_types_supported.iter().any(|g| g == GRANT)
                && metadata
                    .authorization_grant_profiles_supported
                    .iter()
                    .any(|p| p == PROFILE),
            "workload metadata does not match approved target and profile"
        );

        let scope = binding.scopes.join(" ");
        let assertion = binding.issuer.sign(&binding, &scope)?;
        self.policy.grant_signed().await?;
        let form = BTreeMap::from([
            ("grant_type", GRANT.to_owned()),
            ("assertion", assertion),
            ("resource", binding.resource.clone()),
            ("scope", scope),
        ]);
        let token = client
            .post_form(&binding.token_endpoint, &form, "workload exchange")
            .await?;
        credential(token, &binding.scopes).map(Some)
    }
}

fn credential(token: TokenResponse, scopes: &[String]) -> Result<McpCredential> {
    ensure!(
        token
            .token_type
            .as_deref()
            .is_some_and(|s| s.eq_ignore_ascii_case("bearer"))
            && matches!(token.expires_in, Some(1..=300))
            && token.refresh_token.is_none()
            && !token.access_token.is_empty()
            && token.access_token.bytes().all(|b| b.is_ascii_graphic()),
        "invalid workload token response"
    );
    if let Some(granted) = token.scope {
        // Fail closed on downscoping until the host can map scopes to tools.
        ensure!(
            granted.split(' ').all(|s| scopes.iter().any(|v| v == s))
                && scopes.iter().all(|s| granted.split(' ').any(|v| v == s)),
            "workload token scope mismatch"
        );
    }
    Ok(McpCredential::bearer(token.access_token))
}

#[cfg(test)]
mod tests;
