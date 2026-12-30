//! `/v1/sessions/{id}/permission-requests` and `/grants`: what the agent asks
//! a person for, one answer at a time, and what this chat was allowed.
//!
//! Decision: the grant routes exist on a standalone install only. With a
//! control plane it keeps every grant, with who gave it and for whom.

use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::{delete, get, post};
use axum::{Extension, Json, Router};
use everruns_contracts::permissions::PermissionScope;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::gateway::storage::standalone;
use crate::gateway::{Gateway, parse};

type ApiError = (StatusCode, String);

pub fn routes() -> Router<Arc<Gateway>> {
    Router::new()
        .route("/v1/sessions/{session}/permission-requests", get(requests))
        .route(
            "/v1/sessions/{session}/permission-requests/{request}/answer",
            post(answer),
        )
        .route("/v1/sessions/{session}/grants", get(grants))
        .route("/v1/sessions/{session}/grants/{grant}", delete(revoke))
}

/// What the paused turn asks for.
async fn requests(
    State(gateway): State<Arc<Gateway>>,
    Path(session): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let session = parse(&session)?;
    Ok(Json(
        gateway
            .session_command(session, "permission-requests", &json!({}))
            .await?,
    ))
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Decision {
    Allow,
    Deny,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AnswerBody {
    decision: Decision,
    /// One of the request's options; the single action when absent.
    #[serde(default)]
    permission: Option<String>,
    /// The shortest offered when absent.
    #[serde(default)]
    scope: Option<PermissionScope>,
    /// What to tell the agent with a no.
    #[serde(default)]
    note: Option<String>,
    #[serde(default)]
    command_id: Option<uuid::Uuid>,
}

/// Answer one request; the others stay open.
async fn answer(
    State(gateway): State<Arc<Gateway>>,
    Path((session, request)): Path<(String, String)>,
    claims: Option<Extension<crate::org_token::OrgTokenClaims>>,
    Json(body): Json<AnswerBody>,
) -> Result<Json<Value>, ApiError> {
    let session = parse(&session)?;
    let decision = match body.decision {
        Decision::Allow => "allow",
        Decision::Deny => "reject",
    };
    let command = json!({
        "command": body.command_id.unwrap_or_else(uuid::Uuid::new_v4),
        "decisions": [{
            "tool_call_id": request, "decision": decision,
            "permission": body.permission, "scope": body.scope, "note": body.note,
        }],
        "partial": true,
        "authorizer": super::v1::answering(claims.as_deref()),
    });
    Ok(Json(
        gateway
            .session_command(session, "approvals", &command)
            .await?,
    ))
}

/// What people allowed for this chat.
async fn grants(
    State(gateway): State<Arc<Gateway>>,
    caller: Option<Extension<crate::install::Caller>>,
    Path(session): Path<String>,
) -> Result<Json<Value>, ApiError> {
    standalone(&gateway, caller.as_ref())?;
    let session = parse(&session)?;
    Ok(Json(
        gateway
            .session_command(session, "grants", &json!({}))
            .await?,
    ))
}

/// Take a grant back. It counts from the next call.
async fn revoke(
    State(gateway): State<Arc<Gateway>>,
    caller: Option<Extension<crate::install::Caller>>,
    Path((session, grant)): Path<(String, String)>,
) -> Result<StatusCode, ApiError> {
    standalone(&gateway, caller.as_ref())?;
    let session = parse(&session)?;
    let body = json!({ "command": uuid::Uuid::new_v4(), "grant": grant });
    let revoked = gateway
        .session_command(session, "revoke-grant", &body)
        .await?;
    if revoked == true {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err((StatusCode::NOT_FOUND, "Grant not found".into()))
    }
}
