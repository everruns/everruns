use super::*;

// ============================================================================
// Password reset + email verification (native auth)
// ============================================================================
//
// Token model: each emailed link carries a 32-byte random token (hex). Only its
// SHA-256 hash is persisted (reusing `hash_invite_token`); the raw token never
// touches the database. Tokens are single-use and short-lived (claimed via an
// atomic `consume_*` UPDATE). Both "start" endpoints are enumeration-safe: they
// always return 200 with a generic body whether or not the email is registered,
// so an attacker cannot use them to discover accounts. Email delivery is
// best-effort — a disabled/unconfigured sender or a transport failure is logged
// but never surfaced, matching the org-invitation delivery contract.

/// Password reset links are valid for one hour: long enough to act on the
/// email, short enough to bound the value of a leaked link.
const PASSWORD_RESET_TTL: std::time::Duration = std::time::Duration::from_secs(60 * 60);
/// Verification links are valid for 24 hours so a new user has ample time.
const EMAIL_VERIFICATION_TTL: std::time::Duration = std::time::Duration::from_secs(24 * 60 * 60);
/// Token entropy: 32 random bytes, hex-encoded into the link.
const RECOVERY_TOKEN_BYTES: usize = 32;
/// Minimum response time for account-recovery start endpoints. This keeps
/// generic `200 {"ok":true}` responses from becoming an account-state timing
/// oracle while actual email delivery runs off the request path.
pub(super) const RECOVERY_START_MIN_RESPONSE_TIME: std::time::Duration =
    std::time::Duration::from_millis(50);

/// Generate a fresh recovery token and its storage hash. The raw token is shown
/// once (embedded in the emailed URL) and never persisted.
pub(super) fn generate_recovery_token() -> (String, String) {
    let mut rng = rand::rng();
    let bytes: [u8; RECOVERY_TOKEN_BYTES] = rng.random();
    let token = hex::encode(bytes);
    let hash = crate::api::org_invitations::hash_invite_token(&token);
    (token, hash)
}

/// True when this account authenticates with a local password (vs OAuth-only).
/// Verification only applies to password accounts because OAuth providers own
/// their own email proof. Password reset can add a password to OAuth-only
/// accounts after the user proves inbox control with the emailed token.
pub(super) fn is_local_password_user(user: &crate::storage::UserRow) -> bool {
    user.password_hash.is_some()
        || user.auth_provider.as_deref() == Some("local")
        || user.auth_provider.is_none()
}

/// Best-effort send of the password-reset email. Never errors; delivery
/// problems are logged so a missing/disabled sender does not break the flow.
pub(super) async fn send_password_reset_email(
    state: &BuiltinAuthBackend,
    to: &str,
    raw_token: &str,
) {
    let url = format!(
        "{}/reset-password?token={raw_token}",
        state.config.frontend_url.trim_end_matches('/')
    );
    use crate::records::email::branded_button;
    let button = branded_button(&url, "Reset your password");
    let subject = "Reset your Everruns password";
    let text = format!(
        "We received a request to reset your Everruns password.Reset it here:{url}This link expires in 1 hour. If you didn't request a password reset, you can safely ignore this email."
    );
    let html = format!(
        "<p>We received a request to reset your Everruns password.</p>\
         {button}\
         <p>This link expires in 1 hour. If you didn't request a password reset, you can safely ignore this email.</p>"
    );
    deliver_account_email(state, to, subject, text, html).await;
}

/// Best-effort send of the email-verification email.
pub(super) async fn send_verification_email(state: &BuiltinAuthBackend, to: &str, raw_token: &str) {
    // Carry the (URL-encoded) email so the verify-email page can offer a
    // one-click "resend" without an active session. The raw token is server-
    // generated hex; the email is user-controlled, so it must be encoded.
    let url = format!(
        "{}/verify-email?token={raw_token}&email={}",
        state.config.frontend_url.trim_end_matches('/'),
        urlencoding::encode(to),
    );
    use crate::records::email::branded_button;
    let button = branded_button(&url, "Verify your email");
    let subject = "Verify your Everruns email";
    let text = format!(
        "Welcome to Everruns!Please confirm your email address:{url}If you didn't create an Everruns account, you can ignore this email."
    );
    let html = format!(
        "<p>Welcome to <strong>Everruns</strong>!</p>\
         <p>Please confirm your email address:</p>\
         {button}\
         <p>If you didn't create an Everruns account, you can ignore this email.</p>"
    );
    deliver_account_email(state, to, subject, text, html).await;
}

/// Confirm-mode signup with an already-registered address: the on-screen
/// response is identical to a fresh signup, and THIS email is the only place
/// the user learns they already have an account (anti-enumeration).
pub(super) async fn send_account_exists_email(state: &BuiltinAuthBackend, to: &str) {
    let url = format!(
        "{}/login",
        state.config.login_origin().trim_end_matches('/')
    );
    use crate::records::email::branded_button;
    let button = branded_button(&url, "Log in to Everruns");
    let subject = "You already have an Everruns account";
    let text = format!(
        "Someone (probably you) tried to create an Everruns account with this email — but you already have one.Log in here:{url}Forgot your password? Use \"Reset your password\" on the login page. If this wasn't you, you can safely ignore this email."
    );
    let html = format!(
        "<p>Someone (probably you) tried to create an Everruns account with this email — but you already have one.</p>\
         {button}\
         <p>Forgot your password? Use \"Reset your password\" on the login page. If this wasn't you, you can safely ignore this email.</p>"
    );
    deliver_account_email(state, to, subject, text, html).await;
}

/// Shared best-effort delivery. The raw token is the only secret in the URL and
/// is generated server-side (hex), so no user-controlled value is interpolated
/// into the HTML here — escaping is therefore unnecessary.
pub(super) async fn deliver_account_email(
    state: &BuiltinAuthBackend,
    to: &str,
    subject: &str,
    text: String,
    html: String,
) {
    use crate::records::email::{EmailError, EmailMessage};
    let sender = state.email_sender.clone();
    let message = EmailMessage::basic(to, subject, text, html);
    match sender.send_email(message).await {
        Ok(_) => {}
        // Disabled/unconfigured sender: expected in OSS without an email
        // provider. Not an error condition.
        Err(EmailError::Configuration(_)) => {
            tracing::debug!("account email not sent: email delivery is not configured");
        }
        Err(err) => {
            tracing::warn!(error = %err.with_causes(), "account recovery email delivery failed");
        }
    }
}

pub(super) fn recovery_start_response_delay(elapsed: std::time::Duration) -> std::time::Duration {
    RECOVERY_START_MIN_RESPONSE_TIME.saturating_sub(elapsed)
}

pub(super) async fn finish_recovery_start_response(
    started_at: tokio::time::Instant,
) -> Json<OkResponse> {
    let delay = recovery_start_response_delay(started_at.elapsed());
    if !delay.is_zero() {
        tokio::time::sleep(delay).await;
    }
    OkResponse::ok()
}

pub(super) async fn issue_password_reset_email(
    state: &BuiltinAuthBackend,
    user_id: Uuid,
    email: &str,
) {
    let (raw_token, token_hash) = generate_recovery_token();
    let expires_at =
        Utc::now() + Duration::from_std(PASSWORD_RESET_TTL).unwrap_or_else(|_| Duration::hours(1));
    match state
        .db
        .create_password_reset_token(user_id, &token_hash, expires_at)
        .await
    {
        Ok(()) => send_password_reset_email(state, email, &raw_token).await,
        Err(e) => {
            tracing::error!(error = %e.with_causes(), "failed to create password reset token")
        }
    }
}

/// POST /v1/platform/auth/forgot-password - Begin a password reset.
///
/// Enumeration-safe: always returns 200 `{ "ok": true }`. If an account exists
/// for the email, a single-use reset token (1h TTL) is created and emailed.
/// Completing the reset sets a local password, including for OAuth-created
/// accounts, so users never land in a "check your inbox" flow that sends no
/// email for an existing account.
pub async fn forgot_password(
    State(state): State<BuiltinAuthBackend>,
    Json(req): Json<EmailOnlyRequest>,
) -> Result<Json<OkResponse>, AuthError> {
    let started_at = tokio::time::Instant::now();
    // Bot gate (when configured) before any account work. A captcha failure
    // is account-independent, so surfacing it is not an enumeration signal.
    enforce_auth_captcha(&state, req.captcha_token.as_deref(), None).await?;

    // Email-bombing guard: per-address send budget (shared with
    // resend-verification). Over budget → the same generic success, silently
    // skipping token creation and send, so the throttle is not an oracle.
    if state
        .rate_limiter
        .check_account_email_send(&req.email.trim().to_lowercase())
        .await
        .is_err()
    {
        return Ok(finish_recovery_start_response(started_at).await);
    }
    if let Ok(Some(user)) = state.db.get_user_by_email(&req.email).await {
        let state = state.clone();
        tokio::spawn(async move {
            issue_password_reset_email(&state, user.id, &user.email).await;
        });
    }
    // Generic response regardless of outcome — never reveal account existence.
    Ok(finish_recovery_start_response(started_at).await)
}

/// POST /v1/platform/auth/reset-password - Complete a password reset.
///
/// Consumes the token (atomic single-use), enforces the same password policy as
/// registration, updates the hash, and revokes all refresh tokens so any
/// previously stolen sessions are invalidated.
pub async fn reset_password(
    State(state): State<BuiltinAuthBackend>,
    Json(req): Json<ResetPasswordRequest>,
) -> Result<Json<OkResponse>, AuthError> {
    // Validate password before consuming the token so an invalid password does
    // not burn a single-use token.
    validate_new_password(&req.password)?;

    let token_hash = crate::api::org_invitations::hash_invite_token(&req.token);
    let user_id = state
        .db
        .consume_password_reset_token(&token_hash)
        .await
        .map_err(|e| {
            tracing::error!(error = %e.with_causes(), "failed to consume password reset token");
            AuthError::internal("Password reset failed")
        })?
        // Invalid / expired / already-used: generic 400, no detail.
        .ok_or_else(|| AuthError::bad_request("Invalid or expired reset token"))?;

    let password_hash = hash_password(&req.password).map_err(|e| {
        tracing::error!(error = %e.with_causes(), "password hashing error during reset");
        AuthError::internal("Password reset failed")
    })?;

    state
        .db
        .update_user(
            user_id,
            crate::storage::UpdateUser {
                password_hash: Some(password_hash),
                ..Default::default()
            },
        )
        .await
        .map_err(|e| {
            tracing::error!(error = %e.with_causes(), "failed to update password during reset");
            AuthError::internal("Password reset failed")
        })?;

    // Revoke all refresh tokens: a reset implies the account may be compromised,
    // so existing sessions must not survive it.
    if let Err(e) = state.db.delete_user_refresh_tokens(user_id).await {
        tracing::warn!(error = %e.with_causes(), "failed to revoke refresh tokens after password reset");
    }

    Ok(OkResponse::ok())
}

/// POST /v1/platform/auth/verify-email - Mark the user's email verified.
pub async fn verify_email(
    State(state): State<BuiltinAuthBackend>,
    Json(req): Json<VerifyEmailRequest>,
) -> Result<Json<OkResponse>, AuthError> {
    let token_hash = crate::api::org_invitations::hash_invite_token(&req.token);
    let user_id = state
        .db
        .consume_email_verification_token(&token_hash)
        .await
        .map_err(|e| {
            tracing::error!(error = %e.with_causes(), "failed to consume email verification token");
            AuthError::internal("Email verification failed")
        })?
        .ok_or_else(|| AuthError::bad_request("Invalid or expired verification token"))?;

    state
        .db
        .update_user(
            user_id,
            crate::storage::UpdateUser {
                email_verified: Some(true),
                ..Default::default()
            },
        )
        .await
        .map_err(|e| {
            tracing::error!(error = %e.with_causes(), "failed to mark email verified");
            AuthError::internal("Email verification failed")
        })?;

    Ok(OkResponse::ok())
}

/// POST /v1/platform/auth/resend-verification - Re-send a verification email.
///
/// Enumeration-safe like `forgot_password`. Only issues a token for an existing
/// local account whose email is not already verified.
pub async fn resend_verification(
    State(state): State<BuiltinAuthBackend>,
    Json(req): Json<EmailOnlyRequest>,
) -> Result<Json<OkResponse>, AuthError> {
    let started_at = tokio::time::Instant::now();
    // Bot gate (when configured), then the same per-address send budget as
    // forgot-password (email-bombing guard); over budget → generic success
    // without sending.
    enforce_auth_captcha(&state, req.captcha_token.as_deref(), None).await?;
    if state
        .rate_limiter
        .check_account_email_send(&req.email.trim().to_lowercase())
        .await
        .is_err()
    {
        return Ok(finish_recovery_start_response(started_at).await);
    }
    if let Ok(Some(user)) = state.db.get_user_by_email(&req.email).await
        && is_local_password_user(&user)
        && !user.email_verified
    {
        let state = state.clone();
        tokio::spawn(async move {
            issue_verification_email(&state, user.id, &user.email).await;
        });
    }
    Ok(finish_recovery_start_response(started_at).await)
}

/// Create + send a verification token for a user. Best-effort; logs on failure.
/// Shared by `register` (auto-send on signup) and `resend_verification`.
pub(super) async fn issue_verification_email(
    state: &BuiltinAuthBackend,
    user_id: Uuid,
    email: &str,
) {
    let (raw_token, token_hash) = generate_recovery_token();
    let expires_at = Utc::now()
        + Duration::from_std(EMAIL_VERIFICATION_TTL).unwrap_or_else(|_| Duration::hours(24));
    match state
        .db
        .create_email_verification_token(user_id, &token_hash, expires_at)
        .await
    {
        Ok(()) => send_verification_email(state, email, &raw_token).await,
        Err(e) => {
            tracing::error!(error = %e.with_causes(), "failed to create email verification token")
        }
    }
}
