use super::*;

/// GET /v1/platform/auth/oauth/:provider - Redirect to OAuth provider
/// TM-AUTH-007: State stored in HttpOnly cookie for CSRF validation in callback.
pub async fn oauth_redirect(
    State(state): State<BuiltinAuthBackend>,
    Path(provider): Path<String>,
    jar: CookieJar,
) -> Result<(CookieJar, Redirect), AuthError> {
    ensure_oauth_enabled(&state.config)?;

    let provider_enum = OAuthProvider::parse(&provider)
        .ok_or_else(|| AuthError::unauthorized("Unknown OAuth provider"))?;

    // Generate a random state for CSRF protection
    let oauth_state = generate_oauth_state();

    let mut jar = jar;
    let auth_url = match provider_enum {
        OAuthProvider::Google => {
            let config = state
                .config
                .google
                .as_ref()
                .ok_or_else(|| AuthError::unauthorized("Google OAuth not configured"))?;
            let service = GoogleOAuthService::new(config)
                .map_err(|_| AuthError::unauthorized("OAuth configuration error"))?;
            service.authorization_url(&oauth_state).url
        }
        OAuthProvider::GitHub => {
            let config = state
                .config
                .github
                .as_ref()
                .ok_or_else(|| AuthError::unauthorized("GitHub OAuth not configured"))?;
            let service = GitHubOAuthService::new(config)
                .map_err(|_| AuthError::unauthorized("OAuth configuration error"))?;
            service.authorization_url(&oauth_state).url
        }
        OAuthProvider::Oidc => {
            let config = oidc_config(&state.config)?;
            let flow = OidcFlow::generate();
            let url = OidcService::new(config)
                .authorization_url(&oauth_state, &flow)
                .await;
            let url = match url {
                Ok(url) => url,
                Err(error) => {
                    // A browser navigation: land back on the login page, not on JSON.
                    tracing::error!(
                        error = %error.with_causes(),
                        "OIDC sign-in cannot start"
                    );
                    return Ok((jar, oauth_failure_redirect(&state.config, "oauth_failed")));
                }
            };
            jar = jar.add(oauth_cookie(OIDC_FLOW_COOKIE, flow.to_cookie_value()));
            url
        }
    };

    // TM-AUTH-007: Store state in HttpOnly cookie for CSRF validation
    let jar = jar.add(oauth_cookie(OAUTH_STATE_COOKIE, oauth_state));

    Ok((jar, Redirect::to(&auth_url)))
}

fn oauth_cookie(name: &'static str, value: String) -> Cookie<'static> {
    Cookie::build((name, value))
        .path("/")
        .http_only(true)
        .secure(true)
        .same_site(SameSite::Lax)
        .max_age(time::Duration::minutes(10))
        .build()
}

/// Both cookies are single-use: every callback outcome clears them.
fn clear_oauth_cookies(jar: CookieJar) -> CookieJar {
    jar.remove(Cookie::build(OAUTH_STATE_COOKIE).path("/"))
        .remove(Cookie::build(OIDC_FLOW_COOKIE).path("/"))
}

fn oidc_config(
    config: &super::super::config::AuthConfig,
) -> Result<&super::super::oidc::OidcConfig, AuthError> {
    config
        .oidc
        .as_ref()
        .ok_or_else(|| AuthError::unauthorized("OpenID Connect not configured"))
}

/// Build the branded failure redirect for the OAuth callback: back to the
/// unified login door with a coarse error category (never provider detail —
/// specifics stay in logs/audit only).
fn oauth_failure_redirect(config: &super::super::config::AuthConfig, category: &str) -> Redirect {
    let url = format!(
        "{}/login?error={category}",
        config.login_origin().trim_end_matches('/')
    );
    Redirect::to(&url)
}

/// GET /v1/auth/callback/:provider - OAuth callback
///
/// This endpoint is only ever hit by a browser redirected from the provider,
/// so failures redirect back to `/login?error=<category>` where the UI shows
/// a friendly generic message — a raw JSON error page here is a dead end.
/// Categories: `oauth_cancelled` (user denied consent), `oauth_not_permitted`
/// (identity gate: unverified email / domain not allowed),
/// `oauth_account_exists` (unsafe or conflicting identity link), `oauth_failed`
/// (everything else). The state cookie is cleared on every outcome.
pub async fn oauth_callback(
    State(state): State<BuiltinAuthBackend>,
    connect_info: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    Path(provider): Path<String>,
    Query(query): Query<OAuthCallbackQuery>,
    jar: CookieJar,
) -> (CookieJar, Redirect) {
    let peer_addr = connect_info.map(|Extension(ConnectInfo(addr))| addr);
    let cleared_jar = clear_oauth_cookies(jar.clone());

    // Provider bounced back with an explicit error (e.g. the user cancelled).
    if let Some(err) = query.error.as_deref() {
        audit::emit(
            state.db.clone(),
            DEFAULT_ORG_ID,
            None,
            "auth.oauth.failure",
            audit::client_ip(peer_addr, &headers),
            serde_json::json!({"provider": provider, "reason": "provider_error", "error": err}),
        );
        let category = if err == "access_denied" {
            "oauth_cancelled"
        } else {
            "oauth_failed"
        };
        return (cleared_jar, oauth_failure_redirect(&state.config, category));
    }

    let (Some(code), Some(cb_state)) = (query.code.clone(), query.state.clone()) else {
        tracing::warn!("OAuth callback missing code or state parameter");
        return (
            cleared_jar,
            oauth_failure_redirect(&state.config, "oauth_failed"),
        );
    };

    match oauth_callback_inner(
        &state, peer_addr, &headers, &provider, &code, &cb_state, jar,
    )
    .await
    {
        Ok(ok) => ok,
        Err(e) => {
            // Map the failure onto a coarse, safe category the login page renders
            // as fixed copy. CONFLICT is the "your verified email already has an
            // account — use your original method" case: a PERMANENT condition, so
            // it must not fall into the generic "didn't complete, try again"
            // bucket that implies a transient error (auth-flow dead-end audit).
            let category = match e.status {
                StatusCode::FORBIDDEN => "oauth_not_permitted",
                StatusCode::CONFLICT => "oauth_account_exists",
                _ => "oauth_failed",
            };
            (cleared_jar, oauth_failure_redirect(&state.config, category))
        }
    }
}

/// The original callback body: validates CSRF state, exchanges the code,
/// applies identity gates, links or creates the account, and mints the
/// session. Errors bubble to `oauth_callback`, which maps them onto the
/// branded `/login?error=…` redirect.
async fn oauth_callback_inner(
    state: &BuiltinAuthBackend,
    peer_addr: Option<SocketAddr>,
    headers: &HeaderMap,
    provider: &str,
    code: &str,
    callback_state: &str,
    jar: CookieJar,
) -> Result<(CookieJar, Redirect), AuthError> {
    ensure_oauth_enabled(&state.config)?;

    let provider_enum = OAuthProvider::parse(provider)
        .ok_or_else(|| AuthError::unauthorized("Unknown OAuth provider"))?;

    // TM-AUTH-007: Validate CSRF state parameter
    let stored_state = jar
        .get(OAUTH_STATE_COOKIE)
        .map(|c| c.value().to_string())
        .ok_or_else(|| {
            tracing::warn!("OAuth callback missing state cookie (possible CSRF attempt)");
            AuthError::unauthorized("Invalid OAuth state")
        })?;

    if stored_state != callback_state {
        tracing::warn!("OAuth callback state mismatch (possible CSRF attempt)");
        return Err(AuthError::unauthorized("Invalid OAuth state"));
    }

    let oidc_flow = jar
        .get(OIDC_FLOW_COOKIE)
        .and_then(|cookie| OidcFlow::from_cookie_value(cookie.value()));
    let jar = clear_oauth_cookies(jar);

    let user_info = match provider_enum {
        OAuthProvider::Google => {
            let config = state
                .config
                .google
                .as_ref()
                .ok_or_else(|| AuthError::unauthorized("Google OAuth not configured"))?;
            let service = GoogleOAuthService::new(config)
                .map_err(|_| AuthError::unauthorized("OAuth configuration error"))?;
            service.exchange_code(code).await
        }
        OAuthProvider::GitHub => {
            let config = state
                .config
                .github
                .as_ref()
                .ok_or_else(|| AuthError::unauthorized("GitHub OAuth not configured"))?;
            let service = GitHubOAuthService::new(config)
                .map_err(|_| AuthError::unauthorized("OAuth configuration error"))?;
            service.exchange_code(code).await
        }
        OAuthProvider::Oidc => {
            let config = oidc_config(&state.config)?;
            let flow = oidc_flow.ok_or_else(|| {
                tracing::warn!("OIDC callback missing its flow cookie");
                AuthError::unauthorized("Invalid OAuth state")
            })?;
            OidcService::new(config).exchange_code(code, &flow).await
        }
    }
    .map_err(|e| {
        tracing::error!(
            error = %e.with_causes(),
            "OAuth exchange failed"
        );
        audit::emit(
            state.db.clone(),
            DEFAULT_ORG_ID,
            None,
            "auth.oauth.failure",
            audit::client_ip(peer_addr, headers),
            serde_json::json!({"provider": provider, "reason": "exchange_failed"}),
        );
        AuthError::unauthorized("OAuth authentication failed")
    })?;

    // EVE-451 / TM-AUTH: enforce provider-side identity gates before any user
    // lookup or creation so a hostile provider account cannot mint a session
    // even on the first use of an existing email and so deployments using
    // `AUTH_GOOGLE_ALLOWED_DOMAINS` get the restriction they configured.
    if let Some(reason) = oauth_identity_rejection_reason(provider_enum, &state.config, &user_info)
    {
        tracing::warn!(
            "OAuth identity rejected for provider={} reason={}",
            provider,
            reason
        );
        audit::emit(
            state.db.clone(),
            DEFAULT_ORG_ID,
            None,
            "auth.oauth.failure",
            audit::client_ip(peer_addr, headers),
            serde_json::json!({"provider": provider, "reason": reason}),
        );
        return Err(AuthError::forbidden("OAuth account not permitted"));
    }

    // Find or create user
    let provider_str = match provider_enum {
        OAuthProvider::Oidc => oidc_config(&state.config)?.provider_id.as_str(),
        _ => provider_enum.as_str(),
    };
    let user = state
        .db
        .get_user_by_oauth(provider_str, &user_info.provider_id)
        .await
        .map_err(|e| {
            tracing::error!(error = %e.with_causes(), "Database error during OAuth");
            AuthError::unauthorized("OAuth authentication failed")
        })?;

    let user = if let Some(user) = user {
        user
    } else {
        // Check if user exists by email (for account linking)
        let existing_user = state
            .db
            .get_user_by_email(&user_info.email)
            .await
            .map_err(|e| {
                tracing::error!(error = %e.with_causes(), "Database error during OAuth");
                AuthError::unauthorized("OAuth authentication failed")
            })?;

        if let Some(existing) = existing_user {
            // Only auto-link to an existing account whose email was already
            // verified by this service. Otherwise an attacker could pre-create
            // a local account for a victim email and retain its password/session
            // after the real mailbox owner later completes OAuth.
            if let Some(reason) = existing_oauth_link_rejection_reason(&existing, provider_str) {
                tracing::warn!(
                    provider = %provider_str,
                    existing_provider = existing.auth_provider.as_deref().unwrap_or(""),
                    reason = reason,
                    "OAuth login blocked: existing same-email account is not safe to auto-link"
                );
                // 409, not the generic 401: the caller completed the provider
                // handshake and thus owns this mailbox, so we can safely tell them
                // the account already exists and to use their original method,
                // rather than the misleading transient "try again" (dead-end
                // audit). Still no auto-link — that remains refused (TM-AUTH-012).
                return Err(AuthError::conflict(
                    "This email already has an Everruns account. Sign in with your original method.",
                ));
            }

            let linked = state
                .db
                .link_oauth_identity(existing.id, provider_str, &user_info.provider_id)
                .await
                .map_err(|e| {
                    tracing::error!(error = %e.with_causes(), "Failed to link OAuth identity");
                    AuthError::unauthorized("OAuth authentication failed")
                })?
                .ok_or_else(|| {
                    tracing::warn!(
                        provider = %provider_str,
                        "OAuth identity conflicts with an existing provider binding"
                    );
                    AuthError::conflict(
                        "This OAuth identity cannot be linked to the existing account.",
                    )
                })?;

            if let Err(e) = state.db.delete_user_refresh_tokens(linked.id).await {
                tracing::warn!(
                    error = %e.with_causes(),
                    user_id = %linked.id,
                    "failed to revoke refresh tokens after OAuth identity link"
                );
            }

            audit::emit(
                state.db.clone(),
                DEFAULT_ORG_ID,
                Some(linked.id),
                "auth.oauth.linked",
                audit::client_ip(peer_addr, headers),
                serde_json::json!({"provider": provider}),
            );
            tracing::info!(
                provider = %provider_str,
                "Linked OAuth identity to existing account by verified email"
            );
            linked
        } else {
            // A company identity provider usually knows more people than should
            // get in, so OIDC honors AUTH_DISABLE_SIGNUP: only existing accounts
            // sign in.
            if provider_enum == OAuthProvider::Oidc && !state.config.signup_enabled() {
                audit::emit(
                    state.db.clone(),
                    DEFAULT_ORG_ID,
                    None,
                    "auth.oauth.failure",
                    audit::client_ip(peer_addr, headers),
                    serde_json::json!({"provider": provider, "reason": "signup_disabled"}),
                );
                return Err(AuthError::forbidden("Signup is disabled"));
            }

            // Create new user
            let created_user = state
                .db
                .create_user(CreateUserRow {
                    email: user_info.email.clone(),
                    name: user_info.name.clone(),
                    avatar_url: user_info.avatar_url.clone(),
                    roles: vec!["user".to_string()],
                    password_hash: None,
                    email_verified: user_info.email_verified,
                    auth_provider: Some(provider_str.to_string()),
                    auth_provider_id: Some(user_info.provider_id.clone()),
                    external_id: None,
                })
                .await
                .map_err(|e| {
                    tracing::error!(error = %e.with_causes(), "User creation error during OAuth");
                    AuthError::unauthorized("OAuth authentication failed")
                })?;

            // Add newly created user to the default organization — single-tenant
            // convenience only, gated on `auto_join_default_org` (off by default).
            // In a multi-tenant deployment a first-time-OAuth user must own no org
            // so zero-org onboarding creates their own. See `register` and
            // `knowledge/security/authentication.md`.
            if state.config.auto_join_default_org {
                let _ = state
                    .db
                    .add_organization_member(DEFAULT_ORG_ID, created_user.id, "member")
                    .await
                    .map_err(|e| {
                        tracing::error!(error = %e.with_causes(), "Failed to add OAuth user to default org");
                        // Continue anyway
                    });

                // Harness-seed safety net (see equivalent comment in `register` and
                // EVE-390). Drive the provisioner from `host_composition`, not
                // `oss_built_in_harnesses()`, so a custom platform definition is
                // never overridden on OAuth signup.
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

            created_user
        }
    };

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
        "auth.oauth.success",
        audit::client_ip(peer_addr, headers),
        serde_json::json!({"provider": provider}),
    );

    // Generate tokens and set cookies
    let (jar, _) = generate_token_response(state, jar, &auth_user).await?;

    // Redirect to frontend (different origin in dev)
    let redirect_url = format!("{}/", state.config.frontend_url.trim_end_matches('/'));
    Ok((jar, Redirect::to(&redirect_url)))
}
