use std::sync::Arc;

use axum::{
    Json, Router,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use everruns_core::events::{TURN_CANCELLED, TURN_COMPLETED, TURN_FAILED};

use super::agent_api;
use crate::api::channel_auth::ChannelAuthVerifier;
use crate::api::channel_rate_limit::ChannelRateLimiter;
use crate::api::common::ErrorResponse;
use crate::api::sse::SseConnectionTracker;
use crate::common_dto::AllowedAction;
use crate::domains::messages::MessageService;
use crate::domains::sessions::SessionService;
use crate::live_updates::event_delivery::EventDelivery;
use crate::services::EventService;
use crate::storage::{EncryptionService, StorageBackend};

/// Where a caller of a retired `api_endpoint` route or wire shape is sent.
pub(crate) const AGENT_API_DOCS_URL: &str =
    "https://everruns.com/docs/features/channels/#agent-api";

#[derive(Clone)]
pub struct ChannelApiState {
    pub db: Arc<StorageBackend>,
    pub encryption: Option<Arc<EncryptionService>>,
    pub session_service: Arc<SessionService>,
    pub message_service: Arc<MessageService>,
    pub rate_limiter: ChannelRateLimiter,
    pub auth_verifier: ChannelAuthVerifier,
    /// Live session streams on `api` channels.
    pub event_service: Arc<EventService>,
    pub sse_tracker: Arc<SseConnectionTracker>,
    /// Checks runtime tokens minted by `/runtime-auth` for `api` channels.
    pub runtime_auth: Option<crate::auth::AuthState>,
    /// Downloads files callers send by URL; without it they become notes.
    pub egress: Option<Arc<dyn everruns_core::EgressService>>,
    pub command_service: Option<Arc<crate::domains::session_commands::SessionCommandService>>,
}

impl ChannelApiState {
    pub fn new(
        db: Arc<StorageBackend>,
        encryption: Option<Arc<EncryptionService>>,
        runner: Arc<dyn everruns_core::host::TurnBackend>,
        event_delivery: EventDelivery,
        sse_tracker: Arc<SseConnectionTracker>,
        rate_limiter: ChannelRateLimiter,
    ) -> Self {
        let message_service = Arc::new(MessageService::new(db.clone(), runner, event_delivery));
        Self {
            session_service: Arc::new(SessionService::new(db.clone())),
            event_service: Arc::new(message_service.event_service().clone()),
            message_service,
            db,
            encryption,
            rate_limiter,
            auth_verifier: ChannelAuthVerifier::new(),
            sse_tracker,
            command_service: None,
            runtime_auth: None,
            egress: None,
        }
    }

    pub fn with_command_service(
        mut self,
        service: Arc<crate::domains::session_commands::SessionCommandService>,
    ) -> Self {
        self.command_service = Some(service);
        self
    }

    pub fn with_session_service(mut self, service: Arc<SessionService>) -> Self {
        self.session_service = service;
        self
    }

    pub fn with_egress(mut self, egress: Arc<dyn everruns_core::EgressService>) -> Self {
        self.egress = Some(egress);
        self
    }

    pub fn with_runtime_auth(mut self, auth: crate::auth::AuthState) -> Self {
        self.runtime_auth = Some(auth);
        self
    }
}

pub fn routes(state: ChannelApiState) -> Router {
    agent_api::routes(state)
}

/// The problem a caller of a retired `api_endpoint` route or shape gets.
pub(crate) fn retired_api_endpoint_problem(status: StatusCode, detail: &str) -> Response {
    ErrorResponse::new(detail)
        .with_code("api_endpoint_retired")
        .with_type(AGENT_API_DOCS_URL)
        .with_action(
            AllowedAction::new("docs")
                .with_href(AGENT_API_DOCS_URL)
                .with_hint("Call the agent through the Agent API at /v1/channels/{channel_id}"),
        )
        .into_response(status)
        .into_response()
}

pub use crate::turns::cancel::cancel_session_turn_for;

pub(crate) fn command_error_response(
    err: crate::domains::common::CommandError,
) -> (StatusCode, Json<ErrorResponse>) {
    use crate::domains::common::CommandErrorKind;
    match err {
        crate::domains::common::CommandError {
            kind: CommandErrorKind::BadRequest(msg),
            ..
        } => ErrorResponse::new(msg).into_response(StatusCode::BAD_REQUEST),
        crate::domains::common::CommandError {
            kind: CommandErrorKind::Forbidden(msg),
            ..
        } => ErrorResponse::new(msg).into_response(StatusCode::FORBIDDEN),
        crate::domains::common::CommandError {
            kind: CommandErrorKind::NotFound(_),
            ..
        } => {
            ErrorResponse::new("Channel or session not found").into_response(StatusCode::NOT_FOUND)
        }
        crate::domains::common::CommandError {
            kind: CommandErrorKind::Conflict(msg),
            ..
        } => ErrorResponse::new(msg).into_response(StatusCode::CONFLICT),
        crate::domains::common::CommandError {
            kind: CommandErrorKind::RateLimited(msg),
            ..
        } => ErrorResponse::new(msg).into_response(StatusCode::TOO_MANY_REQUESTS),
        crate::domains::common::CommandError {
            kind: CommandErrorKind::Unprocessable(msg),
            ..
        } => ErrorResponse::new(msg).into_response(StatusCode::UNPROCESSABLE_ENTITY),
        error @ crate::domains::common::CommandError {
            kind: CommandErrorKind::Unavailable(_),
            ..
        } => error.into(),
        crate::domains::common::CommandError {
            kind: CommandErrorKind::Internal(error),
            ..
        } => {
            tracing::error!(error = %error, "Failed to handle channel session request");
            ErrorResponse::new("Internal server error")
                .into_response(StatusCode::INTERNAL_SERVER_ERROR)
        }
    }
}
