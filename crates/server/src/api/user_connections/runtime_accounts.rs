use super::*;

pub(super) fn form_schema_to_response(schema: &CoreFormSchema) -> FormSchemaResponse {
    FormSchemaResponse {
        instructions_markdown: schema.instructions_markdown.clone(),
        fields: schema
            .fields
            .iter()
            .map(|f| {
                let field_type = match f.field_type {
                    everruns_contracts::connector::FieldType::Password => "password",
                    everruns_contracts::connector::FieldType::Text => "text",
                    everruns_contracts::connector::FieldType::Url => "url",
                };
                FormFieldResponse {
                    name: f.name.clone(),
                    label: f.label.clone(),
                    field_type: field_type.to_string(),
                    required: f.required,
                    placeholder: f.placeholder.clone(),
                    help_text: f.help_text.clone(),
                }
            })
            .collect(),
    }
}

pub(super) fn oauth_state_cookie_name(provider: &str) -> String {
    format!("oauth_connection_state_{}", provider.replace(':', "_"))
}

pub(super) fn normalize_return_to(value: Option<&str>, default_path: &str) -> String {
    match value {
        Some(path) if is_safe_return_to(path) => path.to_string(),
        _ => default_path.to_string(),
    }
}

pub(super) fn mcp_oauth_redirect_uri(config: &AuthConfig, provider: &str) -> String {
    // base_url already includes any API prefix (set by AUTH_BASE_URL / BASE_URL env)
    format!(
        "{}/v1/user/connections/{provider}/callback",
        config.base_url.trim_end_matches('/')
    )
}

/// Path of Everruns' own Client ID Metadata Document, under the API base.
pub(super) const MCP_CLIENT_METADATA_PATH: &str = "/v1/oauth/client-metadata.json";
/// Provider segment of the one callback every CIMD sign-in returns to. A
/// metadata document lists its redirect URIs exactly, so they cannot carry
/// the per-server provider id; the callback finds it from the state cookie.
pub(super) const MCP_CIMD_CALLBACK_PROVIDER: &str = "mcp";

/// URL of Everruns' Client ID Metadata Document, when this server has a
/// public HTTPS address an authorization server can fetch it from. `None` on
/// plain HTTP, loopback and private addresses (local development), where
/// sign-in falls back to dynamic registration.
pub(crate) fn mcp_client_metadata_url(config: &AuthConfig) -> Option<String> {
    let base = config.base_url.trim_end_matches('/');
    let url = format!("{base}{MCP_CLIENT_METADATA_PATH}");
    everruns_core::mcp::oauth::validate_client_metadata_url(&url).ok()?;
    crate::kernel_imports::contracts::url_validation::validate_safe_url(&url).ok()?;
    Some(url)
}

/// The callback of a CIMD sign-in, listed in the published document.
pub(crate) fn mcp_cimd_redirect_uri(config: &AuthConfig) -> String {
    format!(
        "{}/v1/connection-callbacks/{MCP_CIMD_CALLBACK_PROVIDER}",
        config.base_url.trim_end_matches('/')
    )
}

/// The redirect URI of a sign-in with `client_id`: the shared CIMD callback
/// when the client is Everruns' metadata document, else the per-server one.
pub(super) fn mcp_oauth_redirect_uri_for(
    config: &AuthConfig,
    provider: &str,
    client_id: Option<&str>,
) -> String {
    match (client_id, mcp_client_metadata_url(config)) {
        (Some(client_id), Some(document)) if client_id == document => mcp_cimd_redirect_uri(config),
        _ => mcp_oauth_redirect_uri(config, provider),
    }
}

/// Everruns' Client ID Metadata Document: a public client (PKCE, no secret)
/// named "Everruns" with the instance's icon, home page and CIMD callback.
pub(crate) fn mcp_client_metadata_document(
    config: &AuthConfig,
) -> Option<everruns_core::mcp::oauth::ClientMetadataDocument> {
    let client_id = mcp_client_metadata_url(config)?;
    let root = crate::auth::builtin::root_url_from_api_base(&config.base_url);
    let mut document = everruns_core::mcp::oauth::ClientMetadataDocument::public_client(
        client_id,
        "Everruns",
        vec![mcp_cimd_redirect_uri(config)],
    );
    document.client_uri = Some(format!("{root}/"));
    document.logo_uri = Some(format!("{root}/.well-known/mcp/icon.png"));
    document.software_id = Some("everruns".to_string());
    document.software_version = Some(env!("CARGO_PKG_VERSION").to_string());
    Some(document)
}

pub(super) fn parse_mcp_oauth_provider_id(provider: &str) -> Option<uuid::Uuid> {
    provider
        .strip_prefix("mcp_oauth_")
        .and_then(|value| uuid::Uuid::parse_str(value).ok())
}

pub(super) async fn register_pending_setup(
    state: &AppState,
    pending: &PendingOAuthState,
) -> Result<(), (StatusCode, String)> {
    let hash = Sha256::digest(
        serde_json::to_vec(pending).map_err(|e| sanitized_internal_error("Setup state", &e))?,
    );
    state
        .db
        .register_connection_setup(
            &pending.state,
            &pending.provider,
            &hash,
            chrono::Utc::now() + chrono::Duration::minutes(10),
        )
        .await
        .map_err(|e| sanitized_internal_error("Setup state", &e))
}
// THREAT[TM-TOOL-041]: Capture the complete target and authority before redirect;
// hash binding, server expiry, and atomic consume prevent retargeting and replay.
pub(super) async fn consume_pending_setup(
    state: &AppState,
    pending: &PendingOAuthState,
) -> Result<(), (StatusCode, String)> {
    let hash = Sha256::digest(
        serde_json::to_vec(pending).map_err(|e| sanitized_internal_error("Setup state", &e))?,
    );
    if !state
        .db
        .consume_connection_setup(&pending.state, &pending.provider, &hash)
        .await
        .map_err(|e| sanitized_internal_error("Setup state", &e))?
    {
        return Err((
            StatusCode::BAD_REQUEST,
            "Setup expired, changed, or already completed; restart setup".into(),
        ));
    }
    Ok(())
}

pub(super) fn validate_pending_oauth_state(
    jar: &CookieJar,
    provider: &str,
    query_state: Option<&str>,
) -> Result<PendingOAuthState, (StatusCode, String)> {
    let cookie_name = oauth_state_cookie_name(provider);
    let cookie = jar.get(&cookie_name).ok_or_else(|| {
        (
            StatusCode::BAD_REQUEST,
            "Invalid or expired OAuth state".to_string(),
        )
    })?;
    let decoded = URL_SAFE_NO_PAD
        .decode(cookie.value())
        .map_err(|_| (StatusCode::BAD_REQUEST, "Invalid OAuth state".to_string()))?;
    let pending: PendingOAuthState = serde_json::from_slice(&decoded)
        .map_err(|_| (StatusCode::BAD_REQUEST, "Invalid OAuth state".to_string()))?;
    let callback_state = query_state.ok_or_else(|| {
        (
            StatusCode::BAD_REQUEST,
            "Missing state parameter".to_string(),
        )
    })?;
    everruns_core::mcp::oauth::validate_callback_state(&pending.state, callback_state)
        .map_err(|_| (StatusCode::BAD_REQUEST, "Invalid OAuth state".to_string()))?;
    Ok(pending)
}

pub(super) fn finalize_oauth_redirect(
    auth_config: &AuthConfig,
    return_to: &str,
    provider: &str,
    popup: bool,
) -> String {
    let frontend = auth_config.frontend_url.trim_end_matches('/');
    let encoded_provider = urlencoding::encode(provider);
    if popup {
        format!(
            "{}/connection-complete?provider={}&status=success&return_to={}",
            frontend,
            encoded_provider,
            urlencoding::encode(return_to),
        )
    } else if return_to.contains('?') {
        format!("{frontend}{return_to}&connected={encoded_provider}")
    } else {
        format!("{frontend}{return_to}?connected={encoded_provider}")
    }
}

/// Gate for authorizing a grant owned by an actor.
///
/// Requires the organization MCP-server management permission. Connecting your
/// own account stays ungated because it spends only your own access (EVE-1030).
pub(super) fn enforce_identity_grant_policy(
    state: &AppState,
    caller: &Caller,
) -> Result<(), (StatusCode, String)> {
    let resolver = state.auth.permission_resolver.as_ref();
    MCP_SERVER_MANAGE
        .evaluate_with(resolver, caller)
        .map_err(|_| {
            (
            StatusCode::FORBIDDEN,
            "Permission denied: authorizing an agent service grant requires MCP server management"
                .to_string(),
        )
        })?;
    Ok(())
}

pub(super) fn normalize_oauth_mode(mode: Option<&str>) -> Result<String, (StatusCode, String)> {
    match mode.unwrap_or("user") {
        "user" => Ok("user".to_string()),
        "session" => Ok("session".to_string()),
        // A grant owned by the agent itself, shared by every session and every
        // invoking user (EVE-1030).
        "identity" => Ok("identity".to_string()),
        // `virtual_user`: links built before the actor rename.
        "actor" | "virtual_user" => Ok("actor".to_string()),
        other => Err((
            StatusCode::BAD_REQUEST,
            format!("Invalid OAuth mode: {other}"),
        )),
    }
}

#[utoipa::path(summary = "Start provider setup bound to the authorized actor.", get, path = "/v1/platform/actors/{identity_id}/connections/{provider}/authorize", params(("identity_id" = String, Path),("provider" = String, Path)),  responses((status = 303, description = "Success"), (status = 401, description = "Authentication required"), (status = 403, description = "Permission denied")), tag = "actors")]
pub(crate) async fn authorize_target_connection(
    State(state): State<AppState>,
    account: crate::auth::runtime::RuntimeAccount,
    jar: CookieJar,
    Path((id, provider)): Path<(String, String)>,
    Query(query): Query<OAuthAuthorizeQuery>,
    headers: axum::http::HeaderMap,
) -> Result<(CookieJar, Redirect), (StatusCode, String)> {
    // Browser navigation: a failure goes back to `return_to` when it is safe.
    let auth_config = state.auth_config.clone();
    let return_to = query.return_to.clone();
    let popup = query.popup.unwrap_or(false);
    let result =
        start_target_connection_inner(state, account, jar, id, provider.clone(), query, headers)
            .await;
    match redirect_on_connect_error(
        &auth_config,
        result,
        return_to.as_deref(),
        &provider,
        popup,
        None,
    )? {
        Ok(redirect) => Ok(redirect),
        Err(target) => Ok((CookieJar::new(), Redirect::to(&target))),
    }
}

async fn start_target_connection_inner(
    state: AppState,
    account: crate::auth::runtime::RuntimeAccount,
    jar: CookieJar,
    id: String,
    provider: String,
    mut query: OAuthAuthorizeQuery,
    headers: axum::http::HeaderMap,
) -> Result<(CookieJar, Redirect), (StatusCode, String)> {
    if !account
        .permits_provider(&state.db, &provider)
        .await
        .log_fault("permits provider")
        .map_err(|_| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                "Provider availability unavailable".into(),
            )
        })?
    {
        return Err((
            StatusCode::FORBIDDEN,
            "Provider not attached to this endpoint".into(),
        ));
    }
    let target = account
        .connection_target(&state.db, state.auth.permission_resolver.as_ref(), &id)
        .await
        .map_err(|_| {
            (
                StatusCode::FORBIDDEN,
                "Connection setup not authorized".into(),
            )
        })?;
    let credential = if account.management.is_none() {
        let token = headers
            .get(axum::http::header::AUTHORIZATION)
            .and_then(|h| h.to_str().ok())
            .and_then(|h| h.strip_prefix("Bearer "))
            .ok_or((
                StatusCode::UNAUTHORIZED,
                "Runtime credential required".into(),
            ))?;
        let encryption = state.encryption.as_ref().ok_or((
            StatusCode::INTERNAL_SERVER_ERROR,
            "Encryption unavailable".into(),
        ))?;
        Some(
            URL_SAFE_NO_PAD.encode(
                encryption
                    .encrypt_string(token)
                    .map_err(|e| sanitized_internal_error("Connection setup", &e))?,
            ),
        )
    } else {
        None
    };
    let authority = OAuthAuthority {
        org_id: account.org_id,
        caller: account.management.as_ref().map(Caller::from),
        target_id: target.uuid(),
        management_user_id: account.management.as_ref().and_then(|o| o.user_id),
        runtime_credential: credential,
    };
    query.mode = Some("actor".into());
    if provider == "github" {
        let popup = query.popup.unwrap_or(false);
        return github_authorize_inner(state, authority, jar, query.return_to, popup).await;
    }
    authorize_connection_inner(state, authority, jar, provider, query).await
}
/// Browser URL returned to a bearer-authenticated consumer before navigation.
#[derive(Debug, Serialize, ToSchema)]
pub struct ConnectionSetupResponse {
    /// Navigate the browser to this provider authorization URL.
    #[schema(example = "https://provider.example/authorize?state=opaque")]
    pub authorization_url: String,
}
#[utoipa::path(post,path="/v1/platform/actors/{identity_id}/connections/{provider}/authorize", summary="Create a target-bound provider setup URL.",params(("identity_id"=String,Path),("provider"=String,Path)), request_body=OAuthAuthorizeQuery,responses((status=200,description="Browser setup created",body=ConnectionSetupResponse),(status=403,description="Setup not authorized")),tag="actors")]
pub(super) async fn start_target_connection(
    state: State<AppState>,
    account: crate::auth::runtime::RuntimeAccount,
    jar: CookieJar,
    path: Path<(String, String)>,
    headers: axum::http::HeaderMap,
    Json(body): Json<OAuthAuthorizeQuery>,
) -> Result<(CookieJar, Json<ConnectionSetupResponse>), (StatusCode, String)> {
    // JSON variant: errors stay JSON-shaped status responses (the caller has
    // no page to return to); a blocked host carries a message naming the policy.
    let (State(state), Path((id, provider))) = (state, path);
    let (jar, redirect) =
        start_target_connection_inner(state, account, jar, id, provider, body, headers).await?;
    let response = redirect.into_response();
    let authorization_url = response
        .headers()
        .get(axum::http::header::LOCATION)
        .and_then(|value| value.to_str().ok())
        .ok_or((
            StatusCode::INTERNAL_SERVER_ERROR,
            "Setup URL unavailable".into(),
        ))?
        .to_string();
    Ok((jar, Json(ConnectionSetupResponse { authorization_url })))
}

pub(super) async fn callback_authority(
    state: &AppState,
    pending: &PendingOAuthState,
    org: Result<ResolvedOrg, crate::auth::middleware::AuthError>,
) -> Result<OAuthAuthority, (StatusCode, String)> {
    let target = pending
        .actor_id
        .as_deref()
        .and_then(|id| id.parse::<ActorId>().ok())
        .ok_or((StatusCode::BAD_REQUEST, "Missing runtime subject".into()))?;
    if let Some(credential) = &pending.runtime_credential {
        let bytes = URL_SAFE_NO_PAD
            .decode(credential)
            .map_err(|_| (StatusCode::UNAUTHORIZED, "Invalid setup credential".into()))?;
        let token = state
            .encryption
            .as_ref()
            .ok_or((
                StatusCode::INTERNAL_SERVER_ERROR,
                "Encryption unavailable".into(),
            ))?
            .decrypt_to_string(&bytes)
            .map_err(|_| (StatusCode::UNAUTHORIZED, "Invalid setup credential".into()))?;
        let account = crate::auth::runtime::RuntimeAccount::from_token(&state.auth, &token)
            .await
            .map_err(|_| {
                (
                    StatusCode::UNAUTHORIZED,
                    "Runtime setup authority expired or revoked".into(),
                )
            })?;
        if pending.management_user_id.is_some()
            || pending.org_id != account.org_id
            || target != account.id
        {
            return Err((StatusCode::FORBIDDEN, "Setup subject mismatch".into()));
        }
        if !account
            .permits_provider(&state.db, &pending.provider)
            .await
            .log_fault("permits provider")
            .map_err(|_| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Provider availability unavailable".into(),
                )
            })?
        {
            return Err((
                StatusCode::FORBIDDEN,
                "Provider no longer attached to this endpoint".into(),
            ));
        }
        return Ok(OAuthAuthority {
            org_id: account.org_id,
            caller: None,
            target_id: target.uuid(),
            management_user_id: None,
            runtime_credential: Some(credential.clone()),
        });
    }
    let org = org.map_err(|_| {
        (
            StatusCode::UNAUTHORIZED,
            "Management authentication required".into(),
        )
    })?;
    if pending.management_user_id != org.user_id {
        return Err((
            StatusCode::FORBIDDEN,
            "OAuth setup account changed; restart setup".into(),
        ));
    }
    let caller = crate::auth::caller_resolution::caller_for_user(
        &state.db,
        pending.org_id,
        org.user_id.ok_or((
            StatusCode::UNAUTHORIZED,
            "Management authentication required".into(),
        ))?,
    )
    .await
    .map_err(|_| (StatusCode::FORBIDDEN, "Membership no longer active".into()))?;
    crate::domains::actors::connection_target(
        &state.db,
        state.auth.permission_resolver.as_ref(),
        &caller,
        &target.to_string(),
    )
    .await
    .map_err(|_| {
        (
            StatusCode::FORBIDDEN,
            "Connection setup authority is no longer valid".into(),
        )
    })?;
    Ok(OAuthAuthority {
        org_id: pending.org_id,
        caller: Some(caller),
        target_id: target.uuid(),
        management_user_id: org.user_id,
        runtime_credential: None,
    })
}

#[utoipa::path(summary = "List legacy credentials awaiting an organization", description = "List legacy credentials requiring an explicit organization destination.", get, path = "/v1/platform/user/connection-migrations",   responses((status = 200, description = "Success", body = serde_json::Value), (status = 401, description = "Authentication required"), (status = 403, description = "Permission denied")), tag = "actors")]
pub(super) async fn list_pending_connection_migrations(
    State(state): State<AppState>,
    auth: ManagementUser,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    let rows = state
        .db
        .list_pending_connections(auth.id)
        .await
        .map_err(|e| sanitized_internal_error("Connection migration", &e))?;
    Ok(Json(
        serde_json::json!({"data":rows.into_iter().map(|r|serde_json::json!({"id":r.id,"provider":r.provider,"connection_type":r.connection_type,"provider_username":r.provider_username,"connected_at":r.created_at})).collect::<Vec<_>>()}),
    ))
}
#[utoipa::path(summary = "Move a legacy credential into an organization", description = "Move one legacy credential into the selected organization without copying it.", post, path = "/v1/platform/user/connection-migrations/{connection_id}", params(("connection_id" = String, Path)),  responses((status = 204, description = "Success"), (status = 401, description = "Authentication required"), (status = 403, description = "Permission denied")), tag = "actors")]
pub(super) async fn migrate_pending_connection(
    State(state): State<AppState>,
    org: ResolvedOrg,
    auth: ManagementUser,
    Path(id): Path<uuid::Uuid>,
) -> Result<StatusCode, (StatusCode, String)> {
    match state
        .db
        .migrate_pending_connection(org.org_id, auth.id, id)
        .await
    {
        Ok(true) => Ok(StatusCode::NO_CONTENT),
        Ok(false) => Err((StatusCode::NOT_FOUND, "Pending connection not found".into())),
        Err(_) => Err((
            StatusCode::CONFLICT,
            "Destination already has this provider or migration authority is unavailable".into(),
        )),
    }
}

#[cfg(test)]
mod client_metadata_tests {
    use super::*;

    fn config(base_url: &str) -> AuthConfig {
        AuthConfig {
            base_url: base_url.to_string(),
            ..AuthConfig::default()
        }
    }

    #[test]
    fn public_https_instance_publishes_a_public_client_document() {
        let config = config("https://everruns.example.com/api");
        let document = mcp_client_metadata_document(&config).expect("document");
        assert_eq!(
            document.client_id,
            "https://everruns.example.com/api/v1/oauth/client-metadata.json"
        );
        assert_eq!(document.client_name.as_deref(), Some("Everruns"));
        assert_eq!(
            document.redirect_uris,
            vec!["https://everruns.example.com/api/v1/connection-callbacks/mcp".to_string()]
        );
        assert!(
            document
                .logo_uri
                .as_deref()
                .unwrap()
                .ends_with("/.well-known/mcp/icon.png")
        );
        // The served document round-trips through the same parser the
        // authorization server side uses.
        let json = serde_json::to_value(&document).unwrap();
        let parsed =
            everruns_core::mcp::oauth::ClientMetadataDocument::parse(&document.client_id, &json)
                .expect("valid document");
        assert_eq!(
            parsed.auth_method().unwrap(),
            everruns_core::mcp::oauth::ClientMetadataAuthMethod::None
        );
    }

    #[test]
    fn local_instances_publish_nothing_and_keep_per_server_callbacks() {
        for base in [
            "http://localhost:9300/api",
            "https://127.0.0.1/api",
            "http://example.com/api",
        ] {
            let config = config(base);
            assert!(mcp_client_metadata_url(&config).is_none(), "{base}");
            assert!(mcp_client_metadata_document(&config).is_none(), "{base}");
        }
    }

    #[test]
    fn only_the_document_client_uses_the_shared_callback() {
        let config = config("https://everruns.example.com/api");
        let document = mcp_client_metadata_url(&config).unwrap();
        assert_eq!(
            mcp_oauth_redirect_uri_for(&config, "mcp_oauth_x", Some(&document)),
            "https://everruns.example.com/api/v1/connection-callbacks/mcp"
        );
        assert_eq!(
            mcp_oauth_redirect_uri_for(&config, "mcp_oauth_x", Some("dcr-client")),
            "https://everruns.example.com/api/v1/user/connections/mcp_oauth_x/callback"
        );
        assert_eq!(
            mcp_oauth_redirect_uri_for(&config, "mcp_oauth_x", None),
            "https://everruns.example.com/api/v1/user/connections/mcp_oauth_x/callback"
        );
    }
}
