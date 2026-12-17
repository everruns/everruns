//! HTTP surface for answering tool-approval requests; the logic every
//! surface shares is in `domains::tool_results::tool_approvals`.

use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
    routing::post,
};
use chrono::Utc;
use everruns_contracts::typed_id::SessionId;
use everruns_core::Caller;

use super::common::{ApiOptionExt, ApiResult, ApiResultExt, ErrorResponse};
use super::tool_results::AppState;
pub use crate::domains::tool_results::tool_approvals::*;

/// Routes for answering tool-approval requests. Merged into the tool-results
/// router because it is the same pause-and-resume surface.
pub fn routes() -> axum::Router<AppState> {
    axum::Router::new().route(
        "/v1/platform/sessions/{session_id}/tool-approvals",
        post(submit_tool_approvals),
    )
}

/// POST /v1/platform/sessions/{session_id}/tool-approvals
///
/// Records a person's decisions about tool calls an agent's `tool_approval`
/// gate held back, and resumes the paused turn.
#[utoipa::path(
    post,
    path = "/v1/platform/sessions/{session_id}/tool-approvals",
    params(
        ("session_id" = String, Path, description = "Session ID (prefixed, e.g., session_...)")
    ),
    request_body = SubmitToolApprovalsRequest,
    responses(
        (status = 200, description = "Decisions recorded and turn made runnable", body = SubmitToolApprovalsResponse),
        (status = 400, description = "Invalid session ID or decisions"),
        (status = 403, description = "Caller may not manage this session"),
        (status = 404, description = "Session or pending approval request not found"),
        (status = 409, description = "Session is not waiting, the request expired, or it was already answered"),
        (status = 500, description = "Internal server error")
    ),
    tag = "sessions"
)]
pub async fn submit_tool_approvals(
    org: crate::auth::ResolvedOrg,
    State(state): State<AppState>,
    Path(session_id): Path<String>,
    Json(req): Json<SubmitToolApprovalsRequest>,
) -> ApiResult<SubmitToolApprovalsResponse> {
    let session_id: SessionId = session_id.parse().map_err(|e| {
        ErrorResponse::new(format!("Invalid session ID: {}", e))
            .into_response(StatusCode::BAD_REQUEST)
    })?;

    // Approving lets a held-back action run, so it takes the same authority as
    // any other session write; attribution comes from the principal, never the
    // payload.
    let caller = Caller::from(&org);
    crate::domains::sessions::SESSION_MANAGE
        .evaluate_with(state.auth.permission_resolver.as_ref(), &caller)
        .map_err(|error| {
            ErrorResponse::new(error.to_string()).into_response(StatusCode::FORBIDDEN)
        })?;
    let session = state
        .session_service
        .get(&caller, session_id.uuid(), None)
        .await
        .log_internal_error_json("get session")?
        .ok_or_not_found_json("Session")?;
    if !crate::domains::sessions::platform_chat_owner_matches_session(&state.db, &caller, &session)
        .await
        .log_internal_error_json("authorize session owner")?
    {
        // THREAT[TM-AGENT-017]: approvals resume Platform Chat like any other
        // answer and must bind to its persisted owner too.
        return Err(ErrorResponse::not_found("Session"));
    }
    // A run's first session answers the other agents' approvals too.
    let named: Vec<&str> = req
        .decisions
        .iter()
        .map(|answer| answer.tool_call_id.as_str())
        .collect();
    let session_id =
        super::run_requests::route_answer(&state.db, org.org_id, &session, &named).await?;

    let pending = pending_tool_approvals(&state.db, session_id)
        .await
        .log_internal_error_json("read session events")?;
    let outcomes = validate_decisions(&pending, &req.decisions, Utc::now())
        .map_err(approval_error_response)?;
    let credential_ctx = crate::domains::common::Ctx::minimal(
        caller.clone(),
        state.db.clone(),
        None,
        state.auth.permission_resolver.clone(),
    );
    let resolved = resolve_tool_approvals(
        &ApprovalServices {
            db: &state.db,
            event_service: &state.event_service,
            runner: &state.runner,
            credential_authorizer: Some(&credential_ctx),
        },
        org.org_id,
        session_id,
        &pending,
        &outcomes,
        ApprovalOutcome::NotApproved,
        "tool_approvals",
    )
    .await
    .map_err(approval_error_response)?;

    Ok(Json(SubmitToolApprovalsResponse {
        resolved,
        status: "active".to_string(),
    }))
}

/// The HTTP answer for a resolution that did not happen. Shared by every
/// surface that serves `POST …/tool-approvals`.
pub(crate) fn approval_error_response(
    error: ApprovalResolveError,
) -> (StatusCode, Json<ErrorResponse>) {
    match error {
        ApprovalResolveError::NotWaiting(detail) => ErrorResponse::new(format!(
            "Session is not waiting for tool results (current status: {detail})"
        ))
        .into_response(StatusCode::CONFLICT),
        ApprovalResolveError::NotFound(detail) => {
            ErrorResponse::new(detail).into_response(StatusCode::NOT_FOUND)
        }
        ApprovalResolveError::AlreadyResolved => {
            ErrorResponse::new("These approval requests were already answered".to_string())
                .into_response(StatusCode::CONFLICT)
        }
        ApprovalResolveError::Expired => {
            ErrorResponse::new("The approval request expired and counts as rejected".to_string())
                .into_response(StatusCode::CONFLICT)
        }
        ApprovalResolveError::Invalid(detail) => {
            ErrorResponse::new(detail).into_response(StatusCode::BAD_REQUEST)
        }
        ApprovalResolveError::Internal(detail) => {
            tracing::error!(error = %detail, "Failed to resolve tool approvals");
            ErrorResponse::new("Internal server error".to_string())
                .into_response(StatusCode::INTERNAL_SERVER_ERROR)
        }
    }
}
