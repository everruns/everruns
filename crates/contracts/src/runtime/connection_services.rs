//! Neutral contracts for provider credentials and user connections.

use crate::runtime::error::Result;
use crate::runtime::typed_id::SessionId;
use async_trait::async_trait;
use uuid::Uuid;

/// Provider credentials resolved for tool-side API clients.
#[derive(Debug, Clone)]
pub struct ProviderCredentials {
    pub api_key: String,
    pub base_url: Option<String>,
}

#[async_trait]
pub trait ProviderCredentialStore: Send + Sync {
    /// Resolve a trusted catalog selection. Never falls back to another account.
    async fn get_decision_model(
        &self,
        _model_id: Option<&str>,
        _session_id: SessionId,
    ) -> Result<Option<DecisionModelBinding>> {
        Err(crate::runtime::error::AgentLoopError::store(
            "Decision model resolution is unavailable",
        ))
    }

    /// Who answers deployment-owned decision checks (guardrail `jev` checks,
    /// Slack relevance) for this session's org.
    ///
    /// `Deployment` keeps the deployment's decisions. `Organization` carries the
    /// org's decision default. An org that opted in but has no usable model is
    /// an error, never `Deployment`: callers fail open or stay silent instead of
    /// spending deployment keys (THREAT[TM-LLM-037]). Hosts without org settings
    /// keep the deployment.
    async fn get_system_decision_model(
        &self,
        _session_id: SessionId,
    ) -> Result<SystemDecisionModel> {
        Ok(SystemDecisionModel::Deployment)
    }

    /// Resolve an image model for this session: the catalog model id when
    /// given (a capability setting), otherwise the org's default image model.
    /// `Ok(None)` means no default is chosen, so callers fall back to the
    /// provider-type defaults below. Never falls back to another account for
    /// an explicit id.
    async fn get_image_model(
        &self,
        _model_id: Option<&str>,
        _session_id: SessionId,
    ) -> Result<Option<ImageModelBinding>> {
        Ok(None)
    }

    /// Resolve default credentials for a provider type (for example `openai`).
    ///
    /// Implementations may apply environment fallbacks internally, but tools
    /// should never read provider env vars directly.
    async fn get_default_provider_credentials(
        &self,
        provider_type: &str,
    ) -> Result<Option<ProviderCredentials>>;
}

/// An MCP credential and the concrete identity (`user` or `service`) whose
/// grant supplied it.
#[derive(Clone, PartialEq, Eq)]
pub struct McpResolvedCredential {
    /// Decrypted bearer token.
    pub token: String,
    /// Identity whose grant the token came from.
    pub acted_as: crate::runtime::mcp_server::McpServerActsAs,
    /// Trusted installation-mint evidence; absent for MCP, personal and legacy tokens.
    pub github_installation_scope: Option<crate::runtime::GitHubInstallationScope>,
}

impl std::fmt::Debug for McpResolvedCredential {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("McpResolvedCredential")
            .field("token", &"<redacted>")
            .field("acted_as", &self.acted_as)
            .finish()
    }
}

impl McpResolvedCredential {
    /// A host-side credential with no installation-mint evidence.
    pub fn unscoped(token: String, acted_as: crate::runtime::mcp_server::McpServerActsAs) -> Self {
        Self {
            token,
            acted_as,
            github_installation_scope: None,
        }
    }
}

/// What one GitHub use asks for: who it acts as, and the least access it needs.
///
/// The resolver mints an installation token limited to `repositories` and
/// `permissions`, so a tool that only reads a diff never holds write access.
/// Empty `repositories` means every repository the installation covers; empty
/// `permissions` means everything the installation was granted. A person's own
/// login cannot be narrowed by GitHub and answers with its full reach.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct GitHubAccess {
    /// Whose GitHub identity answers. `none` resolves nothing.
    pub acts_as: crate::runtime::mcp_server::McpServerActsAs,
    /// Repositories as `owner/repo`, all under one owner.
    #[serde(default)]
    pub repositories: Vec<String>,
    /// GitHub App permission name to level (`read` or `write`).
    #[serde(default)]
    pub permissions: std::collections::BTreeMap<String, String>,
    /// The agent permission (`github.pull_request.merge`) this use was allowed
    /// under. Set by the tool that was checked for it, never by a model. The
    /// controller looks up that it holds before it hands out more than the
    /// agent may do without asking.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub under_permission: Option<String>,
}

impl GitHubAccess {
    /// Access acting as `acts_as`, limited to `permissions`.
    pub fn new(
        acts_as: crate::runtime::mcp_server::McpServerActsAs,
        permissions: &[(&str, &str)],
    ) -> Self {
        Self {
            acts_as,
            repositories: Vec::new(),
            permissions: permissions
                .iter()
                .map(|(name, level)| ((*name).to_string(), (*level).to_string()))
                .collect(),
            under_permission: None,
        }
    }

    /// The same access, for a call allowed under `permission`.
    pub fn under_permission(mut self, permission: impl Into<String>) -> Self {
        self.under_permission = Some(permission.into());
        self
    }

    /// The same access, limited to one repository.
    pub fn for_repository(mut self, repository: impl Into<String>) -> Self {
        self.repositories = vec![repository.into()];
        self
    }
}

/// The source an org picked for deployment-owned decision checks.
#[derive(Clone)]
pub enum SystemDecisionModel {
    /// The deployment's decisions service answers.
    Deployment,
    /// The org's decision default answers, through the host's model boundary.
    Organization(DecisionModelBinding),
}

/// Runs an org-selected decision model through the host's egress, budget, and
/// usage path, the same path the Jev tool takes.
#[async_trait]
pub trait DecisionModelExecutor: Send + Sync {
    async fn evaluate(
        &self,
        binding: DecisionModelBinding,
        request: crate::runtime::decisions::DecisionRequest,
        context: &crate::runtime::tool_context::ToolContext,
    ) -> Result<crate::runtime::decisions::DecisionOutcome>;
}

/// Tool-context extension carrying the host's [`DecisionModelExecutor`].
pub struct DecisionModelExecutorExt(pub std::sync::Arc<dyn DecisionModelExecutor>);

/// Resolves user connection tokens (e.g. GitHub) lazily at tool execution time.
///
/// Instead of eagerly injecting tokens at session creation, tools call this
/// resolver when they need a token. If the user hasn't connected, returns None.
#[async_trait]
pub trait UserConnectionResolver: Send + Sync {
    /// Bind credential resolution to a stored input-message invocation. Implementations
    /// without this capability remain service-only and fail closed for consumer grants.
    fn for_execution(
        &self,
        _input_message_id: Uuid,
    ) -> Option<std::sync::Arc<dyn UserConnectionResolver>> {
        None
    }

    /// Bind a configured MCP attachment at a remote execution boundary.
    fn for_mcp_operation(
        &self,
        _server_prefix: &str,
    ) -> Option<std::sync::Arc<dyn UserConnectionResolver>> {
        None
    }

    /// Get a decrypted connection token for the given provider.
    /// Returns None if the user has no connection for this provider.
    async fn get_connection_token(
        &self,
        session_id: SessionId,
        provider: &str,
    ) -> Result<Option<String>>;

    /// Resolve a decrypted MCP connection token as a pure function of the
    /// attachment's `actsAs`.
    ///
    /// Acting identity is explicit configuration over one credential store:
    /// none reads no grant; service reads the responding agent's service virtual
    /// user; user reads the current invocation's end user. Neither identity
    /// falls back to the other, and session ownership never selects a grant.
    ///
    /// `Ok(None)` means "no credential", which callers surface as
    /// `connection_required` rather than an unauthenticated request.
    ///
    /// THREAT[TM-TOOL-041]: the default implementation is fail-closed on
    /// purpose. A resolver that has not opted in must never silently fall back
    /// to the identity-preferring lookup, because that is the substitution this
    /// method exists to remove.
    async fn get_mcp_connection_token(
        &self,
        _session_id: SessionId,
        _provider: &str,
        _acts_as: crate::runtime::mcp_server::McpServerActsAs,
    ) -> Result<Option<String>> {
        Ok(None)
    }

    /// Resolve an MCP credential together with the identity that supplied it.
    ///
    /// `user_or_service` tries the invoking user's grant first and falls back
    /// to the agent's service grant; every other value reads exactly one store,
    /// as [`Self::get_mcp_connection_token`] does. An unattended run has no
    /// invoking user, so its user lookup is empty and it uses the service grant.
    /// The returned `acted_as` is always concrete (`user` or `service`), so a
    /// caller can record which account a call ran as.
    async fn get_mcp_connection_credential(
        &self,
        session_id: SessionId,
        provider: &str,
        acts_as: crate::runtime::mcp_server::McpServerActsAs,
    ) -> Result<Option<McpResolvedCredential>> {
        for identity in acts_as.resolution_order() {
            if let Some(token) = self
                .get_mcp_connection_token(session_id, provider, *identity)
                .await?
            {
                return Ok(Some(McpResolvedCredential {
                    token,
                    acted_as: *identity,
                    github_installation_scope: None,
                }));
            }
        }
        Ok(None)
    }

    /// Resolve the responding agent's own service-account API-key connection
    /// for `provider`: its key and the provider metadata stored with it.
    ///
    /// Reads only the agent's service actor. It never reads the
    /// invoking end user's connections and never falls back to them, or to a
    /// management user's. `Ok(None)` means "no service connection".
    ///
    /// THREAT[TM-TOOL-041]: fail-closed by default, like
    /// [`Self::get_mcp_connection_token`]; a resolver that has not opted in
    /// must not substitute the identity-preferring lookup.
    async fn get_service_api_key_connection(
        &self,
        _session_id: SessionId,
        _provider: &str,
    ) -> Result<Option<ServiceApiKeyConnection>> {
        Ok(None)
    }

    /// Resolve a GitHub token for one use, as `access.acts_as` says and
    /// limited to `access.repositories` and `access.permissions`.
    ///
    /// Neither identity falls back to the other except under
    /// `user_or_service`, and the returned `acted_as` names the one that
    /// answered. `Ok(None)` means that identity has no GitHub connection.
    /// Personal tokens cannot be narrowed and carry no installation evidence.
    /// A sandbox caller must validate `github_installation_scope` before delivery;
    /// the access request alone does not attest the returned token's scope.
    ///
    /// THREAT[TM-GITHUB-006]: fail-closed by default, like
    /// [`Self::get_mcp_connection_token`]; a resolver that has not opted in
    /// must not substitute the identity-preferring lookup.
    async fn get_github_token(
        &self,
        _session_id: SessionId,
        _access: &GitHubAccess,
    ) -> Result<Option<McpResolvedCredential>> {
        Ok(None)
    }

    /// Resolve a GitHub token for work done on behalf of one actor
    /// outside a session (a memory or knowledge source sync), limited to
    /// `access.repositories` and `access.permissions`. `access.acts_as` is
    /// not consulted: the owner is the identity.
    ///
    /// THREAT[TM-GITHUB-006]: fail-closed by default, like
    /// [`Self::get_github_token`].
    async fn get_github_token_for_owner(
        &self,
        _org_id: i64,
        _owner: Uuid,
        _access: &GitHubAccess,
    ) -> Result<Option<String>> {
        Ok(None)
    }

    /// Resolve a GitHub token through one exact connection of `owner`, outside
    /// a session, limited to `access.repositories` and `access.permissions`.
    /// Used where the caller already selected and recorded the connection (an
    /// Agent source binding), so an owner holding several GitHub connections
    /// (the org's shared App links) never answers with a different one.
    ///
    /// THREAT[TM-GITHUB-006]: fail-closed by default, like
    /// [`Self::get_github_token`].
    async fn get_github_token_for_connection(
        &self,
        _org_id: i64,
        _owner: Uuid,
        _connection_id: Uuid,
        _access: &GitHubAccess,
    ) -> Result<Option<String>> {
        Ok(None)
    }

    /// Invalidate an MCP credential after the remote server rejects it.
    ///
    /// Implementations that own persistent grants can remove the credential
    /// selected by `acts_as` and its credential-scoped tool cache. The default
    /// is a no-op. Implementations must preserve a replacement grant when its
    /// fingerprint differs from the credential the remote server rejected.
    async fn invalidate_mcp_connection(
        &self,
        _session_id: SessionId,
        _provider: &str,
        _acts_as: crate::runtime::mcp_server::McpServerActsAs,
        _rejected_credential_fingerprint: &str,
    ) -> Result<()> {
        Ok(())
    }

    /// Resolve the user ID of the connection used for a session/provider pair.
    ///
    /// This is used by leased resources to bind cleanup to the same provider
    /// identity that created the remote resource.
    async fn get_connection_user(
        &self,
        _session_id: SessionId,
        _provider: &str,
    ) -> Result<Option<Uuid>> {
        Ok(None)
    }

    /// Resolve a sandbox credential only after authorizing it against the
    /// server-pinned sandbox of this session. Identity-only cleanup lookups
    /// must never serve caller-authored sandbox configuration.
    async fn get_sandbox_connection_token(
        &self,
        _session_id: SessionId,
        _provider: &str,
        _credential: &crate::session_sandbox::SessionSandboxCredential,
    ) -> Result<Option<String>> {
        Ok(None)
    }

    /// Resolve a provider token for a specific user.
    ///
    /// Cleanup workers use this to avoid "first org member wins" behavior when
    /// cleaning resources created by a specific provider connection owner.
    async fn get_connection_token_for_user(
        &self,
        _user_id: Uuid,
        _provider: &str,
    ) -> Result<Option<String>> {
        Ok(None)
    }

    /// Cleanup-only lookup of one exact connection owned by an actor.
    /// Sandbox lifecycle must use the session-authorized lookup instead.
    async fn get_connection_token_for_connection(
        &self,
        _connection_id: Uuid,
        _actor_id: Uuid,
        _provider: &str,
    ) -> Result<Option<String>> {
        Ok(None)
    }

    /// The session's organization web search defaults and search accounts
    /// (no keys). `Ok(None)` means the host has no organization settings, and
    /// web search uses the built-in defaults.
    async fn get_web_search_settings(
        &self,
        _session_id: SessionId,
    ) -> Result<Option<crate::runtime::web_search::WebSearchOrgSettings>> {
        Ok(None)
    }

    /// The organization policy and the session owner's own settings for the
    /// `tool_approval` gate. `Ok(None)` means the host has neither, and the
    /// gate follows the agent's config alone.
    async fn get_tool_approval_policy(
        &self,
        _session_id: SessionId,
    ) -> Result<Option<crate::tool_approval_policy::SessionToolApprovalPolicy>> {
        Ok(None)
    }

    /// Ask the control plane about roles, as the person the bound input
    /// acts for.
    ///
    /// THREAT[TM-AUTHZ]: fail-closed by default. `Ok(None)` means roles
    /// cannot be known here, and the `roles` gate then treats the turn as
    /// holding no role, so a restricted call is held, never run.
    async fn roles(
        &self,
        _session_id: SessionId,
        _request: crate::roles::RolesQuery,
    ) -> Result<Option<crate::roles::RolesResponse>> {
        Ok(None)
    }

    /// Ask whoever keeps grants and knows people about one permission, as the
    /// person the bound input acts for.
    ///
    /// `Ok(None)` means nobody keeps them here: the session then keeps its
    /// own, for this chat at most. An error refuses the call.
    async fn permissions(
        &self,
        _session_id: SessionId,
        _query: crate::permissions::PermissionsQuery,
    ) -> Result<Option<crate::permissions::PermissionsAnswer>> {
        Ok(None)
    }

    /// Decrypt one organization search account's key for this session.
    ///
    /// THREAT[TM-TOOL-041]: fail-closed by default. An implementation answers
    /// only for an account of the session's own organization whose provider
    /// has a search driver, never for another kind of organization account
    /// (for example a sandbox provider key).
    async fn get_web_search_account_key(
        &self,
        _session_id: SessionId,
        _account_id: Uuid,
    ) -> Result<Option<String>> {
        Ok(None)
    }

    /// Get provider-specific metadata stored alongside the connection.
    /// Returns None if no metadata is stored or no connection exists.
    async fn get_connection_metadata(
        &self,
        _session_id: SessionId,
        _provider: &str,
    ) -> Result<Option<serde_json::Value>> {
        Ok(None)
    }
}

/// An API key held by an agent's own service account, with the provider
/// metadata stored beside it (for example an AgentMail inbox id).
#[derive(Clone)]
pub struct ServiceApiKeyConnection {
    pub api_key: String,
    pub metadata: Option<serde_json::Value>,
}

impl std::fmt::Debug for ServiceApiKeyConnection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ServiceApiKeyConnection")
            .field("api_key", &"[redacted]")
            .field("metadata", &self.metadata)
            .finish()
    }
}

/// A resolved image model and account: same shape as a decision binding, and
/// it never leaves the host boundary either.
pub type ImageModelBinding = DecisionModelBinding;

/// Resolved account material stays internal to the host boundary.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct DecisionModelBinding {
    pub model_id: String,
    pub provider_id: String,
    pub provider_type: String,
    pub model: String,
    pub profile_key: String,
    pub api_key: String,
    pub base_url: Option<String>,
    pub headers: std::collections::BTreeMap<String, String>,
}
