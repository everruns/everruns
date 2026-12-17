//! HTTP surface for answering an `ask_user` question set; the logic every
//! surface shares is in `domains::tool_results::question_answers`.

pub use crate::domains::tool_results::question_answers::*;
use everruns_core::builtins::ask_user::{AskUserAnswer, AskUserResult, AskUserStatus};

/// Routes for answering `ask_user` question sets. Merged into the tool-results
/// router because it is the same pause-and-resume surface.
pub fn routes() -> axum::Router<super::tool_results::AppState> {
    axum::Router::new().route(
        "/v1/platform/sessions/{session_id}/question-answers",
        axum::routing::post(submit_question_answers),
    )
}

/// POST /v1/platform/sessions/{session_id}/question-answers
///
/// Answers the question set an agent raised with `ask_user`, and resumes the
/// paused turn.
#[utoipa::path(
    post,
    path = "/v1/platform/sessions/{session_id}/question-answers",
    params(
        ("session_id" = String, Path, description = "Session ID (prefixed, e.g., session_...)")
    ),
    request_body = QuestionAnswersRequest,
    responses(
        (status = 200, description = "Answer recorded and turn made runnable", body = QuestionAnswersResponse),
        (status = 400, description = "Invalid session ID, or answers that do not match what was asked"),
        (status = 404, description = "Session or pending question set not found"),
        (status = 409, description = "Session is not waiting for tool results, or the question set was already answered"),
        (status = 500, description = "Internal server error")
    ),
    tag = "sessions"
)]
pub async fn submit_question_answers(
    org: crate::auth::ResolvedOrg,
    axum::extract::State(state): axum::extract::State<super::tool_results::AppState>,
    axum::extract::Path(session_id): axum::extract::Path<String>,
    axum::Json(req): axum::Json<QuestionAnswersRequest>,
) -> super::common::ApiResult<QuestionAnswersResponse> {
    let session_id: everruns_contracts::typed_id::SessionId =
        session_id.parse().map_err(|error| {
            super::common::ErrorResponse::new(format!("Invalid session ID: {error}"))
                .into_response(axum::http::StatusCode::BAD_REQUEST)
        })?;

    // Attribution comes from the authenticated principal, never the payload.
    let caller = everruns_core::Caller::from(&org);
    let status = match req.status {
        SubmittedStatus::Answered => AskUserStatus::Answered,
        SubmittedStatus::Declined => AskUserStatus::Declined,
    };
    let submitted: Vec<AskUserAnswer> = req.answers.into_iter().map(AskUserAnswer::from).collect();

    let resolver = QuestionResolver {
        db: &state.db,
        session_service: &state.session_service,
        event_service: &state.event_service,
        runner: state.runner.clone(),
    };
    // A run's first session answers the other agents' questions too. The
    // asking session is checked again, owner included, when it resolves.
    let session_id = match req.tool_call_id.as_deref() {
        Some(tool_call_id) => {
            let session = state
                .session_service
                .get(&caller, session_id.uuid(), None)
                .await
                .map_err(|error| resolve_error_response(ResolveError::Internal(error.to_string())))?
                .ok_or_else(|| resolve_error_response(ResolveError::NoPendingQuestions))?;
            // THREAT[TM-AGENT-017]: another user's Platform Chat routes nothing.
            if !crate::domains::sessions::platform_chat_owner_matches_session(
                &state.db, &caller, &session,
            )
            .await
            .map_err(|error| resolve_error_response(ResolveError::Internal(error.to_string())))?
            {
                return Err(resolve_error_response(ResolveError::NoPendingQuestions));
            }
            super::run_requests::route_answer(&state.db, org.org_id, &session, &[tool_call_id])
                .await?
        }
        None => session_id,
    };
    let result = resolve_question_answers(
        &resolver,
        &caller,
        session_id,
        req.tool_call_id.as_deref(),
        status,
        &submitted,
    )
    .await
    .map_err(resolve_error_response)?;

    Ok(question_answers_response(&result))
}

/// The HTTP answer for a resolution that did not happen. Shared by every
/// surface that serves `POST …/question-answers`.
pub(crate) fn resolve_error_response(
    error: ResolveError,
) -> (
    axum::http::StatusCode,
    axum::Json<super::common::ErrorResponse>,
) {
    match error {
        ResolveError::NotWaiting(detail) => super::common::ErrorResponse::new(format!(
            "Session is not waiting for tool results (current status: {detail})"
        ))
        .into_response(axum::http::StatusCode::CONFLICT),
        ResolveError::AlreadyResolved => super::common::ErrorResponse::new(
            "This question set has already been answered".to_string(),
        )
        .into_response(axum::http::StatusCode::CONFLICT),
        ResolveError::NoPendingQuestions => {
            super::common::ErrorResponse::new("Pending question set not found".to_string())
                .into_response(axum::http::StatusCode::NOT_FOUND)
        }
        ResolveError::WrongPendingCall => super::common::ErrorResponse::new(
            "Session is waiting on a different tool call".to_string(),
        )
        .into_response(axum::http::StatusCode::CONFLICT),
        ResolveError::Invalid(detail) => super::common::ErrorResponse::new(detail)
            .into_response(axum::http::StatusCode::BAD_REQUEST),
        ResolveError::Internal(detail) => {
            tracing::error!(error = %detail, "Failed to resolve question answers");
            super::common::ErrorResponse::new("Internal server error".to_string())
                .into_response(axum::http::StatusCode::INTERNAL_SERVER_ERROR)
        }
    }
}

pub(crate) fn question_answers_response(
    result: &AskUserResult,
) -> axum::Json<QuestionAnswersResponse> {
    axum::Json(QuestionAnswersResponse {
        status: serde_json::to_value(result.status)
            .ok()
            .and_then(|v| v.as_str().map(str::to_string))
            .unwrap_or_default(),
        answered_by: serde_json::to_value(result.answered_by)
            .ok()
            .and_then(|v| v.as_str().map(str::to_string))
            .unwrap_or_default(),
        session_status: "active".to_string(),
    })
}
