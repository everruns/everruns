// Org-scoped runtime account management and self-service.
// Routes use ResolvedOrg: org derived from auth context (API key or cookie).

use crate::api::state::ApiState;
use crate::auth::runtime::RuntimeAccount;
use crate::auth::{AuthState, ResolvedOrg};
use crate::domains::actors::record::Actor;
use crate::domains::actors::types::{CreateActorRequest, ListActorsQuery, UpdateActorRequest};
use crate::domains::actors::{ACTOR_DANGEROUS, ACTOR_MANAGE, ACTOR_VIEW};
use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::StatusCode,
    routing::{get, post},
};
use everruns_contracts::error_causes::LogFault as _;
use everruns_core::{Caller, ResourceConfigResponse, evaluate_policies_with};

use super::command_http::CommandRouterExt;
use super::common::{ErrorResponse, PaginatedResponse};
use super::dispatch::Dispatchable;
use crate::domains::common::Command;

pub fn routes(state: ApiState) -> Router {
    Router::new()
        .command::<crate::domains::actors::self_profile::GetOwnActorProfile>()
        .command::<crate::domains::actors::self_profile::UpdateOwnActorProfile>()
        .route("/v1/platform/actors/config", get(actor_config))
        .route("/v1/actors/me", get(get_me).patch(update_me))
        .route(
            "/v1/platform/actors/{identity_id}/sessions",
            get(list_sessions),
        )
        .route(
            "/v1/platform/actors/{identity_id}/bindings",
            get(list_bindings),
        )
        .route(
            "/v1/platform/actors/{identity_id}/bindings/{binding_id}",
            axum::routing::delete(revoke_binding),
        )
        .route(
            "/v1/platform/actors/{identity_id}/bindings/{binding_id}/unlink",
            axum::routing::post(unlink_binding),
        )
        .route(
            "/v1/platform/actors/{identity_id}/preferences",
            get(list_preferences),
        )
        .route(
            "/v1/platform/actors/{identity_id}/preferences/{key}",
            get(get_preference)
                .put(set_preference)
                .delete(delete_preference),
        )
        .route("/v1/platform/actors", post(create_actor).get(list_actors))
        .route(
            "/v1/platform/actors/{identity_id}",
            get(get_actor).patch(update_actor).delete(delete_actor),
        )
        .route(
            "/v1/platform/actors/{identity_id}/delete",
            post(destroy_actor),
        )
        .merge(super::user_mcp_servers::routes())
        .merge(runtime_routes(state.auth.clone()))
        .with_state(state)
}

/// Runtime profile operations retain their published URLs. They cannot be used
/// to administer another account; that authority belongs to the Platform API.
fn runtime_routes(auth: AuthState) -> Router<ApiState> {
    Router::new()
        .route(
            "/v1/actors/{identity_id}",
            get(get_actor).patch(update_me_by_id),
        )
        .route("/v1/actors/{identity_id}/bindings", get(list_bindings))
        .route(
            "/v1/actors/{identity_id}/bindings/{binding_id}",
            axum::routing::delete(revoke_binding),
        )
        .route(
            "/v1/actors/{identity_id}/preferences",
            get(list_preferences),
        )
        .route(
            "/v1/actors/{identity_id}/preferences/{key}",
            get(get_preference)
                .put(set_preference)
                .delete(delete_preference),
        )
        .merge(super::user_mcp_servers::runtime_routes())
        .route_layer(axum::middleware::from_fn_with_state(auth, require_self))
}

async fn update_me_by_id(
    account: RuntimeAccount,
    state: State<ApiState>,
    Json(req): Json<UpdateActorRequest>,
) -> Result<Json<Actor>, (StatusCode, Json<ErrorResponse>)> {
    update_me(account, state, Json(req)).await
}

pub(crate) async fn require_self(
    State(auth): State<AuthState>,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    use axum::extract::FromRequestParts;
    use axum::response::IntoResponse;
    let (mut parts, body) = request.into_parts();
    let account = match RuntimeAccount::from_request_parts(&mut parts, &auth).await {
        Ok(account) => account,
        Err(error) => return error.into_response(),
    };
    let target = parts
        .uri
        .path()
        .split("/actors/")
        .nth(1)
        .and_then(|s| s.split('/').next());
    if !target.is_some_and(|id| account.permits_self(id)) {
        return StatusCode::FORBIDDEN.into_response();
    }
    next.run(axum::extract::Request::from_parts(parts, body))
        .await
}

pub async fn actor_config(
    State(auth): State<AuthState>,
    org: ResolvedOrg,
) -> Json<ResourceConfigResponse> {
    let caller = Caller::from(&org);
    let policies = evaluate_policies_with(
        auth.permission_resolver.as_ref(),
        &caller,
        &[&ACTOR_VIEW, &ACTOR_MANAGE, &ACTOR_DANGEROUS],
    );
    Json(ResourceConfigResponse { policies })
}

#[utoipa::path(summary = "Create actor.", post, path = "/v1/platform/actors",  request_body = CreateActorRequest, responses((status = 201, description = "Success", body = Actor), (status = 401, description = "Authentication required"), (status = 403, description = "Permission denied")), tag = "actors")]
pub async fn create_actor(
    org: ResolvedOrg,
    State(state): State<ApiState>,
    Json(req): Json<CreateActorRequest>,
) -> Result<(StatusCode, Json<Actor>), (StatusCode, Json<ErrorResponse>)> {
    state
        .dispatcher(&org)
        .run_created(crate::domains::actors::CreateActor(req))
        .await
}

#[utoipa::path(summary = "List actors.", get, path = "/v1/platform/actors", params(ListActorsQuery), responses((status = 200, description = "Success", body = PaginatedResponse<Actor>), (status = 401, description = "Authentication required"), (status = 403, description = "Permission denied")), tag = "actors")]
pub async fn list_actors(
    org: ResolvedOrg,
    State(state): State<ApiState>,
    Query(query): Query<ListActorsQuery>,
) -> Result<Json<PaginatedResponse<Actor>>, (StatusCode, Json<ErrorResponse>)> {
    let result = crate::domains::actors::ListActors {
        usage: query.usage,
        search: query.search,
        include_archived: query.include_archived.unwrap_or(false),
        offset: query.offset,
        limit: query.limit,
    }
    .run(&state.ctx(&org))
    .await?;
    Ok(Json(PaginatedResponse::new(
        result.data,
        result.total,
        result.offset,
        result.limit,
    )))
}

#[utoipa::path(summary = "Get actor.", get, path = "/v1/platform/actors/{identity_id}", params(("identity_id" = String, Path)),  responses((status = 200, description = "Success", body = Actor), (status = 401, description = "Authentication required"), (status = 403, description = "Permission denied")), tag = "actors")]
pub async fn get_actor(
    account: RuntimeAccount,
    State(state): State<ApiState>,
    Path(identity_id): Path<String>,
) -> Result<Json<Actor>, (StatusCode, Json<ErrorResponse>)> {
    if account.permits_self(&identity_id) {
        return get_me(account, State(state)).await;
    }
    let org = account.management.as_ref().ok_or_else(|| {
        ErrorResponse::new("Self-service only").into_response(StatusCode::FORBIDDEN)
    })?;
    state
        .dispatcher(org)
        .run(crate::domains::actors::GetActor { id: identity_id })
        .await
}

#[utoipa::path(summary = "Update actor.", patch, path = "/v1/platform/actors/{identity_id}", params(("identity_id" = String, Path)), request_body = UpdateActorRequest, responses((status = 200, description = "Success", body = Actor), (status = 401, description = "Authentication required"), (status = 403, description = "Permission denied")), tag = "actors")]
pub async fn update_actor(
    account: RuntimeAccount,
    State(state): State<ApiState>,
    Path(identity_id): Path<String>,
    Json(req): Json<UpdateActorRequest>,
) -> Result<Json<Actor>, (StatusCode, Json<ErrorResponse>)> {
    // Management lifecycle changes always use management policy, including one's own account.
    if account.management.is_none() {
        if !account.permits_self(&identity_id) {
            return Err(
                ErrorResponse::new("Self-service only").into_response(StatusCode::FORBIDDEN)
            );
        }
        return update_me(account, State(state), Json(req)).await;
    }
    let org = account.management.as_ref().unwrap();
    state
        .dispatcher(org)
        .run(crate::domains::actors::UpdateActorCmd {
            id: identity_id,
            req,
        })
        .await
}

#[utoipa::path(summary = "Delete actor.", delete, path = "/v1/platform/actors/{identity_id}", params(("identity_id" = String, Path)),  responses((status = 204, description = "Success"), (status = 401, description = "Authentication required"), (status = 403, description = "Permission denied")), tag = "actors")]
pub async fn delete_actor(
    org: ResolvedOrg,
    State(state): State<ApiState>,
    Path(identity_id): Path<String>,
) -> Result<StatusCode, (StatusCode, Json<ErrorResponse>)> {
    state
        .dispatcher(&org)
        .run_no_content(crate::domains::actors::DeleteActor { id: identity_id })
        .await
}

#[utoipa::path(summary = "Destroy actor.", post, path = "/v1/platform/actors/{identity_id}/delete", params(("identity_id" = String, Path)),  responses((status = 204, description = "Success"), (status = 401, description = "Authentication required"), (status = 403, description = "Permission denied")), tag = "actors")]
pub async fn destroy_actor(
    org: ResolvedOrg,
    State(state): State<ApiState>,
    Path(identity_id): Path<String>,
) -> Result<StatusCode, (StatusCode, Json<ErrorResponse>)> {
    state
        .dispatcher(&org)
        .run_no_content(crate::domains::actors::DestroyActor { id: identity_id })
        .await
}

pub(crate) async fn authorized_profile(
    state: &ApiState,
    org: &RuntimeAccount,
    raw: &str,
) -> Result<everruns_contracts::typed_id::ActorId, (StatusCode, Json<ErrorResponse>)> {
    if org.permits_self(raw) {
        return Ok(org.id);
    }
    let Some(management) = org.management.as_ref() else {
        return Err(ErrorResponse::new("Self-service only").into_response(StatusCode::FORBIDDEN));
    };
    let id = raw.parse().map_err(|_| {
        ErrorResponse::new("Invalid actor ID").into_response(StatusCode::BAD_REQUEST)
    })?;
    ACTOR_MANAGE
        .evaluate_with(
            state.auth.permission_resolver.as_ref(),
            &Caller::from(management),
        )
        .map_err(|_| {
            ErrorResponse::new("Permission denied").into_response(StatusCode::FORBIDDEN)
        })?;
    state
        .db
        .get_actor(org.org_id, id)
        .await
        .log_fault("get actor")
        .map_err(|_| {
            ErrorResponse::new("Runtime account unavailable")
                .into_response(StatusCode::INTERNAL_SERVER_ERROR)
        })?
        .ok_or_else(|| {
            ErrorResponse::new("Actor not found").into_response(StatusCode::NOT_FOUND)
        })?;
    Ok(id)
}
#[utoipa::path(summary = "Read the authenticated consumer runtime account.", get, path = "/v1/actors/me",   responses((status = 200, description = "Success", body = Actor), (status = 401, description = "Authentication required"), (status = 403, description = "Permission denied")), tag = "actors")]
async fn get_me(
    org: RuntimeAccount,
    State(state): State<ApiState>,
) -> Result<Json<Actor>, (StatusCode, Json<ErrorResponse>)> {
    let id = org.id;
    crate::domains::actors::queries::get_by_id(&state.db, org.org_id, id)
        .await
        .log_fault("get actor")
        .map_err(|_| {
            ErrorResponse::new("Runtime account unavailable")
                .into_response(StatusCode::INTERNAL_SERVER_ERROR)
        })?
        .map(Json)
        .ok_or_else(|| ErrorResponse::new("Actor not found").into_response(StatusCode::NOT_FOUND))
}
#[utoipa::path(summary = "Update the runtime user's profile", description = "Update the runtime profile without changing management identity or lifecycle.", patch, path = "/v1/actors/me",  request_body = UpdateActorRequest, responses((status = 200, description = "Success", body = Actor), (status = 401, description = "Authentication required"), (status = 403, description = "Permission denied")), tag = "actors")]
async fn update_me(
    org: RuntimeAccount,
    State(state): State<ApiState>,
    Json(mut req): Json<UpdateActorRequest>,
) -> Result<Json<Actor>, (StatusCode, Json<ErrorResponse>)> {
    let id = org.id;
    if let Some(management) = &org.management {
        return state
            .dispatcher(management)
            .run(
                crate::domains::actors::self_profile::UpdateOwnActorProfile {
                    id: id.to_string(),
                    req,
                },
            )
            .await;
    }
    // Runtime credentials have already proved this account in the extractor.
    // Share the mutation lock without manufacturing management rights.
    let caller = everruns_core::Caller {
        org_id: org.org_id,
        org_public_id: everruns_core::organization::org_public_id_from_internal(org.org_id),
        user_id: None,
        role: everruns_core::OrgRole::Member,
        is_platform_user: false,
        is_internal: false,
        read_only: false,
    };
    let ctx = crate::domains::common::Ctx::minimal(
        caller,
        state.db.clone(),
        None,
        std::sync::Arc::new(everruns_core::DefaultPermissionResolver),
    );
    let _lease = crate::domains::change_history::mutation_guard::acquire(
        &ctx,
        &crate::domains::change_history::mutation_guard::Key::new(
            &ctx,
            crate::domains::change_history::EntityKind::Actor,
            &id.to_string(),
        ),
    )
    .await?;
    if req.status.is_some() {
        return Err(ErrorResponse::new("Self-service cannot change lifecycle")
            .into_response(StatusCode::FORBIDDEN));
    }
    if req
        .name
        .as_ref()
        .is_some_and(|name| name.trim().is_empty() || name.len() > 255)
    {
        return Err(ErrorResponse::new("Invalid name").into_response(StatusCode::BAD_REQUEST));
    }
    req.status = None;
    // The self shortcut shares profile validation and storage, with explicit self authority.
    if let crate::storage::UpdateField::Set(ref value) = req.locale {
        crate::domains::actors::queries::validate_locale(value).map_err(|_| {
            ErrorResponse::new("Invalid locale").into_response(StatusCode::BAD_REQUEST)
        })?;
    }
    if let crate::storage::UpdateField::Set(ref value) = req.timezone {
        crate::domains::actors::queries::validate_timezone(value).map_err(|_| {
            ErrorResponse::new("Invalid timezone").into_response(StatusCode::BAD_REQUEST)
        })?;
    }
    state
        .db
        .update_actor(
            org.org_id,
            id,
            crate::storage::UpdateActor {
                name: req.name,
                description: req.description,
                avatar_url: req.avatar_url,
                locale: req.locale,
                timezone: req.timezone,
                status: None,
            },
        )
        .await
        .log_fault("update actor")
        .map_err(|_| {
            ErrorResponse::new("Runtime account unavailable")
                .into_response(StatusCode::INTERNAL_SERVER_ERROR)
        })?;
    get_me(org, State(state)).await
}
#[utoipa::path(summary = "List verified external identity bindings.", get, path = "/v1/platform/actors/{identity_id}/bindings", params(("identity_id" = String, Path)),  responses((status = 200, description = "Success", body = serde_json::Value), (status = 401, description = "Authentication required"), (status = 403, description = "Permission denied")), tag = "actors")]
async fn list_bindings(
    org: RuntimeAccount,
    State(state): State<ApiState>,
    Path(raw): Path<String>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<ErrorResponse>)> {
    let id = authorized_profile(&state, &org, &raw).await?;
    let bindings = state
        .db
        .list_actor_bindings(org.org_id, id)
        .await
        .log_fault("list actor bindings")
        .map_err(|_| {
            ErrorResponse::new("Bindings unavailable")
                .into_response(StatusCode::INTERNAL_SERVER_ERROR)
        })?;
    Ok(Json(serde_json::json!({"data":bindings})))
}
#[utoipa::path(summary = "List agent-facing preferences.", get, path = "/v1/platform/actors/{identity_id}/preferences", params(("identity_id" = String, Path)),  responses((status = 200, description = "Success", body = serde_json::Value), (status = 401, description = "Authentication required"), (status = 403, description = "Permission denied")), tag = "actors")]
async fn list_preferences(
    org: RuntimeAccount,
    State(state): State<ApiState>,
    Path(raw): Path<String>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<ErrorResponse>)> {
    let id = authorized_profile(&state, &org, &raw).await?;
    let rows = state
        .db
        .list_actor_preferences(id, 100)
        .await
        .log_fault("list actor preferences")
        .map_err(|_| {
            ErrorResponse::new("Preferences unavailable")
                .into_response(StatusCode::INTERNAL_SERVER_ERROR)
        })?;
    Ok(Json(
        serde_json::json!({"data":rows.into_iter().map(preference_response).collect::<Vec<_>>()}),
    ))
}
#[utoipa::path(summary = "Read one agent-facing preference.", get, path = "/v1/platform/actors/{identity_id}/preferences/{key}", params(("identity_id" = String, Path),("key" = String, Path)),  responses((status = 200, description = "Success", body = serde_json::Value), (status = 401, description = "Authentication required"), (status = 403, description = "Permission denied")), tag = "actors")]
async fn get_preference(
    org: RuntimeAccount,
    State(state): State<ApiState>,
    Path((raw, key)): Path<(String, String)>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<ErrorResponse>)> {
    let id = authorized_profile(&state, &org, &raw).await?;
    let row = state
        .db
        .get_actor_preference(id, &key)
        .await
        .log_fault("get actor preference")
        .map_err(|_| {
            ErrorResponse::new("Preferences unavailable")
                .into_response(StatusCode::INTERNAL_SERVER_ERROR)
        })?;
    row.map(|r| Json(preference_response(r))).ok_or_else(|| {
        ErrorResponse::new("Preference not found").into_response(StatusCode::NOT_FOUND)
    })
}
#[utoipa::path(summary = "Set a bounded agent-facing preference.", put, path = "/v1/platform/actors/{identity_id}/preferences/{key}", params(("identity_id" = String, Path),("key" = String, Path)), request_body = crate::api::user_preferences::SetPreferenceRequest, responses((status = 200, description = "Success", body = serde_json::Value), (status = 401, description = "Authentication required"), (status = 403, description = "Permission denied")), tag = "actors")]
async fn set_preference(
    org: RuntimeAccount,
    State(state): State<ApiState>,
    Path((raw, key)): Path<(String, String)>,
    Json(body): Json<crate::api::user_preferences::SetPreferenceRequest>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<ErrorResponse>)> {
    let id = authorized_profile(&state, &org, &raw).await?;
    crate::api::user_preferences::validate_preference(
        &key,
        &serde_json::to_string(&body.value).unwrap_or_default(),
    )
    .map_err(|status| ErrorResponse::new("Invalid preference").into_response(status))?;
    let row = state
        .db
        .set_actor_preference(
            id,
            &key,
            &serde_json::to_string(&body.value).unwrap_or_default(),
            100,
        )
        .await
        .map_err(|_| {
            ErrorResponse::new("Invalid preference or preference limit exceeded")
                .into_response(StatusCode::BAD_REQUEST)
        })?;
    Ok(Json(preference_response(row)))
}
#[utoipa::path(summary = "Delete an agent-facing preference.", delete, path = "/v1/platform/actors/{identity_id}/preferences/{key}", params(("identity_id" = String, Path),("key" = String, Path)),  responses((status = 204, description = "Success"), (status = 401, description = "Authentication required"), (status = 403, description = "Permission denied")), tag = "actors")]
async fn delete_preference(
    org: RuntimeAccount,
    State(state): State<ApiState>,
    Path((raw, key)): Path<(String, String)>,
) -> Result<StatusCode, (StatusCode, Json<ErrorResponse>)> {
    let id = authorized_profile(&state, &org, &raw).await?;
    state
        .db
        .delete_actor_preference(id, &key)
        .await
        .log_fault("delete actor preference")
        .map_err(|_| {
            ErrorResponse::new("Preferences unavailable")
                .into_response(StatusCode::INTERNAL_SERVER_ERROR)
        })?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(summary = "Revoke an external binding and its runtime self authority.", delete, path = "/v1/platform/actors/{identity_id}/bindings/{binding_id}", params(("identity_id" = String, Path),("binding_id" = String, Path)),  responses((status = 204, description = "Success"), (status = 401, description = "Authentication required"), (status = 403, description = "Permission denied")), tag = "actors")]
async fn revoke_binding(
    org: RuntimeAccount,
    State(state): State<ApiState>,
    Path((raw, binding)): Path<(String, uuid::Uuid)>,
) -> Result<StatusCode, (StatusCode, Json<ErrorResponse>)> {
    let id = authorized_profile(&state, &org, &raw).await?;
    if state
        .db
        .revoke_actor_binding(org.org_id, id, binding)
        .await
        .log_fault("revoke actor binding")
        .map_err(|_| {
            ErrorResponse::new("Binding unavailable")
                .into_response(StatusCode::INTERNAL_SERVER_ERROR)
        })?
    {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(
            ErrorResponse::new("Binding not found or cannot be unlinked")
                .into_response(StatusCode::NOT_FOUND),
        )
    }
}
/// Undo a person's self-service link: the account starts over as a separate
/// actor. Admins can unlink (someone left) but never link: only the person
/// can, by proving they own the account (api/user_connections/actor_links.rs).
#[utoipa::path(summary = "Unlink an account a person linked to themselves.", description = "The external account starts over as a separate actor; what the link already joined stays with the person.", post, path = "/v1/platform/actors/{identity_id}/bindings/{binding_id}/unlink", params(("identity_id" = String, Path),("binding_id" = String, Path)),  responses((status = 204, description = "Unlinked"), (status = 401, description = "Authentication required"), (status = 403, description = "Permission denied"), (status = 404, description = "Not a linked account")), tag = "actors")]
pub(crate) async fn unlink_binding(
    org: RuntimeAccount,
    State(state): State<ApiState>,
    Path((raw, binding)): Path<(String, uuid::Uuid)>,
) -> Result<StatusCode, (StatusCode, Json<ErrorResponse>)> {
    let id = authorized_profile(&state, &org, &raw).await?;
    match state
        .db
        .unlink_actor_binding(org.org_id, id, binding)
        .await
        .log_fault("unlink actor binding")
        .map_err(|_| {
            ErrorResponse::new("Binding unavailable")
                .into_response(StatusCode::INTERNAL_SERVER_ERROR)
        })? {
        Some(_) => Ok(StatusCode::NO_CONTENT),
        None => Err(ErrorResponse::new("Not a linked account of this actor")
            .into_response(StatusCode::NOT_FOUND)),
    }
}
fn preference_response(row: crate::storage::ActorPreferenceRow) -> serde_json::Value {
    serde_json::json!({"key":row.key,"value":serde_json::from_str::<serde_json::Value>(&row.value).unwrap_or(serde_json::Value::Null),"created_at":row.created_at,"updated_at":row.updated_at})
}

#[utoipa::path(summary = "List the actor's recent sessions", description = "List recent sessions associated with the authorized actor.", get, path = "/v1/platform/actors/{identity_id}/sessions", params(("identity_id" = String, Path)),  responses((status = 200, description = "Success", body = serde_json::Value), (status = 401, description = "Authentication required"), (status = 403, description = "Permission denied")), tag = "actors")]
async fn list_sessions(
    org: RuntimeAccount,
    State(state): State<ApiState>,
    Path(raw): Path<String>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<ErrorResponse>)> {
    let id = authorized_profile(&state, &org, &raw).await?;
    let sessions = state
        .db
        .list_actor_sessions(org.org_id, id)
        .await
        .log_fault("list actor sessions")
        .map_err(|_| {
            ErrorResponse::new("Sessions unavailable")
                .into_response(StatusCode::INTERNAL_SERVER_ERROR)
        })?;
    Ok(Json(
        serde_json::json!({"data":sessions.into_iter().map(|s|serde_json::json!({"id":s.id,"title":s.title,"status":s.status,"source":s.source,"created_at":s.created_at,"updated_at":s.updated_at})).collect::<Vec<_>>()}),
    ))
}
