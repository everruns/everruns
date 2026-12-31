// Authentication HTTP routes
// Decision: Use /v1/platform/auth/* prefix for all auth endpoints (consistent with other API routes)
// Decision: Support both JSON and cookie-based sessions

use axum::{
    Json, Router,
    body::Body,
    extract::{ConnectInfo, Extension, FromRef, Path, Query, State},
    http::{HeaderMap, Request, StatusCode},
    middleware::{self, Next},
    response::{Redirect, Response},
    routing::{get, post},
};
use axum_extra::extract::cookie::{Cookie, CookieJar, SameSite};
use chrono::{Duration, Utc};
use everruns_contracts::error_causes::WithCauses as _;
use everruns_core::{DEFAULT_ORG_ID, OrgRole};
use rand::RngExt;
use serde::{Deserialize, Serialize};
use std::net::SocketAddr;
use utoipa::ToSchema;
use uuid::Uuid;

use super::audit;
use super::rate_limit::extract_client_ip;

use super::{
    builtin::{self, BuiltinAuthBackend},
    config::AuthMode,
    jwt::hash_token,
    middleware::{AuthError, AuthMethod, AuthState, AuthUser, ORG_COOKIE_NAME},
    oauth::{GitHubOAuthService, GoogleOAuthService, OAuthProvider},
    oidc::{OidcFlow, OidcService},
};
use crate::security::constant_time_eq;
/// Enable AuthUser extractor when BuiltinAuthBackend is the route state.
/// AuthUser needs AuthState via FromRef — this converts BuiltinAuthBackend to AuthState.
impl FromRef<BuiltinAuthBackend> for AuthState {
    fn from_ref(backend: &BuiltinAuthBackend) -> Self {
        AuthState::new(backend.config.clone(), std::sync::Arc::new(backend.clone()))
    }
}

use crate::storage::{
    CreateRefreshTokenRow, CreateUserRow, UserRow,
    password::{hash_password, verify_password},
};

/// Generate a random state string for OAuth (32 hex characters)
fn generate_oauth_state() -> String {
    let mut rng = rand::rng();
    let bytes: [u8; 16] = rng.random();
    hex::encode(bytes)
}

/// Extract the lowercased domain from an email address.
fn email_domain_lowercase(email: &str) -> Option<String> {
    email
        .rsplit_once('@')
        .map(|(_, d)| d.trim().to_ascii_lowercase())
        .filter(|d| !d.is_empty())
}

/// Normalize a configured `allowed_domains` entry: trim whitespace, drop an
/// optional leading `@`, lowercase. Returns `None` for empty entries so a
/// stray `,` in `AUTH_GOOGLE_ALLOWED_DOMAINS=,company.com` does not silently
/// match every email.
///
/// Matching is intentionally **exact-domain** (not suffix).
/// `company.com` does not authorize `attacker.company.com`. Operators who
/// want subdomains must list each one explicitly.
fn normalize_allowed_domain(entry: &str) -> Option<String> {
    let trimmed = entry.trim().strip_prefix('@').unwrap_or(entry.trim());
    let cleaned = trimmed.trim();
    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned.to_ascii_lowercase())
    }
}

/// Whether `email` belongs to one of `allowed_domains` (case-insensitive,
/// **exact** match against the lowercased host portion of the address).
/// Accepts configured entries written as either `company.com` or
/// `@company.com` so a small operator typo is not silently permissive.
fn email_domain_allowed(email: &str, allowed_domains: &[String]) -> bool {
    let Some(domain) = email_domain_lowercase(email) else {
        return false;
    };
    allowed_domains
        .iter()
        .filter_map(|d| normalize_allowed_domain(d))
        .any(|d| d == domain)
}

/// Per-provider identity gates applied after `exchange_code` and before any
/// user lookup or creation. Returns the audit `reason` string when the
/// identity must be rejected.
///
/// Google: must report `email_verified` and, when `allowed_domains` is set,
/// the email domain must be in that list. GitHub: must report `email_verified`
/// (derived from the real provider flag, not hardcoded — see EVE-702) so an
/// attacker cannot pre-empt an account with an unverified GitHub address.
fn oauth_identity_rejection_reason(
    provider: super::oauth::OAuthProvider,
    config: &super::config::AuthConfig,
    user_info: &super::oauth::OAuthUserInfo,
) -> Option<&'static str> {
    match provider {
        super::oauth::OAuthProvider::Google => {
            if !user_info.email_verified {
                return Some("email_unverified");
            }
            if let Some(google) = config.google.as_ref()
                && let Some(allowed) = google.allowed_domains.as_ref()
            {
                let any_real = allowed
                    .iter()
                    .any(|d| normalize_allowed_domain(d).is_some());
                if any_real && !email_domain_allowed(&user_info.email, allowed) {
                    return Some("domain_not_allowed");
                }
            }
            None
        }
        // OIDC: an absent `email_verified` claim counts as unverified.
        super::oauth::OAuthProvider::GitHub | super::oauth::OAuthProvider::Oidc => {
            if !user_info.email_verified {
                return Some("email_unverified");
            }
            None
        }
    }
}

/// Returns the audit reason when an existing same-email account must not be auto-linked to an OAuth
/// identity. Verified OAuth proves the callback caller owns the mailbox now, but an unverified
/// password account may have been pre-created by an attacker who never controlled that mailbox.
/// Likewise, provider verification alone is insufficient to link two OAuth identities: stale or
/// reassigned email claims could otherwise grant cross-provider access.
fn existing_oauth_link_rejection_reason(
    existing: &UserRow,
    provider: &str,
) -> Option<&'static str> {
    if matches!(
        existing.auth_provider.as_deref(),
        Some(existing_provider) if existing_provider != "local" && existing_provider != provider
    ) {
        return Some("email_bound_to_different_provider");
    }

    if !existing.email_verified {
        return Some("existing_email_unverified");
    }

    None
}

/// Login request
#[derive(Debug, Deserialize, ToSchema)]
pub struct LoginRequest {
    pub email: String,
    pub password: String,
}

/// Register request
#[derive(Debug, Deserialize, ToSchema)]
pub struct RegisterRequest {
    pub email: String,
    pub password: String,
    /// Optional human-readable name. Minimal signup only asks for email +
    /// password; when omitted (or blank) the display name is derived from the
    /// email local-part. Safe to render in user-facing messages.
    #[serde(default)]
    pub name: Option<String>,
    /// Captcha token, required when `/v1/platform/auth/config` advertises a captcha.
    #[serde(default)]
    pub captcha_token: Option<String>,
}

/// Derive a friendly display name from an email address when the client does not supply one
/// (minimal signup flow). Uses the local-part (before `@`), splits on `.`/`_`/`-`, capitalizes each
/// word, and joins with spaces: `eli@acme.com` → "Eli", `eli.wong@x.com` → "Eli Wong". Falls back
/// to the raw email if the local-part yields nothing usable.
fn display_name_from_email(email: &str) -> String {
    let local = email.split('@').next().unwrap_or(email);
    let derived = local
        .split(['.', '_', '-'])
        .filter(|part| !part.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ");
    if derived.trim().is_empty() {
        email.to_string()
    } else {
        derived
    }
}

/// Token response
#[derive(Debug, Serialize, ToSchema)]
pub struct TokenResponse {
    pub access_token: String,
    pub token_type: String,
    pub expires_in: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refresh_token: Option<String>,
}

/// Organization membership in user response
#[derive(Debug, Serialize, ToSchema)]
pub struct OrgMembershipResponse {
    /// Prefixed public identifier. See [ID Schema](https://everruns.com/docs/advanced/id-schema/).
    pub public_id: String,
    /// Human-readable name. Safe to render in user-facing messages.
    pub name: String,
    pub role: String,
}

/// User info response
#[derive(Debug, Serialize, ToSchema)]
pub struct UserInfoResponse {
    /// Prefixed public identifier. See [ID Schema](https://everruns.com/docs/advanced/id-schema/).
    pub id: String,
    pub email: String,
    /// Human-readable name. Safe to render in user-facing messages.
    pub name: String,
    pub roles: Vec<String>,
    pub avatar_url: Option<String>,
    /// Whether the account's email address has been verified. Drives the
    /// in-app "verify your email" nudge so a signed-in but unverified user has
    /// a surfaced path to verification (auth-flow dead-end audit).
    pub email_verified: bool,
    /// Organizations the user belongs to
    #[serde(skip_serializing_if = "Option::is_none")]
    pub organizations: Option<Vec<OrgMembershipResponse>>,
    /// Scope of the authenticating PAT (`*` or `read`); null for cookie or JWT.
    pub token_scope: Option<&'static str>,
}

/// Refresh token request
#[derive(Debug, Deserialize, ToSchema)]
pub struct RefreshTokenRequest {
    pub refresh_token: String,
}

/// Request to start a password reset (or resend a verification email).
/// Only the email is supplied; the response is intentionally identical
/// regardless of whether the account exists (account-enumeration safety).
#[derive(Debug, Deserialize, ToSchema)]
pub struct EmailOnlyRequest {
    pub email: String,
    /// Captcha token, required when `/v1/platform/auth/config` advertises a captcha.
    #[serde(default)]
    pub captcha_token: Option<String>,
}

/// Request to complete a password reset with the emailed token.
#[derive(Debug, Deserialize, ToSchema)]
pub struct ResetPasswordRequest {
    pub token: String,
    pub password: String,
}

/// Request to verify an email address with the emailed token.
#[derive(Debug, Deserialize, ToSchema)]
pub struct VerifyEmailRequest {
    pub token: String,
}

/// Generic success body. Account-recovery endpoints return this with no
/// account-specific detail so callers cannot probe which emails are registered.
#[derive(Debug, Serialize, ToSchema)]
pub struct OkResponse {
    pub ok: bool,
}

impl OkResponse {
    fn ok() -> Json<Self> {
        Json(Self { ok: true })
    }
}

/// Cookie name for OAuth CSRF state (TM-AUTH-007)
const OAUTH_STATE_COOKIE: &str = "oauth_state";
/// Cookie holding the OIDC nonce and PKCE verifier between redirect and callback.
const OIDC_FLOW_COOKIE: &str = "oidc_flow";

/// OAuth callback query parameters. `code`/`state` are optional so a provider error callback (e.g.
/// `?error=access_denied` when the user cancels the consent screen) is handled by the branded
/// redirect flow instead of failing axum's extractor with a bare 400.
#[derive(Debug, Deserialize)]
pub struct OAuthCallbackQuery {
    pub code: Option<String>,
    pub state: Option<String>,
    /// Provider-reported error code, if the provider redirected with one.
    pub error: Option<String>,
}

/// Auth configuration response
#[derive(Debug, Serialize, ToSchema)]
pub struct AuthConfigResponse {
    pub mode: String,
    /// Trusted configured origin hosting the login page. Absent means the
    /// frontend's same-origin `/login` route.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub login_origin: Option<String>,
    pub password_auth_enabled: bool,
    pub oauth_providers: Vec<String>,
    /// Name for the `oidc` provider's sign-in button. Absent when no OpenID
    /// Connect provider is configured.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub oidc_name: Option<String>,
    pub signup_enabled: bool,
    /// True when email/password signup ends at a "check your email"
    /// confirmation instead of an instant session (AUTH_SIGNUP_EMAIL_CONFIRM).
    pub signup_email_confirm: bool,
    /// Bot-mitigation challenge the UI must solve on abuse-prone auth forms
    /// (register / forgot-password / resend-verification). Absent when no
    /// captcha is configured.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub captcha: Option<CaptchaConfigResponse>,
}

/// Public captcha configuration (site key only — never the secret).
#[derive(Debug, Serialize, ToSchema)]
pub struct CaptchaConfigResponse {
    /// Challenge provider; currently always `turnstile`.
    pub provider: String,
    pub site_key: String,
}

pub(super) fn oauth_providers(config: &super::config::AuthConfig) -> Vec<String> {
    if !config.oauth_enabled() {
        return Vec::new();
    }

    let mut providers = Vec::new();
    if config.google.is_some() {
        providers.push("google".to_string());
    }
    if config.github.is_some() {
        providers.push("github".to_string());
    }
    if config.oidc.is_some() {
        providers.push(super::oidc::OIDC_ROUTE_ID.to_string());
    }
    providers
}

pub(super) fn oidc_name(config: &super::config::AuthConfig) -> Option<String> {
    let oidc = config.oidc.as_ref().filter(|_| config.oauth_enabled())?;
    Some(oidc.display_name.clone())
}

fn ensure_oauth_enabled(config: &super::config::AuthConfig) -> Result<(), AuthError> {
    if config.oauth_enabled() {
        return Ok(());
    }
    Err(AuthError::unauthorized("OAuth authentication is disabled"))
}

/// Rate limit middleware for login endpoint
async fn rate_limit_login(
    State(state): State<BuiltinAuthBackend>,
    req: Request<Body>,
    next: Next,
) -> Response {
    let ip = extract_client_ip(&req);
    if let Err(e) = state.rate_limiter.check_login(ip).await {
        return e.into();
    }
    next.run(req).await
}

/// Rate limit middleware for register endpoint
async fn rate_limit_register(
    State(state): State<BuiltinAuthBackend>,
    req: Request<Body>,
    next: Next,
) -> Response {
    let ip = extract_client_ip(&req);
    if let Err(e) = state.rate_limiter.check_register(ip).await {
        return e.into();
    }
    next.run(req).await
}

/// Rate limit middleware for refresh endpoint
pub(crate) async fn rate_limit_refresh(
    State(state): State<BuiltinAuthBackend>,
    req: Request<Body>,
    next: Next,
) -> Response {
    let ip = extract_client_ip(&req);
    if let Err(e) = state.rate_limiter.check_refresh(ip).await {
        return e.into();
    }
    next.run(req).await
}

/// Create auth routes
pub fn routes(state: BuiltinAuthBackend) -> Router {
    // Rate-limited routes (sensitive auth endpoints)
    let login_route = Router::new()
        .route("/v1/platform/auth/login", post(login))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            rate_limit_login,
        ));
    let register_route = Router::new()
        .route("/v1/platform/auth/register", post(register))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            rate_limit_register,
        ));
    let refresh_route = Router::new()
        .route("/v1/platform/auth/refresh", post(refresh_token))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            rate_limit_refresh,
        ));

    // Account-recovery routes. These are reused enumeration-safe email and
    // token flows. They send email (forgot-password / resend-verification) or
    // mutate credentials (reset-password / verify-email), so they share the
    // register rate limiter to throttle abuse per client IP.
    let recovery_routes = Router::new()
        .route("/v1/platform/auth/forgot-password", post(forgot_password))
        .route("/v1/platform/auth/reset-password", post(reset_password))
        .route("/v1/platform/auth/verify-email", post(verify_email))
        .route(
            "/v1/platform/auth/resend-verification",
            post(resend_verification),
        )
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            rate_limit_register,
        ));

    // OAuth endpoints share the login limiter: the redirect mints state
    // cookies and the callback performs an outbound token exchange plus DB
    // writes per hit — neither should be free to flood.
    let oauth_routes = Router::new()
        .route("/v1/platform/auth/oauth/{provider}", get(oauth_redirect))
        .route("/v1/auth/callback/{provider}", get(oauth_callback))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            rate_limit_login,
        ));

    Router::new()
        // Public routes (no rate limit needed)
        .route("/v1/platform/auth/config", get(get_auth_config))
        .route("/v1/platform/auth/logout", post(logout))
        // Protected routes
        .route("/v1/platform/auth/me", get(get_current_user))
        // Merge rate-limited routes
        .merge(login_route)
        .merge(register_route)
        .merge(refresh_route)
        .merge(recovery_routes)
        .merge(oauth_routes)
        .with_state(state)
}

/// GET /v1/platform/auth/config - Get authentication configuration
pub async fn get_auth_config(State(state): State<BuiltinAuthBackend>) -> Json<AuthConfigResponse> {
    Json(AuthConfigResponse {
        mode: state.config.mode.as_str().to_string(),
        login_origin: state.config.login_origin.clone(),
        password_auth_enabled: state.config.password_auth_enabled(),
        oauth_providers: oauth_providers(&state.config),
        oidc_name: oidc_name(&state.config),
        signup_enabled: state.config.signup_enabled(),
        signup_email_confirm: state.config.signup_email_confirm,
        captcha: state
            .config
            .turnstile
            .as_ref()
            .map(|t| CaptchaConfigResponse {
                provider: "turnstile".to_string(),
                site_key: t.site_key.clone(),
            }),
    })
}

/// Enforce the configured captcha on an abuse-prone auth endpoint. No-op when
/// no captcha is configured. Fail closed: a missing/invalid token is a
/// generic 403 (independent of account existence, so not an enumeration
/// oracle); a siteverify outage is a 503 the client may retry.
async fn enforce_auth_captcha(
    state: &BuiltinAuthBackend,
    token: Option<&str>,
    remote_ip: Option<std::net::IpAddr>,
) -> Result<(), AuthError> {
    let Some(turnstile) = state.config.turnstile.as_ref() else {
        return Ok(());
    };
    let outcome = crate::api::turnstile::TurnstileVerifier::default()
        .verify(&turnstile.secret_key, token.unwrap_or(""), remote_ip)
        .await;
    match outcome {
        crate::api::turnstile::TurnstileOutcome::Allowed => Ok(()),
        crate::api::turnstile::TurnstileOutcome::Rejected => Err(AuthError::forbidden(
            "Verification failed. Please try again.",
        )),
        crate::api::turnstile::TurnstileOutcome::Unavailable => Err(AuthError::internal(
            "Verification is temporarily unavailable. Please try again.",
        )),
    }
}

/// POST /v1/platform/auth/login - Login with email and password
pub async fn login(
    State(state): State<BuiltinAuthBackend>,
    connect_info: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    jar: CookieJar,
    Json(req): Json<LoginRequest>,
) -> Result<(CookieJar, Json<TokenResponse>), AuthError> {
    let ip = audit::client_ip_from_connect_info(connect_info, &headers);

    // In admin mode, check admin credentials directly (no database lookup)
    if state.config.mode == AuthMode::Admin {
        // Constant-time comparison of both email and password, combined with a
        // non-short-circuiting `&`, so login timing does not reveal which field
        // matched or how many leading bytes of the password were correct.
        if let Some(admin) = &state.config.admin
            && (constant_time_eq(req.email.as_bytes(), admin.email.as_bytes())
                & constant_time_eq(req.password.as_bytes(), admin.password.as_bytes()))
        {
            // Create or get admin user
            let user = get_or_create_admin_user(&state, admin).await?;
            audit::emit(
                state.db.clone(),
                DEFAULT_ORG_ID,
                Some(user.id),
                "auth.login.success",
                ip,
                serde_json::json!({"method": "admin"}),
            );
            return generate_token_response(&state, jar, &user).await;
        }
        // Admin mode only allows the configured admin credentials
        audit::emit(
            state.db.clone(),
            DEFAULT_ORG_ID,
            None,
            "auth.login.failure",
            ip,
            serde_json::json!({"method": "admin", "reason": "invalid_credentials"}),
        );
        return Err(AuthError::unauthorized("Invalid email or password"));
    }

    // Check if password auth is enabled (for non-admin modes)
    if !state.config.password_auth_enabled() {
        return Err(AuthError::unauthorized(
            "Password authentication is disabled",
        ));
    }

    // TM-AUTH-001: per-account throttle across ALL source IPs — the per-IP
    // middleware alone leaves a single account open to distributed credential
    // stuffing. Keyed on the submitted email (no DB read, so unknown emails
    // are throttled identically — no enumeration signal).
    if state
        .rate_limiter
        .check_account_login(&req.email.trim().to_lowercase())
        .await
        .is_err()
    {
        audit::emit(
            state.db.clone(),
            DEFAULT_ORG_ID,
            None,
            "auth.login.rate_limited",
            ip,
            serde_json::json!({"scope": "account"}),
        );
        return Err(AuthError::too_many_requests(
            "Too many attempts. Please try again later.",
        ));
    }

    // Cap pre-hash work: no legitimate password exceeds PASSWORD_MAX_LENGTH
    // (register enforces it), so never feed oversized inputs to Argon2.
    // Same generic failure as any bad credential — no oracle.
    if req.password.len() > PASSWORD_MAX_BYTES {
        audit::emit(
            state.db.clone(),
            DEFAULT_ORG_ID,
            None,
            "auth.login.failure",
            ip,
            serde_json::json!({"reason": "password_too_long"}),
        );
        return Err(AuthError::unauthorized("Invalid email or password"));
    }

    // Find user by email
    let user = state.db.get_user_by_email(&req.email).await.map_err(|e| {
        tracing::error!(error = %e.with_causes(), "Database error during login");
        AuthError::unauthorized("Login failed")
    })?;

    let Some(user) = user else {
        audit::emit(
            state.db.clone(),
            DEFAULT_ORG_ID,
            None,
            "auth.login.failure",
            ip,
            serde_json::json!({"reason": "user_not_found"}),
        );
        return Err(AuthError::unauthorized("Invalid email or password"));
    };

    // EVE-452 / TM-AUTH-019: account-enumeration via login error differences.
    // OAuth-only accounts (no `password_hash`) used to receive a distinct
    // "Password login not available for this account" message, letting an
    // attacker tell OAuth-registered emails apart from unknown emails or
    // password-backed login failures. Return the same generic
    // `Invalid email or password` for *all* credential failure paths so the
    // UI cannot leak the difference even if it renders the raw message.
    let Some(password_hash) = user.password_hash.as_ref() else {
        audit::emit(
            state.db.clone(),
            DEFAULT_ORG_ID,
            Some(user.id),
            "auth.login.failure",
            ip,
            serde_json::json!({"reason": "no_password_hash"}),
        );
        return Err(AuthError::unauthorized("Invalid email or password"));
    };

    let valid = verify_password(&req.password, password_hash).map_err(|e| {
        tracing::error!(error = %e.with_causes(), "Password verification error");
        AuthError::unauthorized("Login failed")
    })?;

    if !valid {
        audit::emit(
            state.db.clone(),
            DEFAULT_ORG_ID,
            Some(user.id),
            "auth.login.failure",
            ip,
            serde_json::json!({"reason": "invalid_password"}),
        );
        return Err(AuthError::unauthorized("Invalid email or password"));
    }

    let roles: Vec<String> = serde_json::from_value(user.roles.clone()).unwrap_or_default();

    let organizations = builtin::fetch_user_organizations(&state.db, user.id)
        .await
        .unwrap_or_default();

    let auth_user = AuthUser {
        id: user.id,
        email: user.email,
        name: user.name,
        roles,
        is_platform_user: user
            .roles
            .as_array()
            .is_some_and(|roles| roles.iter().any(|role| role.as_str() == Some("admin"))),
        auth_method: AuthMethod::Jwt,
        organizations,
        ..AuthUser::anonymous()
    };

    audit::emit(
        state.db.clone(),
        DEFAULT_ORG_ID,
        Some(auth_user.id),
        "auth.login.success",
        ip,
        serde_json::json!({"method": "password"}),
    );

    generate_token_response(&state, jar, &auth_user).await
}

/// Minimum password length enforced on `/v1/platform/auth/register`. Matches the
/// UI's `minLength={8}` on
/// the register form (TM-AUTH-004 / EVE-453). UI validation is convenience;
/// this server-side check is the trust boundary.
const PASSWORD_MIN_LENGTH: usize = 12;

/// Maximum password length (characters) accepted on register / reset.
/// Argon2's per-hash work grows with input size, so unbounded passwords are a
/// cheap DoS lever; 128 chars comfortably exceeds any real passphrase (NIST
/// asks that at least 64 be allowed).
const PASSWORD_MAX_LENGTH: usize = 128;

/// Byte-level guard for the login path (UTF-8 can be up to 4 bytes/char).
/// Anything larger cannot be a registered password, so it is rejected with
/// the generic credential failure before any hashing work.
const PASSWORD_MAX_BYTES: usize = PASSWORD_MAX_LENGTH * 4;

/// Policy for any NEWLY SET password (signup + reset): at least 12 codepoints,
/// at most 128, and at least one ASCII digit. Existing passwords are never
/// re-validated — login is unaffected. `chars().count()` so multi-byte
/// padding cannot cheat the minimum.
fn validate_new_password(password: &str) -> Result<(), AuthError> {
    if password.chars().count() < PASSWORD_MIN_LENGTH {
        return Err(AuthError::unprocessable(
            "Password must be at least 12 characters",
        ));
    }
    if password.chars().count() > PASSWORD_MAX_LENGTH {
        return Err(AuthError::unprocessable(
            "Password must be at most 128 characters",
        ));
    }
    if !password.chars().any(|c| c.is_ascii_digit()) {
        return Err(AuthError::unprocessable(
            "Password must include at least one number",
        ));
    }
    Ok(())
}

/// Generic registration-failure message returned to the client on every
/// signup rejection that touches an account record — password register and
/// OAuth signup alike. It must never disclose whether an account with a given
/// email already exists, otherwise the signup endpoints become an
/// account-enumeration oracle (EVE-632 / TM-AUTH-014). The precise reason is
/// logged server-side only.
const GENERIC_REGISTRATION_FAILED: &str = "Registration failed";

/// Outcome of `register`, shaped by `signup_email_confirm`:
/// - `Session`: classic instant-session signup (201 + cookies + tokens).
/// - `ConfirmationSent`: confirm mode — the account may or may not have been
///   created, no session exists yet, and the body is the same generic
///   `{ok:true}` either way (anti-enumeration; the emailed link is the only
///   place the two cases diverge).
#[derive(Debug)]
pub enum RegisterOutcome {
    Session(StatusCode, CookieJar, Json<TokenResponse>),
    ConfirmationSent(Json<OkResponse>),
}

impl axum::response::IntoResponse for RegisterOutcome {
    fn into_response(self) -> axum::response::Response {
        match self {
            Self::Session(status, jar, json) => (status, jar, json).into_response(),
            Self::ConfirmationSent(json) => (StatusCode::OK, json).into_response(),
        }
    }
}

/// POST /v1/platform/auth/register - Register a new user
pub async fn register(
    State(state): State<BuiltinAuthBackend>,
    connect_info: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    jar: CookieJar,
    Json(req): Json<RegisterRequest>,
) -> Result<RegisterOutcome, AuthError> {
    let ip = audit::client_ip_from_connect_info(connect_info, &headers);

    // Check if signup is enabled. Admin mode accepts password login for the
    // configured administrator, but must not expose public self-registration.
    if !state.config.signup_enabled() {
        return Err(AuthError::forbidden("Registration is disabled"));
    }

    // Check if password auth is enabled
    if !state.config.password_auth_enabled() {
        return Err(AuthError::forbidden("Password registration is disabled"));
    }

    // Bot gate (when configured) before any account work.
    enforce_auth_captcha(&state, req.captcha_token.as_deref(), None).await?;

    // TM-AUTH-004: enforce the password policy server-side so direct API
    // callers cannot bypass the UI's client-side checks. Runs before the
    // email lookup and password hash — input validation only, no account
    // record touched, so 422 here is not an enumeration signal.
    validate_new_password(&req.password)?;

    // Hash password first to make timing consistent whether or not the email exists.
    // This prevents account enumeration via response-time differences (TM-AUTH-014).
    let password_hash = hash_password(&req.password).map_err(|e| {
        tracing::error!(error = %e.with_causes(), "Password hashing error");
        AuthError::unauthorized(GENERIC_REGISTRATION_FAILED)
    })?;

    // Check if user already exists — generic error to prevent account enumeration
    let existing = state.db.get_user_by_email(&req.email).await.map_err(|e| {
        tracing::error!(error = %e.with_causes(), "Database error during registration");
        AuthError::unauthorized(GENERIC_REGISTRATION_FAILED)
    })?;

    if existing.is_some() {
        if state.config.signup_email_confirm {
            // Same generic success as a fresh signup; the divergence lives in
            // the email body only. Budgeted like all account emails.
            if state
                .rate_limiter
                .check_account_email_send(&req.email.trim().to_lowercase())
                .await
                .is_ok()
            {
                send_account_exists_email(&state, &req.email).await;
            }
            audit::emit(
                state.db.clone(),
                DEFAULT_ORG_ID,
                None,
                "auth.register.existing_email",
                ip.clone(),
                serde_json::json!({}),
            );
            return Ok(RegisterOutcome::ConfirmationSent(OkResponse::ok()));
        }
        return Err(AuthError::unauthorized(GENERIC_REGISTRATION_FAILED));
    }

    // Minimal signup: name is optional. When absent or blank, derive a display
    // name from the email local-part so the account still has a friendly name.
    let name = req
        .name
        .as_deref()
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| display_name_from_email(&req.email));

    // Create user
    let user = state
        .db
        .create_user(CreateUserRow {
            email: req.email.clone(),
            name: name.clone(),
            avatar_url: None,
            roles: vec!["user".to_string()],
            password_hash: Some(password_hash),
            email_verified: false,
            auth_provider: Some("local".to_string()),
            auth_provider_id: None,
            external_id: None,
        })
        .await
        .map_err(|e| {
            tracing::error!(error = %e.with_causes(), "User creation error");
            AuthError::unauthorized(GENERIC_REGISTRATION_FAILED)
        })?;

    // Add user to the default organization — single-tenant convenience only.
    // Gated on `auto_join_default_org` (off by default): in a multi-tenant
    // deployment a fresh signup must own no org so the zero-org onboarding flow
    // creates the user's own org, instead of every tenant landing in the shared
    // default organization. See `knowledge/security/authentication.md`.
    if state.config.auto_join_default_org {
        let _ = state
            .db
            .add_organization_member(DEFAULT_ORG_ID, user.id, "member")
            .await
            .map_err(|e| {
                tracing::error!(error = %e.with_causes(), "Failed to add user to default org");
                // Continue anyway - user is created, they just might not have org membership
            });

        // Harness-seed safety net: the async seed task (500 ms delay, see
        // `seed::spawn_seed_task_with_host_composition`) may not have provisioned DEFAULT_ORG_ID's
        // built-in harnesses yet when a user registers immediately after server startup. Re-run the
        // provisioner using the *platform definition*'s harness set (NOT the OSS default) so a
        // custom `HostComposition` is never overridden — that was the security concern addressed by
        // PR #1462. The call is idempotent: if seeding has already completed, every harness is
        // "unchanged". See EVE-390 and `knowledge/security/authentication.md`.
        if let Err(e) = crate::setup::org_init::initialize_org_harnesses_with_definitions(
            &state.db,
            DEFAULT_ORG_ID,
            state.built_in_harnesses.as_slice(),
        )
        .await
        {
            tracing::warn!(error = %e.with_causes(), "Failed to ensure default org harnesses (non-fatal)");
        }
    }

    // Email verification: on successful signup, issue a single-use verification
    // token and email a confirmation link. Best-effort — a delivery failure or
    // unconfigured email provider must never fail registration, so the user can
    // still log in and verify later via /v1/platform/auth/resend-verification. Called
    // before `user.email` is moved into `auth_user` below.
    issue_verification_email(&state, user.id, &user.email).await;

    if state.config.signup_email_confirm {
        // No session is minted during confirm-mode signup. The emailed link
        // only verifies the address; users sign in explicitly afterward.
        audit::emit(
            state.db.clone(),
            DEFAULT_ORG_ID,
            Some(user.id),
            "auth.register.pending_confirmation",
            ip.clone(),
            serde_json::json!({}),
        );
        return Ok(RegisterOutcome::ConfirmationSent(OkResponse::ok()));
    }

    let organizations = builtin::fetch_user_organizations(&state.db, user.id)
        .await
        .unwrap_or_default();

    let auth_user = AuthUser {
        id: user.id,
        email: user.email,
        name: user.name,
        roles: vec!["user".to_string()],
        is_platform_user: false,
        auth_method: AuthMethod::Jwt,
        organizations,
        ..AuthUser::anonymous()
    };

    audit::emit(
        state.db.clone(),
        DEFAULT_ORG_ID,
        Some(auth_user.id),
        "auth.register.success",
        ip,
        serde_json::json!({}),
    );

    let (jar, json) = generate_token_response(&state, jar, &auth_user).await?;
    Ok(RegisterOutcome::Session(StatusCode::CREATED, jar, json))
}

/// POST /v1/platform/auth/refresh - Refresh access token
///
/// Accepts the refresh token from either the JSON body (`{ "refresh_token": "..." }`)
/// or the `refresh_token` HttpOnly cookie (set at login). Cookie-based is the
/// primary flow for browser clients since the cookie is HttpOnly.
pub async fn refresh_token(
    State(state): State<BuiltinAuthBackend>,
    connect_info: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    jar: CookieJar,
    body: Option<Json<RefreshTokenRequest>>,
) -> Result<(CookieJar, Json<TokenResponse>), AuthError> {
    let ip = audit::client_ip_from_connect_info(connect_info, &headers);

    // Prefer JSON body, fall back to cookie
    let refresh_token_value = if let Some(Json(req)) = body {
        req.refresh_token
    } else if let Some(cookie) = jar.get("refresh_token") {
        cookie.value().to_string()
    } else {
        return Err(AuthError::unauthorized("Missing refresh token"));
    };

    // Validate refresh token
    let claims = state
        .jwt_service
        .validate_refresh_token(&refresh_token_value)
        .map_err(|_| AuthError::unauthorized("Invalid refresh token"))?;

    // EVE-454 / TM-AUTH-018: atomic single-use consume. The previous
    // get-then-delete pattern allowed concurrent refresh requests with the
    // same token to both pass the existence check before either delete
    // committed, weakening single-use rotation. The consume is one SQL
    // statement (`DELETE … RETURNING`) and one in-memory write-lock for the
    // memory backend, so only one caller observes the row.
    let token_hash = hash_token(&refresh_token_value);
    let _token_row = state
        .db
        .consume_refresh_token_by_hash(&token_hash)
        .await
        .map_err(|e| {
            tracing::error!(error = %e.with_causes(), "Database error during refresh");
            AuthError::unauthorized("Refresh failed")
        })?
        .ok_or_else(|| AuthError::unauthorized("Invalid refresh token"))?;

    // Get user
    let user_id = Uuid::parse_str(&claims.sub)
        .map_err(|_| AuthError::unauthorized("Invalid user ID in token"))?;

    let user = state
        .db
        .get_user(user_id)
        .await
        .map_err(|e| {
            tracing::error!(error = %e.with_causes(), "Database error during refresh");
            AuthError::unauthorized("Refresh failed")
        })?
        .ok_or_else(|| AuthError::unauthorized("User not found"))?;

    let roles: Vec<String> = serde_json::from_value(user.roles.clone()).unwrap_or_default();

    let organizations = builtin::fetch_user_organizations(&state.db, user.id)
        .await
        .unwrap_or_default();

    let auth_user = AuthUser {
        id: user.id,
        email: user.email,
        name: user.name,
        roles,
        is_platform_user: user
            .roles
            .as_array()
            .is_some_and(|roles| roles.iter().any(|role| role.as_str() == Some("admin"))),
        auth_method: AuthMethod::Jwt,
        organizations,
        ..AuthUser::anonymous()
    };

    audit::emit(
        state.db.clone(),
        DEFAULT_ORG_ID,
        Some(auth_user.id),
        "auth.token_refresh.success",
        ip,
        serde_json::json!({}),
    );

    generate_token_response(&state, jar, &auth_user).await
}

/// POST /v1/platform/auth/logout - Logout (clear cookies + revoke the refresh token)
///
/// The refresh-token row is deleted server-side so a captured cookie is dead
/// after logout, not merely absent from this browser. The short-lived access
/// token (15 min) expires on its own (TM-AUTH-003). Best-effort: cookie
/// clearing must succeed even if the DB is unavailable.
pub async fn logout(State(state): State<BuiltinAuthBackend>, jar: CookieJar) -> CookieJar {
    if let Some(cookie) = jar.get("refresh_token") {
        let token_hash = hash_token(cookie.value());
        if let Err(e) = state.db.consume_refresh_token_by_hash(&token_hash).await {
            tracing::warn!(error = %e.with_causes(), "failed to revoke refresh token on logout");
        }
    }
    jar.remove(Cookie::build("access_token").path("/"))
        .remove(Cookie::build("refresh_token").path("/"))
}

/// GET /v1/platform/auth/me - Current user info, with `token_scope` for a PAT. Sets the
/// everruns_org cookie if missing (first org). Reads memberships from the DB so new
/// orgs appear at once (the middleware may cache a stale list, e.g. anonymous()).
pub async fn get_current_user(
    State(state): State<BuiltinAuthBackend>,
    user: AuthUser,
    jar: CookieJar,
) -> (CookieJar, Json<UserInfoResponse>) {
    // Query DB for fresh organization memberships instead of using the
    // potentially stale list from the auth middleware / anonymous() default.
    let organizations = match state.db.list_user_organizations(user.id).await {
        Ok(rows) => Some(
            rows.iter()
                .map(|o| OrgMembershipResponse {
                    public_id: o.public_id.clone(),
                    name: o.name.clone(),
                    role: o.role.clone(),
                })
                .collect::<Vec<_>>(),
        ),
        Err(e) => {
            tracing::warn!(user_id = %user.id, error = %e.with_causes(), "Failed to query user organizations, falling back to auth context");
            Some(
                user.organizations
                    .iter()
                    .map(|o| OrgMembershipResponse {
                        public_id: o.public_id.clone(),
                        name: o.name.clone(),
                        role: o.role.as_str().to_string(),
                    })
                    .collect::<Vec<_>>(),
            )
        }
    };

    // Determine first org for cookie (prefer DB result)
    let first_org_public_id: Option<String> = organizations
        .as_ref()
        .and_then(|orgs| orgs.first().map(|o| o.public_id.clone()))
        .or_else(|| user.organizations.first().map(|o| o.public_id.clone()));

    // Set org cookie if missing (ensures subsequent API calls have org context)
    let jar = if jar.get(ORG_COOKIE_NAME).is_none() {
        if let Some(public_id) = &first_org_public_id {
            let cookie = Cookie::build((ORG_COOKIE_NAME, public_id.clone()))
                .path("/")
                .http_only(false) // Allow JS to read for UI state
                .secure(true)
                .same_site(SameSite::Lax)
                .max_age(super::middleware::ORG_COOKIE_MAX_AGE)
                .build();
            jar.add(cookie)
        } else {
            jar
        }
    } else {
        jar
    };

    // Fetch the verified flag from the DB row (AuthUser does not carry it).
    // Default to `true` when the row is absent (e.g. the anonymous user in
    // `none` mode) so we never nag a principal whose mailbox we can't check.
    let email_verified = state
        .db
        .get_user(user.id)
        .await
        .ok()
        .flatten()
        .map(|u| u.email_verified)
        .unwrap_or(true);

    (
        jar,
        Json(UserInfoResponse {
            id: user.id.to_string(),
            email: user.email,
            name: user.name,
            roles: user.roles,
            avatar_url: None,
            email_verified,
            organizations,
            token_scope: user.pat_scope.map(|scope| scope.as_str()),
        }),
    )
}

mod oauth;
mod recovery;

pub use oauth::{oauth_callback, oauth_redirect};
use recovery::*;
pub use recovery::{forgot_password, resend_verification, reset_password, verify_email};

/// Helper: Generate token response with cookies
async fn generate_token_response(
    state: &BuiltinAuthBackend,
    jar: CookieJar,
    user: &AuthUser,
) -> Result<(CookieJar, Json<TokenResponse>), AuthError> {
    let (token_pair, _refresh_jti) = state
        .jwt_service
        .generate_token_pair(user.id, &user.email, &user.name, &user.roles)
        .map_err(|e| {
            tracing::error!(error = %e.with_causes(), "Token generation error");
            AuthError::unauthorized("Login failed")
        })?;

    // Store refresh token hash in database
    let refresh_token_hash = hash_token(&token_pair.refresh_token);
    let expires_at = Utc::now()
        + Duration::from_std(state.config.jwt.refresh_token_lifetime)
            .map_err(|_| AuthError::unauthorized("Login failed"))?;

    state
        .db
        .create_refresh_token(CreateRefreshTokenRow {
            user_id: user.id,
            token_hash: refresh_token_hash,
            expires_at,
        })
        .await
        .map_err(|e| {
            tracing::error!(error = %e.with_causes(), "Failed to store refresh token");
            AuthError::unauthorized("Login failed")
        })?;

    // Set cookies
    let access_cookie = Cookie::build(("access_token", token_pair.access_token.clone()))
        .path("/")
        .http_only(true)
        .secure(true)
        .same_site(SameSite::Lax)
        .max_age(time::Duration::seconds(token_pair.expires_in))
        .build();

    // Path must be "/" so the cookie is sent through the /api proxy.
    // "/v1/platform/auth" doesn't match the browser-side path "/api/v1/platform/auth".
    let refresh_cookie = Cookie::build(("refresh_token", token_pair.refresh_token.clone()))
        .path("/")
        .http_only(true)
        .secure(true)
        .same_site(SameSite::Strict)
        .max_age(time::Duration::seconds(
            state.jwt_service.refresh_token_lifetime_secs(),
        ))
        .build();

    let mut jar = jar.add(access_cookie).add(refresh_cookie);

    // Ensure org context for subsequent API calls, but never clobber a
    // selection that still maps to one of the user's organizations: this
    // helper runs on every login AND every silent refresh (~each access-token
    // lifetime), so unconditional re-minting silently reset the selected org
    // to the first (alphabetical) one.
    let keep_existing_org = jar
        .get(ORG_COOKIE_NAME)
        .is_some_and(|c| user.organizations.iter().any(|o| o.public_id == c.value()));
    if !keep_existing_org && let Some(org) = user.organizations.first() {
        let org_cookie = Cookie::build((ORG_COOKIE_NAME, org.public_id.clone()))
            .path("/")
            .http_only(false) // Allow JS to read for UI state
            .secure(true)
            .same_site(SameSite::Lax)
            .max_age(super::middleware::ORG_COOKIE_MAX_AGE)
            .build();
        jar = jar.add(org_cookie);
    }

    Ok((
        jar,
        Json(TokenResponse {
            access_token: token_pair.access_token,
            token_type: token_pair.token_type,
            expires_in: token_pair.expires_in,
            refresh_token: Some(token_pair.refresh_token),
        }),
    ))
}

/// Helper: Get or create admin user
async fn get_or_create_admin_user(
    state: &BuiltinAuthBackend,
    admin: &super::config::AdminConfig,
) -> Result<AuthUser, AuthError> {
    let existing_user = state
        .db
        .get_user_by_email(&admin.email)
        .await
        .map_err(|e| {
            tracing::error!(error = %e.with_causes(), "Database error");
            AuthError::unauthorized("Login failed")
        })?;

    let user = if let Some(user) = existing_user {
        let roles: Vec<String> = serde_json::from_value(user.roles.clone()).unwrap_or_default();
        if !roles.iter().any(|role| role == "admin") {
            tracing::error!(
                user_id = %user.id,
                email = %user.email,
                "Configured admin email collides with a non-admin account"
            );
            return Err(AuthError::unauthorized("Login failed"));
        }
        user
    } else {
        // Create admin user
        let password_hash = hash_password(&admin.password).map_err(|e| {
            tracing::error!(error = %e.with_causes(), "Password hashing error");
            AuthError::unauthorized("Login failed")
        })?;

        let created_user = state
            .db
            .create_user(CreateUserRow {
                email: admin.email.clone(),
                name: "Admin".to_string(),
                avatar_url: None,
                roles: vec!["admin".to_string()],
                password_hash: Some(password_hash),
                email_verified: true,
                auth_provider: Some("local".to_string()),
                auth_provider_id: None,
                external_id: None,
            })
            .await
            .map_err(|e| {
                tracing::error!(error = %e.with_causes(), "User creation error");
                AuthError::unauthorized("Login failed")
            })?;

        // Add admin user to default organization as owner
        let _ = state
            .db
            .add_organization_member(DEFAULT_ORG_ID, created_user.id, "owner")
            .await
            .map_err(|e| {
                tracing::error!(error = %e.with_causes(), "Failed to add admin user to default org");
                // Continue anyway
            });

        // Ensure default org has built-in harnesses (safety net — background
        // seed task may not have completed yet or may have failed silently).
        // Drive from `host_composition` (not `oss_built_in_harnesses()`)
        // so operator-customized harnesses are never overridden — see
        // EVE-390 and PR #1462.
        if let Err(e) = crate::setup::org_init::initialize_org_harnesses_with_definitions(
            &state.db,
            DEFAULT_ORG_ID,
            state.built_in_harnesses.as_slice(),
        )
        .await
        {
            tracing::warn!(error = %e.with_causes(), "Failed to ensure default org harnesses (non-fatal)");
        }

        created_user
    };

    let roles: Vec<String> = serde_json::from_value(user.roles.clone()).unwrap_or_default();

    let mut organizations = builtin::fetch_user_organizations(&state.db, user.id)
        .await
        .unwrap_or_default();

    if organizations.is_empty() {
        // Admin user not in any org — add them as owner
        let _ = state
            .db
            .add_organization_member(DEFAULT_ORG_ID, user.id, "owner")
            .await;
    } else {
        // Ensure admin user has owner role in default org (fixes users created with member role)
        if let Some(membership) = organizations
            .iter_mut()
            .find(|m| m.org_id == DEFAULT_ORG_ID)
            && membership.role != OrgRole::Owner
        {
            let _ = state
                .db
                .update_organization_member_role(DEFAULT_ORG_ID, user.id, "owner")
                .await;
            membership.role = OrgRole::Owner;
        }
    }

    Ok(AuthUser {
        id: user.id,
        email: user.email,
        name: user.name,
        roles,
        is_platform_user: user
            .roles
            .as_array()
            .is_some_and(|roles| roles.iter().any(|role| role.as_str() == Some("admin"))),
        auth_method: AuthMethod::Jwt,
        organizations,
        ..AuthUser::anonymous()
    })
}

#[cfg(test)]
mod tests;

// Additional TM-AUTH-007 validation tests
#[cfg(test)]
mod oauth_state_tests;
