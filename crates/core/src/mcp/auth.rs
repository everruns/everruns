//! Pluggable MCP credential acquisition.
//!
//! The current control-plane OAuth flow is browser/redirect based. Runtime
//! hosts are often CLI, so credential acquisition is an injectable trait: the
//! server implements it over its session-secret + connection-resolver web
//! OAuth, while a CLI host can supply static tokens or a device-code flow. The
//! transport layer stays stateless — token caching/refresh is owned by the
//! provider implementation.

use crate::McpServerAuthMode;
use async_trait::async_trait;
use std::collections::HashMap;

/// A resolved credential to apply to an outbound MCP request.
#[derive(Clone, Default)]
pub struct McpCredential {
    /// Full `Authorization` header value, e.g. `"Bearer xyz"`.
    pub authorization: Option<String>,
    /// Additional headers to merge onto the request.
    pub headers: HashMap<String, String>,
}

impl std::fmt::Debug for McpCredential {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("McpCredential").finish_non_exhaustive()
    }
}

impl McpCredential {
    /// Build a `Bearer` credential from a raw token.
    pub fn bearer(token: impl Into<String>) -> Self {
        Self {
            authorization: Some(format!("Bearer {}", token.into())),
            headers: HashMap::new(),
        }
    }

    /// Build a credential from a full `Authorization` header value.
    pub fn authorization(value: impl Into<String>) -> Self {
        Self {
            authorization: Some(value.into()),
            headers: HashMap::new(),
        }
    }
}

/// Identity of the logical server a provider is resolving credentials for.
///
/// Providers receive only this — never a host's connection-resolver internals.
pub struct McpAuthRequest<'a> {
    /// Exact HTTP endpoint, absent for local-process servers.
    pub server_url: Option<&'a str>,
    pub server_name: &'a str,
    pub auth_mode: McpServerAuthMode,
    pub oauth_provider_id: Option<&'a str>,
    /// The session the request is made for, when the host's runtime runs
    /// one: a provider serving several tenants picks their credentials by
    /// it. `None` outside a session (a probe, a standalone client).
    pub session_id: Option<uuid::Uuid>,
}

/// Resolves (and, in stateful implementations, refreshes) MCP credentials.
#[async_trait]
pub trait McpAuthProvider: Send + Sync {
    /// Reject incompatible connection settings before acquiring a credential.
    fn validate_connection(&self, _connection: &super::McpConnection) -> anyhow::Result<()> {
        Ok(())
    }

    async fn authorization(
        &self,
        request: &McpAuthRequest<'_>,
    ) -> anyhow::Result<Option<McpCredential>>;

    /// The sign-in a person must give before `request`'s server accepts a
    /// call, when this provider resolves its credential from a grant only a
    /// person can create (the agent's own login, or the turn's person's).
    ///
    /// Decision: a host whose connection resolver cannot mark a missing grant
    /// in advance (the data plane resolves grants per call) still owes the
    /// person the same Connect card the control plane's worker shows. The
    /// executor asks this after the server rejects the call, and for the
    /// `sign_in_required` placeholder, instead of reporting a bare 401.
    fn sign_in_required(
        &self,
        _request: &McpAuthRequest<'_>,
    ) -> Option<everruns_contracts::ConnectionRequired> {
        None
    }
}

/// Provider that never returns a credential. Used for `auth_mode = None`
/// servers or servers whose auth is carried as literal headers.
#[derive(Debug, Default, Clone)]
pub struct NoAuthProvider;

#[async_trait]
impl McpAuthProvider for NoAuthProvider {
    async fn authorization(
        &self,
        _request: &McpAuthRequest<'_>,
    ) -> anyhow::Result<Option<McpCredential>> {
        Ok(None)
    }
}

/// Static credential provider keyed by logical server name. Suitable for CLI
/// hosts that hold long-lived tokens (e.g. from `.mcp.json` or env vars).
#[derive(Debug, Default, Clone)]
pub struct StaticAuthProvider {
    tokens: HashMap<String, McpCredential>,
}

impl StaticAuthProvider {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_bearer(mut self, server_name: impl Into<String>, token: impl Into<String>) -> Self {
        self.tokens
            .insert(server_name.into(), McpCredential::bearer(token));
        self
    }

    pub fn with_credential(
        mut self,
        server_name: impl Into<String>,
        credential: McpCredential,
    ) -> Self {
        self.tokens.insert(server_name.into(), credential);
        self
    }
}

#[async_trait]
impl McpAuthProvider for StaticAuthProvider {
    async fn authorization(
        &self,
        request: &McpAuthRequest<'_>,
    ) -> anyhow::Result<Option<McpCredential>> {
        Ok(self.tokens.get(request.server_name).cloned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn static_provider_returns_bearer_by_name() {
        let provider = StaticAuthProvider::new().with_bearer("docs", "secret");
        let cred = provider
            .authorization(&McpAuthRequest {
                server_name: "docs",
                server_url: Some("https://docs.example/mcp"),
                auth_mode: McpServerAuthMode::ApiKey,
                oauth_provider_id: None,
                session_id: None,
            })
            .await
            .unwrap()
            .unwrap();
        assert_eq!(cred.authorization.as_deref(), Some("Bearer secret"));
    }

    #[tokio::test]
    async fn static_provider_misses_unknown_server() {
        let provider = StaticAuthProvider::new().with_bearer("docs", "secret");
        let cred = provider
            .authorization(&McpAuthRequest {
                server_name: "other",
                server_url: Some("https://other.example/mcp"),
                auth_mode: McpServerAuthMode::ApiKey,
                oauth_provider_id: None,
                session_id: None,
            })
            .await
            .unwrap();
        assert!(cred.is_none());
    }
}
