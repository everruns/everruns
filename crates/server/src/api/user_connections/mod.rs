// User Connections API routes
// Console adapters use the selected organization’s default actor.
// Decision: GitHub App installation flow replaces OAuth App for repo access
// Decision: API-key providers (Daytona etc.) register via ConnectorPlugin
//   and define their own form schema + validation. Server discovers them at runtime.

use crate::auth::ResolvedOrg;
use crate::auth::config::AuthConfig;
use crate::auth::middleware::{AuthState, AuthUser as ManagementUser};
use crate::auth::oauth::GitHubAppService;
use crate::domains::mcp_servers::McpServerService;
use crate::domains::mcp_servers::record::{McpConnectionCheck, McpConnectionCheckStatus};
use crate::domains::plugins::oauth_anchor::humanize_connection_name;
use crate::kernel_imports::{
    Caller, McpServerAuthMode,
    contracts::typed_id::{ActorId, AgentId, SessionId},
    contracts::url_validation::validate_safe_url,
    mcp_oauth_provider_id_for_uuid,
};
use crate::oauth_client::{
    McpRefreshGrant, OAuthCodeExchangeRequest, exchange_oauth_code, mcp_oauth_config_hash,
    org_scoped_egress,
};
use crate::storage::{EncryptionService, StorageBackend};
use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::StatusCode,
    response::{IntoResponse, Redirect},
    routing::{delete, get, post},
};
use axum_extra::extract::cookie::{Cookie, CookieJar, SameSite};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::{DateTime, Utc};
use everruns_contracts::connector::{
    ConnectorFormSchema as CoreFormSchema, ConnectorRegistry, ConnectorType,
};
use everruns_contracts::error_causes::{LogFault as _, WithCauses as _};
use rand::RngExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{collections::HashMap, sync::Arc};
use utoipa::ToSchema;

use super::common::{impl_auth_state, sanitized_internal_error};
use crate::domains::actors::lifecycle::ensure_identity_for_agent;
use crate::domains::mcp_servers::MCP_SERVER_MANAGE;
use crate::storage::{
    CreateActorConnectionRow, CreateUserConnectionRow, UpsertMcpOAuthSessionCredentials,
};
pub mod mcp_connections;
use mcp_connections::list_mcp_connections;
mod browser;
mod connect_errors;
use connect_errors::{ConnectErrorCode, is_safe_return_to, redirect_on_connect_error};
mod connection_check;
pub use connection_check::OAuthConnectionChecker;
mod mcp_callback;
use mcp_callback::complete_mcp_oauth_callback;
mod mcp_oauth;
use mcp_oauth::{ensure_mcp_oauth_registration, oauth_refusal_message};

/// App state for user connections routes
#[derive(Clone)]
pub struct AppState {
    pub db: Arc<StorageBackend>,
    pub encryption: Option<Arc<EncryptionService>>,
    pub auth: AuthState,
    pub auth_config: AuthConfig,
    pub connectors: ConnectorRegistry,
    pub mcp_service: Arc<McpServerService>,
}

impl AppState {
    pub fn new(
        db: Arc<StorageBackend>,
        encryption: Option<Arc<EncryptionService>>,
        auth: AuthState,
        auth_config: AuthConfig,
        connectors: ConnectorRegistry,
        mcp_service: Arc<McpServerService>,
    ) -> Self {
        Self {
            db,
            encryption,
            auth,
            auth_config,
            connectors,
            mcp_service,
        }
    }
}

impl_auth_state!(AppState);

/// Console connections proxy the authenticated account's default runtime account
/// in its selected organization. Management authentication stays separate.
#[derive(Debug, Clone)]
pub struct ConnectionUser {
    pub id: uuid::Uuid,
    pub management_user_id: uuid::Uuid,
    pub org_id: i64,
}
impl<S> axum::extract::FromRequestParts<S> for ConnectionUser
where
    S: Send + Sync,
    AuthState: axum::extract::FromRef<S>,
{
    type Rejection = crate::auth::middleware::AuthError;
    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        state: &S,
    ) -> Result<Self, Self::Rejection> {
        use axum::extract::FromRef;
        let management = ManagementUser::from_request_parts(parts, state).await?;
        let org = ResolvedOrg::from_request_parts(parts, state).await?;
        let auth = AuthState::from_ref(state);
        let db = auth
            .db
            .as_ref()
            .ok_or_else(|| Self::Rejection::internal("Runtime identity unavailable"))?;
        let user = db
            .default_actor(org.org_id, management.id)
            .await
            .log_fault("default actor")
            .map_err(|_| Self::Rejection::internal("Runtime identity unavailable"))?;
        if user.status != "active" {
            return Err(Self::Rejection::forbidden("Runtime account is not active"));
        }
        Ok(Self {
            id: user.id.uuid(),
            management_user_id: management.id,
            org_id: org.org_id,
        })
    }
}

// ============================================================================
// Response / Request Types
// ============================================================================

/// Connection info returned in API responses (never includes token)
#[derive(Debug, Serialize, ToSchema)]
#[schema(as = Connection)]
pub struct ConnectionResponse {
    /// Stable provider identifier.
    #[schema(example = "github")]
    pub provider: String,
    /// Credential mechanism used by this connection.
    #[schema(example = "oauth")]
    pub connection_type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    /// Display name on the provider.
    #[schema(example = "octocat")]
    pub provider_username: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    /// Provider scopes granted to this account.
    #[schema(example = "read:user")]
    pub scopes: Option<String>,
    /// Time the grant was created.
    #[schema(example = "2026-09-29T12:00:00Z")]
    pub connected_at: DateTime<Utc>,
}

/// Provider info for the connections UI
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct ProviderResponse {
    /// Stable provider identifier.
    #[schema(example = "github")]
    pub provider_id: String,
    /// Provider display name.
    #[schema(example = "GitHub")]
    pub display_name: String,
    /// Provider description.
    #[schema(example = "Connect your repositories")]
    pub description: String,
    /// Provider icon name.
    #[schema(example = "github")]
    pub icon: String,
    /// Theme-neutral icon published by an MCP server. The named `icon` remains
    /// the fallback when this is absent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon_url: Option<String>,
    /// Icons published by an MCP server, including light and dark variants.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub icons: Vec<crate::domains::mcp_servers::presentation::McpServerIcon>,
    /// Operator slug when the heading is a discovered title or a plugin name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub slug: Option<String>,
    /// Provider credential mechanism.
    #[schema(example = "oauth")]
    pub connection_type: String,
    /// Product features that can consume this connection.
    pub capabilities: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    /// Fields required for API key providers.
    pub form_schema: Option<FormSchemaResponse>,
}

/// Form schema for API-key providers
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct FormSchemaResponse {
    /// Provider form fields.
    pub fields: Vec<FormFieldResponse>,
    /// Instructions shown before connection setup.
    #[schema(example = "Create an API key in provider settings.")]
    pub instructions_markdown: String,
}

/// Single form field
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct FormFieldResponse {
    /// Provider form field name.
    #[schema(example = "api_key")]
    pub name: String,
    /// Provider form field label.
    #[schema(example = "API key")]
    pub label: String,
    /// Input type used by the form.
    #[schema(example = "password")]
    pub field_type: String,
    /// Whether the field must be supplied.
    #[schema(example = true)]
    pub required: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    /// Suggested input placeholder.
    #[schema(example = "Enter your API key")]
    pub placeholder: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    /// Explanation for this form field.
    #[schema(example = "Your key is stored encrypted.")]
    pub help_text: Option<String>,
}

/// Request body for API-key connection creation (plugin-based providers).
/// Accepts api_key plus any additional form fields as extra_fields.
#[derive(Debug, Deserialize, ToSchema)]
#[schema(as = CreateConnectionRequest)]
pub struct CreateApiKeyConnectionRequest {
    /// Provider API key, encrypted before storage.
    #[schema(example = "example-api-key")]
    pub api_key: String,
    /// Additional provider-specific form fields (e.g. org_slug for provider personal tokens).
    #[serde(flatten)]
    pub extra_fields: std::collections::HashMap<String, serde_json::Value>,
}

/// Request body for API-key-based connections (e.g., Brave Search)
#[derive(Debug, Deserialize, ToSchema)]
pub struct ApiKeyConnectionRequest {
    /// Provider API key, encrypted before storage.
    #[schema(example = "example-api-key")]
    pub api_key: String,
}

/// GitHub App installation callback query params
#[derive(Debug, Deserialize)]
pub struct GitHubInstallationCallbackQuery {
    /// Absent on the return from the user-authorization hop, and when an org
    /// owner still has to approve a requested installation.
    pub installation_id: Option<i64>,
    #[allow(dead_code)]
    pub setup_action: Option<String>,
    pub state: Option<String>,
    /// User-authorization code, present when GitHub authorized the user
    /// during installation or after the explicit authorization hop.
    pub code: Option<String>,
}

/// Browser setup options. The canonical target is selected by the authorized resource path.
#[derive(Debug, Deserialize, ToSchema)]
pub struct OAuthAuthorizeQuery {
    /// Same-origin return path after setup.
    #[schema(example = "/settings/connections")]
    pub return_to: Option<String>,
    /// Legacy setup mode; canonical resource paths capture the target.
    #[schema(example = "actor")]
    pub mode: Option<String>,
    /// Optional session grant destination for legacy setup.
    pub session_id: Option<String>,
    /// Required when `mode = identity`: the agent whose service grant this is.
    /// The grant is owned by the agent's identity, not by the admin who
    /// authorizes it (EVE-1030).
    /// Optional legacy service agent target.
    pub agent_id: Option<String>,
    /// Whether setup completes in a popup.
    #[schema(example = false)]
    pub popup: Option<bool>,
}

#[derive(Debug, Deserialize)]
pub struct OAuthCallbackQuery {
    /// RFC 9207 authorization-server issuer, when returned.
    pub iss: Option<String>,
    pub code: Option<String>,
    pub state: Option<String>,
    pub error: Option<String>,
    pub error_description: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
struct PendingOAuthState {
    state: String,
    org_id: i64,
    management_user_id: Option<uuid::Uuid>,
    #[serde(default)]
    runtime_credential: Option<String>,
    provider: String,
    return_to: String,
    mode: String,
    session_id: Option<String>,
    /// Set only for `mode = identity`. These bind the callback to the exact
    /// agent and identity resolved before the redirect. The callback atomically
    /// requires both to remain active, linked, and in the authorized org.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    agent_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    actor_id: Option<String>,
    popup: bool,
    code_verifier: String,
    /// GitHub App setup only: the installation GitHub reported before the
    /// user-authorization hop. A claim until a user-to-server token proves
    /// access to it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    github_installation_id: Option<i64>,
    /// Server-ledger hash binds this browser round trip to its original config.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mcp_config_hash: Option<String>,
}

// ============================================================================
// Routes
// ============================================================================

/// Create user connections routes
pub fn routes(state: AppState) -> Router {
    Router::new()
        .route("/v1/connection-providers", get(list_runtime_connectors))
        .route(MCP_CLIENT_METADATA_PATH, get(mcp_client_metadata))
        .merge(browser::routes())
        .merge(
            Router::new()
                .route(
                    "/v1/actors/{identity_id}/connections/{provider}/authorize",
                    get(authorize_target_connection).post(start_target_connection),
                )
                .route_layer(axum::middleware::from_fn_with_state(
                    state.auth.clone(),
                    super::actors::require_self,
                )),
        )
        .route(
            "/v1/platform/user/connection-migrations",
            get(list_pending_connection_migrations),
        )
        .route(
            "/v1/platform/user/connection-migrations/{connection_id}",
            post(migrate_pending_connection),
        )
        .route(
            "/v1/platform/actors/{identity_id}/connections/{provider}/authorize",
            get(authorize_target_connection).post(start_target_connection),
        )
        .route("/v1/actors/me/mcp-connections", get(list_mcp_connections))
        .route("/v1/platform/user/connections", get(list_connections))
        .route(
            "/v1/platform/user/mcp-connections",
            get(list_mcp_connections),
        )
        .route(
            "/v1/platform/user/connections/providers",
            get(list_connectors),
        )
        .route(
            "/v1/platform/user/connections/{provider}",
            delete(delete_connection).post(create_api_key_connection),
        )
        .route(
            "/v1/platform/user/connections/{provider}/verify",
            post(verify_connection),
        )
        .route(
            "/v1/platform/user/connections/{provider}/authorize",
            get(authorize_connection),
        )
        .route(
            "/v1/user/connections/{provider}/callback",
            get(connection_oauth_callback),
        )
        .route(
            "/v1/platform/user/connections/github/authorize",
            get(github_authorize),
        )
        .route("/v1/user/connections/github/callback", get(github_callback))
        .route(
            "/v1/connection-callbacks/{provider}",
            get(connection_oauth_callback),
        )
        .route("/v1/connection-callbacks/github", get(github_callback))
        .merge(actor_links::routes())
        .with_state(state.clone())
        .merge(github_org::routes(state))
}

// ============================================================================
// Handlers
// ============================================================================

/// GET /v1/platform/user/connections — List user's connected accounts
pub async fn list_connections(
    State(state): State<AppState>,
    auth: ConnectionUser,
) -> Result<Json<Vec<ConnectionResponse>>, StatusCode> {
    let rows = state.db.list_user_connections(auth.id).await.map_err(|e| {
        tracing::error!(error = %e.with_causes(), "Failed to list user connections");
        StatusCode::INTERNAL_SERVER_ERROR
    })?;

    let connections = rows
        .into_iter()
        .map(|r| ConnectionResponse {
            provider: r.provider,
            connection_type: r.connection_type,
            provider_username: r.provider_username,
            scopes: r.scopes,
            connected_at: r.created_at,
        })
        .collect();

    Ok(Json(connections))
}

/// GET /v1/platform/user/connections/providers — List available connectors
///
/// Returns both hardcoded connectors (GitHub/OAuth) and plugin-registered
/// connectors (Daytona/API-key). Frontend uses this to render connection forms.
pub async fn list_connectors(
    State(state): State<AppState>,
    org: ResolvedOrg,
) -> Json<Vec<ProviderResponse>> {
    list_connectors_for_org(&state, org.org_id).await
}
#[utoipa::path(summary = "List providers available to this runtime", description = "List providers available to this runtime account and endpoint.", get, path="/v1/connection-providers", responses((status=200,description="Available connection providers",body=Vec<ProviderResponse>)),tag="actors")]
async fn list_runtime_connectors(
    State(state): State<AppState>,
    account: crate::auth::runtime::RuntimeAccount,
) -> Result<Json<Vec<ProviderResponse>>, StatusCode> {
    let allowed = account
        .allowed_mcp_providers(&state.db)
        .await
        .log_fault("allowed mcp providers")
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let Json(mut providers) = list_connectors_for_org(&state, account.org_id).await;
    if let Some(allowed) = allowed {
        providers.retain(|p| {
            !p.provider_id.starts_with("mcp_oauth_") || allowed.contains(&p.provider_id)
        });
    }
    Ok(Json(providers))
}
async fn list_connectors_for_org(state: &AppState, org_id: i64) -> Json<Vec<ProviderResponse>> {
    let mut providers = Vec::new();
    let feature_flags = org_feature_flags(state, org_id).await;

    // GitHub: a person's own sign-in (D1); the shared App's installations are
    // linked by org admins in Settings > Organization instead.
    if state.auth_config.github_connection.is_some() {
        providers.push(ProviderResponse {
            provider_id: "github".to_string(),
            display_name: "GitHub".to_string(),
            description: "Act on GitHub as yourself".to_string(),
            icon: "github".to_string(),
            icon_url: None,
            icons: Vec::new(),
            slug: None,
            connection_type: "oauth".to_string(),
            capabilities: Vec::new(),
            form_schema: None,
        });
    }

    // Platform-registered providers (API-key based)
    for provider in state.connectors.list() {
        if !feature_flags.is_connector_enabled(provider.provider_id()) {
            continue;
        }
        let form_schema = provider.form_schema().map(|s| form_schema_to_response(&s));
        let conn_type = match provider.connection_type() {
            ConnectorType::OAuth => "oauth",
            ConnectorType::ApiKey => "api_key",
        };
        providers.push(ProviderResponse {
            provider_id: provider.provider_id().to_string(),
            display_name: provider.display_name().to_string(),
            description: provider.description().to_string(),
            icon: provider.icon().to_string(),
            icon_url: None,
            icons: Vec::new(),
            slug: None,
            connection_type: conn_type.to_string(),
            capabilities: provider
                .capabilities()
                .iter()
                .map(|capability| (*capability).to_string())
                .collect(),
            form_schema,
        });
    }

    let plugin_display_names = match state.db.list_active_plugin_installs(org_id).await {
        Ok(installs) => installs
            .into_iter()
            .map(|install| {
                let display_name = serde_json::from_value::<
                    everruns_core::DeclarativeCapabilityDefinition,
                >(install.definition.clone())
                .ok()
                .and_then(|definition| definition.display_name)
                .or_else(|| {
                    install
                        .manifest
                        .get("displayName")
                        .or_else(|| install.manifest.get("display_name"))
                        .and_then(|value| value.as_str())
                        .map(str::to_string)
                })
                .unwrap_or_else(|| humanize_connection_name(&install.name));
                (install.name, display_name)
            })
            .collect::<HashMap<_, _>>(),
        Err(error) => {
            tracing::error!(error = %error.with_causes(), org_id = org_id, "Failed to list plugin connection labels");
            HashMap::new()
        }
    };

    match state.db.list_mcp_servers(org_id, None, false).await {
        Ok(mut servers) => {
            let mut oauth_rows = Vec::new();
            let mut oauth_indexes = Vec::new();
            for (index, server) in servers.iter().enumerate() {
                if McpServerService::settings_from_row(server).auth_mode == McpServerAuthMode::OAuth
                {
                    oauth_indexes.push(index);
                    oauth_rows.push(server.clone());
                }
            }
            crate::domains::mcp_servers::presentation::refresh_rows(
                &state.db,
                state.mcp_service.egress_service().as_ref(),
                org_id,
                &mut oauth_rows,
            )
            .await;
            for (index, row) in oauth_indexes.into_iter().zip(oauth_rows) {
                servers[index].presentation = row.presentation;
            }
            providers.extend(servers.into_iter().filter_map(|server| {
                let settings = McpServerService::settings_from_row(&server);
                if settings.auth_mode != McpServerAuthMode::OAuth {
                    return None;
                }
                let presentation =
                    crate::domains::mcp_servers::presentation::McpServerPresentation::for_api(
                        &server.presentation,
                    );
                let slug = server.name.clone();
                let plugin_name =
                    mcp_connection_display_name(&server.settings, &slug, &plugin_display_names);
                let display_name = if plugin_name != slug {
                    plugin_name
                } else {
                    presentation
                        .as_ref()
                        .and_then(|found| found.title.clone())
                        .unwrap_or(slug.clone())
                };
                let show_slug = (display_name != slug).then(|| slug.clone());
                let description = server
                    .description
                    .or_else(|| {
                        presentation
                            .as_ref()
                            .and_then(|found| found.description.clone())
                    })
                    .unwrap_or_else(|| format!("Authenticate {slug} for chat MCP tool access"));
                Some(ProviderResponse {
                    provider_id: mcp_oauth_provider_id_for_uuid(server.id.uuid()),
                    display_name,
                    description,
                    icon: "plug".to_string(),
                    icon_url: presentation
                        .as_ref()
                        .and_then(|found| found.icon_src().map(str::to_string)),
                    icons: presentation
                        .as_ref()
                        .map(|found| found.icons.clone())
                        .unwrap_or_default(),
                    slug: show_slug,
                    connection_type: "oauth".to_string(),
                    capabilities: Vec::new(),
                    form_schema: None,
                })
            }));
        }
        Err(error) => {
            tracing::error!(error = %error.with_causes(), org_id = org_id, "Failed to list MCP OAuth providers");
        }
    }

    Json(providers)
}

/// Effective flags for `org_id`. A storage failure hides flag-gated
/// connectors rather than offering them.
async fn org_feature_flags(state: &AppState, org_id: i64) -> crate::records::FeatureFlags {
    crate::services::org_feature_flags::resolve_org_feature_flags(
        &state.db,
        org_id,
        &state.auth.feature_flag_policy,
    )
    .await
    .unwrap_or_else(|error| {
        tracing::error!(error = %error.with_causes(), org_id, "Failed to resolve connector feature flags");
        crate::records::FeatureFlags::default()
    })
}

fn mcp_connection_display_name(
    settings: &serde_json::Value,
    fallback: &str,
    plugin_display_names: &HashMap<String, String>,
) -> String {
    if let Some(display_name) = settings
        .get(crate::domains::plugins::oauth_anchor::CONNECTION_DISPLAY_NAME_KEY)
        .and_then(|value| value.as_str())
    {
        return display_name.to_string();
    }

    let Some(anchor) = settings.get("plugin_anchor") else {
        return fallback.to_string();
    };
    let Some(plugin_name) = anchor.get("plugin").and_then(|value| value.as_str()) else {
        return fallback.to_string();
    };
    let plugin_display_name = plugin_display_names
        .get(plugin_name)
        .cloned()
        .unwrap_or_else(|| humanize_connection_name(plugin_name));
    match anchor.get("server").and_then(|value| value.as_str()) {
        Some(server_name) if server_name != plugin_name => {
            format!("{plugin_display_name} — {server_name}")
        }
        _ => plugin_display_name,
    }
}

/// POST /v1/platform/user/connections/:provider — Create API-key connection
///
/// For providers that use direct API key entry (not OAuth).
/// Validates the key via the provider's validate() method before saving.
pub async fn create_api_key_connection(
    State(state): State<AppState>,
    auth: ConnectionUser,
    Path(provider_id): Path<String>,
    Json(body): Json<CreateApiKeyConnectionRequest>,
) -> Result<(StatusCode, Json<ConnectionResponse>), (StatusCode, String)> {
    let provider = state.connectors.get(&provider_id).ok_or_else(|| {
        (
            StatusCode::NOT_FOUND,
            format!("Unknown connector: {provider_id}"),
        )
    })?;
    if !org_feature_flags(&state, auth.org_id)
        .await
        .is_connector_enabled(&provider_id)
    {
        // The connector exists but its feature flag is off for this org. Say
        // so: "Unknown connector" sent people looking for a typo.
        return Err((
            StatusCode::NOT_FOUND,
            format!(
                "{} is turned off for this organization. An organization admin can turn it on in Settings > Features.",
                provider.display_name()
            ),
        ));
    }

    // Only API-key providers support direct creation
    if provider.connection_type() != ConnectorType::ApiKey {
        return Err((
            StatusCode::BAD_REQUEST,
            format!("Provider '{provider_id}' uses OAuth, not API key"),
        ));
    }

    let encryption = state.encryption.as_ref().ok_or_else(|| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            "Encryption not configured".to_string(),
        )
    })?;

    // Build form fields map for validation (includes api_key + any extra fields)
    let mut fields = std::collections::HashMap::new();
    fields.insert("api_key".to_string(), body.api_key.clone());
    for (key, value) in &body.extra_fields {
        if let Some(s) = value.as_str() {
            fields.insert(key.clone(), s.to_string());
        }
    }

    // Validate all fields via the provider
    let validation: everruns_contracts::connector::ConnectorValidation =
        provider.validate_fields(&fields).await.map_err(|e| {
            (
                StatusCode::BAD_REQUEST,
                format!("API key validation failed: {e}"),
            )
        })?;

    // Encrypt and store
    let access_token_encrypted = encryption.encrypt_string(&body.api_key).map_err(|e| {
        tracing::error!(error = %e.with_causes(), "Failed to encrypt API key");
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            "Failed to store connection".to_string(),
        )
    })?;

    let row = state
        .db
        .upsert_user_connection(CreateUserConnectionRow {
            user_id: auth.id,
            provider: provider_id.clone(),
            connection_type: "api_key".to_string(),
            provider_user_id: None,
            provider_username: validation.provider_username.clone(),
            access_token_encrypted: Some(access_token_encrypted),
            installation_id: None,
            refresh_token_encrypted: None,
            scopes: None,
            expires_at: None,
            provider_metadata: validation.provider_metadata.clone(),
        })
        .await
        .map_err(|e| {
            tracing::error!(provider_id = %provider_id, error = %e.with_causes(), "Failed to store connection");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                "Failed to store connection".to_string(),
            )
        })?;

    Ok((
        StatusCode::CREATED,
        Json(ConnectionResponse {
            provider: row.provider,
            connection_type: row.connection_type,
            provider_username: row.provider_username,
            scopes: row.scopes,
            connected_at: row.created_at,
        }),
    ))
}

/// DELETE /v1/platform/user/connections/:provider — Disconnect
pub async fn delete_connection(
    State(state): State<AppState>,
    auth: ConnectionUser,
    Path(provider): Path<String>,
) -> Result<StatusCode, StatusCode> {
    state
        .db
        .delete_user_connection(auth.id, &provider)
        .await
        .map_err(|e| {
            tracing::error!(error = %e.with_causes(), "Failed to delete connection");
            StatusCode::INTERNAL_SERVER_ERROR
        })?;

    Ok(StatusCode::NO_CONTENT)
}

/// Response for connection verification
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct VerifyConnectionResponse {
    /// Whether the provider accepted the saved credential.
    #[schema(example = true)]
    pub valid: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    /// Provider verification failure without credential details.
    #[schema(example = "Credential expired")]
    pub error: Option<String>,
}

/// POST /v1/platform/user/connections/:provider/verify — Verify stored API key still works
///
/// Generic endpoint: decrypts the stored credential and calls the provider's
/// validate() method. Works for any API-key provider that implements
/// Connector::validate().
pub async fn verify_connection(
    State(state): State<AppState>,
    auth: ConnectionUser,
    Path(provider_id): Path<String>,
) -> Result<Json<VerifyConnectionResponse>, (StatusCode, String)> {
    // Look up the stored connection
    let row = state
        .db
        .get_user_connection(auth.id, &provider_id)
        .await
        .map_err(|e| {
            tracing::error!(error = %e.with_causes(), "Failed to look up connection for verify");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                "Failed to look up connection".to_string(),
            )
        })?
        .ok_or_else(|| {
            (
                StatusCode::NOT_FOUND,
                format!("No connection found for provider: {provider_id}"),
            )
        })?;

    // Only API-key connections can be verified this way
    if row.connection_type != "api_key" {
        return Err((
            StatusCode::BAD_REQUEST,
            format!("Provider '{provider_id}' does not support API key verification"),
        ));
    }

    let encrypted = row.access_token_encrypted.ok_or_else(|| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            "No stored credential found".to_string(),
        )
    })?;

    // Decrypt
    let encryption = state.encryption.as_ref().ok_or_else(|| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            "Encryption not configured".to_string(),
        )
    })?;
    let credential = encryption.decrypt_to_string(&encrypted).map_err(|e| {
        tracing::error!(error = %e.with_causes(), "Failed to decrypt credential for verify");
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            "Failed to decrypt credential".to_string(),
        )
    })?;

    let provider = state.connectors.get(&provider_id).ok_or_else(|| {
        (
            StatusCode::NOT_FOUND,
            format!("Unknown connector: {provider_id}"),
        )
    })?;

    // Build fields map from stored credential + metadata for full validation
    let mut fields = std::collections::HashMap::new();
    fields.insert("api_key".to_string(), credential);
    if let Some(meta) = row.provider_metadata.as_ref()
        && let Some(obj) = meta.as_object()
    {
        for (k, v) in obj {
            if let Some(s) = v.as_str() {
                fields.insert(k.clone(), s.to_string());
            }
        }
    }

    match provider.validate_fields(&fields).await {
        Ok(_) => Ok(Json(VerifyConnectionResponse {
            valid: true,
            error: None,
        })),
        Err(msg) => Ok(Json(VerifyConnectionResponse {
            valid: false,
            error: Some(msg),
        })),
    }
}

/// GET /v1/platform/user/connections/:provider/authorize — start OAuth flow for dynamic providers.
pub async fn authorize_connection(
    State(state): State<AppState>,
    org: ResolvedOrg,
    auth: ConnectionUser,
    jar: CookieJar,
    Path(provider): Path<String>,
    Query(query): Query<OAuthAuthorizeQuery>,
) -> Result<(CookieJar, Redirect), (StatusCode, String)> {
    let auth_config = state.auth_config.clone();
    let return_to = query.return_to.clone();
    let popup = query.popup.unwrap_or(false);
    let result = authorize_connection_inner(
        state,
        OAuthAuthority {
            org_id: org.org_id,
            caller: Some(Caller::from(&org)),
            target_id: auth.id,
            management_user_id: Some(auth.management_user_id),
            runtime_credential: None,
        },
        jar,
        provider.clone(),
        query,
    )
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
struct OAuthAuthority {
    org_id: i64,
    caller: Option<Caller>,
    target_id: uuid::Uuid,
    management_user_id: Option<uuid::Uuid>,
    runtime_credential: Option<String>,
}
impl OAuthAuthority {
    fn management_caller(&self) -> Result<&Caller, (StatusCode, String)> {
        self.caller.as_ref().ok_or((
            StatusCode::FORBIDDEN,
            "Management authority required".into(),
        ))
    }
}
async fn authorize_connection_inner(
    state: AppState,
    authority: OAuthAuthority,
    jar: CookieJar,
    provider: String,
    query: OAuthAuthorizeQuery,
) -> Result<(CookieJar, Redirect), (StatusCode, String)> {
    let Some(server_id) = parse_mcp_oauth_provider_id(&provider) else {
        return Err((
            StatusCode::NOT_FOUND,
            format!("Unknown OAuth provider: {provider}"),
        ));
    };
    let owned = state
        .db
        .get_mcp_server_with_owner(authority.org_id, server_id)
        .await
        .map_err(|e| sanitized_internal_error("OAuth connection", &e))?
        .ok_or((StatusCode::NOT_FOUND, "MCP server not found".to_string()))?;
    let mode = normalize_oauth_mode(query.mode.as_deref())?;
    // THREAT[TM-AUTHZ-018]: a user MCP server is connectable only by its owner,
    // and only for that owner's own grant. Anyone else sees it as missing.
    if let Some(owner) = owned.owner_actor_id
        && (owner != authority.target_id || mode == "identity")
    {
        return Err((StatusCode::NOT_FOUND, "MCP server not found".to_string()));
    }
    let row = owned.row;
    if row.status != "active" {
        return Err((
            StatusCode::BAD_REQUEST,
            "MCP server is not active".to_string(),
        ));
    }
    let settings = McpServerService::settings_from_row(&row);
    if settings.auth_mode != McpServerAuthMode::OAuth {
        return Err((
            StatusCode::BAD_REQUEST,
            "MCP server does not use OAuth".to_string(),
        ));
    }

    let return_to = normalize_return_to(
        query.return_to.as_deref(),
        &format!("/settings/connections?connected={provider}"),
    );
    let popup = query.popup.unwrap_or(false);
    let session_id = match mode.as_str() {
        "session" => Some(query.session_id.ok_or((
            StatusCode::BAD_REQUEST,
            "session_id is required for session OAuth flows".to_string(),
        ))?),
        _ => None,
    };

    // Identity mode authorizes a grant the agent owns: one credential shared by
    // every session and every invoking user. That is a different privilege from
    // connecting your own account, so it is gated and resolved here, before the
    // redirect. The callback writes only while this exact agent remains linked
    // to the identity that was authorized (EVE-1030).
    let identity_agent = match mode.as_str() {
        "identity" => {
            let agent_public_id = query.agent_id.ok_or((
                StatusCode::BAD_REQUEST,
                "agent_id is required for identity OAuth flows".to_string(),
            ))?;
            let caller = authority.management_caller()?;
            // THREAT[TM-AUTHZ-018]: service grants require MCP management
            // authority before any discovery, registration, or identity write.
            enforce_identity_grant_policy(&state, caller)?;

            let agent = state
                .db
                .get_agent_by_public_id(authority.org_id, &agent_public_id)
                .await
                .map_err(|e| sanitized_internal_error("OAuth connection", &e))?
                .ok_or((StatusCode::NOT_FOUND, "Agent not found".to_string()))?;
            if agent.status != "active" {
                return Err((StatusCode::BAD_REQUEST, "Agent is not active".to_string()));
            }
            Some(agent)
        }
        _ => None,
    };

    let oauth_state = everruns_core::mcp::oauth::random_state();
    let pkce = everruns_core::mcp::oauth::PkcePair::generate();
    let code_verifier = pkce.verifier;
    let code_challenge = pkce.challenge;

    let (metadata, registration, mut updated_settings) =
        ensure_mcp_oauth_registration(&state, authority.org_id, &row, settings, &provider).await?;
    // Discovery and registration just worked: a preset nobody checked yet
    // (one saved before checks existed) now reads "Ready to connect". A
    // recorded result is left to the check that produced it.
    if updated_settings
        .connection_check
        .as_ref()
        .is_none_or(|check| check.status == McpConnectionCheckStatus::NotChecked)
    {
        updated_settings.connection_check = Some(McpConnectionCheck {
            status: McpConnectionCheckStatus::Ready,
            checked_at: Some(Utc::now()),
            host: None,
            reason: None,
        });
    }
    state
        .db
        .update_mcp_server_settings_any_owner(
            authority.org_id,
            server_id,
            serde_json::to_value(&updated_settings).unwrap_or_default(),
        )
        .await
        .map_err(|e| sanitized_internal_error("OAuth connection", &e))?;

    let (agent_id, actor_id) = match identity_agent {
        Some(agent) => {
            let agent_id = agent.id.to_string();
            let (identity_id, _principal) =
                ensure_identity_for_agent(&state.db, authority.org_id, &agent)
                    .await
                    .map_err(|e| sanitized_internal_error("OAuth connection", &e))?;
            (Some(agent_id), Some(identity_id.to_string()))
        }
        None => (
            None,
            Some(everruns_contracts::typed_id::ActorId::from_uuid(authority.target_id).to_string()),
        ),
    };

    let service_grant = mode == "identity";
    let pending = PendingOAuthState {
        state: oauth_state.clone(),
        org_id: authority.org_id,
        management_user_id: authority.management_user_id,
        runtime_credential: authority.runtime_credential,
        provider: provider.clone(),
        return_to,
        mode,
        session_id,
        actor_id,
        agent_id,
        popup,
        code_verifier,
        github_installation_id: None,
        mcp_config_hash: updated_settings
            .oauth
            .as_ref()
            .map(|oauth| mcp_oauth_config_hash(&row.url, oauth)),
    };
    register_pending_setup(&state, &pending).await?;
    let cookie = Cookie::build((
        oauth_state_cookie_name(&provider),
        URL_SAFE_NO_PAD.encode(
            serde_json::to_vec(&pending)
                .map_err(|e| sanitized_internal_error("OAuth connection", &e))?,
        ),
    ))
    .path("/")
    .http_only(true)
    .secure(true)
    .same_site(SameSite::Lax)
    .max_age(time::Duration::minutes(10))
    .build();

    // Validate authorize URL even for preconfigured endpoints (settings may
    // have been stored before SSRF validation was enforced at discovery time).
    validate_safe_url(&metadata.authorization_endpoint).map_err(|e| {
        (
            StatusCode::BAD_REQUEST,
            format!("Authorization endpoint blocked: {e}"),
        )
    })?;
    let oauth = updated_settings.oauth.as_ref().ok_or((
        StatusCode::BAD_REQUEST,
        "OAuth settings missing for MCP server".into(),
    ))?;
    let scopes = oauth.scope.clone().unwrap_or_else(|| {
        if metadata.scopes_supported.is_empty() {
            "email".into()
        } else {
            metadata.scopes_supported.join(" ")
        }
    });
    let redirect_uri =
        mcp_oauth_redirect_uri_for(&state.auth_config, &provider, Some(&registration.client_id));
    let extensions = if service_grant {
        oauth.service_authorization_params.clone()
    } else {
        Default::default()
    };
    let url = everruns_core::mcp::oauth::protocol::authorize_url_with_params(
        &metadata,
        &everruns_core::mcp::oauth::AuthorizeParams {
            client_id: &registration.client_id,
            redirect_uri: &redirect_uri,
            code_challenge: &code_challenge,
            state: &oauth_state,
            scope: Some(&scopes),
            resource: oauth.resource.as_deref(),
        },
        &extensions,
    )
    .map_err(crate::oauth_client::oauth_error)?;

    Ok((jar.add(cookie), Redirect::to(&url)))
}

/// GET /v1/oauth/client-metadata.json — Everruns' Client ID Metadata
/// Document. MCP authorization servers that support CIMD fetch it when
/// Everruns signs in with this URL as its `client_id`. Public, no auth.
pub async fn mcp_client_metadata(State(state): State<AppState>) -> axum::response::Response {
    use axum::response::IntoResponse;
    match mcp_client_metadata_document(&state.auth_config) {
        Some(document) => (
            [
                (axum::http::header::CACHE_CONTROL, "public, max-age=3600"),
                (axum::http::header::ACCESS_CONTROL_ALLOW_ORIGIN, "*"),
            ],
            Json(document),
        )
            .into_response(),
        None => (
            StatusCode::NOT_FOUND,
            "This server has no public HTTPS address, so it publishes no client metadata document",
        )
            .into_response(),
    }
}

/// The provider of a CIMD sign-in returning to the shared callback: the one
/// whose pending-state cookie carries the returned `state`.
fn cimd_callback_provider(jar: &CookieJar, state: Option<&str>) -> Option<String> {
    let state = state?;
    let prefix = oauth_state_cookie_name("mcp_oauth_");
    jar.iter()
        .filter(|cookie| cookie.name().starts_with(&prefix))
        .filter_map(|cookie| {
            let decoded = URL_SAFE_NO_PAD.decode(cookie.value()).ok()?;
            serde_json::from_slice::<PendingOAuthState>(&decoded).ok()
        })
        .find(|pending| {
            everruns_core::mcp::oauth::validate_callback_state(&pending.state, state).is_ok()
        })
        .map(|pending| pending.provider)
}

pub async fn connection_oauth_callback(
    State(state): State<AppState>,
    org: Result<ResolvedOrg, crate::auth::middleware::AuthError>,
    jar: CookieJar,
    Path(provider): Path<String>,
    Query(query): Query<OAuthCallbackQuery>,
) -> Result<(CookieJar, Redirect), (StatusCode, String)> {
    let provider = if provider == MCP_CIMD_CALLBACK_PROVIDER {
        cimd_callback_provider(&jar, query.state.as_deref()).ok_or((
            StatusCode::BAD_REQUEST,
            "Invalid or expired OAuth state".to_string(),
        ))?
    } else {
        provider
    };
    if provider == "github" {
        return Err((
            StatusCode::BAD_REQUEST,
            "Use the GitHub-specific callback".to_string(),
        ));
    }
    let Some(server_id) = parse_mcp_oauth_provider_id(&provider) else {
        return Err((
            StatusCode::NOT_FOUND,
            format!("Unknown OAuth provider: {provider}"),
        ));
    };
    let pending = validate_pending_oauth_state(&jar, &provider, query.state.as_deref())?;
    let clear_cookie = jar.remove(Cookie::from(oauth_state_cookie_name(&provider)));
    // Past this point the browser-bound state is valid, so a failure returns
    // the browser to its (re-validated) `return_to` with a `connect_error`.
    let provider_refused = query.error.is_some();
    let result =
        complete_mcp_oauth_callback(&state, org, server_id, &provider, &pending, &query).await;
    let code_override =
        (result.is_err() && provider_refused).then_some(ConnectErrorCode::ProviderRefused);
    match redirect_on_connect_error(
        &state.auth_config,
        result,
        Some(pending.return_to.as_str()),
        &provider,
        pending.popup,
        code_override,
    )? {
        Ok(()) => {
            let redirect_target = finalize_oauth_redirect(
                &state.auth_config,
                &pending.return_to,
                &provider,
                pending.popup,
            );
            Ok((clear_cookie, Redirect::to(&redirect_target)))
        }
        Err(target) => Ok((clear_cookie, Redirect::to(&target))),
    }
}

/// A personal sign-in to a catalog server puts it on the person's My MCP
/// servers list (knowledge/integrations/user-mcp-servers.md, D8).
///
/// Only the durable personal grant (modes `user` and `actor`) counts.
/// Session mode stores the token as a secret of one chat, so it is not the
/// person's sign-in and lists nothing; identity mode is the agent's own grant.
/// Fails soft: the grant is already written, and a missing list row only
/// costs the User MCP servers capability this server until the next connect.
async fn list_signed_in_catalog_server(
    state: &AppState,
    org_id: i64,
    owner: uuid::Uuid,
    preset_id: uuid::Uuid,
) {
    let servers = crate::domains::mcp_servers::user_servers::UserMcpServers {
        db: &state.db,
        encryption: state.encryption.as_deref(),
        org_id,
        owner,
        // The new row is stale until the next list, which discovers presentation.
        egress: None,
    };
    match servers.list_signed_in_catalog_server(preset_id).await {
        Ok(crate::storage::CatalogListing::Added { name, .. }) => {
            tracing::info!(%preset_id, %name, "listed a signed-in catalog MCP server for its user");
        }
        Ok(crate::storage::CatalogListing::AlreadyListed { .. }) => {}
        Ok(crate::storage::CatalogListing::Skipped(reason)) => {
            tracing::info!(%preset_id, reason, "signed-in catalog MCP server not listed");
        }
        Err(error) => {
            tracing::warn!(%preset_id, error = %error.with_causes(), "failed to list a signed-in catalog MCP server");
        }
    }
}

pub(crate) mod actor_links;
pub(crate) mod github_org;
mod github_setup;
use github_org::*;
use github_setup::*;
pub(crate) mod runtime_accounts;
pub use runtime_accounts::ConnectionSetupResponse;
use runtime_accounts::*;

#[cfg(test)]
mod tests;
