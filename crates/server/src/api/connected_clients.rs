// Connected AI clients API: list and revoke the external MCP clients the
// signed-in person approved on `/oauth/authorize`.
//
// Spec: knowledge/integrations/mcp-connected-clients.md. The member routes are user-scoped
// like `/v1/platform/user/preferences`: a grant spans all of the person's organizations.
// MCP access tokens are rejected on `/api/*`, so a connected client cannot list
// or revoke grants itself. The organization routes (admins) list the clients
// members use in the organization and set its policy over them.

use crate::api::state::ApiState;
use crate::auth::audit;
use crate::auth::middleware::{AuthUser, OrgAdmin};
use crate::domains::connected_clients::{
    self, ConnectedClientsResponse, UpdateConnectedClientRequest, UpdateError,
};
use crate::domains::org_ai_clients::{
    self, OrgAiClientsResponse, RuleError, SetOrgAiClientModeRequest, SetOrgAiClientRuleRequest,
};
use crate::domains::org_identity_providers::{
    self, CreateError, CreateOrgIdentityProviderRequest, OrgIdentityProvidersResponse,
};
use axum::{
    Json, Router,
    extract::{ConnectInfo, Extension, Path, State},
    http::{HeaderMap, StatusCode},
    routing::{delete, get, put},
};
use everruns_contracts::error_causes::WithCauses as _;
use std::net::SocketAddr;
use uuid::Uuid;

use super::common::ErrorResponse;

type ApiError = (StatusCode, Json<ErrorResponse>);

pub fn routes(state: ApiState) -> Router {
    Router::new()
        .route(
            "/v1/platform/user/connected-clients",
            get(list_connected_clients),
        )
        .route(
            "/v1/platform/user/connected-clients/{grant_id}",
            delete(revoke_connected_client).patch(update_connected_client),
        )
        .route(
            "/v1/platform/orgs/{org}/ai-clients",
            get(list_org_ai_clients),
        )
        .route(
            "/v1/platform/orgs/{org}/ai-clients/mode",
            put(set_org_ai_client_mode),
        )
        .route(
            "/v1/platform/orgs/{org}/ai-clients/rules",
            put(set_org_ai_client_rule),
        )
        .route(
            "/v1/platform/orgs/{org}/identity-providers",
            get(list_org_identity_providers).post(create_org_identity_provider),
        )
        .route(
            "/v1/platform/orgs/{org}/identity-providers/{id}",
            delete(remove_org_identity_provider),
        )
        .with_state(state)
}

fn internal(context: &str, error: anyhow::Error) -> ApiError {
    tracing::error!(error = %error.with_causes(), "{context}");
    ErrorResponse::new("Connected AI clients unavailable")
        .into_response(StatusCode::INTERNAL_SERVER_ERROR)
}

#[utoipa::path(summary = "List the AI clients you connected to Everruns MCP.", description = "External MCP clients (Claude, ChatGPT, Cursor, ...) you approved to act as you on `/mcp`, most recently used first.", get, path = "/v1/platform/user/connected-clients", responses((status = 200, description = "Success", body = ConnectedClientsResponse), (status = 401, description = "Authentication required")), tag = "users")]
pub async fn list_connected_clients(
    State(state): State<ApiState>,
    user: AuthUser,
) -> Result<Json<ConnectedClientsResponse>, ApiError> {
    let data = connected_clients::list(&state.db, user.id, &user.organizations)
        .await
        .map_err(|e| internal("Failed to list connected AI clients", e))?;
    Ok(Json(ConnectedClientsResponse { data }))
}

#[utoipa::path(summary = "Disconnect an AI client.", description = "Revokes the grant: the client's refresh tokens are deleted and `/mcp` rejects its access tokens within about 30 seconds. Reconnecting needs a new approval.", delete, path = "/v1/platform/user/connected-clients/{grant_id}", params(("grant_id" = Uuid, Path, description = "Connected client (grant) id")), responses((status = 204, description = "Revoked"), (status = 401, description = "Authentication required"), (status = 404, description = "Not found")), tag = "users")]
pub async fn revoke_connected_client(
    State(state): State<ApiState>,
    connect_info: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    user: AuthUser,
    Path(grant_id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    let client_id = connected_clients::revoke(&state.db, user.id, grant_id)
        .await
        .map_err(|e| internal("Failed to revoke connected AI client", e))?
        .ok_or_else(|| {
            ErrorResponse::new("Connected client not found").into_response(StatusCode::NOT_FOUND)
        })?;

    state.auth.backend.on_mcp_grant_revoked(grant_id).await;
    audit::emit(
        state.db.clone(),
        user.organizations
            .first()
            .map(|o| o.org_id)
            .unwrap_or(everruns_core::DEFAULT_ORG_ID),
        Some(user.id),
        "auth.mcp_oauth.revoke",
        audit::client_ip_from_connect_info(connect_info, &headers),
        serde_json::json!({"client_id": client_id, "grant_id": grant_id.to_string()}),
    );
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(summary = "Change an AI client's access.", description = "Sets the access level (read only, or read and run) and the organizations one of your connected AI clients may act in. Applies to tokens already issued within about 30 seconds. Organizations whose admins refuse the client stay refused.", patch, path = "/v1/platform/user/connected-clients/{grant_id}", params(("grant_id" = Uuid, Path, description = "Connected client (grant) id")), request_body = UpdateConnectedClientRequest, responses((status = 204, description = "Updated"), (status = 400, description = "Invalid organizations"), (status = 401, description = "Authentication required"), (status = 404, description = "Not found")), tag = "users")]
pub async fn update_connected_client(
    State(state): State<ApiState>,
    connect_info: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    user: AuthUser,
    Path(grant_id): Path<Uuid>,
    Json(request): Json<UpdateConnectedClientRequest>,
) -> Result<StatusCode, ApiError> {
    let client_id =
        connected_clients::update(&state.db, user.id, &user.organizations, grant_id, &request)
            .await
            .map_err(|error| match error {
                UpdateError::NotFound => ErrorResponse::new("Connected client not found")
                    .into_response(StatusCode::NOT_FOUND),
                UpdateError::InvalidOrganizations(message) => {
                    ErrorResponse::new(message).into_response(StatusCode::BAD_REQUEST)
                }
                UpdateError::Storage(e) => internal("Failed to update connected AI client", e),
            })?;
    state.auth.backend.on_mcp_grant_revoked(grant_id).await;
    audit::emit(
        state.db.clone(),
        user.organizations
            .first()
            .map(|o| o.org_id)
            .unwrap_or(everruns_core::DEFAULT_ORG_ID),
        Some(user.id),
        "auth.mcp_oauth.grant.update",
        audit::client_ip_from_connect_info(connect_info, &headers),
        serde_json::json!({
            "client_id": client_id,
            "grant_id": grant_id.to_string(),
            "access": request.access,
            "organization_ids": request.organization_ids,
        }),
    );
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(summary = "List AI clients acting in the organization.", description = "Admins only. External AI clients (Claude, ChatGPT, Cursor, ...) that members approved to act as them in this organization, who uses each, and the organization's policy over them.", get, path = "/v1/platform/orgs/{org}/ai-clients", params(("org" = String, Path, description = "Organization public id")), responses((status = 200, description = "Success", body = OrgAiClientsResponse), (status = 403, description = "Admins only")), tag = "Organizations")]
pub async fn list_org_ai_clients(
    State(state): State<ApiState>,
    OrgAdmin(org): OrgAdmin,
) -> Result<Json<OrgAiClientsResponse>, ApiError> {
    org_ai_clients::list(&state.db, org.org_id)
        .await
        .map(Json)
        .map_err(|e| internal("Failed to list organization AI clients", e))
}

#[utoipa::path(summary = "Set which AI clients may act in the organization.", description = "Admins only. `any`: every client a member approves; `verified`: only clients identified by a Client ID Metadata Document; `approved`: only clients an admin allowed. Applies to members' existing connections within about 30 seconds.", put, path = "/v1/platform/orgs/{org}/ai-clients/mode", params(("org" = String, Path, description = "Organization public id")), request_body = SetOrgAiClientModeRequest, responses((status = 204, description = "Updated"), (status = 403, description = "Admins only")), tag = "Organizations")]
pub async fn set_org_ai_client_mode(
    State(state): State<ApiState>,
    connect_info: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    user: AuthUser,
    OrgAdmin(org): OrgAdmin,
    Json(request): Json<SetOrgAiClientModeRequest>,
) -> Result<StatusCode, ApiError> {
    org_ai_clients::set_mode(&state.db, org.org_id, request.mode, user.id)
        .await
        .map_err(|e| internal("Failed to set organization AI client policy", e))?;
    state.auth.backend.on_mcp_client_policy_changed().await;
    audit::emit(
        state.db.clone(),
        org.org_id,
        Some(user.id),
        "auth.mcp_oauth.org_policy.mode",
        audit::client_ip_from_connect_info(connect_info, &headers),
        serde_json::json!({"mode": request.mode}),
    );
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(summary = "Allow, block or remove an AI client in the organization.", description = "Admins only. Without `user_id`: allow the client whatever the policy, block it for every member, or (`none`) let the policy decide. With `user_id`: `block` removes that member's use of the client in this organization only, `none` restores it.", put, path = "/v1/platform/orgs/{org}/ai-clients/rules", params(("org" = String, Path, description = "Organization public id")), request_body = SetOrgAiClientRuleRequest, responses((status = 204, description = "Updated"), (status = 400, description = "Invalid rule"), (status = 403, description = "Admins only")), tag = "Organizations")]
pub async fn set_org_ai_client_rule(
    State(state): State<ApiState>,
    connect_info: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    user: AuthUser,
    OrgAdmin(org): OrgAdmin,
    Json(request): Json<SetOrgAiClientRuleRequest>,
) -> Result<StatusCode, ApiError> {
    org_ai_clients::set_rule(&state.db, org.org_id, &request, user.id)
        .await
        .map_err(|error| match error {
            RuleError::Invalid(message) => {
                ErrorResponse::new(message).into_response(StatusCode::BAD_REQUEST)
            }
            RuleError::Storage(e) => internal("Failed to set organization AI client rule", e),
        })?;
    state.auth.backend.on_mcp_client_policy_changed().await;
    audit::emit(
        state.db.clone(),
        org.org_id,
        Some(user.id),
        "auth.mcp_oauth.org_policy.rule",
        audit::client_ip_from_connect_info(connect_info, &headers),
        serde_json::json!({
            "client_id": request.client_id,
            "user_id": request.user_id,
            "rule": request.rule,
        }),
    );
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(summary = "List the organization's trusted identity providers.", description = "Admins only. Identity providers whose Identity Assertion JWT Authorization Grants (ID-JAG) AI clients may exchange for access to this organization (enterprise sign-in).", get, path = "/v1/platform/orgs/{org}/identity-providers", params(("org" = String, Path, description = "Organization public id")), responses((status = 200, description = "Success", body = OrgIdentityProvidersResponse), (status = 403, description = "Admins only")), tag = "Organizations")]
pub async fn list_org_identity_providers(
    State(state): State<ApiState>,
    OrgAdmin(org): OrgAdmin,
) -> Result<Json<OrgIdentityProvidersResponse>, ApiError> {
    org_identity_providers::list(&state.db, org.org_id)
        .await
        .map(Json)
        .map_err(|e| internal("Failed to list identity providers", e))
}

#[utoipa::path(summary = "Trust an identity provider for AI clients.", description = "Admins only. Members signed in to this provider can connect AI clients to this organization with an ID-JAG, without a consent screen. Access is limited to this organization and to `max_access`; the organization's AI client policy still applies. A member is matched by the provider's subject once linked, else by email among current members.", post, path = "/v1/platform/orgs/{org}/identity-providers", params(("org" = String, Path, description = "Organization public id")), request_body = CreateOrgIdentityProviderRequest, responses((status = 201, description = "Added"), (status = 400, description = "Invalid provider"), (status = 403, description = "Admins only"), (status = 409, description = "Issuer and tenant already trusted on this server")), tag = "Organizations")]
pub async fn create_org_identity_provider(
    State(state): State<ApiState>,
    connect_info: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    user: AuthUser,
    OrgAdmin(org): OrgAdmin,
    Json(request): Json<CreateOrgIdentityProviderRequest>,
) -> Result<StatusCode, ApiError> {
    let id = org_identity_providers::create(&state.db, org.org_id, &request, user.id)
        .await
        .map_err(|error| match error {
            CreateError::Invalid(message) => {
                ErrorResponse::new(message).into_response(StatusCode::BAD_REQUEST)
            }
            CreateError::Taken => {
                ErrorResponse::new("This issuer and tenant are already trusted on this server")
                    .into_response(StatusCode::CONFLICT)
            }
            CreateError::Storage(e) => internal("Failed to add identity provider", e),
        })?;
    audit::emit(
        state.db.clone(),
        org.org_id,
        Some(user.id),
        "auth.mcp_oauth.identity_provider.create",
        audit::client_ip_from_connect_info(connect_info, &headers),
        serde_json::json!({"identity_provider_id": id.to_string(), "issuer": request.issuer.trim()}),
    );
    Ok(StatusCode::CREATED)
}

#[utoipa::path(summary = "Stop trusting an identity provider.", description = "Admins only. Revokes every AI client connection the provider gave; `/mcp` rejects their access tokens within about 30 seconds.", delete, path = "/v1/platform/orgs/{org}/identity-providers/{id}", params(("org" = String, Path, description = "Organization public id"), ("id" = Uuid, Path, description = "Identity provider id")), responses((status = 204, description = "Removed"), (status = 403, description = "Admins only"), (status = 404, description = "Not found")), tag = "Organizations")]
pub async fn remove_org_identity_provider(
    State(state): State<ApiState>,
    connect_info: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    user: AuthUser,
    OrgAdmin(org): OrgAdmin,
    Path((_org, id)): Path<(String, Uuid)>,
) -> Result<StatusCode, ApiError> {
    let revoked = org_identity_providers::remove(&state.db, org.org_id, id, user.id)
        .await
        .map_err(|e| internal("Failed to remove identity provider", e))?
        .ok_or_else(|| {
            ErrorResponse::new("Identity provider not found").into_response(StatusCode::NOT_FOUND)
        })?;
    for grant_id in &revoked {
        state.auth.backend.on_mcp_grant_revoked(*grant_id).await;
    }
    audit::emit(
        state.db.clone(),
        org.org_id,
        Some(user.id),
        "auth.mcp_oauth.identity_provider.remove",
        audit::client_ip_from_connect_info(connect_info, &headers),
        serde_json::json!({"identity_provider_id": id.to_string(), "revoked_grants": revoked.len()}),
    );
    Ok(StatusCode::NO_CONTENT)
}
