// Built-in authentication backend (JWT + password + OAuth + personal access tokens)
// Decision: Default for OSS. All existing behavior preserved.
// Decision: personal access token auth cache is write-only for now. Read-through
// caching of AuthUser introduced a TOCTOU authorization window for token expiry and
// membership/role changes. We keep inserts + invalidation hooks so follow-up
// work can safely reintroduce cache reads with fresh-state guarantees.

use crate::domains::organizations::record::OrgMembership;
use async_trait::async_trait;
use axum::Router;
use everruns_contracts::error_causes::WithCauses as _;
use everruns_core::OrgRole;
use everruns_core::host::HostComposition;
use moka::future::Cache;
use std::sync::Arc;
use std::time::Duration;
use uuid::Uuid;

use super::backend::AuthBackend;
use super::config::AuthConfig;
use super::jwt::JwtService;
use super::mcp_grant_guard::McpGrantGuard;
use super::middleware::{AuthError, AuthMethod, AuthUser};
use super::personal_access_token::{
    ValidatedPersonalAccessToken, hash_personal_access_token, is_valid_personal_access_token_format,
};
use super::rate_limit::AuthRateLimiter;
use super::routes::{self, AuthConfigResponse};
use crate::storage::StorageBackend;
use crate::valkey::ValkeyClient;

/// TTL for cached personal access token auth results.
const PAT_CACHE_TTL: Duration = Duration::from_secs(300); // 5 minutes

/// Max entries in the personal access token auth cache.
const PAT_CACHE_MAX_CAPACITY: u64 = 10_000;

/// Built-in authentication backend (JWT + password + OAuth + personal access tokens).
/// This is the default for OSS deployments.
///
/// HARNESS-SEED SAFETY NET:
/// When default-org auto-join is enabled, `register` and `oauth_callback`
/// add new users to `DEFAULT_ORG_ID`.
/// Startup [`crate::setup::seed::prepare_seed_task`] provisions that org's identities
/// and harnesses before serving. The signup safety net still repairs missing
/// harnesses using the operator-composed set, without relying on background
/// catalog seeding or a completely provisioned database.
///
/// PR #1462 removed an earlier safety-net call that used
/// `oss_built_in_harnesses()`, because that could override an operator's
/// custom harness set. The fix is to keep the safety net but drive it from
/// the operator-composed `built_in_harnesses` set owned by this backend
/// (EVE-881: the templates moved off `HostComposition` into server
/// composition; `ServerAppBuilder` threads its resolved set in via
/// [`BuiltinAuthBackend::with_built_in_harnesses`]).
#[derive(Clone)]
pub struct BuiltinAuthBackend {
    pub config: AuthConfig,
    pub jwt_service: Arc<JwtService>,
    pub db: Arc<StorageBackend>,
    pub rate_limiter: AuthRateLimiter,
    /// Platform definition (capability surface, built-in provisioning).
    pub host_composition: Arc<HostComposition>,
    /// System email sender for account emails (verification, recovery,
    /// anti-enumeration notices). Server composition threads the operator's
    /// sender in via [`BuiltinAuthBackend::with_email_sender`] (EVE-879);
    /// defaults to the environment-configured sender.
    pub email_sender: Arc<dyn crate::records::email::EmailSender>,
    /// Operator-composed built-in harness set. Used by the signup safety-net
    /// in `register` / `oauth_callback` so a pre-seed signup still lands in
    /// an org with the correct (operator-chosen) harnesses.
    pub built_in_harnesses: Arc<Vec<crate::domains::harnesses::record::BuiltInHarnessDefinition>>,
    /// In-process cache: token_hash -> AuthUser (including its parsed
    /// `pat_scope`; scopes are immutable after creation, so nothing to
    /// invalidate). Avoids 4 sequential DB queries per token request.
    personal_access_token_cache: Cache<String, AuthUser>,
    /// Rejects MCP tokens whose grant was revoked (connected AI clients).
    mcp_grant_guard: McpGrantGuard,
    /// Fetches MCP clients' metadata documents, keys and logos (CIMD).
    client_documents: Arc<dyn super::mcp_oauth::cimd::ClientDocumentFetcher>,
    /// Single use of MCP clients' `private_key_jwt` assertions.
    client_assertion_replay: crate::channels::a2a::signing::A2aReplayStore,
}

fn build_personal_access_token_cache() -> Cache<String, AuthUser> {
    Cache::builder()
        .max_capacity(PAT_CACHE_MAX_CAPACITY)
        .time_to_live(PAT_CACHE_TTL)
        .build()
}

/// Strip the API prefix from the base URL to recover the public root origin.
/// Used by MCP metadata endpoints and the MCP 401 `WWW-Authenticate` header
/// so clients can locate `/.well-known/oauth-protected-resource/mcp` (RFC 9728
/// §3.1 path-derived for the `/mcp` resource), and by the URL mode elicitation
/// pages that hang off the same root. `pub` so test harnesses can wire the
/// routes exactly as `app_builder` does.
pub fn root_url_from_api_base(api_base_url: &str) -> String {
    let trimmed = api_base_url.trim_end_matches('/');
    if let Ok(api_prefix) = std::env::var("API_PREFIX") {
        let api_prefix = api_prefix.trim_end_matches('/');
        if !api_prefix.is_empty() && trimmed.ends_with(api_prefix) {
            return trimmed[..trimmed.len() - api_prefix.len()].to_string();
        }
    }
    trimmed.strip_suffix("/api").unwrap_or(trimmed).to_string()
}

fn platform_user_from_roles(roles: &[String]) -> bool {
    roles.iter().any(|role| role == "admin")
}

impl BuiltinAuthBackend {
    /// Create with in-memory rate limiting (per-instance).
    pub fn new(
        config: AuthConfig,
        db: Arc<StorageBackend>,
        host_composition: Arc<HostComposition>,
    ) -> Self {
        let jwt_service = Arc::new(JwtService::new(config.jwt.clone()));
        Self {
            config,
            jwt_service,
            rate_limiter: AuthRateLimiter::new(),
            host_composition,
            email_sender: crate::platform::system_email_sender(),
            built_in_harnesses: Arc::new(crate::platform::oss_built_in_harnesses()),
            personal_access_token_cache: build_personal_access_token_cache(),
            mcp_grant_guard: McpGrantGuard::new(db.clone()),
            client_documents: Arc::new(super::mcp_oauth::cimd::SafeClientDocumentFetcher::default()),
            client_assertion_replay: crate::channels::a2a::signing::A2aReplayStore::in_memory(),
            db,
        }
    }

    /// Replace the built-in harness set used by the signup safety net.
    /// `ServerAppBuilder` calls this with its resolved (operator-chosen) set.
    pub fn with_built_in_harnesses(
        mut self,
        built_in_harnesses: Arc<Vec<crate::domains::harnesses::record::BuiltInHarnessDefinition>>,
    ) -> Self {
        self.built_in_harnesses = built_in_harnesses;
        self
    }

    /// Replace the system email sender used for account emails (EVE-879).
    /// `ServerAppBuilder` calls this with its composed sender.
    pub fn with_email_sender(
        mut self,
        email_sender: Arc<dyn crate::records::email::EmailSender>,
    ) -> Self {
        self.email_sender = email_sender;
        self
    }

    /// Replace how MCP client metadata documents, keys and logos are fetched.
    /// Tests use this to serve documents without network access.
    pub fn with_client_document_fetcher(
        mut self,
        fetcher: Arc<dyn super::mcp_oauth::cimd::ClientDocumentFetcher>,
    ) -> Self {
        self.client_documents = fetcher;
        self
    }

    /// Create with Valkey-backed distributed rate limiting.
    pub fn with_valkey(
        config: AuthConfig,
        db: Arc<StorageBackend>,
        host_composition: Arc<HostComposition>,
        valkey: ValkeyClient,
    ) -> Self {
        let jwt_service = Arc::new(JwtService::new(config.jwt.clone()));
        Self {
            config,
            jwt_service,
            rate_limiter: AuthRateLimiter::with_valkey(valkey.clone()),
            host_composition,
            email_sender: crate::platform::system_email_sender(),
            built_in_harnesses: Arc::new(crate::platform::oss_built_in_harnesses()),
            personal_access_token_cache: build_personal_access_token_cache(),
            mcp_grant_guard: McpGrantGuard::new(db.clone()),
            client_documents: Arc::new(super::mcp_oauth::cimd::SafeClientDocumentFetcher::default()),
            client_assertion_replay: crate::channels::a2a::signing::A2aReplayStore::with_valkey(
                valkey,
            ),
            db,
        }
    }

    /// Invalidate all cached personal access token entries (e.g. after user/org updates).
    pub fn invalidate_all_personal_access_token_cache(&self) {
        self.personal_access_token_cache.invalidate_all();
    }

    /// Entry count in the cache (for testing/metrics).
    #[cfg(test)]
    pub fn personal_access_token_cache_entry_count(&self) -> u64 {
        self.personal_access_token_cache.entry_count()
    }

    /// Validate personal access token against DB (4 sequential queries).
    async fn validate_personal_access_token_from_db(
        &self,
        token_hash: &str,
    ) -> Result<AuthUser, AuthError> {
        let token_row = self
            .db
            .get_personal_access_token_by_hash(token_hash)
            .await
            .map_err(|e| {
                tracing::error!(error = %e.with_causes(), "Failed to fetch personal access token");
                AuthError::unavailable("Failed to validate personal access token")
            })?
            .ok_or_else(|| AuthError::unauthorized("Invalid personal access token"))?;

        // THREAT[TM-AUTH-032]: anonymous-admin PATs minted under AUTH_MODE=none
        // must never authenticate after the deployment enables auth, even if a
        // seed pass has not yet deleted the row.
        if token_row.user_id == crate::domains::organizations::record::ANONYMOUS_USER_ID {
            return Err(AuthError::unauthorized("Invalid personal access token"));
        }

        // Check if expired
        let validated_token = ValidatedPersonalAccessToken {
            token_id: token_row.id,
            user_id: token_row.user_id,
            name: token_row.name.clone(),
            scopes: serde_json::from_value(token_row.scopes.clone()).unwrap_or_default(),
            expires_at: token_row.expires_at,
        };

        if validated_token.is_expired() {
            return Err(AuthError::unauthorized("Personal access token expired"));
        }

        // Update last used timestamp (fire and forget)
        let db = self.db.clone();
        let token_id = token_row.id;
        tokio::spawn(async move {
            let _ = db.update_personal_access_token_last_used(token_id).await;
        });

        // Fetch user info
        let user = self
            .db
            .get_user(token_row.user_id)
            .await
            .map_err(|e| {
                tracing::error!(error = %e.with_causes(), "Failed to fetch user for personal access token");
                AuthError::unavailable("Failed to validate personal access token")
            })?
            .ok_or_else(|| AuthError::unauthorized("User not found for personal access token"))?;

        let roles: Vec<String> = serde_json::from_value(user.roles.clone()).unwrap_or_default();

        // Fetch all user's organizations (same as JWT auth)
        let user_orgs = self
            .db
            .list_user_organizations(user.id)
            .await
            .map_err(|e| {
                tracing::error!(error = %e.with_causes(), "Failed to fetch orgs for personal access token user");
                AuthError::unavailable("Failed to validate personal access token")
            })?;

        let organizations: Vec<OrgMembership> = user_orgs
            .into_iter()
            .map(|o| OrgMembership {
                org_id: o.org_id,
                public_id: o.public_id,
                name: o.name,
                role: o.role.parse::<OrgRole>().unwrap_or(OrgRole::Member),
            })
            .collect();

        Ok(AuthUser {
            mcp_client: None,
            id: user.id,
            email: user.email,
            name: user.name,
            is_platform_user: platform_user_from_roles(&roles),
            roles,
            auth_method: AuthMethod::PersonalAccessToken,
            organizations,
            // Parsed from the raw column, fail-closed: a value that is not
            // exactly `["*"]` or only `read` is in scope for no route.
            pat_scope: Some(super::pat_scope::PatScope::parse_stored(&token_row.scopes)),
        })
    }
}

impl BuiltinAuthBackend {
    /// Build an `AuthUser` from validated JWT claims, enforcing that the subject
    /// user still exists and loading current org memberships from the DB.
    ///
    /// Shared by [`validate_token`](AuthBackend::validate_token) (regular access
    /// tokens) and [`validate_mcp_token`](AuthBackend::validate_mcp_token)
    /// (MCP-scoped tokens). `auth_method` distinguishes the two so downstream
    /// extractors and audit can tell an MCP-resource caller apart.
    /// Narrow an MCP caller to what its grant and its organizations allow:
    /// read-only grants act as a read-only token, and organizations the
    /// person did not select, or whose admins refuse the client, drop out of
    /// the memberships every `/mcp` org lookup reads
    /// (knowledge/integrations/mcp-connected-clients.md).
    async fn limit_to_grant(
        &self,
        user: &mut AuthUser,
        client: &super::mcp_attribution::McpClientAttribution,
        client_source: &str,
        access: super::mcp_grant_guard::GrantAccess,
    ) -> Result<(), AuthError> {
        if access.read_only {
            user.pat_scope = Some(super::pat_scope::PatScope::Read);
        }
        if let Some(allowed) = &access.allowed_org_ids {
            user.organizations
                .retain(|org| allowed.contains(&org.org_id));
        }
        let org_ids: Vec<i64> = user.organizations.iter().map(|org| org.org_id).collect();
        let refusals = self
            .mcp_grant_guard
            .org_refusals(
                client.grant_id,
                user.id,
                &client.client_id,
                client_source,
                &org_ids,
            )
            .await?;
        if !refusals.is_empty() {
            user.organizations
                .retain(|org| !refusals.iter().any(|(id, _)| *id == org.org_id));
        }
        Ok(())
    }

    async fn auth_user_from_claims(
        &self,
        claims: super::jwt::AccessTokenClaims,
        auth_method: AuthMethod,
    ) -> Result<AuthUser, AuthError> {
        let user_id = Uuid::parse_str(&claims.sub)
            .map_err(|_| AuthError::unauthorized("Invalid user ID in token"))?;

        // Enforce subject user still exists. Deleted users must not remain authenticated
        // with previously issued JWTs until token expiry.
        let user = self.db.get_user(user_id).await.map_err(|e| {
            tracing::error!(error = %e.with_causes(), "Failed to fetch JWT user");
            AuthError::unavailable("Failed to validate token user")
        })?;
        let Some(user) = user else {
            tracing::warn!(user_id = %user_id, "JWT subject user not found");
            return Err(AuthError::unauthorized("Invalid or expired token"));
        };

        // Fetch real organization memberships for the user. A zero-org user must
        // stay zero-org so onboarding can create an isolated tenant-owned org.
        let organizations = fetch_user_organizations(&self.db, user_id).await?;

        let roles: Vec<String> = serde_json::from_value(user.roles).map_err(|e| {
            tracing::error!(user_id = %user_id, error = %e.with_causes(), "Failed to decode JWT user roles");
            AuthError::unauthorized("Failed to validate token user")
        })?;
        let is_platform_user = platform_user_from_roles(&roles);

        // EVE-715: derive identity fields (name, email) from the freshly-loaded DB
        // user row rather than the JWT claims. Profile updates write the DB but do
        // not mint a new token, so claim-sourced values go stale until re-login.
        // The PAT and caller-resolution paths already read fresh; this keeps the
        // JWT/MCP paths consistent (and complements EVE-703's DB-sourced roles).
        Ok(AuthUser {
            mcp_client: None,
            id: user_id,
            email: user.email,
            name: user.name,
            roles,
            is_platform_user,
            auth_method,
            organizations,
            pat_scope: None,
        })
    }
}

#[async_trait]
impl AuthBackend for BuiltinAuthBackend {
    async fn validate_token(&self, token: &str) -> Result<AuthUser, AuthError> {
        // `validate_access_token` rejects `mcp_access` tokens, so an MCP-scoped
        // token cannot authenticate the general `/api/*` surface (TM-MCP-006).
        let claims = self.jwt_service.validate_access_token(token).map_err(|e| {
            tracing::debug!(error = %e.with_causes(), "JWT validation failed");
            AuthError::unauthorized("Invalid or expired token")
        })?;

        self.auth_user_from_claims(claims, AuthMethod::Jwt).await
    }

    async fn validate_mcp_token(
        &self,
        token: &str,
        expected_resource: &str,
    ) -> Result<AuthUser, AuthError> {
        // THREAT[TM-MCP-006]: accept only resource-bound `mcp_access` tokens here.
        // `validate_mcp_access_token` rejects regular session/access tokens and
        // tokens bound to a different audience, so the `/mcp` endpoint cannot be
        // entered with a full-API token and an `/mcp` token cannot escape to the
        // REST API.
        let claims = self
            .jwt_service
            .validate_mcp_access_token(token, expected_resource)
            .map_err(|e| {
                tracing::debug!(error = %e.with_causes(), "MCP JWT validation failed");
                AuthError::unauthorized("Invalid or expired MCP token")
            })?;
        // A token minted under a grant stops working once the user revokes
        // that client (cached ~30s; fails closed on lookup errors).
        let access = self.mcp_grant_guard.check(&claims).await?;

        let client = match (&claims.client_id, claims.grant_id) {
            (Some(client_id), Some(grant_id)) => {
                let row = self
                    .db
                    .get_oauth_client_by_client_id(client_id)
                    .await
                    .map_err(|_| AuthError::unavailable("Could not load MCP client"))?
                    .ok_or_else(|| AuthError::unauthorized("Invalid MCP client"))?;
                // The operator's policy applies to clients approved before it
                // was tightened, too.
                if super::mcp_client_policy::instance().refusal(&row).is_some() {
                    return Err(AuthError::unauthorized(
                        "This AI client is not allowed on this server",
                    ));
                }
                Some((
                    super::mcp_attribution::McpClientAttribution {
                        client_id: client_id.clone(),
                        grant_id,
                        client_name: row.client_name.clone(),
                    },
                    row.source,
                ))
            }
            _ => None,
        };
        let mut user = self.auth_user_from_claims(claims, AuthMethod::Mcp).await?;
        if let (Some((attribution, source)), Some(access)) = (&client, access) {
            self.limit_to_grant(&mut user, attribution, source, access)
                .await?;
        }
        user.mcp_client = client.map(|(attribution, _)| attribution);
        Ok(user)
    }

    async fn validate_personal_access_token(&self, token: &str) -> Result<AuthUser, AuthError> {
        if !is_valid_personal_access_token_format(token) {
            return Err(AuthError::unauthorized(
                "Invalid personal access token format",
            ));
        }

        let token_hash = hash_personal_access_token(token);

        // Security: always validate against DB to enforce real-time token expiry
        // and org membership/role changes.
        let auth_user = self
            .validate_personal_access_token_from_db(&token_hash)
            .await?;

        // Populate cache
        self.personal_access_token_cache
            .insert(token_hash, auth_user.clone())
            .await;

        Ok(auth_user)
    }

    fn auth_routes(&self) -> Option<Router> {
        let auth_routes = super::dbsc::mount(routes::routes(self.clone()), self.clone());
        let auth_state =
            super::middleware::AuthState::new(self.config.clone(), Arc::new(self.clone()));
        let api_base_url = self.config.base_url.trim_end_matches('/').to_string();
        let cli_state = super::cli_auth::CliAuthState {
            db: self.db.clone(),
            auth: auth_state,
            frontend_url: self.config.frontend_url.clone(),
            login_origin: self.config.login_origin.clone(),
            base_url: api_base_url,
        };
        let cli_routes = super::cli_auth::cli_auth_routes(cli_state);
        Some(auth_routes.merge(cli_routes))
    }

    fn on_personal_access_token_deleted(&self) {
        self.invalidate_all_personal_access_token_cache();
    }

    async fn on_mcp_grant_revoked(&self, grant_id: Uuid) {
        self.mcp_grant_guard.forget(grant_id).await;
    }

    async fn on_mcp_client_policy_changed(&self) {
        self.mcp_grant_guard.forget_org_refusals();
    }

    fn public_routes(&self) -> Option<Router> {
        let auth_state =
            super::middleware::AuthState::new(self.config.clone(), Arc::new(self.clone()));
        let api_base_url = self.config.base_url.trim_end_matches('/').to_string();
        let cli_state = super::cli_auth::CliAuthState {
            db: self.db.clone(),
            auth: auth_state.clone(),
            frontend_url: self.config.frontend_url.clone(),
            login_origin: self.config.login_origin.clone(),
            base_url: api_base_url.clone(),
        };
        let mcp_oauth_state = super::mcp_oauth::McpOAuthState {
            db: self.db.clone(),
            auth: auth_state,
            jwt_service: self.jwt_service.clone(),
            issuer_url: root_url_from_api_base(&api_base_url),
            frontend_url: self.config.frontend_url.clone(),
            login_origin: self.config.login_origin.clone(),
            rate_limiter: self.rate_limiter.clone(),
            client_documents: self.client_documents.clone(),
            client_assertion_replay: self.client_assertion_replay.clone(),
        };
        Some(
            super::cli_auth::cli_auth_public_routes(cli_state)
                .merge(super::mcp_oauth::mcp_oauth_routes(mcp_oauth_state)),
        )
    }

    fn auth_config_response(&self) -> AuthConfigResponse {
        AuthConfigResponse {
            mode: self.config.mode.as_str().to_string(),
            login_origin: self.config.login_origin.clone(),
            password_auth_enabled: self.config.password_auth_enabled(),
            oauth_providers: super::routes::oauth_providers(&self.config),
            oidc_name: super::routes::oidc_name(&self.config),
            signup_enabled: self.config.signup_enabled(),
            signup_email_confirm: self.config.signup_email_confirm,
            captcha: None,
        }
    }
}

/// Fetch organization memberships for a user
pub(super) async fn fetch_user_organizations(
    db: &StorageBackend,
    user_id: Uuid,
) -> Result<Vec<OrgMembership>, AuthError> {
    let org_rows = db.list_user_organizations(user_id).await.map_err(|e| {
        tracing::error!(error = %e.with_causes(), "Failed to fetch user organizations");
        AuthError::unavailable("Failed to fetch organizations")
    })?;

    Ok(org_rows
        .into_iter()
        .map(|row| OrgMembership {
            org_id: row.org_id,
            public_id: row.public_id,
            name: row.name,
            role: row.role.parse::<OrgRole>().unwrap_or(OrgRole::Member),
        })
        .collect())
}

#[cfg(test)]
mod tests {
    // Regression tests for the fix that dropped read-through API-key caching.
    // See fix(auth): always revalidate API keys against DB (#1532). These tests
    // lock in that `validate_api_key` goes to the DB on every call, so revoked
    // keys and stale user state cannot re-authenticate via the in-process cache.
    mod revalidation {
        use super::super::super::backend::AuthBackend;
        use super::super::*;
        use crate::storage::StorageBackend;
        use crate::storage::{CreatePersonalAccessTokenRow, CreateUserRow, UpdateUser};

        async fn seed_user_with_key(
            db: &Arc<StorageBackend>,
            email: &str,
            name: &str,
        ) -> (uuid::Uuid, uuid::Uuid, String) {
            let user = db
                .create_user(CreateUserRow {
                    email: email.to_string(),
                    name: name.to_string(),
                    avatar_url: None,
                    roles: vec!["user".to_string()],
                    password_hash: None,
                    email_verified: true,
                    auth_provider: None,
                    auth_provider_id: None,
                    external_id: None,
                })
                .await
                .expect("create user");

            let generated = crate::auth::personal_access_token::generate_personal_access_token();
            let token_row = db
                .create_personal_access_token(CreatePersonalAccessTokenRow {
                    user_id: user.id,
                    name: "test-token".to_string(),
                    token_hash: generated.token_hash.clone(),
                    token_prefix: generated.token_prefix.clone(),
                    scopes: vec!["*".to_string()],
                    expires_at: None,
                    metadata: serde_json::json!({}),
                })
                .await
                .expect("create personal access token");

            (user.id, token_row.id, generated.token)
        }

        #[tokio::test]
        async fn validate_api_key_rejects_after_key_deleted_from_db() {
            let db = Arc::new(StorageBackend::test_database());
            let backend = BuiltinAuthBackend::new(
                AuthConfig::default(),
                db.clone(),
                Arc::new(crate::platform::oss_host_composition()),
            );
            let (user_id, key_id, plaintext_key) =
                seed_user_with_key(&db, "revoked@example.com", "Revoked User").await;

            // First call succeeds and populates the cache.
            let first = backend.validate_personal_access_token(&plaintext_key).await;
            assert!(first.is_ok(), "initial validation should succeed");

            // Delete the key from the DB but do NOT invalidate the cache. Prior to
            // the fix this would silently keep authenticating from the cache.
            let removed = db
                .delete_personal_access_token(key_id, user_id)
                .await
                .expect("delete");
            assert!(removed);

            // Re-validate: must reject because revalidation always hits the DB.
            let second = backend.validate_personal_access_token(&plaintext_key).await;
            assert!(
                second.is_err(),
                "revoked key must not authenticate even when cached"
            );
        }

        #[tokio::test]
        async fn validate_api_key_reflects_fresh_user_state_on_revalidation() {
            let db = Arc::new(StorageBackend::test_database());
            let backend = BuiltinAuthBackend::new(
                AuthConfig::default(),
                db.clone(),
                Arc::new(crate::platform::oss_host_composition()),
            );
            let (user_id, _key_id, plaintext_key) =
                seed_user_with_key(&db, "user@example.com", "Original Name").await;

            let first = backend
                .validate_personal_access_token(&plaintext_key)
                .await
                .expect("first validation");
            assert_eq!(
                first.pat_scope,
                Some(crate::auth::pat_scope::PatScope::Full),
                "a `[\"*\"]` token carries the full scope onto AuthUser"
            );
            assert_eq!(first.name, "Original Name");

            // Rename the user in the DB. With read-through caching this change
            // would not surface until TTL expired.
            db.update_user(
                user_id,
                UpdateUser {
                    name: Some("Renamed User".to_string()),
                    ..Default::default()
                },
            )
            .await
            .expect("rename user");

            let second = backend
                .validate_personal_access_token(&plaintext_key)
                .await
                .expect("second validation");
            assert_eq!(
                second.name, "Renamed User",
                "validate must re-read user state from DB on every call"
            );
        }

        #[tokio::test]
        async fn storage_failure_is_unavailable_not_unauthorized() {
            use axum::http::StatusCode;
            use axum::response::IntoResponse;

            // A pool that can never connect stands in for a pool timeout or a
            // database restart: the credential may be fine, so the client must
            // be told to retry (503), not that its token is wrong (401).
            let pool = sqlx::postgres::PgPoolOptions::new()
                .acquire_timeout(std::time::Duration::from_millis(200))
                .connect_lazy("postgres://unused@127.0.0.1:1/unused")
                .unwrap();
            let db = Arc::new(StorageBackend::from_database(
                crate::storage::Database::new(pool),
            ));
            let backend = BuiltinAuthBackend::new(
                AuthConfig::default(),
                db,
                Arc::new(crate::platform::oss_host_composition()),
            );
            let token = crate::auth::personal_access_token::generate_personal_access_token();

            let error = backend
                .validate_personal_access_token(&token.token)
                .await
                .expect_err("unreachable storage must fail");
            assert_eq!(error.status, StatusCode::SERVICE_UNAVAILABLE);

            let error = fetch_user_organizations(&backend.db, Uuid::new_v4())
                .await
                .expect_err("unreachable storage must fail");
            assert_eq!(error.status, StatusCode::SERVICE_UNAVAILABLE);

            let response = error.into_response();
            assert_eq!(response.headers()["retry-after"], "1");
        }

        #[tokio::test]
        async fn validate_api_key_rejects_invalid_format_without_db_lookup() {
            let db = Arc::new(StorageBackend::test_database());
            let backend = BuiltinAuthBackend::new(
                AuthConfig::default(),
                db.clone(),
                Arc::new(crate::platform::oss_host_composition()),
            );

            let result = backend
                .validate_personal_access_token("not-an-api-key")
                .await;
            assert!(result.is_err(), "malformed key must be rejected");
        }

        #[tokio::test]
        async fn validate_personal_access_token_rejects_anonymous_user_tokens() {
            use crate::auth::config::AuthMode;
            use crate::domains::organizations::record::{
                ANONYMOUS_USER_EMAIL, ANONYMOUS_USER_ID, ANONYMOUS_USER_NAME,
            };

            let db = Arc::new(StorageBackend::test_database());
            db.create_user_with_id(
                ANONYMOUS_USER_ID,
                CreateUserRow {
                    email: ANONYMOUS_USER_EMAIL.to_string(),
                    name: ANONYMOUS_USER_NAME.to_string(),
                    avatar_url: None,
                    roles: vec!["admin".to_string()],
                    password_hash: None,
                    email_verified: true,
                    auth_provider: Some("none".to_string()),
                    auth_provider_id: None,
                    external_id: None,
                },
            )
            .await
            .expect("create anonymous user");

            let generated = crate::auth::personal_access_token::generate_personal_access_token();
            db.create_personal_access_token(CreatePersonalAccessTokenRow {
                user_id: ANONYMOUS_USER_ID,
                name: "stale-none-pat".to_string(),
                token_hash: generated.token_hash,
                token_prefix: generated.token_prefix,
                scopes: vec!["*".to_string()],
                expires_at: None,
                metadata: serde_json::json!({}),
            })
            .await
            .expect("create anonymous PAT");

            let backend = BuiltinAuthBackend::new(
                AuthConfig {
                    mode: AuthMode::Full,
                    ..AuthConfig::default()
                },
                db.clone(),
                Arc::new(crate::platform::oss_host_composition()),
            );

            let result = backend
                .validate_personal_access_token(&generated.token)
                .await;
            assert!(
                result.is_err(),
                "anonymous-user PATs must never authenticate in authenticated modes"
            );
        }
    }

    // EVE-703: JWT role claims are not an authorization source. Tokens can be
    // stale or attacker-controlled in tests; platform status must come from the
    // current server-side user row after subject validation.
    mod jwt_roles_trust_boundary {
        use super::super::super::backend::AuthBackend;
        use super::super::*;
        use crate::storage::CreateUserRow;
        use crate::storage::StorageBackend;

        const MCP_RESOURCE: &str = "https://app.example.com/mcp";

        async fn backend_with_user_roles(roles: Vec<String>) -> (BuiltinAuthBackend, uuid::Uuid) {
            let db = Arc::new(StorageBackend::test_database());
            let backend = BuiltinAuthBackend::new(
                AuthConfig::default(),
                db.clone(),
                Arc::new(crate::platform::oss_host_composition()),
            );
            let user = db
                .create_user(CreateUserRow {
                    email: "roles@example.com".to_string(),
                    name: "Roles User".to_string(),
                    avatar_url: None,
                    roles,
                    password_hash: None,
                    email_verified: true,
                    auth_provider: None,
                    auth_provider_id: None,
                    external_id: None,
                })
                .await
                .expect("create user");
            (backend, user.id)
        }

        #[tokio::test]
        async fn access_token_admin_claim_does_not_grant_platform_access() {
            let (backend, user_id) = backend_with_user_roles(vec!["user".to_string()]).await;
            let forged_roles = vec!["admin".to_string()];
            let token = backend
                .jwt_service
                .generate_access_token(user_id, "roles@example.com", "Roles User", &forged_roles)
                .expect("generate token");

            let user = backend
                .validate_token(&token)
                .await
                .expect("token subject exists");
            assert_eq!(user.roles, vec!["user".to_string()]);
            assert!(
                !user.is_platform_user,
                "platform access must be derived from DB roles, not JWT roles"
            );
        }

        #[tokio::test]
        async fn access_token_uses_db_admin_role_even_when_token_roles_are_stale() {
            let (backend, user_id) = backend_with_user_roles(vec!["admin".to_string()]).await;
            let stale_roles = vec!["user".to_string()];
            let token = backend
                .jwt_service
                .generate_access_token(user_id, "roles@example.com", "Roles User", &stale_roles)
                .expect("generate token");

            let user = backend
                .validate_token(&token)
                .await
                .expect("token subject exists");
            assert_eq!(user.roles, vec!["admin".to_string()]);
            assert!(
                user.is_platform_user,
                "current DB admin role must grant platform access despite stale token roles"
            );
        }

        #[tokio::test]
        async fn mcp_token_admin_claim_does_not_grant_platform_access() {
            let (backend, user_id) = backend_with_user_roles(vec!["user".to_string()]).await;
            let forged_roles = vec!["admin".to_string()];
            let token = backend
                .jwt_service
                .generate_mcp_access_token(
                    user_id,
                    "roles@example.com",
                    "Roles User",
                    &forged_roles,
                    MCP_RESOURCE,
                )
                .expect("generate mcp token");

            let user = backend
                .validate_mcp_token(&token, MCP_RESOURCE)
                .await
                .expect("mcp token subject exists");
            assert_eq!(user.roles, vec!["user".to_string()]);
            assert!(
                !user.is_platform_user,
                "MCP platform access must be derived from DB roles, not JWT roles"
            );
        }
    }

    // EVE-715: profile-name updates must surface on the next request within the
    // same access-token session. `/v1/platform/auth/me` builds `UserInfoResponse.name` from
    // `AuthUser.name`, which comes from `auth_user_from_claims`. Because profile
    // updates write the DB but do not mint a new token, the name must be sourced
    // from the freshly-loaded DB user row, not the (now stale) JWT claim.
    mod jwt_fresh_profile_name {
        use super::super::super::backend::AuthBackend;
        use super::super::*;
        use crate::storage::StorageBackend;
        use crate::storage::{CreateUserRow, UpdateUser};

        const MCP_RESOURCE: &str = "https://app.example.com/mcp";

        async fn backend_with_named_user(name: &str) -> (BuiltinAuthBackend, uuid::Uuid) {
            let db = Arc::new(StorageBackend::test_database());
            let backend = BuiltinAuthBackend::new(
                AuthConfig::default(),
                db.clone(),
                Arc::new(crate::platform::oss_host_composition()),
            );
            let user = db
                .create_user(CreateUserRow {
                    email: "profile@example.com".to_string(),
                    name: name.to_string(),
                    avatar_url: None,
                    roles: vec!["user".to_string()],
                    password_hash: None,
                    email_verified: true,
                    auth_provider: None,
                    auth_provider_id: None,
                    external_id: None,
                })
                .await
                .expect("create user");
            (backend, user.id)
        }

        #[tokio::test]
        async fn access_token_reflects_db_name_after_profile_update() {
            let (backend, user_id) = backend_with_named_user("Original Name").await;
            // Token minted with the original name; a profile rename does not reissue it.
            let token = backend
                .jwt_service
                .generate_access_token(user_id, "profile@example.com", "Original Name", &[])
                .expect("generate token");

            let before = backend.validate_token(&token).await.expect("validate");
            assert_eq!(before.name, "Original Name");

            backend
                .db
                .update_user(
                    user_id,
                    UpdateUser {
                        name: Some("Updated Name".to_string()),
                        ..Default::default()
                    },
                )
                .await
                .expect("rename user");

            // Same access token, next request: name must reflect the DB write.
            let after = backend.validate_token(&token).await.expect("validate");
            assert_eq!(
                after.name, "Updated Name",
                "auth_user_from_claims must source name from the fresh DB user row"
            );
        }

        #[tokio::test]
        async fn mcp_token_reflects_db_name_after_profile_update() {
            let (backend, user_id) = backend_with_named_user("Original Name").await;
            let token = backend
                .jwt_service
                .generate_mcp_access_token(
                    user_id,
                    "profile@example.com",
                    "Original Name",
                    &[],
                    MCP_RESOURCE,
                )
                .expect("generate mcp token");

            backend
                .db
                .update_user(
                    user_id,
                    UpdateUser {
                        name: Some("Updated Name".to_string()),
                        ..Default::default()
                    },
                )
                .await
                .expect("rename user");

            let after = backend
                .validate_mcp_token(&token, MCP_RESOURCE)
                .await
                .expect("validate mcp");
            assert_eq!(
                after.name, "Updated Name",
                "MCP path must also source name from the fresh DB user row"
            );
        }
    }

    // TM-MCP-006: MCP OAuth token audience binding. Proves the OSS backend keeps
    // the `/mcp` and `/api/*` validation paths audience-isolated.
    mod mcp_token_audience {
        use super::super::super::backend::AuthBackend;
        use super::super::super::middleware::AuthMethod;
        use super::super::*;
        use crate::storage::CreateUserRow;
        use crate::storage::StorageBackend;

        const RESOURCE: &str = "https://app.example.com/mcp";

        async fn backend_with_user() -> (BuiltinAuthBackend, uuid::Uuid) {
            let db = Arc::new(StorageBackend::test_database());
            let backend = BuiltinAuthBackend::new(
                AuthConfig::default(),
                db.clone(),
                Arc::new(crate::platform::oss_host_composition()),
            );
            let user = db
                .create_user(CreateUserRow {
                    email: "mcp@example.com".to_string(),
                    name: "MCP User".to_string(),
                    avatar_url: None,
                    roles: vec!["user".to_string()],
                    password_hash: None,
                    email_verified: true,
                    auth_provider: None,
                    auth_provider_id: None,
                    external_id: None,
                })
                .await
                .expect("create user");
            (backend, user.id)
        }

        #[tokio::test]
        async fn mcp_token_rejected_by_general_validate_token() {
            // (a) An mcp_access token must NOT authenticate the general /api/*
            // path — this is the confused-deputy fix.
            let (backend, user_id) = backend_with_user().await;
            let token = backend
                .jwt_service
                .generate_mcp_access_token(user_id, "mcp@example.com", "MCP User", &[], RESOURCE)
                .unwrap();

            assert!(
                backend.validate_token(&token).await.is_err(),
                "mcp_access token must be rejected by /api/* validate_token"
            );
        }

        #[tokio::test]
        async fn regular_access_token_rejected_by_validate_mcp_token() {
            // (b) A normal access token must NOT authenticate the /mcp path.
            let (backend, user_id) = backend_with_user().await;
            let token = backend
                .jwt_service
                .generate_access_token(user_id, "mcp@example.com", "MCP User", &[])
                .unwrap();

            assert!(
                backend.validate_mcp_token(&token, RESOURCE).await.is_err(),
                "regular access token must be rejected at /mcp"
            );
        }

        #[tokio::test]
        async fn mcp_token_accepted_at_mcp_path_with_mcp_auth_method() {
            let (backend, user_id) = backend_with_user().await;
            let token = backend
                .jwt_service
                .generate_mcp_access_token(user_id, "mcp@example.com", "MCP User", &[], RESOURCE)
                .unwrap();

            let user = backend
                .validate_mcp_token(&token, RESOURCE)
                .await
                .expect("mcp token must validate at /mcp");
            assert_eq!(user.id, user_id);
            assert_eq!(user.auth_method, AuthMethod::Mcp);
        }

        #[tokio::test]
        async fn mcp_token_rejected_for_wrong_resource() {
            let (backend, user_id) = backend_with_user().await;
            let token = backend
                .jwt_service
                .generate_mcp_access_token(user_id, "mcp@example.com", "MCP User", &[], RESOURCE)
                .unwrap();

            assert!(
                backend
                    .validate_mcp_token(&token, "https://evil.example.com/mcp")
                    .await
                    .is_err(),
                "mcp token bound to another resource must be rejected"
            );
        }
    }
}
