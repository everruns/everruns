//! One-click Slack install: create the endpoint's app, then finish its OAuth.
//!
//! Replaces three of the four values an operator used to copy out of
//! api.slack.com. `apps.manifest.create` returns the signing secret and the
//! client pair; the OAuth install returns the bot token and workspace id; the
//! channel id was already optional.
//!
//! Two routes with deliberately different auth:
//!
//! * `POST /v1/platform/channels/{channel_id}/slack/install` is authenticated. It spends a
//!   connected workspace's app configuration token and creates a real app in
//!   that workspace, so an unauthenticated caller could exhaust the
//!   organization's credential and fill its workspace with orphans.
//! * `GET /v1/channels/{channel_id}/slack/oauth/callback` cannot be: Slack redirects
//!   the operator's browser to it and carries none of our auth. It is
//!   protected by the single-use `install_state` nonce instead.
//!
//! The organization's workspace connection itself comes from a pasted
//! configuration token, or, on a deployment with a Slack manager app, from one
//! OAuth consent (`/v1/platform/slack/workspaces/oauth`, EVE-1102). Its callback is
//! unauthenticated for the same reason. A per-transaction browser cookie and a
//! durable single-use ledger bind its encrypted, expiring state to the start.

use crate::domains::agent_channels::record::ChannelType;
use crate::domains::agent_channels::record::slack_channel::{SlackChannelConfig, SlackConnection};
use crate::domains::agent_channels::record::slack_provisioning::{
    ProvisionedSlackApp, SlackAppProvisioner, SlackProvisioningConnectionStatus,
    SlackProvisioningError, UnavailableSlackAppProvisioner,
};
use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::StatusCode,
    response::{IntoResponse, Redirect, Response},
    routing::{delete, get, post},
};
use everruns_contracts::error_causes::WithCauses as _;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

use super::manager_connect::{begin_manager_connect, finish_manager_connect};

use super::events::SlackState;
use crate::api::common::ErrorResponse;
use crate::auth::{AuthState, ResolvedOrg};
use crate::channels::slack::provisioning::{SlackApiProvisioner, SlackProvisioningSetup};
use crate::storage::OrgSlackConnectionRow;

/// How long a minted `install_state` stays valid.
///
/// The operator is mid-flow with a consent screen in front of them, so this is
/// generous rather than tight; its job is to stop an abandoned install leaving
/// a nonce that is good forever, not to race the human.
const INSTALL_STATE_TTL_MINUTES: i64 = 30;

/// Slack's OAuth v2 endpoints. Separated from `SLACK_API_BASE` so tests can
/// point the exchange at a stub without redirecting every other Slack call.
const SLACK_OAUTH_AUTHORIZE_URL: &str = "https://slack.com/oauth/v2/authorize";

#[derive(Clone)]
pub struct SlackInstallState {
    pub slack: SlackState,
    pub auth: AuthState,
    pub provisioner: Arc<dyn SlackAppProvisioner>,
    pub connection_manager: Option<Arc<SlackApiProvisioner>>,
    /// Where `oauth.v2.access` is posted. Overridden in tests.
    pub slack_api_base: String,
    /// Where the callback sends the operator's browser when it is done.
    pub ui_base_url: String,
}

#[derive(Deserialize)]
pub struct ConnectSlackWorkspaceRequest {
    refresh_token: String,
}

/// A connected workspace as the UI sees it. Never carries a token.
#[derive(Serialize)]
pub struct SlackWorkspace {
    pub id: uuid::Uuid,
    /// `None` only briefly, for a connection made before workspaces were
    /// recorded; the rotation sweep fills it.
    pub team_id: Option<String>,
    pub team_name: Option<String>,
    /// `connected` or `reconnect_required`.
    pub status: &'static str,
    /// `config_token` or `manager_app`: how it was connected, and so how the
    /// UI offers to reconnect it.
    pub connected_with: &'static str,
    pub connected_at: chrono::DateTime<chrono::Utc>,
}

impl From<OrgSlackConnectionRow> for SlackWorkspace {
    fn from(row: OrgSlackConnectionRow) -> Self {
        let connected_with = row.grant_kind().as_str();
        Self {
            connected_with,
            id: row.id,
            team_id: row.team_id,
            team_name: row.team_name,
            status: if row.state == "reconnect_required" {
                "reconnect_required"
            } else {
                "connected"
            },
            connected_at: row.created_at,
        }
    }
}

/// GET /v1/platform/slack/workspaces — any member: builders choose from this list when
/// putting an agent in Slack, and it holds names, not credentials.
async fn list_workspaces(
    org: ResolvedOrg,
    State(state): State<SlackInstallState>,
) -> Result<Json<Vec<SlackWorkspace>>, (StatusCode, Json<ErrorResponse>)> {
    let Some(manager) = state.connection_manager else {
        return Ok(Json(Vec::new()));
    };
    let rows = manager
        .list_connections(org.org_id)
        .await
        .map_err(connection_error_response)?;
    Ok(Json(rows.into_iter().map(SlackWorkspace::from).collect()))
}

/// POST /v1/platform/slack/workspaces — admin only. Connects whichever workspace the
/// refresh token belongs to; Slack tells us which on the first rotation.
async fn connect_workspace(
    org: ResolvedOrg,
    State(state): State<SlackInstallState>,
    Json(request): Json<ConnectSlackWorkspaceRequest>,
) -> Result<Json<SlackWorkspace>, (StatusCode, Json<ErrorResponse>)> {
    require_org_admin(&org)?;
    let manager = state.connection_manager.ok_or_else(unsupported_response)?;
    let row = manager
        .connect(org.org_id, &request.refresh_token)
        .await
        .map_err(connection_error_response)?;
    Ok(Json(row.into()))
}

async fn test_workspace(
    org: ResolvedOrg,
    State(state): State<SlackInstallState>,
    Path(id): Path<uuid::Uuid>,
) -> Result<StatusCode, (StatusCode, Json<ErrorResponse>)> {
    require_org_admin(&org)?;
    let manager = state.connection_manager.ok_or_else(unsupported_response)?;
    manager
        .test_connection(org.org_id, id)
        .await
        .map_err(connection_error_response)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn disconnect_workspace(
    org: ResolvedOrg,
    State(state): State<SlackInstallState>,
    Path(id): Path<uuid::Uuid>,
) -> Result<StatusCode, (StatusCode, Json<ErrorResponse>)> {
    require_org_admin(&org)?;
    let manager = state.connection_manager.ok_or_else(unsupported_response)?;
    if manager
        .clear_connection(org.org_id, id)
        .await
        .map_err(connection_error_response)?
    {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(ErrorResponse::new("Slack workspace not found").into_response(StatusCode::NOT_FOUND))
    }
}

/// The workspace an install targets, checked against what this organization
/// has connected.
///
/// A named workspace must be one of the organization's — it is stored on the
/// endpoint and put on Slack's consent URL, so it is never taken on trust. With
/// none named, the organization's only workspace, so the consent screen can
/// still be pre-selected; several connected is left to the provisioner, which
/// refuses to guess.
async fn chosen_workspace(
    state: &SlackInstallState,
    org_id: i64,
    requested: Option<String>,
) -> Result<Option<String>, (StatusCode, Json<ErrorResponse>)> {
    let requested = requested.filter(|team| !team.is_empty());
    let Some(manager) = &state.connection_manager else {
        // A custom provisioner owns workspace resolution entirely.
        return Ok(requested);
    };
    let rows = manager
        .list_connections(org_id)
        .await
        .map_err(provisioning_error_response)?;
    pick_workspace(&rows, requested).map_err(provisioning_error_response)
}

fn pick_workspace(
    rows: &[OrgSlackConnectionRow],
    requested: Option<String>,
) -> Result<Option<String>, SlackProvisioningError> {
    match requested {
        Some(team_id)
            if rows
                .iter()
                .any(|row| row.team_id.as_deref() == Some(&team_id)) =>
        {
            Ok(Some(team_id))
        }
        Some(_) => Err(SlackProvisioningError::WorkspaceNotConnected),
        None => Ok(match rows {
            [only] => only.team_id.clone(),
            _ => None,
        }),
    }
}

pub(super) fn require_org_admin(
    org: &ResolvedOrg,
) -> Result<(), (StatusCode, Json<ErrorResponse>)> {
    if org.role.has_permission(everruns_core::OrgRole::Admin) {
        Ok(())
    } else {
        Err(
            ErrorResponse::new("Organization administrator access required")
                .into_response(StatusCode::FORBIDDEN),
        )
    }
}

fn unsupported_response() -> (StatusCode, Json<ErrorResponse>) {
    ErrorResponse::new("Slack app provisioning is not supported on this deployment")
        .into_response(StatusCode::NOT_IMPLEMENTED)
}

/// Errors from connecting, testing or listing a workspace.
///
/// Any refusal from Slack here is about the token the admin supplied, never
/// about creating an app, and it is their input to fix rather than an upstream
/// outage. A malformed token comes back as `invalid_arguments`, not
/// `invalid_refresh_token`, so the code is reported rather than matched on.
fn connection_error_response(error: SlackProvisioningError) -> (StatusCode, Json<ErrorResponse>) {
    match error {
        SlackProvisioningError::Rejected(code) => ErrorResponse::new(format!(
            "Slack did not accept the configuration refresh token ({code}). Generate a new one and paste its refresh token."
        ))
        .into_response(StatusCode::BAD_REQUEST),
        other => provisioning_error_response(other),
    }
}

impl axum::extract::FromRef<SlackInstallState> for AuthState {
    fn from_ref(state: &SlackInstallState) -> AuthState {
        state.auth.clone()
    }
}

impl SlackInstallState {
    /// `provisioner` is `None` on any deployment that holds no Slack app
    /// configuration token, which stands in the absent one so the route answers
    /// "not configured here" in one shape rather than being absent.
    pub fn new(
        slack: SlackState,
        auth: AuthState,
        ui_base_url: String,
        setup: SlackProvisioningSetup,
    ) -> Self {
        let provisioner = setup
            .provisioner
            .unwrap_or_else(|| Arc::new(UnavailableSlackAppProvisioner));
        Self {
            slack,
            auth,
            provisioner,
            connection_manager: setup.connection_manager,
            slack_api_base: super::events::SLACK_API_BASE.to_string(),
            ui_base_url,
        }
    }
}

pub fn routes(state: SlackInstallState) -> Router {
    Router::new()
        .route("/v1/platform/slack/install", get(install_capability))
        .route(
            "/v1/platform/slack/workspaces",
            get(list_workspaces).post(connect_workspace),
        )
        .route(
            "/v1/platform/slack/workspaces/oauth",
            post(begin_manager_connect),
        )
        .route(
            "/v1/slack/workspaces/oauth/callback",
            get(finish_manager_connect),
        )
        .route(
            "/v1/platform/slack/workspaces/{id}",
            delete(disconnect_workspace),
        )
        .route(
            "/v1/platform/slack/workspaces/{id}/test",
            post(test_workspace),
        )
        .route(
            "/v1/platform/channels/{channel_id}/slack/install",
            post(begin_install),
        )
        .route(
            "/v1/platform/e/{channel_id}/slack/install",
            post(begin_install),
        )
        .route(
            "/v1/channels/{channel_id}/slack/oauth/callback",
            get(finish_install),
        )
        .route(
            "/v1/e/{channel_id}/slack/oauth/callback",
            get(finish_install),
        )
        .with_state(state)
}

#[derive(Serialize)]
pub struct SlackInstallCapability {
    pub supported: bool,
    pub connected: bool,
    pub reconnect_required: bool,
    pub can_manage: bool,
    /// Workspaces connect by Slack consent through this deployment's manager
    /// app, rather than only by a pasted configuration token.
    pub manager_app: bool,
}

async fn install_capability(
    org: ResolvedOrg,
    State(state): State<SlackInstallState>,
) -> Result<Json<SlackInstallCapability>, (StatusCode, Json<ErrorResponse>)> {
    let supported = state.provisioner.deployment_supported();
    let status = if supported {
        state
            .provisioner
            .connection_status(org.org_id)
            .await
            .map_err(provisioning_error_response)?
    } else {
        SlackProvisioningConnectionStatus::default()
    };
    Ok(Json(SlackInstallCapability {
        supported,
        connected: status.connected,
        reconnect_required: status.reconnect_required,
        can_manage: state.connection_manager.is_some()
            && org.role.has_permission(everruns_core::OrgRole::Admin),
        manager_app: state
            .connection_manager
            .as_ref()
            .is_some_and(|manager| manager.manager_app_configured()),
    }))
}
/// Exactly one field is set.
#[derive(Serialize)]
pub struct BeginInstallResponse {
    /// Send the operator here. Slack shows one consent screen and then
    /// redirects to this endpoint's callback.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub authorize_url: Option<String>,
    /// Set instead when Slack cannot redirect back (Socket Mode without public
    /// HTTPS): the app's own install page in Slack. The operator installs it
    /// there and pastes the bot and app-level tokens into the channel.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub install_page_url: Option<String>,
}

/// Slack's page for installing an app to its workspace, which needs no
/// redirect URL.
pub(crate) fn slack_app_install_page(app_id: &str) -> String {
    format!(
        "https://api.slack.com/apps/{}/install-on-team",
        urlencoding::encode(app_id)
    )
}

fn oauth_redirect_available(api_base_url: &str, config: &SlackChannelConfig) -> bool {
    super::events::slack_oauth_redirect_available(
        api_base_url,
        config.connection == SlackConnection::SocketMode,
    )
}

#[derive(Default, Deserialize)]
pub struct BeginInstallRequest {
    /// The connected workspace (`T…`) to create the agent's app in. May be
    /// omitted while the organization has connected exactly one.
    #[serde(default)]
    team_id: Option<String>,
}

async fn resolve_install_channel(
    state: &SlackState,
    channel_id: &str,
) -> Result<
    (
        crate::api::channel_ingress::IngressContext,
        crate::api::channel_ingress::IngressChannel,
    ),
    (StatusCode, Json<ErrorResponse>),
> {
    // Setup precedes publication. Ingress keeps its liveness gate; setup is
    // protected by the caller's organization or the callback's install nonce.
    let endpoint = crate::api::channel_ingress::resolve_channel(
        &state.db,
        state.encryption.as_ref(),
        channel_id,
    )
    .await
    .map_err(|error| {
        tracing::error!(channel_id, error = %error.with_causes(), "Failed to lookup Slack install endpoint");
        ErrorResponse::new("Internal server error").into_response(StatusCode::INTERNAL_SERVER_ERROR)
    })?
    .filter(|(context, endpoint)| {
        endpoint.channel_type == ChannelType::Slack && context.agent_is_active()
    })
    .ok_or_else(|| ErrorResponse::new("Endpoint not found").into_response(StatusCode::NOT_FOUND))?;
    Ok(endpoint)
}

/// POST /v1/platform/channels/{channel_id}/slack/install
async fn begin_install(
    org: ResolvedOrg,
    State(state): State<SlackInstallState>,
    Path(channel_id): Path<String>,
    body: axum::body::Bytes,
) -> Result<Json<BeginInstallResponse>, (StatusCode, Json<ErrorResponse>)> {
    crate::domains::agents::AGENT_MANAGE
        .evaluate_with(
            state.auth.permission_resolver.as_ref(),
            &everruns_core::Caller::from(&org),
        )
        .map_err(|_| {
            ErrorResponse::new("Agent management permission is required")
                .into_response(StatusCode::FORBIDDEN)
        })?;
    let may_publish = crate::domains::agents::AGENT_DANGEROUS
        .evaluate_with(
            state.auth.permission_resolver.as_ref(),
            &everruns_core::Caller::from(&org),
        )
        .is_ok();
    // The body is optional so a single-workspace organization can keep
    // posting nothing; an empty body means "the only workspace".
    let request: BeginInstallRequest = if body.is_empty() {
        BeginInstallRequest::default()
    } else {
        serde_json::from_slice(&body).map_err(|_| {
            ErrorResponse::new("Invalid install request").into_response(StatusCode::BAD_REQUEST)
        })?
    };
    let (app, endpoint) = resolve_install_channel(&state.slack, &channel_id).await?;

    // The webhook routes resolve an endpoint by public id alone because Slack
    // is the caller and there is no org to check against. Here there is one,
    // and skipping it would let any authenticated user provision an app onto
    // another org's endpoint.
    if app.org_id != org.org_id {
        return Err(ErrorResponse::new("Endpoint not found").into_response(StatusCode::NOT_FOUND));
    }
    // THREAT[TM-DOS-042]: app creation spends a deployment-wide Slack
    // credential and cannot be rolled back atomically with our database write.
    // Serialize it in PostgreSQL across server instances, then re-read under
    // the lock so concurrent requests reuse the winner instead of creating
    // orphaned apps. The guard stays live through persistence.
    // Both locks on one connection: the handler reads and persists through
    // the same pool while holding them (see `advisory_xact_lock_also`).
    let mut _install_lock = state
        .slack
        .db
        .lock_slack_install(app.agent_internal_id)
        .await
        .map_err(|_| {
            ErrorResponse::new("Could not lock Slack agent lifecycle")
                .into_response(StatusCode::SERVICE_UNAVAILABLE)
        })?;
    state
        .slack
        .db
        .extend_slack_install_lock(&mut _install_lock, endpoint.internal_id)
        .await
        .map_err(|error| {
            tracing::error!(error = %error.with_causes(), "Failed to lock Slack app installation");
            ErrorResponse::new("Internal server error")
                .into_response(StatusCode::INTERNAL_SERVER_ERROR)
        })?;
    let (app, endpoint) = resolve_install_channel(&state.slack, &channel_id).await?;

    let mut config = parse_config(&endpoint.channel_config);

    // THREAT[TM-SLACK-008]: pin the workspace before anything is created. An
    // app lives in exactly one workspace, so the consent screen, retries and
    // reaping all have to agree on it, and the choice is checked against this
    // organization's connections rather than taken from the request on trust.
    let team_id = chosen_workspace(&state, org.org_id, request.team_id).await?;

    // Reuse the app the endpoint already has rather than creating a second one
    // per retry: a click that failed after creation but before consent would
    // otherwise orphan one app per attempt. Not across workspaces, though —
    // an app made for one workspace cannot be installed into another, so a
    // changed choice reaps the old app and creates a fresh one.
    let (reusable, stale) = match config.provisioned_app.take() {
        Some(existing)
            if existing.team_id.is_none() || team_id.is_none() || existing.team_id == team_id =>
        {
            (Some(existing), None)
        }
        other => (None, other),
    };
    if let Some(stale) = stale {
        // Reaping is only safe before the app was installed. Once it holds a
        // bot token the agent is live in that workspace, and silently deleting
        // it to satisfy a changed choice would take the agent offline.
        if !config.bot_token.is_empty() {
            return Err(ErrorResponse::new(
                "This agent is already live in another Slack workspace; disconnect it there first",
            )
            .into_response(StatusCode::CONFLICT));
        }
        if let Err(error) = state
            .provisioner
            .delete_app(org.org_id, stale.team_id.as_deref(), &stale.app_id)
            .await
        {
            tracing::warn!(app_id = %stale.app_id, error = %error.with_causes(), "Could not reap Slack app created for another workspace");
        }
    }
    let mut provisioned = match reusable {
        Some(mut existing) => {
            if !config.bot_token.is_empty() {
                state
                    .provisioner
                    .update_permissions(
                        org.org_id,
                        existing.team_id.as_deref(),
                        &existing.app_id,
                        &super::events::slack_bot_scopes(config.agent_surface_enabled),
                    )
                    .await
                    .map_err(provisioning_error_response)?;
            }
            if existing.team_id.is_none() {
                existing.team_id = team_id.clone();
            }
            existing
        }
        None => {
            let manifest =
                super::events::manifest_yaml_for_channel(&state.slack, &app, &endpoint).await?;
            let created = state
                .provisioner
                .create_app(org.org_id, team_id.as_deref(), &manifest)
                .await
                .map_err(provisioning_error_response)?;
            // A manifest cannot carry an icon. Set it now, and again after
            // OAuth: Slack may ignore an icon set before the bot user exists.
            let (db, provisioner) = (state.slack.db.clone(), state.provisioner.clone());
            let (agent_id, icon_team, icon_app) = (
                app.agent_internal_id,
                team_id.clone(),
                created.app_id.clone(),
            );
            let api_base = state.slack.api_base_url.clone();
            tokio::spawn(async move {
                crate::domains::agents::avatar_slack::push_agent_avatar_to_slack_app(
                    &db,
                    provisioner.as_ref(),
                    org.org_id,
                    agent_id,
                    icon_team.as_deref(),
                    &icon_app,
                    &api_base,
                )
                .await;
            });
            config.signing_secret = created.signing_secret;
            ProvisionedSlackApp {
                app_id: created.app_id,
                client_id: created.client_id,
                client_secret: created.client_secret,
                install_state: None,
                install_state_issued_at: None,
                team_id: team_id.clone(),
                install_return_issue: None,
                publish_on_install: false,
            }
        }
    };

    if !oauth_redirect_available(&state.slack.api_base_url, &config) {
        // No consent screen to return from: the app is created (signing
        // secret saved) and the operator finishes in Slack. No nonce is
        // minted, since no callback can ever spend it.
        let install_page_url = slack_app_install_page(&provisioned.app_id);
        provisioned.install_state = None;
        provisioned.install_state_issued_at = None;
        provisioned.install_return_issue = None;
        provisioned.publish_on_install = false;
        config.provisioned_app = Some(provisioned);
        persist(&state, endpoint.internal_id, &config).await?;
        return Ok(Json(BeginInstallResponse {
            authorize_url: None,
            install_page_url: Some(install_page_url),
        }));
    }

    let install_state = mint_install_state();
    let client_id = provisioned.client_id.clone();
    let team_id_for_consent = provisioned.team_id.clone();
    provisioned.install_state = Some(install_state.clone());
    provisioned.install_state_issued_at = Some(chrono::Utc::now());
    // An install started here returns to the channel editor.
    provisioned.install_return_issue = None;
    // A successful install makes the channel live, but only for someone who
    // could publish it by hand: publishing is a dangerous agent action and
    // installing is not. Decided now, with the caller in hand, because the
    // callback is unauthenticated.
    // Adoption owns the final publication step. OAuth may finish while setup is
    // still being filled in; consent must not expose the provisional agent.
    let adopting = state
        .slack
        .db
        .get_agent_package_setup(org.org_id, app.agent_internal_id)
        .await
        .map_err(|_| {
            ErrorResponse::new("Could not check agent setup")
                .into_response(StatusCode::SERVICE_UNAVAILABLE)
        })?
        .is_some_and(|setup| setup["started"] != true);
    provisioned.publish_on_install = may_publish && !adopting;
    config.provisioned_app = Some(provisioned);

    persist(&state, endpoint.internal_id, &config).await?;
    let redirect_uri = super::events::slack_oauth_redirect_url(
        &state.slack.api_base_url,
        &endpoint.public_id.to_string(),
    );
    let authorize_url = authorize_url(
        &client_id,
        &install_state,
        &redirect_uri,
        team_id_for_consent.as_deref(),
        config.agent_surface_enabled,
    );
    Ok(Json(BeginInstallResponse {
        authorize_url: Some(authorize_url),
        install_page_url: None,
    }))
}

/// Why [`begin_reconsent`] could not prepare Slack's consent screen.
#[derive(Debug, thiserror::Error)]
pub(crate) enum ReconsentError {
    #[error("This Slack channel no longer exists")]
    NotFound,
    #[error("Everruns did not create this Slack app")]
    NotProvisioned,
    #[error(transparent)]
    Provisioning(#[from] SlackProvisioningError),
    #[error(transparent)]
    Internal(#[from] anyhow::Error),
}

/// Where [`begin_reconsent`] sends the browser.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ReconsentStart {
    /// Slack's consent screen; its callback finishes the fix.
    Consent(String),
    /// The app's install page in Slack, for an app with no OAuth redirect
    /// (Socket Mode without public HTTPS). Nothing returns to Everruns.
    InstallPage(String),
}

/// Prepare Slack's consent screen again for an app this deployment created:
/// add the required bot scopes to its manifest (keeping everything else),
/// mint a fresh install nonce, and return the authorize URL.
///
/// The Health fixer (`domains::health_issues::fixers`) uses it in place of
/// [`begin_install`], which also creates apps and so needs the full Slack
/// state. It never creates or replaces an app: a channel without one is
/// refused. The callback returns the browser to `return_issue`.
pub(crate) async fn begin_reconsent(
    db: &crate::storage::StorageBackend,
    encryption: Option<&Arc<crate::storage::EncryptionService>>,
    provisioner: &dyn SlackAppProvisioner,
    api_base_url: &str,
    org_id: i64,
    channel_public_id: &str,
    return_issue: uuid::Uuid,
) -> Result<ReconsentStart, ReconsentError> {
    let resolve = || async {
        crate::api::channel_ingress::resolve_channel(db, encryption, channel_public_id)
            .await
            .map_err(ReconsentError::Internal)?
            .filter(|(context, endpoint)| {
                endpoint.channel_type == ChannelType::Slack
                    && context.agent_is_active()
                    && context.org_id == org_id
            })
            .ok_or(ReconsentError::NotFound)
    };
    let (app, _) = resolve().await?;
    // Same lock order as `begin_install`: agent lifecycle, then installation.
    let mut _install_lock = db.lock_slack_install(app.agent_internal_id).await?;
    let (_, endpoint) = resolve().await?;
    db.extend_slack_install_lock(&mut _install_lock, endpoint.internal_id)
        .await?;
    let (_, endpoint) = resolve().await?;
    let mut config = parse_config(&endpoint.channel_config);
    let mut provisioned = config
        .provisioned_app
        .take()
        .ok_or(ReconsentError::NotProvisioned)?;
    if !config.bot_token.is_empty() {
        provisioner
            .update_permissions(
                org_id,
                provisioned.team_id.as_deref(),
                &provisioned.app_id,
                &super::events::slack_bot_scopes(config.agent_surface_enabled),
            )
            .await?;
    }
    if !oauth_redirect_available(api_base_url, &config) {
        return Ok(ReconsentStart::InstallPage(slack_app_install_page(
            &provisioned.app_id,
        )));
    }
    let install_state = mint_install_state();
    provisioned.install_state = Some(install_state.clone());
    provisioned.install_state_issued_at = Some(chrono::Utc::now());
    provisioned.install_return_issue = Some(return_issue);
    // A permission fix is not a first install: leave the lifecycle alone.
    provisioned.publish_on_install = false;
    let client_id = provisioned.client_id.clone();
    let team_id = provisioned.team_id.clone();
    config.provisioned_app = Some(provisioned);
    let json = serde_json::to_value(&config).map_err(anyhow::Error::from)?;
    crate::domains::agent_channels::queries::update_channel_config_unscoped(
        db,
        encryption,
        endpoint.internal_id,
        &json,
    )
    .await?;
    let redirect_uri =
        super::events::slack_oauth_redirect_url(api_base_url, &endpoint.public_id.to_string());
    Ok(ReconsentStart::Consent(authorize_url(
        &client_id,
        &install_state,
        &redirect_uri,
        team_id.as_deref(),
        config.agent_surface_enabled,
    )))
}

fn authorize_url(
    client_id: &str,
    install_state: &str,
    redirect_uri: &str,
    team_id: Option<&str>,
    agent_surface_enabled: bool,
) -> String {
    let scopes = super::events::slack_bot_scopes(agent_surface_enabled).join(",");
    let mut authorize_url = format!(
        "{SLACK_OAUTH_AUTHORIZE_URL}?client_id={}&state={}&redirect_uri={}&scope={}",
        urlencoding::encode(client_id),
        urlencoding::encode(install_state),
        urlencoding::encode(redirect_uri),
        urlencoding::encode(&scopes),
    );
    // Pre-select the workspace on Slack's consent screen. Without it Slack
    // offers every workspace the operator belongs to, and picking any other
    // fails, since the app exists only in this one.
    if let Some(team_id) = team_id {
        authorize_url.push_str(&format!("&team={}", urlencoding::encode(team_id)));
    }
    authorize_url
}

#[derive(Deserialize)]
pub struct CallbackQuery {
    pub(super) code: Option<String>,
    pub(super) state: Option<String>,
    pub(super) error: Option<String>,
}

/// GET /v1/channels/{channel_id}/slack/oauth/callback
///
/// THREAT[TM-SLACK-009]: Slack echoes `state` back here without verifying it, and
/// this route cannot be authenticated because it is reached by a browser
/// redirect. Without a stored single-use nonce an attacker could drive it with
/// an authorization code from their own workspace and bind that workspace to
/// someone else's endpoint. The nonce is compared in constant time, checked for
/// expiry, and cleared before the exchange result is stored, so a replay of the
/// same callback URL finds nothing to match.
async fn finish_install(
    State(state): State<SlackInstallState>,
    Path(channel_id): Path<String>,
    Query(query): Query<CallbackQuery>,
) -> Response {
    let ui_base = state.ui_base_url.trim_end_matches('/');
    let rejected = |reason: &str| {
        tracing::warn!(%channel_id, reason, "Slack install callback rejected");
        Redirect::to(&format!("{ui_base}/agents?slack_install=failed")).into_response()
    };
    let (context, endpoint) = match resolve_install_channel(&state.slack, &channel_id).await {
        Ok(endpoint) => endpoint,
        Err(_) => return rejected("endpoint not found"),
    };
    let mut _install_lock = match state
        .slack
        .db
        .lock_slack_install(context.agent_internal_id)
        .await
    {
        Ok(lock) => lock,
        Err(_) => return rejected("could not lock agent lifecycle"),
    };
    if state
        .slack
        .db
        .extend_slack_install_lock(&mut _install_lock, endpoint.internal_id)
        .await
        .is_err()
    {
        return rejected("could not lock installation");
    }
    let (context, endpoint) = match resolve_install_channel(&state.slack, &channel_id).await {
        Ok(endpoint) => endpoint,
        Err(_) => return rejected("endpoint not found"),
    };
    let mut config = parse_config(&endpoint.channel_config);
    let Some(mut provisioned) = config.provisioned_app.take() else {
        return rejected("no provisioned app");
    };
    if let Err(reason) = spend_install_state(
        &mut provisioned,
        query.state.as_deref().unwrap_or_default(),
        chrono::Utc::now(),
    ) {
        return rejected(reason);
    }

    // The publish decision is spent with the nonce it was issued with.
    let publish = std::mem::take(&mut provisioned.publish_on_install);
    // Consume the nonce durably even if consent is declined or the exchange fails.
    config.provisioned_app = Some(provisioned.clone());
    if persist(&state, endpoint.internal_id, &config)
        .await
        .is_err()
    {
        return rejected("could not consume install state");
    }

    // Endpoint editors are agent-scoped. Only a valid install nonce may expose
    // the owning agent in this unauthenticated callback's return URL. A Health
    // fixer's install returns to its issue; the id was stored by the server
    // with the nonce, so the URL is never taken from the request.
    let editor_url = match (provisioned.install_return_issue, context.agent_id) {
        (Some(issue), _) => format!("{ui_base}/settings/health?issue={issue}"),
        (None, Some(agent_id)) => format!(
            "{ui_base}/agents/{agent_id}/channels/{}",
            endpoint.public_id
        ),
        (None, None) => format!("{ui_base}/agents"),
    };
    let editor_url = match editor_url.contains('?') {
        true => format!("{editor_url}&"),
        false => format!("{editor_url}?"),
    };
    let result = finish_install_inner(
        &state,
        &endpoint,
        config,
        provisioned,
        query,
        context.org_id,
        context.agent_internal_id,
    )
    .await;
    // Only a draft goes live: a channel someone disabled stays disabled.
    if result.is_ok()
        && publish
        && let Err(error) = state
            .slack
            .db
            .publish_draft_channel_by_id(endpoint.internal_id)
            .await
    {
        tracing::warn!(%channel_id, error = %error.with_causes(), "Could not publish the installed Slack channel");
    }
    drop(_install_lock);
    let outcome = match result {
        Ok(()) => {
            if let Err(error) = crate::domains::health_issues::service::SlackHealthService::new(
                state.slack.db.clone(),
                state.slack.encryption.clone(),
            )
            .with_api_base(state.slack_api_base.clone())
            .check(&channel_id)
            .await
            {
                tracing::warn!(error = %error.with_causes(),"Could not verify refreshed Slack permissions");
            }
            "ok"
        }
        Err(reason) => {
            // The operator sees a generic marker; the detail stays in the log.
            // This page is reached by a redirect an attacker can also trigger.
            tracing::warn!(%channel_id, reason, "Slack install callback rejected");
            "failed"
        }
    };
    Redirect::to(&format!("{editor_url}slack_install={outcome}")).into_response()
}

async fn finish_install_inner(
    state: &SlackInstallState,
    endpoint: &crate::api::channel_ingress::IngressChannel,
    mut config: SlackChannelConfig,
    provisioned: ProvisionedSlackApp,
    query: CallbackQuery,
    org_id: i64,
    agent_id: uuid::Uuid,
) -> Result<(), &'static str> {
    if query.error.is_some() {
        // Slack reports a declined consent this way; it is not an error of ours.
        return Err("slack reported an error");
    }
    let code = query.code.filter(|c| !c.is_empty()).ok_or("missing code")?;
    let client_id = provisioned.client_id.clone();
    if provisioned.client_secret.is_empty() {
        return Err("no client secret");
    }
    let redirect_uri = super::events::slack_oauth_redirect_url(
        &state.slack.api_base_url,
        &endpoint.public_id.to_string(),
    );
    let exchanged = exchange_code(
        &state.slack_api_base,
        &client_id,
        &provisioned.client_secret,
        &code,
        &redirect_uri,
    )
    .await?;

    // The nonce was taken above, so storing `provisioned` back spends it in the
    // same write that records the result and a replay finds nothing to match.
    if provisioned
        .team_id
        .as_deref()
        .is_some_and(|team| team != exchanged.team_id)
        || config
            .team_id
            .as_deref()
            .is_some_and(|team| team != exchanged.team_id)
    {
        return Err("oauth workspace mismatch");
    }
    if exchanged.app_id.as_deref() != Some(provisioned.app_id.as_str()) {
        return Err("oauth app mismatch");
    }
    config.provisioned_app = Some(provisioned);
    config.bot_token = exchanged.bot_token;
    config.team_id = Some(exchanged.team_id);

    persist(state, endpoint.internal_id, &config)
        .await
        .map_err(|_| "failed to store install result")?;

    // The create-time push can land before Slack has a bot user to copy the
    // icon onto. Set it again now that the install is stored.
    let app_id = config
        .provisioned_app
        .as_ref()
        .map(|app| app.app_id.clone())
        .unwrap_or_default();
    let team_id = config
        .provisioned_app
        .as_ref()
        .and_then(|app| app.team_id.clone());
    if !app_id.is_empty() {
        let (db, provisioner, api_base) = (
            state.slack.db.clone(),
            state.provisioner.clone(),
            state.slack.api_base_url.clone(),
        );
        tokio::spawn(async move {
            crate::domains::agents::avatar_slack::push_agent_avatar_to_slack_app(
                &db,
                provisioner.as_ref(),
                org_id,
                agent_id,
                team_id.as_deref(),
                &app_id,
                &api_base,
            )
            .await;
        });
    }
    Ok(())
}

/// Check the presented nonce against the stored one and spend it.
///
/// Pure and separately tested because it is the whole of this route's
/// protection: it has no auth, so every way in is through here. Takes `now`
/// rather than reading the clock so expiry is testable without sleeping.
///
/// On success the nonce and its timestamp are cleared from `provisioned`, so
/// the caller storing it back is what makes a replay find nothing to match.
fn spend_install_state(
    provisioned: &mut ProvisionedSlackApp,
    presented: &str,
    now: chrono::DateTime<chrono::Utc>,
) -> Result<(), &'static str> {
    let expected = provisioned
        .install_state
        .take()
        .ok_or("no install in flight")?;
    let issued = provisioned.install_state_issued_at.take();
    if !constant_time_eq(&expected, presented) {
        return Err("state mismatch");
    }
    let issued = issued.ok_or("no issue time")?;
    if now - issued > chrono::Duration::minutes(INSTALL_STATE_TTL_MINUTES) {
        return Err("install state expired");
    }
    Ok(())
}

struct ExchangedInstall {
    bot_token: String,
    team_id: String,
    app_id: Option<String>,
}

async fn exchange_code(
    api_base: &str,
    client_id: &str,
    client_secret: &str,
    code: &str,
    redirect_uri: &str,
) -> Result<ExchangedInstall, &'static str> {
    let response = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| "oauth client unavailable")?
        .post(format!(
            "{}/oauth.v2.access",
            api_base.trim_end_matches('/')
        ))
        .form(&[
            ("client_id", client_id),
            ("client_secret", client_secret),
            ("code", code),
            ("redirect_uri", redirect_uri),
        ])
        .send()
        .await
        .map_err(|_| "oauth exchange unreachable")?;

    let body: serde_json::Value = response
        .json()
        .await
        .map_err(|_| "oauth exchange returned no json")?;

    if body.get("ok").and_then(serde_json::Value::as_bool) != Some(true) {
        return Err("oauth exchange refused");
    }
    let bot_token = body
        .get("access_token")
        .and_then(serde_json::Value::as_str)
        .filter(|token| !token.is_empty())
        .ok_or("oauth exchange returned no access token")?
        .to_string();
    let team_id = body
        .get("team")
        .and_then(|team| team.get("id"))
        .and_then(serde_json::Value::as_str)
        .filter(|id| !id.is_empty())
        .ok_or("oauth exchange returned no team id")?
        .to_string();
    let app_id = body
        .get("app_id")
        .and_then(serde_json::Value::as_str)
        .map(str::to_string);
    Ok(ExchangedInstall {
        bot_token,
        team_id,
        app_id,
    })
}

/// The endpoint's Slack config, or an empty one when it will not parse.
///
/// Matching the manifest route's read: a config we cannot parse is not a 500,
/// because the install is how an operator recovers from exactly that. Built
/// from `{}` rather than `Default` so every field's serde default applies,
/// which is the same shape a never-configured endpoint has.
fn parse_config(raw: &serde_json::Value) -> SlackChannelConfig {
    serde_json::from_value(raw.clone()).unwrap_or_else(|_| {
        serde_json::from_value(serde_json::json!({}))
            .expect("an empty object is a valid SlackChannelConfig")
    })
}

async fn persist(
    state: &SlackInstallState,
    channel_internal_id: uuid::Uuid,
    config: &SlackChannelConfig,
) -> Result<(), (StatusCode, Json<ErrorResponse>)> {
    let json = serde_json::to_value(config).map_err(|error| {
        tracing::error!(error = %error.with_causes(), "Failed to serialise Slack channel config");
        ErrorResponse::new("Internal server error").into_response(StatusCode::INTERNAL_SERVER_ERROR)
    })?;
    crate::domains::agent_channels::queries::update_channel_config_unscoped(
        &state.slack.db,
        state.slack.encryption.as_ref(),
        channel_internal_id,
        &json,
    )
    .await
    .map_err(|error| {
        tracing::error!(error = %error.with_causes(), "Failed to store Slack channel config");
        ErrorResponse::new("Internal server error").into_response(StatusCode::INTERNAL_SERVER_ERROR)
    })
}

pub(super) fn provisioning_error_response(
    error: SlackProvisioningError,
) -> (StatusCode, Json<ErrorResponse>) {
    match error {
        // Not a failure: it is the self-hosted steady state. 501 rather than
        // 500 so the UI can tell "this deployment does not do one-click" from
        // "one-click broke" and fall back to the manual fields.
        SlackProvisioningError::Unavailable => ErrorResponse::new(
            "One-click Slack install is not configured on this deployment; configure the endpoint manually",
        )
        .into_response(StatusCode::NOT_IMPLEMENTED),
        SlackProvisioningError::OrgNotConnected => ErrorResponse::new(
            "Connect Slack for this organization before using one-click install",
        )
        .into_response(StatusCode::CONFLICT),
        SlackProvisioningError::ReconnectRequired => ErrorResponse::new(
            "Reconnect Slack for this organization before using one-click install",
        )
        .into_response(StatusCode::CONFLICT),
        SlackProvisioningError::WorkspaceRequired => {
            ErrorResponse::new("Choose which connected Slack workspace this agent belongs in")
                .into_response(StatusCode::BAD_REQUEST)
        }
        SlackProvisioningError::WorkspaceNotConnected => {
            ErrorResponse::new("That Slack workspace is not connected to this organization")
                .into_response(StatusCode::NOT_FOUND)
        }
        SlackProvisioningError::Rejected(code) => {
            tracing::warn!(slack_error = %code, "Slack app provisioning rejected");
            ErrorResponse::new(format!("Slack rejected the app creation: {code}"))
                .with_code(&everruns_contracts::error_codes::SLACK_REJECTED)
                .into_response(StatusCode::UNPROCESSABLE_ENTITY)
        }
        // Slack's own words about which fields it refused. They name manifest
        // fields we generated (no tokens), and without them the person sees
        // only "invalid_manifest" and nobody can tell what to change.
        SlackProvisioningError::RejectedWithProblems { code, problems } => {
            tracing::warn!(slack_error = %code, ?problems, "Slack app provisioning rejected");
            ErrorResponse::new(format!(
                "Slack rejected the app creation: {code} ({})",
                problems.join("; ")
            ))
            .with_code(&everruns_contracts::error_codes::SLACK_REJECTED)
            .into_response(StatusCode::UNPROCESSABLE_ENTITY)
        }
        // Not 502: the edge proxy replaces a 502 body with its own error page,
        // so the person never saw which part of the setup Slack refused.
        SlackProvisioningError::Unreachable(detail) => {
            tracing::warn!(detail, "Slack app creation unreachable");
            ErrorResponse::new("Could not reach Slack to create the app")
                .into_response(StatusCode::FAILED_DEPENDENCY)
        }
    }
}

/// 256 bits of randomness, hex-encoded. Long enough that guessing is not a
/// consideration and the value is URL-safe without escaping.
fn mint_install_state() -> String {
    use rand::RngExt;
    let mut rng = rand::rng();
    let bytes: Vec<u8> = (0..32).map(|_| rng.random()).collect();
    hex::encode(bytes)
}

/// Comparison that does not leak how much of the nonce matched.
///
/// Hand-written rather than pulling in `subtle` as a direct dependency for
/// four lines. The early length check leaks only the length, which for a
/// fixed-width hex nonce is not a secret.
fn constant_time_eq(expected: &str, presented: &str) -> bool {
    let (expected, presented) = (expected.as_bytes(), presented.as_bytes());
    if expected.len() != presented.len() {
        return false;
    }
    expected
        .iter()
        .zip(presented)
        .fold(0u8, |acc, (left, right)| acc | (left ^ right))
        == 0
}

#[cfg(test)]
mod tests;
