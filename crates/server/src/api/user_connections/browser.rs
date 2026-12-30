//! The person's side of Personal Browser: `everruns browser` on their
//! machine connects, asks for actions and returns results.
//!
//! Decision: undocumented routes, like the other console connection routes.
//! The CLI is their only client, and they are the person's own: a connection
//! belongs to the caller's default runtime account in the selected org.

use super::{AppState, ConnectionUser};
use crate::api::common::sanitized_internal_error;
use crate::domains::data_plane::personal_browser::{self, Next};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{delete, post},
};
use everruns_contracts::runtime::personal_browser::{BrowserAnswer, BrowserWork};
use everruns_contracts::typed_id::ActorId;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// A full-page answer is a base64 PNG of at most a few megabytes.
const MAX_ANSWER_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Deserialize)]
struct ConnectRequest {
    /// The machine's name.
    name: String,
}

#[derive(Debug, Serialize)]
struct Connected {
    id: Uuid,
}

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/platform/user/browsers", post(connect))
        .route(
            "/v1/platform/user/browsers/{browser_id}",
            delete(disconnect),
        )
        .route("/v1/platform/user/browsers/{browser_id}/next", post(next))
        .route(
            "/v1/platform/user/browsers/{browser_id}/calls/{call_id}",
            post(finish).layer(DefaultBodyLimit::max(MAX_ANSWER_BYTES)),
        )
}

type Failed = (StatusCode, String);

fn failed(error: anyhow::Error) -> Failed {
    sanitized_internal_error("Personal browser", &error)
}

async fn connect(
    State(state): State<AppState>,
    user: ConnectionUser,
    Json(request): Json<ConnectRequest>,
) -> Result<Json<Connected>, Failed> {
    let person = ActorId::from_uuid(user.id);
    personal_browser::connect(&state.db, user.org_id, person, &request.name)
        .await
        .map(|id| Json(Connected { id }))
        .map_err(failed)
}

async fn disconnect(
    State(state): State<AppState>,
    user: ConnectionUser,
    Path(browser): Path<Uuid>,
) -> Result<StatusCode, Failed> {
    personal_browser::disconnect(&state.db, user.org_id, ActorId::from_uuid(user.id), browser)
        .await
        .map(|()| StatusCode::NO_CONTENT)
        .map_err(failed)
}

/// 200 with work, 204 with none yet, 410 when the connection is over.
async fn next(
    State(state): State<AppState>,
    user: ConnectionUser,
    Path(browser): Path<Uuid>,
) -> Result<Response, Failed> {
    let person = ActorId::from_uuid(user.id);
    let next = personal_browser::next(&state.db, user.org_id, person, browser)
        .await
        .map_err(failed)?;
    Ok(match next {
        Next::Work(work) => Json::<BrowserWork>(*work).into_response(),
        Next::Idle => StatusCode::NO_CONTENT.into_response(),
        Next::Closed => StatusCode::GONE.into_response(),
    })
}

async fn finish(
    State(state): State<AppState>,
    user: ConnectionUser,
    Path((browser, call)): Path<(Uuid, Uuid)>,
    Json(answer): Json<BrowserAnswer>,
) -> Result<StatusCode, Failed> {
    let person = ActorId::from_uuid(user.id);
    personal_browser::finish(&state.db, user.org_id, person, browser, call, &answer)
        .await
        .map(|taken| {
            if taken {
                StatusCode::NO_CONTENT
            } else {
                StatusCode::GONE
            }
        })
        .map_err(failed)
}
