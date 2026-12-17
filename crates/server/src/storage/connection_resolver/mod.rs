// Lazy user connection token resolver
//
// Resolves connection tokens (e.g. GitHub) at tool execution time instead of
// eagerly injecting at session creation. This means:
// - Tokens are always fresh (reconnect mid-session works)
// - Sessions created before connecting still get tokens
// - Tools can show helpful guidance when not connected
//
// GitHub App connections: mints a fresh 1h installation token on each request.
// Legacy OAuth connections: decrypts the stored token.

use crate::kernel_imports::{
    EgressService, McpServerAuthMode, contracts::error::AgentLoopError, contracts::error::Result,
};
use async_trait::async_trait;
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64_STANDARD};
use chrono::{DateTime, Duration, Utc};
use everruns_contracts::typed_id::{ActorId, SessionId};
use everruns_core::connection_services::UserConnectionResolver;
use moka::sync::Cache;
use std::sync::Arc;
use std::time::Duration as StdDuration;
use tokio::sync::Mutex;
use uuid::Uuid;

use super::backend::StorageBackend;
use super::encryption::EncryptionService;
use super::{
    ActorConnectionRow, McpOAuthSessionCredentialsRow, SessionRow, UpdateOAuthConnectionTokens,
    UpsertMcpOAuthSessionCredentials,
};
use crate::auth::oauth::GitHubAppService;
use crate::domains::mcp_servers::{McpServerOAuthSettings, McpServerService};
use crate::oauth_client::{
    EgressOAuthRefreshExchange, McpRefreshGrant, OAuthRefreshError, OAuthRefreshExchange,
    OAuthRefreshRequest, OAuthTokenResponse, mcp_oauth_config_hash,
};

const OAUTH_REFRESH_SKEW: Duration = Duration::seconds(60);

/// Which org an identity grant's OAuth client is looked up in: the session's,
/// or an explicit org for session-less callers.
#[derive(Clone, Copy)]
enum OAuthScope {
    Session(SessionId),
    Org(i64),
}
mod dp_grants;
mod github;
pub mod grant_health;
pub use dp_grants::DataPlaneGrant;
pub(crate) use github::{AsHelper, GitHubIdentityKind};
pub use grant_health::GrantHealth;

const REFRESH_LOCK_MAX_CAPACITY: u64 = 10_000;
const REFRESH_LOCK_IDLE_TTL: StdDuration = StdDuration::from_secs(10 * 60);

/// Resolves connection tokens for tool execution.
///
/// The verified speaker of the current input owns user grants. Autonomous inputs
/// use the actual responding agent's active service account. Session owners and
/// earlier speakers never provide authority. Resource cleanup uses its captured owner.
#[derive(Clone)]
pub struct DbConnectionResolver {
    db: StorageBackend,
    input_message_id: Option<Uuid>,
    encryption: EncryptionService,
    /// GitHub App service for minting installation tokens (None = legacy OAuth only)
    github_app: Option<GitHubAppTokenMinter>,
    /// GitHub client for per-agent Apps (see `crate::github_apps`).
    github_apps: crate::github_apps::GitHubAppApi,
    oauth_refresh: Arc<dyn OAuthRefreshExchange>,
    // THREAT[TM-TOOL-025]: per-grant single-flight locks prevent refresh
    // stampedes; the bounded idle cache prevents session-id memory exhaustion.
    refresh_locks: Cache<String, Arc<Mutex<()>>>,
}

/// Held while one grant refreshes; see `DbConnectionResolver::refresh_guard`.
struct RefreshGuard {
    _replica: sqlx::Transaction<'static, sqlx::Postgres>,
    _local: tokio::sync::OwnedMutexGuard<()>,
}

#[derive(Debug)]
struct OAuthClientConfig {
    token_endpoint: String,
    client_id: String,
    client_secret: Option<String>,
    config_hash: String,
    /// The server's org, to which the refresh request is attributed.
    org_id: i64,
}

/// Handles GitHub App JWT signing and installation token minting.
/// Cloneable so the resolver can be shared across tool executions.
#[derive(Clone)]
pub struct GitHubAppTokenMinter {
    app_id: String,
    private_key: String,
    /// The App's OAuth client, which refreshes people's own tokens (D1).
    user_client: Option<crate::github_user_token::GitHubUserClient>,
}

impl GitHubAppTokenMinter {
    pub fn new(app_id: String, private_key: String) -> Self {
        Self {
            app_id,
            private_key,
            user_client: None,
        }
    }

    pub fn with_user_client(
        mut self,
        client: Option<crate::github_user_token::GitHubUserClient>,
    ) -> Self {
        self.user_client = client;
        self
    }

    /// Mint a fresh installation access token (1h TTL).
    async fn mint_token(&self, installation_id: i64) -> std::result::Result<String, String> {
        use crate::auth::config::GitHubConnectionConfig;

        // Build a minimal config for GitHubAppService
        let config = GitHubConnectionConfig {
            app_id: self.app_id.clone(),
            private_key: self.private_key.clone(),
            app_slug: String::new(),
            setup_url: String::new(),
            client_id: None,
            client_secret: None,
            webhook_secret: None,
            endpoints: Default::default(),
        };
        let service = GitHubAppService::new(&config);
        service
            .mint_installation_token(installation_id)
            .await
            .map_err(|e| format!("Failed to mint GitHub installation token: {e}"))
    }
}

impl DbConnectionResolver {
    pub fn new(
        db: StorageBackend,
        encryption: EncryptionService,
        github_app: Option<GitHubAppTokenMinter>,
        egress: Arc<dyn EgressService>,
    ) -> Self {
        Self::with_oauth_refresh(
            db,
            encryption,
            github_app,
            Arc::new(EgressOAuthRefreshExchange::new(egress)),
        )
    }

    fn with_oauth_refresh(
        db: StorageBackend,
        encryption: EncryptionService,
        github_app: Option<GitHubAppTokenMinter>,
        oauth_refresh: Arc<dyn OAuthRefreshExchange>,
    ) -> Self {
        Self {
            db,
            input_message_id: None,
            encryption,
            github_app,
            github_apps: crate::github_apps::GitHubAppApi::new(
                crate::github_apps::GitHubEndpoints::from_env(),
            ),
            oauth_refresh,
            refresh_locks: Cache::builder()
                .max_capacity(REFRESH_LOCK_MAX_CAPACITY)
                .time_to_idle(REFRESH_LOCK_IDLE_TTL)
                .build(),
        }
    }

    /// Point per-agent GitHub App calls at another API (tests).
    #[cfg(test)]
    pub(crate) fn with_github_apps_api(mut self, api: crate::github_apps::GitHubAppApi) -> Self {
        self.github_apps = api;
        self
    }

    pub fn bound_to_input_message(&self, id: Uuid) -> Self {
        let mut bound = self.clone();
        bound.input_message_id = Some(id);
        bound
    }
    async fn runtime_subject(
        &self,
        session: SessionId,
    ) -> Result<Option<everruns_contracts::typed_id::ActorId>> {
        // THREAT[TM-AUTHZ-021]: Shared transcripts and workspaces cannot receive private grants,
        // even when the operator selected their own identity. Service grants remain explicit.
        if self
            .db
            .is_playground_session(session)
            .await
            .map_err(|e| AgentLoopError::store(e.to_string()))?
        {
            return Ok(None);
        }
        match self.input_message_id {
            Some(id) => self
                .db
                .runtime_invocation_subject(session, id)
                .await
                .map_err(|e| AgentLoopError::store(e.to_string())),
            None => Ok(None),
        }
    }
    async fn service_connection(
        &self,
        session: SessionId,
        provider: &str,
    ) -> Result<Option<ActorConnectionRow>> {
        let Some((row, _, id)) = self.service_actor(session).await? else {
            return Ok(None);
        };
        let own = self
            .db
            .get_actor_connection(id, provider)
            .await
            .map_err(|e| AgentLoopError::store(e.to_string()))?;
        if own.is_some() || Self::parse_mcp_oauth_provider(provider).is_none() {
            return Ok(own);
        }
        self.lent_mcp_connection(&row, provider).await
    }

    /// An MCP sign-in a helper borrows from an agent that started it
    /// (`helper_connections`, kind `mcp`, default `inherit`): the nearest
    /// starter whose agent signed in to the same server as itself. Only an
    /// agent's own service grant is lent, never a person's, and only within
    /// the org; the helper still reaches only the servers attached to it.
    async fn lent_mcp_connection(
        &self,
        session: &SessionRow,
        provider: &str,
    ) -> Result<Option<ActorConnectionRow>> {
        use crate::domains::agents::helper_connections::{HelperConnectionKind, lenders};
        let store = |e: anyhow::Error| AgentLoopError::store(e.to_string());
        for lender in lenders(&self.db, session, HelperConnectionKind::Mcp)
            .await
            .map_err(store)?
        {
            let Some(agent) = lender.agent_id else {
                continue;
            };
            let Some(actor) = self.agent_service_actor(lender.org_id, agent).await? else {
                continue;
            };
            if let Some(row) = self
                .db
                .get_actor_connection(actor, provider)
                .await
                .map_err(store)?
            {
                return Ok(Some(row));
            }
        }
        Ok(None)
    }
    /// The agent answering this input and its active service account, with
    /// the session it answers in.
    async fn service_actor(
        &self,
        session: SessionId,
    ) -> Result<Option<(SessionRow, everruns_contracts::typed_id::AgentId, ActorId)>> {
        if let Some(message) = self.input_message_id
            && !self
                .db
                .runtime_invocation_exists(session, message)
                .await
                .map_err(|e| AgentLoopError::store(e.to_string()))?
        {
            return Ok(None);
        }
        let Some(s) = self
            .db
            .get_session_unscoped(session)
            .await
            .map_err(|e| AgentLoopError::store(e.to_string()))?
        else {
            return Ok(None);
        };
        let responder = match self.input_message_id {
            Some(id) => self
                .db
                .runtime_invocation_responder(session, id)
                .await
                .map_err(|e| AgentLoopError::store(e.to_string()))?
                .map(everruns_contracts::typed_id::AgentId::from_uuid),
            None => s.agent_id,
        };
        let Some(agent_id) = responder else {
            return Ok(None);
        };
        let Some(id) = self.agent_service_actor(s.org_id, agent_id).await? else {
            return Ok(None);
        };
        Ok(Some((s, agent_id, id)))
    }
    /// An agent's own service account, when both are active.
    async fn agent_service_actor(
        &self,
        org_id: i64,
        agent_id: everruns_contracts::typed_id::AgentId,
    ) -> Result<Option<ActorId>> {
        let Some(agent) = self
            .db
            .get_agent_config(org_id, agent_id)
            .await
            .map_err(|e| AgentLoopError::store(e.to_string()))?
        else {
            return Ok(None);
        };
        if agent.status != "active" {
            return Ok(None);
        };
        let Some(id) = agent.actor_id else {
            return Ok(None);
        };
        let Some(v) = self
            .db
            .get_actor(org_id, id)
            .await
            .map_err(|e| AgentLoopError::store(e.to_string()))?
        else {
            return Ok(None);
        };
        if v.status != "active" || v.usage != "service" {
            return Ok(None);
        };
        Ok(Some(id))
    }
    async fn selected_connection(
        &self,
        session: SessionId,
        provider: &str,
    ) -> Result<Option<ActorConnectionRow>> {
        if let Some(id) = self.runtime_subject(session).await? {
            return self
                .db
                .get_actor_connection(id, provider)
                .await
                .map_err(|e| AgentLoopError::store(e.to_string()));
        }
        if let Some(message) = self.input_message_id
            && self
                .db
                .runtime_invocation_has_subject(session, message)
                .await
                .map_err(|e| AgentLoopError::store(e.to_string()))?
        {
            return Ok(None);
        }
        self.service_connection(session, provider).await
    }
    /// The token an agent's own service identity holds for an MCP catalog
    /// server (`provider` = `mcp_oauth_{server_id}`), resolved without a
    /// session: an `mcp_event` trigger subscribes as the agent before any
    /// session exists. Applies `service_connection`'s checks (active agent,
    /// active service identity) and refreshes a grant near expiry. A
    /// connection-backed preset answers from the connection it names, as a
    /// `service` tool call does (`connection_backed_service_token`).
    pub async fn agent_service_mcp_token(
        &self,
        org_id: i64,
        agent_id: everruns_contracts::typed_id::AgentId,
        provider: &str,
    ) -> Result<Option<String>> {
        let Some(server) = Self::parse_mcp_oauth_provider(provider) else {
            return Ok(None);
        };
        let store = |e: anyhow::Error| AgentLoopError::store(e.to_string());
        let Some(agent) = self
            .db
            .get_agent_config(org_id, agent_id)
            .await
            .map_err(store)?
        else {
            return Ok(None);
        };
        let Some(identity_id) = agent.actor_id.filter(|_| agent.status == "active") else {
            return Ok(None);
        };
        let identity = self
            .db
            .get_actor(org_id, identity_id)
            .await
            .map_err(store)?
            .filter(|v| v.status == "active" && v.usage == "service");
        if identity.is_none() {
            return Ok(None);
        }
        if let Some(backing) = self.connection_backing(org_id, server).await? {
            let Some(connection_provider) = backing else {
                return Ok(None);
            };
            let Some(row) = self
                .db
                .get_actor_connection(identity_id, &connection_provider)
                .await
                .map_err(store)?
            else {
                return Ok(None);
            };
            return self
                .token_for_connection_row(OAuthScope::Org(org_id), &connection_provider, row)
                .await;
        }
        let Some(row) = self
            .db
            .get_actor_connection(identity_id, provider)
            .await
            .map_err(store)?
        else {
            return Ok(None);
        };
        self.resolve_identity_oauth_token(OAuthScope::Org(org_id), server, row)
            .await
    }

    fn parse_mcp_oauth_provider(provider: &str) -> Option<Uuid> {
        provider.strip_prefix("mcp_oauth_")?.parse().ok()
    }

    fn decrypt(&self, encrypted: &[u8], label: &str) -> Result<String> {
        self.encryption
            .decrypt_to_string(encrypted)
            .map_err(|e| AgentLoopError::store(format!("Failed to decrypt {label}: {e}")))
    }

    fn needs_refresh(&self, expires_at_encrypted: Option<&[u8]>) -> Result<bool> {
        let Some(encrypted) = expires_at_encrypted else {
            return Ok(false);
        };
        let value = self.decrypt(encrypted, "OAuth token expiry")?;
        let expires_at = DateTime::parse_from_rfc3339(&value)
            .map_err(|e| AgentLoopError::store(format!("Invalid OAuth token expiry: {e}")))?
            .with_timezone(&Utc);
        Ok(expires_at <= Utc::now() + OAUTH_REFRESH_SKEW)
    }

    async fn oauth_client_config(
        &self,
        session_id: SessionId,
        server_id: Uuid,
    ) -> Result<Option<OAuthClientConfig>> {
        // THREAT[TM-TENANT-001]: derive the org from the active session, then
        // scope the OAuth server lookup to that org.
        let session = self
            .db
            .get_session_unscoped(session_id)
            .await
            .map_err(|e| AgentLoopError::store(format!("Failed to resolve OAuth session: {e}")))?;
        let Some(session) = session else {
            return Ok(None);
        };
        self.oauth_client_config_in_org(session.org_id, server_id)
            .await
    }

    async fn oauth_client_config_in_org(
        &self,
        org_id: i64,
        server_id: Uuid,
    ) -> Result<Option<OAuthClientConfig>> {
        // Any owner: refreshing a grant for a user MCP server needs that
        // server's own OAuth client. The grant itself is the subject's, so
        // nobody else's token can be refreshed through this.
        let row = self
            .db
            .get_mcp_server_with_owner(org_id, server_id)
            .await
            .map_err(|e| AgentLoopError::store(format!("Failed to resolve OAuth server: {e}")))?;
        let Some(row) = row.map(|owned| owned.row) else {
            return Ok(None);
        };
        let settings = McpServerService::settings_from_row(&row);
        if settings.auth_mode != McpServerAuthMode::OAuth {
            return Ok(None);
        }
        self.oauth_client_config_from_settings(org_id, &row.url, settings.oauth.as_ref())
    }

    fn oauth_client_config_from_settings(
        &self,
        org_id: i64,
        server_url: &str,
        oauth: Option<&McpServerOAuthSettings>,
    ) -> Result<Option<OAuthClientConfig>> {
        let Some(oauth) = oauth else {
            return Ok(None);
        };
        let (Some(token_endpoint), Some(client_id)) =
            (oauth.token_endpoint.clone(), oauth.client_id.clone())
        else {
            return Ok(None);
        };
        let client_secret = oauth
            .client_secret_encrypted
            .as_deref()
            .map(|value| {
                let encrypted = BASE64_STANDARD.decode(value).map_err(|e| {
                    AgentLoopError::store(format!("Invalid OAuth client secret encoding: {e}"))
                })?;
                self.decrypt(&encrypted, "OAuth client secret")
            })
            .transpose()?;
        Ok(Some(OAuthClientConfig {
            token_endpoint,
            client_id,
            client_secret,
            config_hash: mcp_oauth_config_hash(server_url, oauth),
            org_id,
        }))
    }

    async fn exchange_refresh(
        &self,
        config: OAuthClientConfig,
        grant: &McpRefreshGrant,
    ) -> std::result::Result<OAuthTokenResponse, OAuthRefreshError> {
        match self
            .oauth_refresh
            .exchange(OAuthRefreshRequest {
                token_endpoint: config.token_endpoint,
                client_id: config.client_id,
                client_secret: config.client_secret,
                refresh_token: grant.refresh_token.clone(),
                resource: Some(grant.resource.clone()),
                org_id: config.org_id,
            })
            .await
        {
            Ok(token) => Ok(token),
            Err(OAuthRefreshError::InvalidGrant) => Err(OAuthRefreshError::InvalidGrant),
            Err(OAuthRefreshError::Failed(status)) => {
                // Do not expose provider responses or credentials. Returning no
                // token preserves the existing connection_required behavior.
                tracing::warn!(%status, "MCP OAuth token refresh failed");
                Err(OAuthRefreshError::Failed(status))
            }
        }
    }

    fn expiry_from_response(token: &OAuthTokenResponse) -> Result<Option<DateTime<Utc>>> {
        token
            .expires_at()
            .map_err(|_| AgentLoopError::store("Invalid OAuth token lifetime"))
    }

    /// Single-flight one grant's refresh: the in-process mutex queues this
    /// replica's callers, and a polling advisory lock keeps another server
    /// replica from spending the same rotating refresh token at once (a
    /// provider can revoke a grant whose refresh token is replayed). The guard
    /// holds both until the refresh is persisted.
    async fn refresh_guard(&self, key: String) -> Result<RefreshGuard> {
        let lock = self
            .refresh_locks
            .get_with(key.clone(), || Arc::new(Mutex::new(())));
        let local = lock.lock_owned().await;
        let replica = self
            .db
            .database()
            .advisory_xact_lock_polling(
                "oauth_refresh",
                &key,
                crate::storage::repositories::ADVISORY_LOCK_WAIT,
            )
            .await
            .map_err(|e| AgentLoopError::store(format!("OAuth refresh lock: {e}")))?;
        Ok(RefreshGuard {
            _replica: replica,
            _local: local,
        })
    }

    async fn resolve_session_oauth_token(
        &self,
        session_id: SessionId,
        server_id: Uuid,
        credentials: McpOAuthSessionCredentialsRow,
    ) -> Result<Option<String>> {
        if self.runtime_subject(session_id).await? != credentials.actor_id {
            return Ok(None);
        }
        if !self.needs_refresh(credentials.expires_at_encrypted.as_deref())? {
            return self
                .decrypt(&credentials.access_token_encrypted, "OAuth access token")
                .map(Some);
        }

        let _guard = self
            .refresh_guard(format!("session:{session_id}:{server_id}"))
            .await?;

        // Re-read after taking the lock: another waiter may have refreshed it.
        let Some(credentials) = self
            .db
            .get_mcp_oauth_session_credentials(session_id, server_id)
            .await
            .map_err(|e| AgentLoopError::store(format!("Failed to resolve OAuth grant: {e}")))?
        else {
            return Ok(None);
        };
        if self.runtime_subject(session_id).await? != credentials.actor_id {
            return Ok(None);
        }
        if !self.needs_refresh(credentials.expires_at_encrypted.as_deref())? {
            return self
                .decrypt(&credentials.access_token_encrypted, "OAuth access token")
                .map(Some);
        }
        let Some(refresh_token_encrypted) = credentials.refresh_token_encrypted.as_deref() else {
            return Ok(None);
        };
        let refresh_token = self.decrypt(refresh_token_encrypted, "OAuth refresh token")?;
        let Some(config) = self.oauth_client_config(session_id, server_id).await? else {
            return Ok(None);
        };
        let Some(mut grant) = McpRefreshGrant::decode(&refresh_token, &config.config_hash) else {
            return Ok(None); // Legacy or changed config: reconnect, never guess an audience.
        };
        let Ok(token) = self.exchange_refresh(config, &grant).await else {
            return Ok(None);
        };
        if let Some(rotated) = &token.refresh_token {
            grant.refresh_token = rotated.clone();
        }
        let rotated_refresh = grant.encode();
        let expires_at = Self::expiry_from_response(&token)?;
        // THREAT[TM-TOOL-025]: replace the complete rotated grant in one
        // storage transaction before exposing the new access token.
        let persisted = self
            .db
            .rotate_runtime_session_grant(
                &credentials,
                UpsertMcpOAuthSessionCredentials {
                    actor_id: credentials.actor_id,
                    session_id,
                    server_id,
                    access_token_encrypted: self
                        .encryption
                        .encrypt_string(&token.access_token)
                        .map_err(|e| {
                            AgentLoopError::store(format!(
                                "Failed to encrypt OAuth access token: {e}"
                            ))
                        })?,
                    refresh_token_encrypted: Some(
                        self.encryption
                            .encrypt_string(&rotated_refresh)
                            .map_err(|e| {
                                AgentLoopError::store(format!(
                                    "Failed to encrypt OAuth refresh token: {e}"
                                ))
                            })?,
                    ),
                    expires_at_encrypted: expires_at
                        .map(|value| self.encryption.encrypt_string(&value.to_rfc3339()))
                        .transpose()
                        .map_err(|e| {
                            AgentLoopError::store(format!(
                                "Failed to encrypt OAuth token expiry: {e}"
                            ))
                        })?,
                },
            )
            .await
            .map_err(|e| {
                AgentLoopError::store(format!("Failed to persist refreshed OAuth grant: {e}"))
            })?;
        if !persisted {
            return Ok(None);
        }
        Ok(Some(token.access_token))
    }

    async fn resolve_identity_oauth_token(
        &self,
        scope: OAuthScope,
        server_id: Uuid,
        row: ActorConnectionRow,
    ) -> Result<Option<String>> {
        if !self.authorize_connection(scope, &row, None).await? {
            return Ok(None);
        }
        // A grant marked as needing sign-in produces nothing until someone
        // signs in again; the provider is not asked again (grant_health.rs).
        if grant_health::reconnect_mark(&row).is_some() {
            return Ok(None);
        }

        let Some(access_token_encrypted) = row.access_token_encrypted.as_deref() else {
            return Ok(None);
        };
        if row.connection_type != "oauth"
            || row
                .expires_at
                .is_none_or(|expiry| expiry > Utc::now() + OAUTH_REFRESH_SKEW)
        {
            return self
                .decrypt(access_token_encrypted, "OAuth access token")
                .map(Some);
        }

        let _guard = self
            .refresh_guard(format!("identity-connection:{}", row.id))
            .await?;
        let Some(row) = self
            .db
            .get_actor_connection(row.actor_id, &row.provider)
            .await
            .map_err(|e| AgentLoopError::store(format!("Failed to resolve identity grant: {e}")))?
        else {
            return Ok(None);
        };
        if grant_health::reconnect_mark(&row).is_some() {
            return Ok(None);
        }
        let Some(access_token_encrypted) = row.access_token_encrypted.as_deref() else {
            return Ok(None);
        };
        if row
            .expires_at
            .is_none_or(|expiry| expiry > Utc::now() + OAUTH_REFRESH_SKEW)
        {
            return self
                .decrypt(access_token_encrypted, "OAuth access token")
                .map(Some);
        }
        // Expired, and its refresh token cannot be used: no refresh token, a
        // legacy unbound one, or one bound to settings that changed since.
        // Never guess an audience; mark it so people are told (grant_health.rs).
        if let Some(reason) = self.unrenewable_reason(scope, server_id, &row).await? {
            self.mark_reconnect_required(&row, reason).await;
            return Ok(None);
        }
        let Some(refresh_token_encrypted) = row.refresh_token_encrypted.as_deref() else {
            return Ok(None);
        };
        let refresh_token = self.decrypt(refresh_token_encrypted, "OAuth refresh token")?;
        let config = match scope {
            OAuthScope::Session(session_id) => {
                self.oauth_client_config(session_id, server_id).await?
            }
            OAuthScope::Org(org_id) => self.oauth_client_config_in_org(org_id, server_id).await?,
        };
        let Some(config) = config else {
            return Ok(None);
        };
        let Some(mut grant) = McpRefreshGrant::decode(&refresh_token, &config.config_hash) else {
            return Ok(None);
        };
        let token = match self.exchange_refresh(config, &grant).await {
            Ok(token) => token,
            Err(OAuthRefreshError::InvalidGrant) => {
                self.mark_reconnect_required(&row, grant_health::reason::REFUSED)
                    .await;
                return Ok(None);
            }
            // Transient: the next use tries again.
            Err(OAuthRefreshError::Failed(_)) => return Ok(None),
        };
        if let Some(rotated) = &token.refresh_token {
            grant.refresh_token = rotated.clone();
        }
        let rotated_refresh = grant.encode();
        let fresh_access_token = token.access_token.clone();
        let updated = self
            .db
            .rotate_runtime_connection(
                access_token_encrypted,
                UpdateOAuthConnectionTokens {
                    connection_id: row.id,
                    access_token_encrypted: self
                        .encryption
                        .encrypt_string(&fresh_access_token)
                        .map_err(|e| {
                            AgentLoopError::store(format!(
                                "Failed to encrypt OAuth access token: {e}"
                            ))
                        })?,
                    refresh_token_encrypted: self
                        .encryption
                        .encrypt_string(&rotated_refresh)
                        .map_err(|e| {
                            AgentLoopError::store(format!(
                                "Failed to encrypt OAuth refresh token: {e}"
                            ))
                        })?,
                    expires_at: Self::expiry_from_response(&token)?,
                    scopes: token.scope,
                },
            )
            .await
            .map_err(|e| {
                AgentLoopError::store(format!("Failed to persist refreshed OAuth grant: {e}"))
            })?;
        if updated.is_none() {
            return Ok(None);
        }
        Ok(Some(fresh_access_token))
    }
}

impl DbConnectionResolver {
    /// The provider still owns identity selection and token minting. This adapter
    /// adds the common lifecycle/grant check at the point of each use.
    async fn authorize_connection(
        &self,
        scope: OAuthScope,
        row: &ActorConnectionRow,
        github: Option<&everruns_contracts::runtime::GitHubAccess>,
    ) -> Result<bool> {
        if self.authorize_own_connection(scope, row, github).await? {
            return Ok(true);
        }
        // An MCP sign-in lent by a starting agent (`lent_mcp_connection`) is
        // authorized as the lender's session, with no input of its own: the
        // helper's turn proves itself in `mcp_lender_of`. GitHub handles its
        // lender in `scoped_github_credential`.
        let OAuthScope::Session(session) = scope else {
            return Ok(false);
        };
        if github.is_some() || Self::parse_mcp_oauth_provider(&row.provider).is_none() {
            return Ok(false);
        }
        let Some(lender) = self.mcp_lender_of(session, row).await? else {
            return Ok(false);
        };
        let as_lender = Self {
            input_message_id: None,
            ..self.clone()
        };
        as_lender
            .authorize_own_connection(OAuthScope::Session(lender), row, None)
            .await
    }

    /// The starter session whose agent lends `row` to the helper `session`.
    async fn mcp_lender_of(
        &self,
        session: SessionId,
        row: &ActorConnectionRow,
    ) -> Result<Option<SessionId>> {
        use crate::domains::agents::helper_connections::{HelperConnectionKind, lenders};
        let Some((helper, _, _)) = self.service_actor(session).await? else {
            return Ok(None);
        };
        for lender in lenders(&self.db, &helper, HelperConnectionKind::Mcp)
            .await
            .map_err(|e| AgentLoopError::store(e.to_string()))?
        {
            let Some(agent) = lender.agent_id else {
                continue;
            };
            if self.agent_service_actor(lender.org_id, agent).await? == Some(row.actor_id) {
                return Ok(Some(lender.id));
            }
        }
        Ok(None)
    }

    async fn authorize_own_connection(
        &self,
        scope: OAuthScope,
        row: &ActorConnectionRow,
        github: Option<&everruns_contracts::runtime::GitHubAccess>,
    ) -> Result<bool> {
        use crate::domains::resource_access as access;
        use everruns_contracts::runtime::resource_access::*;
        let org_id = self.scope_org_id(scope).await?;
        let ctx = crate::domains::common::Ctx::minimal(
            everruns_core::Caller::internal(org_id),
            Arc::new(self.db.clone()),
            Some(Arc::new(self.encryption.clone())),
            Arc::new(everruns_core::DefaultPermissionResolver),
        );
        let record = match access::record(&ctx, row.id).await {
            Ok(r) => r,
            Err(_) => return Ok(false),
        };
        if record.kind != "connection" || record.revoked_at.is_some() {
            return Ok(false);
        }
        // Session-less cleanup/sync callers already supply an exact, validated
        // owner or immutable attachment. Keep that adapter's authority local;
        // it cannot be supplied by tool arguments or expanded into a session.
        let OAuthScope::Session(session) = scope else {
            return Ok(true);
        };
        let selected =
            access::usage(&record.usage).map_err(|e| AgentLoopError::store(e.to_string()))?;
        let actor = if let Some(input) = self.input_message_id {
            match access::actor(
                &ctx,
                everruns_contracts::runtime::credential_services::CredentialInvocation {
                    session_id: session,
                    input_message_id: input,
                },
                selected,
            )
            .await
            {
                Ok(a) => a,
                Err(_) => return Ok(false),
            }
        } else {
            if selected == CredentialUsage::User {
                return Ok(false);
            }
            let Some(s) = self
                .db
                .get_session(org_id, session)
                .await
                .map_err(|e| AgentLoopError::store(e.to_string()))?
            else {
                return Ok(false);
            };
            let agent = match s.agent_id {
                Some(a) => self
                    .db
                    .get_agent_config(org_id, a)
                    .await
                    .map_err(|e| AgentLoopError::store(e.to_string()))?
                    .filter(|a| a.status == "active"),
                None => None,
            };
            ResourceActor {
                org_id,
                session_id: session.uuid(),
                agent_id: agent.as_ref().map(|a| a.id.uuid()),
                actor_id: None,
                service_user_id: agent.and_then(|a| a.actor_id).map(|v| v.uuid()),
                usage: selected,
                private_access: false,
            }
        };
        if !access::permits_github(&ctx, &record, &actor, github)
            .await
            .map_err(|e| AgentLoopError::store(e.to_string()))?
        {
            return Ok(false);
        }
        // A selected shared installation remains subordinate to the exact org
        // link. Disconnecting or revoking that link blocks the next mint.
        if let Some(source) = row
            .provider_metadata
            .as_ref()
            .and_then(|m| m.get("org_connection_id"))
            .and_then(serde_json::Value::as_str)
        {
            let Ok(source) = Uuid::parse_str(source) else {
                return Ok(false);
            };
            let shared = match access::record(&ctx, source).await {
                Ok(r) => r,
                Err(_) => return Ok(false),
            };
            if shared.scope != "organization"
                || shared.kind != "connection"
                || !access::permits_github(&ctx, &shared, &actor, github)
                    .await
                    .map_err(|e| AgentLoopError::store(e.to_string()))?
            {
                return Ok(false);
            }
            let link = self
                .db
                .get_everruns_app_link(org_id, source)
                .await
                .map_err(|_| AgentLoopError::store("Shared installation lookup failed"))?;
            if link.is_none_or(|link| {
                link.installation_id != row.installation_id
                    || link.connection_type != row.connection_type
            }) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Token held by one selected connection row: GitHub installations mint a
    /// fresh installation token with the App their kind names, MCP OAuth grants
    /// refresh near expiry, everything else decrypts the stored token.
    async fn token_for_connection_row(
        &self,
        scope: OAuthScope,
        provider: &str,
        row: ActorConnectionRow,
    ) -> Result<Option<String>> {
        if !self.authorize_connection(scope, &row, None).await? {
            return Ok(None);
        }
        // GitHub mints with the App the connection's kind names, so the
        // trigger, the tools and the GitHub MCP all act as the same
        // installation.
        if provider == "github" {
            return self
                .scoped_github_token(scope, row, &crate::github_apps::TokenScope::default())
                .await;
        }
        if let Some(server) = Self::parse_mcp_oauth_provider(provider) {
            return self.resolve_identity_oauth_token(scope, server, row).await;
        }
        row.access_token_encrypted
            .as_deref()
            .map(|v| self.decrypt(v, "connection token"))
            .transpose()
    }

    async fn scope_org_id(&self, scope: OAuthScope) -> Result<i64> {
        match scope {
            OAuthScope::Org(org_id) => Ok(org_id),
            OAuthScope::Session(session) => Ok(self
                .db
                .get_session_unscoped(session)
                .await
                .map_err(|e| AgentLoopError::store(e.to_string()))?
                .ok_or_else(|| AgentLoopError::session_not_found(session))?
                .org_id),
        }
    }

    /// The connection provider a catalog preset names as its service credential
    /// (`service_connection_provider`, e.g. `github`). `None` when the preset
    /// names none and the ordinary MCP OAuth grant applies; `Some(None)` when it
    /// names one its URL may not receive, which fails closed.
    async fn connection_backing(
        &self,
        org_id: i64,
        server_id: Uuid,
    ) -> Result<Option<Option<String>>> {
        let Some(preset) = self
            .db
            .get_mcp_server(org_id, server_id)
            .await
            .map_err(|e| AgentLoopError::store(e.to_string()))?
        else {
            return Ok(None);
        };
        let Some(connection_provider) =
            McpServerService::settings_from_row(&preset).service_connection_provider
        else {
            return Ok(None);
        };
        // THREAT[TM-TOOL-059]: re-check the host on every resolution, so a
        // preset row edited outside the API cannot forward the connection.
        if !crate::domains::mcp_servers::connection_backed::token_may_reach(
            &connection_provider,
            &preset.url,
        ) {
            return Ok(Some(None));
        }
        Ok(Some(Some(connection_provider)))
    }

    /// Service credential for a catalog preset that names a connection provider:
    /// the token of that connection on the responding agent's service virtual
    /// user, so an agent with a GitHub App needs no second login for the GitHub
    /// MCP server. `None` when the preset names no provider and the ordinary MCP
    /// OAuth grant applies.
    async fn connection_backed_service_token(
        &self,
        session: SessionId,
        server_id: Uuid,
    ) -> Result<Option<Option<String>>> {
        let Some(s) = self
            .db
            .get_session_unscoped(session)
            .await
            .map_err(|e| AgentLoopError::store(e.to_string()))?
        else {
            return Ok(None);
        };
        let Some(backing) = self.connection_backing(s.org_id, server_id).await? else {
            return Ok(None);
        };
        let Some(connection_provider) = backing else {
            return Ok(Some(None));
        };
        let token = match self
            .service_connection(session, &connection_provider)
            .await?
        {
            Some(row) => {
                self.token_for_connection_row(
                    OAuthScope::Session(session),
                    &connection_provider,
                    row,
                )
                .await?
            }
            None => None,
        };
        Ok(Some(token))
    }
}

#[async_trait]
impl UserConnectionResolver for DbConnectionResolver {
    fn for_execution(&self, id: Uuid) -> Option<Arc<dyn UserConnectionResolver>> {
        Some(Arc::new(self.bound_to_input_message(id)))
    }
    async fn get_connection_token(
        &self,
        session: SessionId,
        provider: &str,
    ) -> Result<Option<String>> {
        let Some(row) = self.selected_connection(session, provider).await? else {
            return Ok(None);
        };
        self.token_for_connection_row(OAuthScope::Session(session), provider, row)
            .await
    }

    async fn get_github_token(
        &self,
        session: SessionId,
        access: &everruns_contracts::runtime::GitHubAccess,
    ) -> Result<Option<everruns_contracts::runtime::McpResolvedCredential>> {
        self.github_token(session, access).await
    }

    async fn get_github_token_for_owner(
        &self,
        org_id: i64,
        owner: Uuid,
        access: &everruns_contracts::runtime::GitHubAccess,
    ) -> Result<Option<String>> {
        self.github_token_for_owner(org_id, owner, access).await
    }

    async fn get_github_token_for_connection(
        &self,
        org_id: i64,
        owner: Uuid,
        connection_id: Uuid,
        access: &everruns_contracts::runtime::GitHubAccess,
    ) -> Result<Option<String>> {
        self.github_token_for_connection(org_id, owner, connection_id, access)
            .await
    }

    async fn get_sandbox_connection_token(
        &self,
        session_id: SessionId,
        provider: &str,
        credential: &everruns_contracts::session_sandbox::SessionSandboxCredential,
    ) -> Result<Option<String>> {
        use everruns_contracts::session_sandbox::SessionSandboxCredentialSource;
        let Some(org_id) = self
            .db
            .get_session_organization_id(session_id)
            .await
            .map_err(|e| AgentLoopError::store(e.to_string()))?
        else {
            return Ok(None);
        };
        // THREAT[TM-DAYTONA-013]: raw capability IDs are not authority to
        // decrypt grants. Only the Session's immutable, server-resolved
        // Sandbox Template can authorize a provider and exact credential.
        let Some(sandbox) = self
            .db
            .get_primary_sandbox(session_id)
            .await
            .map_err(|e| AgentLoopError::store(e.to_string()))?
        else {
            return Ok(None);
        };
        if sandbox.spec.target.kind
            != crate::domains::sandbox_templates::record::SandboxTargetKind::Managed
            || sandbox.spec.target.provider.as_deref() != Some(provider)
            || &sandbox.spec.target.credential != credential
        {
            return Ok(None);
        }
        let Some(owner) = credential.actor_id else {
            return Ok(None);
        };
        let Some(identity) = self
            .db
            .get_actor(org_id, ActorId::from_uuid(owner))
            .await
            .map_err(|e| AgentLoopError::store(e.to_string()))?
        else {
            return Ok(None);
        };
        if identity.status != "active" {
            return Ok(None);
        }
        match credential.source {
            SessionSandboxCredentialSource::None | SessionSandboxCredentialSource::Platform => {
                Ok(None)
            }
            SessionSandboxCredentialSource::SessionUser | SessionSandboxCredentialSource::Agent => {
                if credential.connection_id.is_some() {
                    return Ok(None);
                }
                self.get_connection_token_for_user(owner, provider).await
            }
            SessionSandboxCredentialSource::Organization => {
                let Some(connection_id) = credential.connection_id else {
                    return Ok(None);
                };
                let Some(connection) = self
                    .db
                    .get_organization_connection(org_id, connection_id)
                    .await
                    .map_err(|e| AgentLoopError::store(e.to_string()))?
                else {
                    return Ok(None);
                };
                if connection.actor_id.uuid() != owner || connection.provider != provider {
                    return Ok(None);
                }
                connection
                    .access_token_encrypted
                    .as_deref()
                    .map(|value| self.decrypt(value, "connection token"))
                    .transpose()
            }
        }
    }

    async fn get_connection_token_for_connection(
        &self,
        connection_id: Uuid,
        actor_id: Uuid,
        provider: &str,
    ) -> Result<Option<String>> {
        let row = self
            .db
            .get_actor_connection_by_id(ActorId::from_uuid(actor_id), connection_id, provider)
            .await
            .map_err(|e| AgentLoopError::store(e.to_string()))?;
        row.and_then(|row| row.access_token_encrypted)
            .as_deref()
            .map(|value| self.decrypt(value, "connection token"))
            .transpose()
    }
    async fn get_mcp_connection_token(
        &self,
        session: SessionId,
        provider: &str,
        acts_as: everruns_core::McpServerActsAs,
    ) -> Result<Option<String>> {
        let Some(server) = Self::parse_mcp_oauth_provider(provider) else {
            return Ok(None);
        };
        let row = match acts_as {
            everruns_core::McpServerActsAs::None => return Ok(None),
            // The person's grant, else the agent's; callers that need to know
            // which one answered use `get_mcp_connection_credential`.
            everruns_core::McpServerActsAs::UserOrService => {
                return Ok(self
                    .get_mcp_connection_credential(session, provider, acts_as)
                    .await?
                    .map(|credential| credential.token));
            }
            everruns_core::McpServerActsAs::Service => {
                if let Some(token) = self
                    .connection_backed_service_token(session, server)
                    .await?
                {
                    return Ok(token);
                }
                self.service_connection(session, provider).await?
            }
            everruns_core::McpServerActsAs::User => {
                let Some(id) = self.runtime_subject(session).await? else {
                    return Ok(None);
                };
                if let Some(grant) = self
                    .db
                    .get_mcp_oauth_session_credentials(session, server)
                    .await
                    .map_err(|e| AgentLoopError::store(e.to_string()))?
                    && grant.actor_id == Some(id)
                {
                    return self
                        .resolve_session_oauth_token(session, server, grant)
                        .await;
                }
                self.db
                    .get_actor_connection(id, provider)
                    .await
                    .map_err(|e| AgentLoopError::store(e.to_string()))?
            }
        };
        match row {
            Some(row) => {
                self.resolve_identity_oauth_token(OAuthScope::Session(session), server, row)
                    .await
            }
            None => Ok(None),
        }
    }

    async fn invalidate_mcp_connection(
        &self,
        session_id: SessionId,
        provider: &str,
        acts_as: everruns_core::McpServerActsAs,
        rejected_credential_fingerprint: &str,
    ) -> Result<()> {
        if acts_as != everruns_core::McpServerActsAs::Service {
            return Ok(());
        }
        let Some(server_id) = Self::parse_mcp_oauth_provider(provider) else {
            return Ok(());
        };
        let session = self
            .db
            .get_session_unscoped(session_id)
            .await
            .map_err(|e| AgentLoopError::store(format!("Failed to resolve OAuth session: {e}")))?;
        let Some(session) = session else {
            return Ok(());
        };
        if self
            .db
            .get_mcp_server(session.org_id, server_id)
            .await
            .map_err(|e| AgentLoopError::store(format!("Failed to resolve OAuth server: {e}")))?
            .is_none()
        {
            return Ok(());
        }
        let agent_id = match self.input_message_id {
            Some(message) => self
                .db
                .runtime_invocation_responder(session_id, message)
                .await
                .map_err(|e| AgentLoopError::store(e.to_string()))?
                .map(everruns_contracts::typed_id::AgentId::from_uuid),
            None => session.agent_id,
        };
        let Some(agent_id) = agent_id else {
            return Ok(());
        };
        let row = self.service_connection(session_id, provider).await?;
        let Some(row) = row else {
            return Ok(());
        };
        let Some(access_token_encrypted) = row.access_token_encrypted.as_deref() else {
            return Ok(());
        };
        let access_token = self.decrypt(access_token_encrypted, "OAuth access token")?;
        if everruns_internal_protocol::credential_fingerprint(&access_token)
            != rejected_credential_fingerprint
        {
            return Ok(());
        }

        // A first rejection forces a refresh on the next use when the grant
        // can be renewed; a second one soon after (the refresh did not help),
        // or one the grant cannot recover from, marks it as needing sign-in.
        // The row is kept either way (grant_health.rs).
        let force_refresh = !grant_health::rejected_recently(&row, Utc::now())
            && self
                .unrenewable_reason(OAuthScope::Session(session_id), server_id, &row)
                .await?
                .is_none();
        self.db
            .invalidate_mcp_service_connection_if_access_token_matches(
                row.actor_id,
                provider,
                access_token_encrypted,
                session.org_id,
                server_id,
                agent_id.uuid(),
                force_refresh,
            )
            .await
            .map_err(|e| {
                AgentLoopError::store(format!("Failed to invalidate MCP service connection: {e}"))
            })?;
        Ok(())
    }

    async fn get_service_api_key_connection(
        &self,
        session: SessionId,
        provider: &str,
    ) -> Result<Option<everruns_contracts::runtime::ServiceApiKeyConnection>> {
        // MCP grants keep their attachment-scoped path.
        if Self::parse_mcp_oauth_provider(provider).is_some() {
            return Ok(None);
        }
        let Some(row) = self.service_connection(session, provider).await? else {
            return Ok(None);
        };
        if row.connection_type != "api_key" {
            return Ok(None);
        }
        let Some(api_key) = row
            .access_token_encrypted
            .as_deref()
            .map(|v| self.decrypt(v, "connection token"))
            .transpose()?
        else {
            return Ok(None);
        };
        Ok(Some(everruns_contracts::runtime::ServiceApiKeyConnection {
            api_key,
            metadata: row.provider_metadata,
        }))
    }
    async fn get_connection_user(&self, s: SessionId, p: &str) -> Result<Option<Uuid>> {
        if let Some(server) = Self::parse_mcp_oauth_provider(p)
            && let Some(subject) = self.runtime_subject(s).await?
            && let Some(grant) = self
                .db
                .get_mcp_oauth_session_credentials(s, server)
                .await
                .map_err(|e| AgentLoopError::store(e.to_string()))?
            && grant.actor_id == Some(subject)
        {
            // PACT grants belong to this invocation's user without a persistent
            // connection. Discovery must cache their tools under the same user
            // whose token get_mcp_connection_token resolves.
            return Ok(Some(subject.uuid()));
        }
        Ok(self
            .selected_connection(s, p)
            .await?
            .map(|r| r.actor_id.uuid()))
    }
    async fn get_connection_metadata(
        &self,
        s: SessionId,
        p: &str,
    ) -> Result<Option<serde_json::Value>> {
        Ok(self
            .selected_connection(s, p)
            .await?
            .and_then(|r| r.provider_metadata))
    }

    async fn get_connection_token_for_user(
        &self,
        user_id: Uuid,
        provider: &str,
    ) -> Result<Option<String>> {
        // GitHub App path: mint a fresh installation token for the specific user connection.
        if provider == "github"
            && let Some(ref minter) = self.github_app
        {
            let installation_id = self
                .db
                .get_installation_id_for_user(user_id, provider)
                .await
                .map_err(|e| {
                    AgentLoopError::store(format!(
                        "Failed to resolve GitHub installation for cleanup: {e}"
                    ))
                })?;

            if let Some(id) = installation_id {
                let token = minter.mint_token(id).await.map_err(AgentLoopError::store)?;
                return Ok(Some(token));
            }
        }

        let encrypted = self
            .db
            .get_connection_token_for_user(user_id, provider)
            .await
            .map_err(|e| AgentLoopError::store(format!("Failed to resolve connection: {e}")))?;

        match encrypted {
            Some(blob) => {
                let token = self.encryption.decrypt_to_string(&blob).map_err(|e| {
                    AgentLoopError::store(format!("Failed to decrypt connection token: {e}"))
                })?;
                Ok(Some(token))
            }
            None => Ok(None),
        }
    }
}

/// Resolver used when encryption is not configured (notably dev mode).
///
/// Returns `None` for every lookup. Without encryption we cannot decrypt
/// stored connection tokens, so behaving as if no connections exist is the
/// only safe option. Tools that need a connection should surface their own
/// "not connected" guidance rather than panicking at the trait boundary.
#[derive(Clone, Default)]
pub struct NoopConnectionResolver;

#[async_trait]
impl UserConnectionResolver for NoopConnectionResolver {
    async fn get_connection_token(
        &self,
        _session_id: SessionId,
        _provider: &str,
    ) -> Result<Option<String>> {
        Ok(None)
    }
}

#[cfg(test)]
mod tests;
