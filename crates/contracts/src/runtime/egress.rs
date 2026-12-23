//! Host-owned outbound network boundary.
//!
//! `EgressService` is the runtime contract for traffic that leaves an
//! Everruns deployment. Provider drivers, capabilities, toolkit integrations,
//! and system services should depend on this trait instead of constructing
//! transport clients directly.

use crate::runtime::network_access::NetworkAccessList;
use crate::runtime::typed_id::{OrgId, SessionId};
use async_trait::async_trait;
use futures::Stream;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::pin::Pin;
use thiserror::Error;

pub type EgressResult<T> = std::result::Result<T, EgressError>;
pub type EgressByteStream = Pin<Box<dyn Stream<Item = EgressResult<Vec<u8>>> + Send>>;

#[derive(Debug, Error)]
pub enum EgressError {
    #[error("Invalid egress request: {0}")]
    InvalidRequest(String),

    #[error("Outbound request blocked by network access policy: {url}")]
    NetworkAccessDenied { url: String },

    #[error("Outbound request signing is not configured")]
    SigningUnavailable,

    #[error("Outbound request timed out")]
    Timeout,

    #[error("Could not connect to the outbound server")]
    ConnectionFailed,

    #[error("Outbound transport error: {0}")]
    Transport(String),
}

impl EgressError {
    #[doc(hidden)]
    pub fn invalid(message: impl Into<String>) -> Self {
        Self::InvalidRequest(message.into())
    }
}

/// Logical owner of an outbound request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EgressRequestKind {
    Provider,
    Capability,
    Integration,
    SystemEmail,
    UtilityLlm,
    Mcp,
    Other(String),
}

/// Request signing behavior requested by the caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EgressSigning {
    Disabled,
    PlatformDefault,
    Required,
}

fn default_signing() -> EgressSigning {
    EgressSigning::Disabled
}

/// Provider-neutral HTTP request carried over the egress boundary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EgressRequest {
    pub method: String,
    pub url: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub body: Vec<u8>,
    pub kind: EgressRequestKind,
    #[serde(default = "default_signing")]
    pub signing: EgressSigning,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub network_access: Option<NetworkAccessList>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
    /// Whether the concrete egress transport must perform DNS-pinned SSRF validation
    /// after all egress policies pass and before connecting (TM-TOOL-018).
    #[serde(default)]
    pub dns_pinning_required: bool,
    /// Pre-resolved socket addresses for DNS pinning (TM-TOOL-018).
    ///
    /// When set, the concrete transport builds a per-request client pinned to
    /// these addresses via `resolve_to_addrs`, closing the TOCTOU window
    /// between URL validation and the actual TCP connect.  Not serialized —
    /// runtime-only hint owned by the egress boundary.
    #[serde(skip)]
    pub pinned_addrs: Option<(String, Vec<std::net::SocketAddr>)>,
    /// Org and session the request is made for. Stamped by the host's
    /// [`ScopedEgressService`], never by the caller, so tools cannot claim
    /// another tenant. Runtime-only: the egress boundary uses it for the
    /// outbound audit log and per-org policy.
    #[serde(skip)]
    pub scope: Option<EgressScope>,
    /// The request goes to one of this deployment's own services (an injected
    /// capability on the linked control plane), not to an outside host: the
    /// egress policy and the tenant proxy, both about what leaves the
    /// deployment, do not apply. Runtime-only, set by the MCP client for the
    /// operator's trusted controller origin alone.
    #[serde(skip)]
    pub own_service: bool,
}

/// Tenant context an outbound request is made for.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EgressScope {
    pub org_id: Option<OrgId>,
    pub session_id: Option<SessionId>,
}

impl EgressRequest {
    pub fn new(method: impl Into<String>, url: impl Into<String>, kind: EgressRequestKind) -> Self {
        Self {
            method: method.into(),
            url: url.into(),
            headers: BTreeMap::new(),
            body: Vec::new(),
            kind,
            signing: EgressSigning::Disabled,
            network_access: None,
            timeout_ms: None,
            dns_pinning_required: false,
            pinned_addrs: None,
            scope: None,
            own_service: false,
        }
    }

    /// Mark a request to one of this deployment's own services.
    pub fn own_service(mut self, own_service: bool) -> Self {
        self.own_service = own_service;
        self
    }

    /// Require the egress boundary to perform DNS-pinned SSRF validation after
    /// all egress policy checks pass and before opening a connection.
    pub fn require_dns_pinning(mut self) -> Self {
        self.dns_pinning_required = true;
        self
    }

    /// Pin the outbound connection to pre-resolved addresses (TM-TOOL-018).
    ///
    /// No-op when `addrs` is empty (e.g. a DNS precheck that produced nothing
    /// to pin). Callers that treat empty pins as "precheck failed" must also
    /// set [`Self::require_dns_pinning`] so the boundary re-resolves and fails
    /// closed rather than connecting unpinned (EVE-1154).
    ///
    /// Kept public for callers that resolve-then-check themselves and hand the
    /// pinned addresses in (e.g. the web_fetch fetchkit transport and the MCP
    /// client). New direct call sites should prefer `require_dns_pinning()` so
    /// DNS resolution stays inside the egress boundary, after policy checks.
    pub fn pinned_addrs(
        mut self,
        host: impl Into<String>,
        addrs: Vec<std::net::SocketAddr>,
    ) -> Self {
        if !addrs.is_empty() {
            self.pinned_addrs = Some((host.into(), addrs));
        }
        self
    }

    pub fn header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.headers.insert(name.into(), value.into());
        self
    }

    pub fn body(mut self, body: impl Into<Vec<u8>>) -> Self {
        self.body = body.into();
        self
    }

    pub fn signing(mut self, signing: EgressSigning) -> Self {
        self.signing = signing;
        self
    }

    pub fn network_access(mut self, network_access: Option<NetworkAccessList>) -> Self {
        self.network_access = network_access;
        self
    }

    pub fn timeout_ms(mut self, timeout_ms: u64) -> Self {
        self.timeout_ms = Some(timeout_ms);
        self
    }

    pub fn scope(mut self, scope: EgressScope) -> Self {
        self.scope = Some(scope);
        self
    }
}

/// Provider-neutral HTTP response returned by the egress boundary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EgressResponse {
    pub status: u16,
    pub headers: BTreeMap<String, String>,
    pub body: Vec<u8>,
}

pub struct EgressStreamResponse {
    pub status: u16,
    pub headers: BTreeMap<String, String>,
    pub body: EgressByteStream,
}

#[async_trait]
pub trait EgressService: Send + Sync {
    async fn send(&self, request: EgressRequest) -> EgressResult<EgressResponse>;

    async fn send_stream(&self, request: EgressRequest) -> EgressResult<EgressStreamResponse>;

    fn name(&self) -> &'static str {
        "EgressService"
    }

    /// A credential for routing a sandbox's own outbound traffic through the
    /// host's tenant egress proxy, valid for `valid_for`, or `None` when the
    /// host does not route sandboxes. The provider hands it to its own API
    /// (E2B's SOCKS5 egress proxy), never into the sandbox. An error means
    /// routing is configured but unusable: the sandbox must not start with
    /// direct egress instead.
    fn sandbox_proxy_credential(
        &self,
        _scope: Option<&EgressScope>,
        _valid_for: std::time::Duration,
    ) -> EgressResult<Option<SandboxProxyCredential>> {
        Ok(None)
    }
}

/// Where and how a sandbox provider tunnels one sandbox's traffic to the
/// tenant egress proxy (SOCKS5 with username and password).
#[derive(Clone, PartialEq, Eq)]
pub struct SandboxProxyCredential {
    /// Public `host:port` of the proxy's SOCKS5 listener. Empty when the
    /// deployment has no public listener: the credential then works only from
    /// inside its network, and providers outside it must not route with it.
    pub address: String,
    /// Whether the provider must reach `address` over TLS.
    pub tls: bool,
    pub username: String,
    /// Signed claims naming the org and session; secret.
    pub password: String,
    /// Expiry, unix seconds.
    pub expires_at: i64,
}

impl std::fmt::Debug for SandboxProxyCredential {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SandboxProxyCredential")
            .field("address", &self.address)
            .field("tls", &self.tls)
            .field("username", &self.username)
            .field("expires_at", &self.expires_at)
            .finish_non_exhaustive()
    }
}

/// Stamps every request with the tenant it is made for, then delegates.
///
/// The host wraps the per-turn egress service in this, so the boundary can
/// attribute traffic (audit log, per-org limits and allowlist extensions)
/// without every tool threading org and session through its requests. The
/// wrapper overwrites any caller-set scope: attribution is host-owned.
pub struct ScopedEgressService {
    inner: std::sync::Arc<dyn EgressService>,
    scope: EgressScope,
}

impl ScopedEgressService {
    pub fn new(inner: std::sync::Arc<dyn EgressService>, scope: EgressScope) -> Self {
        Self { inner, scope }
    }
}

#[async_trait]
impl EgressService for ScopedEgressService {
    async fn send(&self, mut request: EgressRequest) -> EgressResult<EgressResponse> {
        request.scope = Some(self.scope.clone());
        self.inner.send(request).await
    }

    async fn send_stream(&self, mut request: EgressRequest) -> EgressResult<EgressStreamResponse> {
        request.scope = Some(self.scope.clone());
        self.inner.send_stream(request).await
    }

    fn name(&self) -> &'static str {
        self.inner.name()
    }

    /// Minted for this wrapper's scope, whatever the caller passes.
    fn sandbox_proxy_credential(
        &self,
        _scope: Option<&EgressScope>,
        valid_for: std::time::Duration,
    ) -> EgressResult<Option<SandboxProxyCredential>> {
        self.inner
            .sandbox_proxy_credential(Some(&self.scope), valid_for)
    }
}

#[derive(Debug, Clone, Default)]
pub struct DisabledEgressService;

#[async_trait]
impl EgressService for DisabledEgressService {
    async fn send(&self, _request: EgressRequest) -> EgressResult<EgressResponse> {
        Err(EgressError::Transport(
            "outbound egress service is disabled".to_string(),
        ))
    }

    async fn send_stream(&self, _request: EgressRequest) -> EgressResult<EgressStreamResponse> {
        Err(EgressError::Transport(
            "outbound egress service is disabled".to_string(),
        ))
    }

    fn name(&self) -> &'static str {
        "DisabledEgressService"
    }
}
