// MCP OAuth 2.1 endpoints (backend-agnostic)
//
// Spec: knowledge/integrations/mcp.md
//
// Decision: Same pattern as CLI auth — authorize endpoint uses AuthUser extractor,
// works with any auth backend (builtin, PropelAuth, Auth0, etc.).
// Decision: PKCE mandatory (S256 only). No implicit grant.
// Decision: Dynamic client registration per RFC 7591, and Client ID Metadata
// Documents (an HTTPS URL as client_id), see cimd.rs.
// Decision: MCP access tokens are JWTs with token_type="mcp_access".

use super::{
    audit,
    config::AuthMode,
    jwt::JwtService,
    middleware::{AuthError, AuthState, AuthUser},
    rate_limit::{AuthRateLimiter, extract_client_ip},
};
use crate::channels::a2a::signing::A2aReplayStore;
use crate::security::constant_time_eq;
use crate::storage::StorageBackend;
use crate::storage::{
    CreateOAuthAuthorizationCodeRow, CreateOAuthClientRow, CreateOAuthRefreshTokenRow,
    OAuthClientDisplay, OAuthClientRow,
};
use axum::{
    Form, Json, Router,
    body::Body,
    extract::{ConnectInfo, Extension, FromRef, Query, Request, State},
    http::{HeaderMap, StatusCode},
    middleware::{self, Next},
    response::{Html, IntoResponse, Redirect, Response},
    routing::{get, post},
};
use axum_extra::extract::CookieJar;
use chrono::{Duration, Utc};
use cimd::ClientDocumentFetcher;
use everruns_core::mcp::oauth::ClientMetadataAuthMethod;
use rand::RngExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::net::SocketAddr;
use std::sync::Arc;
use utoipa::ToSchema;

/// Authorization code TTL (5 minutes)
const AUTH_CODE_TTL_SECS: i64 = 300;

/// MCP refresh token lifetime (30 days)
const MCP_REFRESH_TOKEN_LIFETIME_SECS: i64 = 30 * 24 * 3600;

/// Generate a random hex string (32 bytes = 64 hex chars)
fn generate_random_hex() -> String {
    let mut rng = rand::rng();
    let bytes: [u8; 32] = rng.random();
    hex::encode(bytes)
}

/// SHA-256 hash for storage
fn hash_value(value: &str) -> String {
    let hash = Sha256::digest(value.as_bytes());
    hex::encode(hash)
}

/// Verify PKCE S256 challenge: BASE64URL(SHA256(verifier)) == challenge
fn verify_pkce_s256(verifier: &str, challenge: &str) -> bool {
    use base64::Engine;
    let hash = Sha256::digest(verifier.as_bytes());
    let computed = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(hash);
    constant_time_eq(computed.as_bytes(), challenge.as_bytes())
}

pub mod cimd;
mod grants;
mod redirect_uri;
pub(crate) mod resource;
mod rotation;
use redirect_uri::{
    is_loopback_http_uri, redirect_uri_matches, redirect_uri_registered, validate_redirect_uri,
};

// ============================================
// Request/Response types
// ============================================

/// OIDC Dynamic Client Registration `application_type`.
///
/// Everruns is not an OIDC provider, and the MCP spec notes that non-OIDC
/// servers may ignore the parameter — but accepting it lets a client state its
/// intent, and a client that says `web` should not then register a loopback
/// callback. It is deliberately *not* defaulted to `web` the way OIDC does:
/// every MCP client in the field today omits it and registers a loopback URI,
/// so defaulting would reject all of them. Absent means "unstated", which keeps
/// the pre-existing permissive behavior.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum OAuthApplicationType {
    /// Desktop, mobile, CLI, or locally-hosted client — loopback callbacks are
    /// the norm.
    Native,
    /// Remote browser-based client served from a non-local host.
    Web,
}

/// POST /oauth/register request
#[derive(Debug, Deserialize, ToSchema)]
pub struct OAuthRegisterRequest {
    pub client_name: String,
    pub redirect_uris: Vec<String>,
    /// Optional OIDC application type. See [`OAuthApplicationType`].
    #[serde(default)]
    pub application_type: Option<OAuthApplicationType>,
    /// Home page of the client (RFC 7591). Shown on the consent page.
    #[serde(default)]
    pub client_uri: Option<String>,
    /// Logo URL (RFC 7591). Fetched once and shown on the consent page and in
    /// Settings > AI clients.
    #[serde(default)]
    pub logo_uri: Option<String>,
    /// Terms of service URL (RFC 7591).
    #[serde(default)]
    pub tos_uri: Option<String>,
    /// Privacy policy URL (RFC 7591).
    #[serde(default)]
    pub policy_uri: Option<String>,
}

/// POST /oauth/register response
#[derive(Debug, Serialize, ToSchema)]
pub struct OAuthRegisterResponse {
    pub client_id: String,
    pub client_secret: String,
    pub client_name: String,
    pub redirect_uris: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_uri: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub logo_uri: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tos_uri: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub policy_uri: Option<String>,
}

/// GET /oauth/authorize query parameters
#[derive(Debug, Deserialize)]
pub struct OAuthAuthorizeQuery {
    pub client_id: String,
    pub redirect_uri: String,
    pub response_type: String,
    pub code_challenge: String,
    pub code_challenge_method: String,
    pub state: String,
    #[serde(default = "default_scope")]
    pub scope: String,
    /// RFC 9728 resource indicator — ignored but accepted so clients like Cursor
    /// don't get a deserialization error.
    #[serde(default)]
    pub resource: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct OAuthAuthorizeConfirmForm {
    pub client_id: String,
    pub redirect_uri: String,
    pub response_type: String,
    pub code_challenge: String,
    pub code_challenge_method: String,
    pub state: String,
    #[serde(default = "default_scope")]
    pub scope: String,
    pub csrf_token: String,
    #[serde(default)]
    pub resource: Option<String>,
}

fn default_scope() -> String {
    "mcp".to_string()
}

/// POST /oauth/token request (form-encoded per OAuth spec)
#[derive(Debug, Deserialize)]
pub struct OAuthTokenRequest {
    pub grant_type: String,
    pub code: Option<String>,
    pub client_id: Option<String>,
    pub client_secret: Option<String>,
    pub redirect_uri: Option<String>,
    pub code_verifier: Option<String>,
    pub refresh_token: Option<String>,
    pub resource: Option<String>,
    /// RFC 7523 client authentication (`private_key_jwt`).
    pub client_assertion_type: Option<String>,
    pub client_assertion: Option<String>,
}

/// POST /oauth/token response
#[derive(Debug, Serialize, ToSchema)]
pub struct OAuthTokenResponse {
    pub access_token: String,
    pub token_type: String,
    pub scope: String,
    pub expires_in: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refresh_token: Option<String>,
}

/// OAuth error response (RFC 6749 §5.2)
#[derive(Debug, Serialize)]
pub struct OAuthErrorResponse {
    pub error: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_description: Option<String>,
}

impl IntoResponse for OAuthErrorResponse {
    fn into_response(self) -> Response {
        (StatusCode::BAD_REQUEST, Json(self)).into_response()
    }
}

/// Protected resource metadata (RFC 9728 / MCP spec)
#[derive(Debug, Serialize, ToSchema)]
pub struct OAuthProtectedResourceMetadata {
    pub resource: String,
    pub authorization_servers: Vec<String>,
    pub bearer_methods_supported: Vec<String>,
    pub scopes_supported: Vec<String>,
}

/// Authorization server metadata (RFC 8414)
#[derive(Debug, Serialize, ToSchema)]
pub struct OAuthServerMetadata {
    pub issuer: String,
    pub authorization_endpoint: String,
    pub token_endpoint: String,
    pub registration_endpoint: String,
    pub response_types_supported: Vec<String>,
    pub grant_types_supported: Vec<String>,
    pub code_challenge_methods_supported: Vec<String>,
    pub token_endpoint_auth_methods_supported: Vec<String>,
    pub scopes_supported: Vec<String>,
    /// Signing algorithms accepted for `private_key_jwt` client assertions.
    pub token_endpoint_auth_signing_alg_values_supported: Vec<String>,
    /// Client ID Metadata Documents: a client may use the HTTPS URL of its
    /// metadata document as `client_id` instead of registering.
    pub client_id_metadata_document_supported: bool,
    /// RFC 9207 §2.3 — declares that authorization responses carry `iss`.
    /// Setting this obliges the server to send `iss` on every authorization
    /// response, success and error alike, and lets clients reject a response
    /// that omits it.
    pub authorization_response_iss_parameter_supported: bool,
}

// ============================================
// State
// ============================================

/// State for MCP OAuth routes — decoupled from any specific AuthBackend.
#[derive(Clone)]
pub struct McpOAuthState {
    pub db: Arc<StorageBackend>,
    pub auth: AuthState,
    pub jwt_service: Arc<JwtService>,
    /// Public issuer URL without the API prefix (e.g. `https://app.example.com`).
    pub issuer_url: String,
    /// Frontend URL for login redirects (e.g. `http://localhost:9300`).
    pub frontend_url: String,
    /// Optional trusted origin hosting the login page.
    pub login_origin: Option<String>,
    /// Per-IP rate limiter shared with the other auth endpoints. Used to throttle
    /// the unauthenticated dynamic client registration endpoint (TM-DOS).
    pub rate_limiter: AuthRateLimiter,
    /// Fetches client metadata documents, client keys and logos.
    pub client_documents: Arc<dyn ClientDocumentFetcher>,
    /// Single use of `private_key_jwt` assertion `jti`s.
    pub client_assertion_replay: A2aReplayStore,
}

impl McpOAuthState {
    /// The token endpoint URL, one of the audiences a client assertion may name.
    fn token_endpoint(&self) -> String {
        format!("{}/oauth/token", self.issuer_url.trim_end_matches('/'))
    }

    /// Canonical MCP resource URL (`{issuer}/mcp`) used as the `aud` for minted
    /// MCP access tokens (RFC 8707). Must match the `resource` advertised in the
    /// protected-resource metadata and the audience the `/mcp` endpoint checks
    /// (TM-MCP-006).
    fn mcp_resource(&self) -> String {
        format!("{}/mcp", self.issuer_url.trim_end_matches('/'))
    }
}

impl FromRef<McpOAuthState> for AuthState {
    fn from_ref(state: &McpOAuthState) -> Self {
        state.auth.clone()
    }
}

// ============================================
// Routes
// ============================================

/// Create root-level MCP OAuth routes (metadata + all OAuth endpoints).
///
/// All OAuth routes live at the server root — not under the API prefix —
/// because the authorize endpoint is browser-facing and the MCP spec
/// discovers them via `/.well-known/oauth-authorization-server`.
pub fn mcp_oauth_routes(state: McpOAuthState) -> Router {
    Router::new()
        // RFC 9728 §3.1 path-derived discovery: resource `{root}/mcp` →
        // PRM at `{root}/.well-known/oauth-protected-resource/mcp`. Real MCP
        // providers (Atlassian, etc.) only serve the path-specific URL, so
        // OSS canonicalises on it too and SaaS no longer needs a root alias.
        .route(
            "/.well-known/oauth-protected-resource/mcp",
            get(oauth_protected_resource_metadata),
        )
        .route(
            "/.well-known/oauth-authorization-server",
            get(oauth_server_metadata),
        )
        // TM-DOS: the registration endpoint is unauthenticated by design (RFC 7591),
        // so an attacker could create unbounded `oauth_clients` rows. Apply the same
        // per-IP "register" rate limit the builtin signup endpoint uses.
        .route(
            "/oauth/register",
            post(oauth_register).route_layer(middleware::from_fn_with_state(
                state.clone(),
                rate_limit_register,
            )),
        )
        .route(
            "/oauth/authorize",
            get(oauth_authorize).post(oauth_authorize_confirm),
        )
        .route("/oauth/token", post(oauth_token))
        .with_state(state)
}

/// Per-IP rate limit middleware for the unauthenticated `/oauth/register`
/// endpoint (TM-DOS). Reuses the shared `register` limit and the same trusted-proxy
/// client-IP extraction the rest of the auth endpoints use, so the limit cannot be
/// bypassed by spoofing forwarding headers from an untrusted peer. On breach it
/// returns an OAuth-shaped error with HTTP 429.
async fn rate_limit_register(
    State(state): State<McpOAuthState>,
    req: Request<Body>,
    next: Next,
) -> Response {
    let ip = extract_client_ip(&req);
    if state.rate_limiter.check_register(ip).await.is_err() {
        tracing::warn!(%ip, "MCP OAuth: registration rate limit exceeded");
        return (
            StatusCode::TOO_MANY_REQUESTS,
            [("retry-after", "60")],
            Json(OAuthErrorResponse {
                error: "too_many_requests".to_string(),
                error_description: Some(
                    "Too many client registrations. Please try again later.".to_string(),
                ),
            }),
        )
            .into_response();
    }
    next.run(req).await
}

// ============================================
// Helpers
// ============================================

/// Try to resolve an authenticated user from the cookie jar.
/// Returns `None` when there is no valid session (no cookie or invalid token).
/// In `AuthMode::None`, returns the anonymous user.
async fn try_resolve_user(state: &McpOAuthState, jar: &CookieJar) -> Option<AuthUser> {
    if state.auth.config.mode == AuthMode::None {
        return Some(AuthUser::anonymous());
    }
    let token = jar.get("access_token")?.value().to_owned();
    state.auth.backend.validate_token(&token).await.ok()
}

// ============================================
// Handlers
// ============================================

/// GET /.well-known/oauth-protected-resource/mcp, path-derived per RFC 9728 §3.1.
/// Clients find the authorization server here; ChatGPT also reads `scopes_supported`.
async fn oauth_protected_resource_metadata(
    State(state): State<McpOAuthState>,
) -> Json<OAuthProtectedResourceMetadata> {
    let issuer = state.issuer_url.trim_end_matches('/');
    Json(OAuthProtectedResourceMetadata {
        resource: format!("{issuer}/mcp"),
        authorization_servers: vec![issuer.to_string()],
        bearer_methods_supported: vec!["header".to_string()],
        scopes_supported: vec!["mcp".to_string()],
    })
}

/// GET /.well-known/oauth-authorization-server — Server metadata
async fn oauth_server_metadata(State(state): State<McpOAuthState>) -> Json<OAuthServerMetadata> {
    tracing::debug!("MCP OAuth: authorization server metadata requested");
    let issuer = state.issuer_url.trim_end_matches('/');
    Json(OAuthServerMetadata {
        issuer: issuer.to_string(),
        authorization_endpoint: format!("{issuer}/oauth/authorize"),
        token_endpoint: format!("{issuer}/oauth/token"),
        registration_endpoint: format!("{issuer}/oauth/register"),
        response_types_supported: vec!["code".to_string()],
        grant_types_supported: vec![
            "authorization_code".to_string(),
            "refresh_token".to_string(),
        ],
        code_challenge_methods_supported: vec!["S256".to_string()],
        token_endpoint_auth_methods_supported: vec![
            "none".to_string(),
            "client_secret_post".to_string(),
            "private_key_jwt".to_string(),
        ],
        scopes_supported: vec!["mcp".to_string()],
        token_endpoint_auth_signing_alg_values_supported: [
            "ES256", "ES384", "RS256", "PS256", "EdDSA",
        ]
        .map(str::to_string)
        .to_vec(),
        client_id_metadata_document_supported: true,
        authorization_response_iss_parameter_supported: true,
    })
}

/// POST /oauth/register — Dynamic Client Registration (RFC 7591).
///
/// DCR is deprecated as of MCP 2026-07-28 in favor of Client ID Metadata
/// Documents (supported too, see cimd.rs), but stays supported through the
/// deprecation window because many MCP clients in the field still register.
/// `registration_endpoint` therefore remains advertised in server metadata.
async fn oauth_register(
    State(state): State<McpOAuthState>,
    Json(req): Json<OAuthRegisterRequest>,
) -> Result<(StatusCode, Json<OAuthRegisterResponse>), OAuthErrorResponse> {
    tracing::info!(client_name = %req.client_name, "MCP OAuth: client registration");
    // Validate
    if req.client_name.is_empty() || req.client_name.len() > 255 {
        return Err(OAuthErrorResponse {
            error: "invalid_client_metadata".to_string(),
            error_description: Some("client_name must be 1-255 characters".to_string()),
        });
    }
    if req.redirect_uris.is_empty() {
        return Err(OAuthErrorResponse {
            error: "invalid_client_metadata".to_string(),
            error_description: Some("At least one redirect_uri is required".to_string()),
        });
    }
    for uri in &req.redirect_uris {
        if let Err(reason) = validate_redirect_uri(uri) {
            tracing::warn!(client_name = %req.client_name, reason, "MCP OAuth: rejected redirect_uri");
            return Err(OAuthErrorResponse {
                error: "invalid_redirect_uri".to_string(),
                error_description: Some(reason.to_string()),
            });
        }
        // A client that declares itself `web` has no local process to receive a
        // loopback callback; such a registration is a misconfiguration at best
        // and an attempt to borrow native-client leniency at worst.
        if req.application_type == Some(OAuthApplicationType::Web) && is_loopback_http_uri(uri) {
            tracing::warn!(
                client_name = %req.client_name,
                "MCP OAuth: rejected loopback redirect_uri for a web application_type"
            );
            return Err(OAuthErrorResponse {
                error: "invalid_redirect_uri".to_string(),
                error_description: Some(
                    "loopback redirect_uri requires application_type \"native\"".to_string(),
                ),
            });
        }
    }

    let display = registration_display(&req);

    // Generate client credentials
    let client_id = format!("mcp_client_{}", generate_random_hex());
    let client_secret = format!("mcp_secret_{}", generate_random_hex());
    let client_secret_hash = hash_value(&client_secret);

    let redirect_uris_json =
        serde_json::to_value(&req.redirect_uris).map_err(|_| OAuthErrorResponse {
            error: "invalid_client_metadata".to_string(),
            error_description: Some("Invalid redirect_uris".to_string()),
        })?;

    state
        .db
        .create_oauth_client(CreateOAuthClientRow {
            client_id: client_id.clone(),
            client_secret_hash,
            client_name: req.client_name.clone(),
            redirect_uris: redirect_uris_json,
        })
        .await
        .map_err(|e| {
            tracing::error!(error = %e, "Failed to create OAuth client");
            OAuthErrorResponse {
                error: "server_error".to_string(),
                error_description: Some("Failed to register client".to_string()),
            }
        })?;
    if display != OAuthClientDisplay::default() {
        state
            .db
            .set_oauth_client_display(&client_id, &display)
            .await
            .map_err(|e| {
                tracing::error!(error = %e, "Failed to store OAuth client links");
                OAuthErrorResponse {
                    error: "server_error".to_string(),
                    error_description: Some("Failed to register client".to_string()),
                }
            })?;
        if let Ok(Some(row)) = state.db.get_oauth_client_by_client_id(&client_id).await {
            cimd::spawn_logo_fetch(state.db.clone(), state.client_documents.clone(), &row);
        }
    }

    Ok((
        StatusCode::CREATED,
        Json(OAuthRegisterResponse {
            client_id,
            client_secret,
            client_name: req.client_name,
            redirect_uris: req.redirect_uris,
            client_uri: display.client_uri,
            logo_uri: display.logo_uri,
            tos_uri: display.tos_uri,
            policy_uri: display.policy_uri,
        }),
    ))
}

/// The display links of a registration, keeping only HTTPS URLs.
fn registration_display(req: &OAuthRegisterRequest) -> OAuthClientDisplay {
    let https = |uri: &Option<String>| {
        uri.as_deref()
            .filter(|uri| uri.len() <= 2048)
            .and_then(|uri| url::Url::parse(uri).ok())
            .filter(|url| url.scheme() == "https" && url.host_str().is_some())
            .map(|url| url.to_string())
    };
    OAuthClientDisplay {
        client_uri: https(&req.client_uri),
        logo_uri: https(&req.logo_uri),
        tos_uri: https(&req.tos_uri),
        policy_uri: https(&req.policy_uri),
    }
}

/// The client for an authorization request, as an `AuthError` page on failure.
async fn authorize_client(
    state: &McpOAuthState,
    client_id: &str,
) -> Result<OAuthClientRow, AuthError> {
    match cimd::resolve_for_authorize(&state.db, &state.client_documents, client_id).await {
        Ok(Some(client)) => Ok(client),
        Ok(None) => Err(AuthError::unauthorized("Invalid client_id")),
        Err(cimd::ResolveError::InvalidDocument(reason)) => Err(AuthError::unauthorized(&format!(
            "Invalid client metadata document: {reason}"
        ))),
        Err(cimd::ResolveError::Storage) => Err(AuthError::unauthorized("Invalid client_id")),
    }
}

/// GET /oauth/authorize — Authorization endpoint (requires authenticated user)
///
/// If the user has no valid session, redirect to the frontend login page with
/// `return_to` pointing back here so the browser lands on the authorize flow
/// after authentication.
async fn oauth_authorize(
    State(state): State<McpOAuthState>,
    original_uri: axum::extract::OriginalUri,
    connect_info: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    jar: CookieJar,
    Query(query): Query<OAuthAuthorizeQuery>,
) -> Result<Response, AuthError> {
    tracing::debug!(client_id = %query.client_id, "MCP OAuth: authorize request");
    // Preserve the full original URI (including `resource` and any other
    // query params) so nothing is lost across the login redirect. Reused for
    // the "Switch account" link, which round-trips through login and
    // re-renders this page (minting a fresh consent token) for the new session.
    let authorize_path = original_uri
        .path_and_query()
        .map(|pq| pq.as_str())
        .unwrap_or("/oauth/authorize");
    let frontend = state
        .login_origin
        .as_deref()
        .unwrap_or(&state.frontend_url)
        .trim_end_matches('/');
    let login_url = format!(
        "{}/login?return_to={}",
        frontend,
        urlencoding::encode(authorize_path)
    );
    // Try to resolve user from cookie session (browser flow)
    let user = match try_resolve_user(&state, &jar).await {
        Some(u) => u,
        None => {
            tracing::debug!("MCP OAuth: no session, redirecting to login");
            return Ok(Redirect::temporary(&login_url).into_response());
        }
    };
    // Account switching is meaningless with a single fixed identity.
    let switch_url = (state.auth.config.mode != AuthMode::None).then_some(login_url.as_str());
    let ip = audit::client_ip_from_connect_info(connect_info, &headers);

    // Validate response_type
    if query.response_type != "code" {
        return Err(AuthError::unauthorized("Unsupported response_type"));
    }

    // Validate PKCE method
    if query.code_challenge_method != "S256" {
        return Err(AuthError::unauthorized(
            "Only S256 code_challenge_method is supported",
        ));
    }

    validate_scope(&query.scope)?;
    resource::validate(&state.issuer_url, query.resource.as_deref())
        .map_err(AuthError::unauthorized)?;

    // Look up the client: registered, or its metadata document (CIMD).
    let client = authorize_client(&state, &query.client_id).await?;

    // Validate redirect_uri against registered URIs
    let registered_uris: Vec<String> =
        serde_json::from_value(client.redirect_uris.clone()).unwrap_or_default();
    if !redirect_uri_registered(&registered_uris, &query.redirect_uri) {
        return Err(AuthError::unauthorized("Invalid redirect_uri"));
    }
    // Defense-in-depth: reject unsafe schemes even if a legacy client managed to
    // register one before scheme validation existed.
    if validate_redirect_uri(&query.redirect_uri).is_err() {
        return Err(AuthError::unauthorized("Invalid redirect_uri"));
    }

    // Anti-CSRF: bind the confirmation form to this session with a short-lived
    // signed consent token instead of a separate cookie. The session cookie
    // that authenticates the POST reliably round-trips from real MCP-client
    // browser contexts; a freshly-set second cookie does not always (popup /
    // embedded webview / partitioned storage), which surfaced as a spurious
    // "Missing CSRF cookie" 401 on confirm. See `generate_oauth_consent_token`.
    let csrf_token = state
        .jwt_service
        .generate_oauth_consent_token_for_resource(user.id, query.resource.clone())
        .map_err(|e| {
            tracing::error!(error = %e, "Failed to mint OAuth consent token");
            AuthError::unauthorized("Failed to start authorization")
        })?;

    let mut confirm_page = render_authorize_confirm_page(
        &query,
        &client,
        &user,
        &csrf_token,
        state.issuer_url.trim_end_matches('/'),
        switch_url,
    );
    if let Some(resource) = query
        .resource
        .as_deref()
        .filter(|r| *r != state.mcp_resource())
    {
        confirm_page = confirm_page.replace("Read and change data, run agents, and send messages across all organizations you can access. Runs can incur costs. This is not read-only access.", &format!("Use only the published experience at {} with its current audience permissions. Send messages, answer questions and run its app actions. Runs can incur costs.", escape_html(resource)));
    }
    audit::emit(
        state.db.clone(),
        user.organizations
            .first()
            .map(|o| o.org_id)
            .unwrap_or(everruns_core::DEFAULT_ORG_ID),
        Some(user.id),
        "auth.mcp_oauth.authorize.prompt",
        ip,
        serde_json::json!({"client_id": query.client_id}),
    );
    let mut response = Html(confirm_page).into_response();
    // The callback redirect chain needs this consent-page CSP override.
    if let Ok(csp) =
        axum::http::HeaderValue::from_str(crate::security_headers::oauth_consent_page_csp())
    {
        response
            .headers_mut()
            .insert(axum::http::header::CONTENT_SECURITY_POLICY, csp);
    }
    Ok(response)
}

async fn oauth_authorize_confirm(
    State(state): State<McpOAuthState>,
    connect_info: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    jar: CookieJar,
    Form(form): Form<OAuthAuthorizeConfirmForm>,
) -> Result<Response, AuthError> {
    let ip = audit::client_ip_from_connect_info(connect_info, &headers);
    let user = try_resolve_user(&state, &jar)
        .await
        .ok_or_else(|| AuthError::unauthorized("Authentication required"))?;

    // Anti-CSRF: the consent token must be one this server signed (proves it
    // originated from our rendered confirm page) and must be bound to the same
    // user the session authenticates as. Both checks are required: the
    // signature alone proves issuance, the `sub` match prevents replaying a
    // token minted for a different session. See `generate_oauth_consent_token`.
    let consent = state
        .jwt_service
        .validate_oauth_consent_token(&form.csrf_token)
        .map_err(|_| AuthError::unauthorized("Invalid or expired authorization request"))?;
    if !constant_time_eq(consent.sub.as_bytes(), user.id.to_string().as_bytes()) {
        return Err(AuthError::unauthorized(
            "Authorization request user mismatch",
        ));
    }

    if form.response_type != "code" {
        return Err(AuthError::unauthorized("Unsupported response_type"));
    }
    if form.code_challenge_method != "S256" {
        return Err(AuthError::unauthorized(
            "Only S256 code_challenge_method is supported",
        ));
    }

    let query = OAuthAuthorizeQuery {
        client_id: form.client_id,
        redirect_uri: form.redirect_uri,
        response_type: form.response_type,
        code_challenge: form.code_challenge,
        code_challenge_method: form.code_challenge_method,
        state: form.state,
        scope: form.scope,
        resource: form.resource.filter(|r| !r.is_empty()),
    };

    resource::validate(&state.issuer_url, query.resource.as_deref())
        .map_err(AuthError::unauthorized)?;
    if consent.resource != query.resource {
        return Err(AuthError::unauthorized("Consent resource mismatch"));
    }
    validate_authorize_client(&state, &query).await?;
    grants::approve(&state, &query.client_id, user.id).await?;
    let redirect_url = issue_authorization_code(&state, &query, &user, ip).await?;

    Ok(Redirect::to(&redirect_url).into_response())
}

async fn validate_authorize_client(
    state: &McpOAuthState,
    query: &OAuthAuthorizeQuery,
) -> Result<(), AuthError> {
    validate_scope(&query.scope)?;
    let client = authorize_client(state, &query.client_id).await?;
    let registered_uris: Vec<String> =
        serde_json::from_value(client.redirect_uris).unwrap_or_default();
    if !redirect_uri_registered(&registered_uris, &query.redirect_uri) {
        return Err(AuthError::unauthorized("Invalid redirect_uri"));
    }
    if validate_redirect_uri(&query.redirect_uri).is_err() {
        return Err(AuthError::unauthorized("Invalid redirect_uri"));
    }
    Ok(())
}

async fn issue_authorization_code(
    state: &McpOAuthState,
    query: &OAuthAuthorizeQuery,
    user: &AuthUser,
    ip: Option<String>,
) -> Result<String, AuthError> {
    let org_id = user
        .organizations
        .first()
        .map(|o| o.org_id)
        .unwrap_or(everruns_core::DEFAULT_ORG_ID);

    let code = generate_random_hex();
    let code_hash = hash_value(&code);
    let expires_at = Utc::now() + Duration::seconds(AUTH_CODE_TTL_SECS);

    state
        .db
        .create_oauth_authorization_code(CreateOAuthAuthorizationCodeRow {
            code_hash,
            client_id: query.client_id.clone(),
            user_id: user.id,
            org_id,
            redirect_uri: query.redirect_uri.clone(),
            code_challenge: query.code_challenge.clone(),
            code_challenge_method: query.code_challenge_method.clone(),
            scope: resource::stored_scope(query.resource.as_deref(), &state.mcp_resource()),
            expires_at,
        })
        .await
        .map_err(|e| {
            tracing::error!(error = %e, "Failed to create authorization code");
            AuthError::unauthorized("Failed to create authorization code")
        })?;

    audit::emit(
        state.db.clone(),
        org_id,
        Some(user.id),
        "auth.mcp_oauth.authorize",
        ip,
        serde_json::json!({"client_id": query.client_id}),
    );

    tracing::info!(user_id = %user.id, client_id = %query.client_id, redirect_uri = %query.redirect_uri, "MCP OAuth: auth code issued, redirecting");
    // RFC 6749 §3.1.2 — the registered redirect URI MAY contain a query component, which must be
    // retained when appending `code` and `state`. Use `Url::query_pairs_mut` so a redirect like
    // `https://app/cb?next=1` becomes `https://app/cb?next=1&code=...&state=...`, not the malformed
    // `...?next=1?code=...` that naive string concatenation would produce. RFC 9207 — `iss` lets
    // the client confirm which authorization server answered, defeating mix-up attacks when it
    // talks to several. Advertised via `authorization_response_iss_parameter_supported` in server
    // metadata, which obliges us to send it on every authorization response.
    build_oauth_redirect_url(
        &query.redirect_uri,
        &[
            ("code", &code),
            ("state", &query.state),
            ("iss", state.issuer_url.trim_end_matches('/')),
        ],
    )
    .map_err(|_| AuthError::unauthorized("Invalid redirect_uri"))
}

fn build_oauth_redirect_url(
    redirect_uri: &str,
    params: &[(&str, &str)],
) -> Result<String, url::ParseError> {
    let mut redirect = url::Url::parse(redirect_uri)?;
    {
        let mut pairs = redirect.query_pairs_mut();
        for (key, value) in params {
            pairs.append_pair(key, value);
        }
    }
    Ok(redirect.into())
}

/// "Not you?" row under "Signed in as". Hidden when account switching is
/// impossible (e.g. single-identity setups), since the link just returns here.
fn switch_account_row(user_name: &str, switch_url: Option<&str>) -> String {
    match switch_url {
        Some(url) => format!(
            "<div class=\"switch-account\">Not {user_name}? <a href=\"{url}\">Switch account</a></div>",
            user_name = escape_html(user_name),
            url = escape_html(url),
        ),
        None => String::new(),
    }
}

/// Identity, logo and links of the client, for the consent page header.
fn render_client_identity(client: &OAuthClientRow) -> (String, String, String) {
    let logo = client
        .logo_data_url
        .as_deref()
        .filter(|url| url.starts_with("data:image/"))
        .map(|url| {
            format!(
                r#"<img class="client-logo" src="{}" alt="" width="56" height="56">"#,
                escape_html(url)
            )
        })
        .unwrap_or_else(|| {
            let initial = client
                .client_name
                .chars()
                .find(|c| c.is_alphanumeric())
                .map(|c| c.to_uppercase().to_string())
                .unwrap_or_else(|| "?".to_string());
            format!(
                r#"<span class="client-logo client-initial" aria-hidden="true">{}</span>"#,
                escape_html(&initial)
            )
        });
    let identity = if client.is_metadata_document() {
        let host = url::Url::parse(&client.client_id)
            .ok()
            .and_then(|url| url.host_str().map(str::to_string))
            .unwrap_or_default();
        format!(
            r#"<p class="client-verified">Identified by its metadata document at <strong>{host}</strong>. The name and logo come from that document.</p>"#,
            host = escape_html(&host)
        )
    } else {
        r#"<p class="client-verified">Registered itself with this server. Its name and logo are self-declared and not verified.</p>"#.to_string()
    };
    let links = [
        ("Website", client.client_uri.as_deref()),
        ("Terms", client.tos_uri.as_deref()),
        ("Privacy", client.policy_uri.as_deref()),
    ]
    .into_iter()
    .filter_map(|(label, uri)| {
        uri.map(|uri| {
            format!(
                r#"<a href="{}" target="_blank" rel="noopener noreferrer">{label}</a>"#,
                escape_html(uri)
            )
        })
    })
    .collect::<Vec<_>>()
    .join(" · ");
    let links = if links.is_empty() {
        String::new()
    } else {
        format!(r#"<p class="client-links">{links}</p>"#)
    };
    (logo, identity, links)
}

fn render_authorize_confirm_page(
    query: &OAuthAuthorizeQuery,
    client: &OAuthClientRow,
    user: &AuthUser,
    csrf_token: &str,
    issuer: &str,
    switch_url: Option<&str>,
) -> String {
    let normalized_scope = default_scope();
    let redirect_host = url::Url::parse(&query.redirect_uri)
        .ok()
        .and_then(|url| url.host_str().map(str::to_owned))
        .unwrap_or_default();
    let redirect_notice = if is_loopback_http_uri(&query.redirect_uri) {
        "This callback goes to software on your device. Localhost does not verify the application or its publisher."
    } else {
        "This is the selected registered callback host. It does not verify the client name or its publisher."
    };
    // RFC 9207 applies to error responses too — a client that validates `iss`
    // must be able to validate the denial it acts on.
    let cancel_url = build_oauth_redirect_url(
        &query.redirect_uri,
        &[
            ("error", "access_denied"),
            ("state", &query.state),
            ("iss", issuer),
        ],
    )
    .unwrap_or_else(|_| "#".to_string());
    let scope_chips = render_scope_chips(&normalized_scope);
    let client_name = client.client_name.as_str();
    let (client_logo, client_verified, client_links) = render_client_identity(client);

    let stylesheet = r#"
:root {
  color-scheme: light;
  font-family: Geist, ui-sans-serif, system-ui, -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif;
  color: #0a0a0a;
  background: #f5f5f5;
}
* { box-sizing: border-box; }
body {
  margin: 0;
  min-height: 100vh;
  display: grid;
  place-items: center;
  padding: 32px 16px;
}
.shell {
  width: min(100%, 720px);
  background: #ffffff;
  border: 1px solid #d9d9d9;
  box-shadow: 0 24px 80px rgba(10, 10, 10, 0.12);
}
.header {
  padding: 32px 36px 24px;
  border-top: 4px solid #d4a43a;
  border-bottom: 1px solid #e5e5e5;
}
.eyebrow {
  margin: 0 0 12px;
  color: #666666;
  font-size: 13px;
  font-weight: 600;
  letter-spacing: 0;
  text-transform: uppercase;
}
h1 {
  margin: 0;
  font-size: 30px;
  line-height: 1.15;
  font-weight: 650;
  letter-spacing: 0;
}
.client-head {
  display: flex;
  align-items: center;
  gap: 16px;
  margin-bottom: 14px;
}
.client-logo {
  flex: none;
  width: 56px;
  height: 56px;
  border: 1px solid #e5e5e5;
  object-fit: contain;
  background: #ffffff;
}
.client-initial {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  background: #0a1636;
  color: #ffffff;
  font-size: 24px;
  font-weight: 650;
}
.client-verified, .client-links {
  margin: 8px 0 0;
  color: #666666;
  font-size: 13px;
  line-height: 1.45;
}
.client-links a { color: #0a1636; }
.client {
  margin-top: 14px;
  color: #404040;
  font-size: 15px;
  line-height: 1.5;
}
.content { padding: 28px 36px 32px; }
.summary {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 12px;
  margin-bottom: 28px;
}
.field {
  min-width: 0;
  padding: 14px 16px;
  border: 1px solid #e5e5e5;
  background: #fafafa;
}
.field-label {
  display: block;
  margin-bottom: 6px;
  color: #666666;
  font-size: 12px;
  font-weight: 650;
  text-transform: uppercase;
}
.field-value {
  display: block;
  overflow-wrap: anywhere;
  font-size: 14px;
  line-height: 1.4;
}
.switch-account {
  margin-top: 6px;
  font-size: 13px;
}
.scope-row {
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
}
.scope {
  display: inline-flex;
  align-items: center;
  min-height: 28px;
  padding: 3px 10px;
  border: 1px solid #d4a43a;
  background: rgba(212, 164, 58, 0.12);
  color: #4f3700;
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-size: 13px;
}
h2 {
  margin: 0 0 12px;
  font-size: 16px;
  font-weight: 650;
}
.grant-list {
  display: grid;
  gap: 10px;
  margin: 0 0 28px;
  padding: 0;
  list-style: none;
}
.grant-list li {
  padding: 14px 16px;
  border-left: 3px solid #d4a43a;
  background: #f8f8f8;
}
.grant-title {
  display: block;
  margin-bottom: 4px;
  font-weight: 650;
}
.grant-copy {
  display: block;
  color: #404040;
  font-size: 14px;
  line-height: 1.45;
}
.notice {
  margin: 0 0 28px;
  padding: 14px 16px;
  border: 1px solid #d9d9d9;
  color: #404040;
  font-size: 14px;
  line-height: 1.5;
}
.actions {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 12px;
}
button,
.cancel {
  min-height: 44px;
  padding: 0 18px;
  border: 1px solid #0a1636;
  font: inherit;
  font-size: 15px;
  font-weight: 650;
  text-decoration: none;
}
button {
  background: #0a1636;
  color: #ffffff;
  cursor: pointer;
}
.cancel {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  color: #0a1636;
  background: #ffffff;
}
@media (max-width: 640px) {
  body { padding: 0; place-items: stretch; }
  .shell { width: 100%; min-height: 100vh; border-width: 0; }
  .header, .content { padding-left: 20px; padding-right: 20px; }
  .summary { grid-template-columns: 1fr; }
  h1 { font-size: 25px; }
  button, .cancel { width: 100%; }
}
"#;

    format!(
        r#"<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <title>Authorize MCP Client</title>
  <style>{style}</style>
</head>
<body>
  <main class="shell">
    <section class="header">
      <p class="eyebrow">Everruns MCP OAuth</p>
      <div class="client-head">
        {client_logo}
        <h1>Authorize this MCP client?</h1>
      </div>
      <p class="client"><strong>{client_name}</strong> (self-declared name) is requesting access to Everruns as <strong>{user_name}</strong>.</p>
      {client_verified}
      {client_links}
    </section>
    <section class="content">
      <div class="summary" aria-label="Authorization details">
        <div class="field">
          <span class="field-label">Client ID</span>
          <span class="field-value">{client_id}</span>
        </div>
        <div class="field">
          <span class="field-label">Signed in as</span>
          <span class="field-value">{user_name} &lt;{user_email}&gt;</span>
          {switch_account_row}
        </div>
        <div class="field">
          <span class="field-label">Selected redirect host</span>
          <span class="field-value">{redirect_host}</span>
        </div>
        <div class="field">
          <span class="field-label">Redirect URI</span>
          <span class="field-value">{redirect_uri}</span>
        </div>
        <div class="field">
          <span class="field-label">Granted scope</span>
          <span class="field-value scope-row">{scope_chips}</span>
        </div>
      </div>

      <h2>Approving allows this client to</h2>
      <ul class="grant-list">
        <li>
          <span class="grant-title">Use Everruns MCP</span>
          <span class="grant-copy">Read and change data, run agents, and send messages across all organizations you can access. Runs can incur costs. This is not read-only access.</span>
        </li>
        <li>
          <span class="grant-title">Act as your signed-in user</span>
          <span class="grant-copy">Requests are authorized as {user_name} using your access to each organization you are a member of.</span>
        </li>
        <li>
          <span class="grant-title">Keep a connection token</span>
          <span class="grant-copy">The client receives an access token and refresh token. It does not receive your Everruns password.</span>
        </li>
      </ul>

      <p class="notice">{redirect_notice} Only approve software you trust. You can revoke access in Settings > AI clients. Revocation can take about 30 seconds.</p>

      <form method="post" action="/oauth/authorize">
        <input type="hidden" name="client_id" value="{client_id}">
        <input type="hidden" name="redirect_uri" value="{redirect_uri}">
        <input type="hidden" name="response_type" value="{response_type}">
        <input type="hidden" name="code_challenge" value="{code_challenge}">
        <input type="hidden" name="code_challenge_method" value="{code_challenge_method}">
        <input type="hidden" name="state" value="{state}">
        <input type="hidden" name="scope" value="{scope}">
        <input type="hidden" name="csrf_token" value="{csrf_token}">
        <input type="hidden" name="resource" value="{resource}">
        <div class="actions">
          <button type="submit">Authorize client</button>
          <a class="cancel" href="{cancel_url}">Cancel</a>
        </div>
      </form>
    </section>
  </main>
</body>
</html>"#,
        style = stylesheet,
        client_name = escape_html(client_name),
        client_logo = client_logo,
        client_verified = client_verified,
        client_links = client_links,
        client_id = escape_html(&query.client_id),
        user_name = escape_html(&user.name),
        user_email = escape_html(&user.email),
        switch_account_row = switch_account_row(&user.name, switch_url),
        redirect_uri = escape_html(&query.redirect_uri),
        redirect_host = escape_html(&redirect_host),
        redirect_notice = redirect_notice,
        resource = escape_html(query.resource.as_deref().unwrap_or("")),
        scope_chips = scope_chips,
        response_type = escape_html(&query.response_type),
        code_challenge = escape_html(&query.code_challenge),
        code_challenge_method = escape_html(&query.code_challenge_method),
        state = escape_html(&query.state),
        scope = escape_html(&normalized_scope),
        csrf_token = escape_html(csrf_token),
        cancel_url = escape_html(&cancel_url),
    )
}

fn validate_scope(scope: &str) -> Result<(), AuthError> {
    if scope.split_whitespace().any(|value| value != "mcp") {
        return Err(AuthError::bad_request(
            "Unsupported scope: only mcp (full access) is supported",
        ));
    }
    Ok(())
}

fn render_scope_chips(scope: &str) -> String {
    scope
        .split_whitespace()
        .map(|scope| format!(r#"<span class="scope">{}</span>"#, escape_html(scope)))
        .collect::<Vec<_>>()
        .join("")
}

fn escape_html(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// POST /oauth/token — Token exchange (authorization_code or refresh_token grant)
///
/// Accepts both `application/x-www-form-urlencoded` (per OAuth spec) and
/// `application/json` (sent by some MCP clients like Cursor).
async fn oauth_token(
    State(state): State<McpOAuthState>,
    connect_info: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Result<Json<OAuthTokenResponse>, OAuthErrorResponse> {
    let content_type = headers
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");

    tracing::debug!(content_type, "MCP OAuth: token request received");

    let req: OAuthTokenRequest = if content_type.contains("application/json") {
        serde_json::from_slice(&body).map_err(|e| {
            tracing::warn!(%e, "Failed to parse JSON token request");
            OAuthErrorResponse {
                error: "invalid_request".to_string(),
                error_description: Some(format!("Invalid JSON body: {e}")),
            }
        })?
    } else {
        serde_urlencoded::from_bytes(&body).map_err(|e| {
            tracing::warn!(%e, "Failed to parse form token request");
            OAuthErrorResponse {
                error: "invalid_request".to_string(),
                error_description: Some(format!("Invalid form body: {e}")),
            }
        })?
    };
    let ip = audit::client_ip_from_connect_info(connect_info, &headers);

    tracing::debug!(grant_type = %req.grant_type, "MCP OAuth: processing token grant");

    let result = match req.grant_type.as_str() {
        "authorization_code" => handle_authorization_code_grant(&state, &req, ip).await,
        "refresh_token" => handle_refresh_token_grant(&state, &req, ip).await,
        _ => Err(OAuthErrorResponse {
            error: "unsupported_grant_type".to_string(),
            error_description: Some("Supported: authorization_code, refresh_token".to_string()),
        }),
    };
    match &result {
        Ok(_) => tracing::info!(grant_type = %req.grant_type, "MCP OAuth: token grant succeeded"),
        Err(e) => {
            tracing::warn!(grant_type = %req.grant_type, error = %e.error, desc = ?e.error_description, "MCP OAuth: token grant failed")
        }
    }
    result
}

fn invalid_client(description: &str) -> OAuthErrorResponse {
    OAuthErrorResponse {
        error: "invalid_client".to_string(),
        error_description: Some(description.to_string()),
    }
}

/// The `iss` of an unverified JWT, used only to find which client to verify
/// the assertion against when the request names no `client_id`.
fn assertion_issuer(assertion: &str) -> Option<String> {
    use base64::Engine;
    let payload = assertion.split('.').nth(1)?;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload)
        .ok()?;
    let claims: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    claims.get("iss")?.as_str().map(str::to_string)
}

/// Identify and authenticate the client of a token request.
///
/// - Registered clients: `client_secret` checked when sent; public clients
///   rely on PKCE (unchanged behavior).
/// - Metadata-document clients never send a secret. `none` relies on PKCE;
///   `private_key_jwt` must send a valid, unused RFC 7523 assertion.
///
/// The row is the one cached at consent time; the document is not re-fetched.
async fn authenticate_client(
    state: &McpOAuthState,
    req: &OAuthTokenRequest,
) -> Result<OAuthClientRow, OAuthErrorResponse> {
    let assertion = match (
        req.client_assertion_type.as_deref(),
        req.client_assertion.as_deref(),
    ) {
        (None, None) => None,
        (Some(cimd::JWT_BEARER_ASSERTION), Some(assertion)) => Some(assertion),
        _ => return Err(invalid_client("Unsupported client_assertion_type")),
    };
    let client_id = req
        .client_id
        .clone()
        .or_else(|| assertion.and_then(assertion_issuer))
        .ok_or_else(|| OAuthErrorResponse {
            error: "invalid_request".to_string(),
            error_description: Some("client_id is required".to_string()),
        })?;
    let client = state
        .db
        .get_oauth_client_by_client_id(&client_id)
        .await
        .map_err(|_| OAuthErrorResponse {
            error: "server_error".to_string(),
            error_description: None,
        })?
        .ok_or_else(|| invalid_client("Unknown client_id"))?;

    if !client.is_metadata_document() {
        if assertion.is_some() {
            return Err(invalid_client(
                "Client assertions are only accepted from metadata-document clients",
            ));
        }
        // Verify client secret if provided (confidential client).
        // Public clients (most MCP clients) rely on PKCE alone.
        if let Some(client_secret) = req.client_secret.as_deref() {
            let secret_hash = hash_value(client_secret);
            if !constant_time_eq(secret_hash.as_bytes(), client.client_secret_hash.as_bytes()) {
                return Err(invalid_client("Invalid client_secret"));
            }
        }
        return Ok(client);
    }

    if req.client_secret.is_some() {
        return Err(invalid_client(
            "Metadata-document clients cannot use a client secret",
        ));
    }
    match (cimd::auth_method(&client), assertion) {
        (Some(ClientMetadataAuthMethod::None), None) => Ok(client),
        (Some(ClientMetadataAuthMethod::None), Some(_)) => Err(invalid_client(
            "Client declares token_endpoint_auth_method none",
        )),
        (Some(ClientMetadataAuthMethod::PrivateKeyJwt), Some(assertion)) => {
            let token_endpoint = state.token_endpoint();
            let issuer = state.issuer_url.trim_end_matches('/').to_string();
            let jti = cimd::verify_client_assertion(
                state.client_documents.as_ref(),
                &client,
                assertion,
                &[token_endpoint.as_str(), issuer.as_str()],
            )
            .await
            .map_err(invalid_client)?;
            if !state
                .client_assertion_replay
                .try_record(&format!("mcp-oauth-assertion:{}", client.client_id), &jti)
                .await
            {
                return Err(invalid_client("Client assertion was already used"));
            }
            Ok(client)
        }
        (Some(ClientMetadataAuthMethod::PrivateKeyJwt), None) => Err(invalid_client(
            "Client declares private_key_jwt; send a client_assertion",
        )),
        (None, _) => Err(invalid_client("Unsupported client authentication method")),
    }
}

async fn handle_authorization_code_grant(
    state: &McpOAuthState,
    req: &OAuthTokenRequest,
    ip: Option<String>,
) -> Result<Json<OAuthTokenResponse>, OAuthErrorResponse> {
    let code = req.code.as_deref().ok_or_else(|| OAuthErrorResponse {
        error: "invalid_request".to_string(),
        error_description: Some("code is required".to_string()),
    })?;
    let client = authenticate_client(state, req).await?;
    let client_id = client.client_id.as_str();
    let redirect_uri = req
        .redirect_uri
        .as_deref()
        .ok_or_else(|| OAuthErrorResponse {
            error: "invalid_request".to_string(),
            error_description: Some("redirect_uri is required".to_string()),
        })?;
    let code_verifier = req
        .code_verifier
        .as_deref()
        .ok_or_else(|| OAuthErrorResponse {
            error: "invalid_request".to_string(),
            error_description: Some("code_verifier is required".to_string()),
        })?;

    // Look up and consume authorization code
    let code_hash = hash_value(code);
    let auth_code = state
        .db
        .get_oauth_authorization_code_by_hash(&code_hash)
        .await
        .map_err(|_| OAuthErrorResponse {
            error: "server_error".to_string(),
            error_description: None,
        })?
        .ok_or_else(|| OAuthErrorResponse {
            error: "invalid_grant".to_string(),
            error_description: Some("Invalid or expired authorization code".to_string()),
        })?;

    // Check not already consumed
    if auth_code.consumed {
        return Err(OAuthErrorResponse {
            error: "invalid_grant".to_string(),
            error_description: Some("Authorization code already used".to_string()),
        });
    }

    // Validate client_id matches
    if auth_code.client_id != client_id {
        return Err(OAuthErrorResponse {
            error: "invalid_grant".to_string(),
            error_description: Some("client_id mismatch".to_string()),
        });
    }

    resource::check_token_resource(&state.issuer_url, req.resource.as_deref(), &auth_code.scope)?;

    // Validate redirect_uri matches
    if !redirect_uri_matches(&auth_code.redirect_uri, redirect_uri) {
        return Err(OAuthErrorResponse {
            error: "invalid_grant".to_string(),
            error_description: Some("redirect_uri mismatch".to_string()),
        });
    }

    // Verify PKCE
    if !verify_pkce_s256(code_verifier, &auth_code.code_challenge) {
        return Err(OAuthErrorResponse {
            error: "invalid_grant".to_string(),
            error_description: Some("PKCE verification failed".to_string()),
        });
    }

    // Consume the code (one-time use). This is an atomic
    // `UPDATE ... WHERE consumed = FALSE RETURNING ...` that returns `false`
    // when a concurrent request already consumed this code. The earlier
    // `auth_code.consumed` check is a stale read taken before PKCE validation,
    // so relying on it alone lets two concurrent `authorization_code` grants
    // for the same code both pass and mint tokens (auth-code replay TOCTOU).
    // Treat losing the atomic consume as `invalid_grant` so only the first
    // redemption succeeds — mirrors the refresh-token rotation gate above.
    let consumed = state
        .db
        .consume_oauth_authorization_code(auth_code.id)
        .await
        .map_err(|_| OAuthErrorResponse {
            error: "server_error".to_string(),
            error_description: None,
        })?;
    if !consumed {
        return Err(OAuthErrorResponse {
            error: "invalid_grant".to_string(),
            error_description: Some("Authorization code already used".to_string()),
        });
    }

    // Fetch user to populate token claims
    let user = state
        .db
        .get_user(auth_code.user_id)
        .await
        .map_err(|_| OAuthErrorResponse {
            error: "server_error".to_string(),
            error_description: None,
        })?
        .ok_or_else(|| OAuthErrorResponse {
            error: "server_error".to_string(),
            error_description: Some("User not found".to_string()),
        })?;

    // The approval this code was issued under; rejected once revoked.
    let grant = grants::live_grant(state, client_id, auth_code.user_id, None).await?;
    let access_token = grants::mint_access_token(
        state,
        &user,
        &grant,
        &resource::audience(&auth_code.scope, &state.mcp_resource()),
    )?;

    // Generate refresh token
    let refresh_token_raw = generate_random_hex();
    let refresh_token_hash = hash_value(&refresh_token_raw);

    state
        .db
        .create_oauth_refresh_token(CreateOAuthRefreshTokenRow {
            token_hash: refresh_token_hash,
            client_id: client_id.to_string(),
            user_id: auth_code.user_id,
            org_id: auth_code.org_id,
            scope: auth_code.scope.clone(),
            expires_at: Utc::now() + Duration::seconds(MCP_REFRESH_TOKEN_LIFETIME_SECS),
            grant_id: grant.id,
            family_id: None,
        })
        .await
        .map_err(|_| OAuthErrorResponse {
            error: "server_error".to_string(),
            error_description: None,
        })?;

    // Cleanup expired codes (fire and forget)
    let db = state.db.clone();
    tokio::spawn(async move {
        let _ = db.delete_expired_oauth_authorization_codes().await;
    });

    audit::emit(
        state.db.clone(),
        auth_code.org_id,
        Some(auth_code.user_id),
        "auth.mcp_oauth.token",
        ip,
        serde_json::json!({"client_id": client_id, "grant_type": "authorization_code"}),
    );

    Ok(Json(OAuthTokenResponse {
        access_token,
        token_type: "Bearer".to_string(),
        scope: default_scope(),
        expires_in: state.jwt_service.access_token_lifetime_secs(),
        refresh_token: Some(refresh_token_raw),
    }))
}

async fn handle_refresh_token_grant(
    state: &McpOAuthState,
    req: &OAuthTokenRequest,
    ip: Option<String>,
) -> Result<Json<OAuthTokenResponse>, OAuthErrorResponse> {
    let refresh_token = req
        .refresh_token
        .as_deref()
        .ok_or_else(|| OAuthErrorResponse {
            error: "invalid_request".to_string(),
            error_description: Some("refresh_token is required".to_string()),
        })?;
    let client = authenticate_client(state, req).await?;
    let client_id = client.client_id.as_str();

    // Look up refresh token
    let token_hash = hash_value(refresh_token);
    let stored_token = state
        .db
        .get_oauth_refresh_token_by_hash(&token_hash)
        .await
        .map_err(|_| OAuthErrorResponse {
            error: "server_error".to_string(),
            error_description: None,
        })?
        .ok_or_else(|| OAuthErrorResponse {
            error: "invalid_grant".to_string(),
            error_description: Some("Invalid or expired refresh token".to_string()),
        })?;

    // Validate client_id matches
    if stored_token.client_id != client_id {
        return Err(OAuthErrorResponse {
            error: "invalid_grant".to_string(),
            error_description: Some("client_id mismatch".to_string()),
        });
    }

    resource::check_token_resource(
        &state.issuer_url,
        req.resource.as_deref(),
        &stored_token.scope,
    )?;

    // Fetch user
    let user = state
        .db
        .get_user(stored_token.user_id)
        .await
        .map_err(|_| OAuthErrorResponse {
            error: "server_error".to_string(),
            error_description: None,
        })?
        .ok_or_else(|| OAuthErrorResponse {
            error: "server_error".to_string(),
            error_description: Some("User not found".to_string()),
        })?;

    let grant = grants::live_grant(state, client_id, user.id, stored_token.grant_id).await?;
    let access_token = grants::mint_access_token(
        state,
        &user,
        &grant,
        &resource::audience(&stored_token.scope, &state.mcp_resource()),
    )?;

    // Generate new refresh token (rotation)
    let new_refresh_token = generate_random_hex();
    let new_refresh_token_hash = hash_value(&new_refresh_token);

    // Rotate the old refresh token: the gate that closes concurrent refresh
    // races, with one replay allowed in a short grace window (rotation.rs).
    let consumed_token = rotation::rotate(state, client_id, &token_hash).await?;
    if consumed_token.client_id != client_id {
        return Err(OAuthErrorResponse {
            error: "invalid_grant".to_string(),
            error_description: Some("client_id mismatch".to_string()),
        });
    }

    state
        .db
        .create_oauth_refresh_token(CreateOAuthRefreshTokenRow {
            token_hash: new_refresh_token_hash,
            client_id: client_id.to_string(),
            user_id: stored_token.user_id,
            org_id: stored_token.org_id,
            scope: stored_token.scope.clone(),
            expires_at: Utc::now() + Duration::seconds(MCP_REFRESH_TOKEN_LIFETIME_SECS),
            grant_id: grant.id,
            family_id: Some(consumed_token.family()),
        })
        .await
        .map_err(|_| OAuthErrorResponse {
            error: "server_error".to_string(),
            error_description: None,
        })?;

    audit::emit(
        state.db.clone(),
        stored_token.org_id,
        Some(stored_token.user_id),
        "auth.mcp_oauth.token",
        ip,
        serde_json::json!({"client_id": client_id, "grant_type": "refresh_token"}),
    );

    Ok(Json(OAuthTokenResponse {
        access_token,
        token_type: "Bearer".to_string(),
        scope: default_scope(),
        expires_in: state.jwt_service.access_token_lifetime_secs(),
        refresh_token: Some(new_refresh_token),
    }))
}

#[cfg(test)]
mod tests;
