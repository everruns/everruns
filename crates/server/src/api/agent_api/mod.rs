// Agent Execution API routes for `api` channels, rooted at the agent base URL
// `/v1/channels/{channel_id}`.
//
// Decisions:
// - Same routes and shapes as serve's per-agent API (`everruns::execution_api`),
//   so the SDK's agent client works against either host.
// - Every route answers 404 for a channel of any other type. Retired
//   `api_endpoint` channels became `api` channels (phase 6); a request still
//   in their wire shape gets a 400 that says so (`retired_shape`) rather than
//   a session started without its message. `/v1/e/{channel_id}/…` stays an
//   alias of the session routes it served.
// - Only an agent key of this channel reaches these routes. They have no
//   handler path into management state (THREAT[TM-AGENTKEY-001]).
// Domain rules (caller confinement, visibility) live in
// `domains::agent_channels::api_sessions`.

pub mod reactions;
pub(crate) mod work_chat;

use everruns_contracts::error_causes::WithCauses as _;
use reactions::{agent_api_add_reaction, agent_api_list_reactions, agent_api_remove_reaction};

use axum::{
    Extension, Json, Router,
    body::Bytes,
    extract::{ConnectInfo, Path, Query, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use everruns_contracts::execution_api::{
    AgentCard, AgentCardAuth, AgentCardInput, AgentCardLinks, CreateAgentSessionRequest,
    MessageFile, SubmitToolApprovalsRequest, SubmitToolApprovalsResponse,
};
use everruns_contracts::typed_id::{EventId, SessionId};
use everruns_core::builtins::ask_user::{AskUserAnswer, AskUserStatus};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;

use super::agent_api_auth::{CallerChecks, resolve_caller};
use super::agent_api_idempotency::{Retryable, run_once};
use super::channel_api::ChannelApiState;
use super::channel_ingress::{IngressChannel, IngressContext, channel_liveness, resolve_channel};
use super::common::ErrorResponse;
use super::events::{SessionEventStream, SseRender, session_event_sse, sse_frame};
use super::question_answers::{
    QuestionAnswersRequest, QuestionAnswersResponse, QuestionResolver, SubmittedStatus,
    question_answers_response, resolve_error_response, resolve_question_answers,
};
use super::tool_approvals::{
    ApprovalOutcome, ApprovalServices, approval_error_response, channel_approver,
    pending_tool_approvals, resolve_tool_approvals, validate_decisions,
};
use crate::auth::rate_limit::extract_client_ip_from_parts;
use crate::domains::agent_channels::api_sessions::{
    AgentSessionView, ApiAuthError, ApiCaller, check_api_message, create_api_session,
    project_event, public_event_json, run_pending_input, send_api_message, session_is_callers,
    visible_event_types,
};
use crate::domains::agent_channels::record::ChannelType;
use crate::domains::agent_channels::record::api::{AgentApiChannelConfig, ApiVisibility};
use crate::domains::events::work::turn_work_report;
use crate::domains::messages::intake::receive_files;
use crate::domains::messages::types::InputMessage;
use crate::storage::SessionRow;

/// Default and largest page of `GET …/sessions` and `GET …/events`.
const DEFAULT_SESSION_PAGE: u32 = 50;
const MAX_SESSION_PAGE: u32 = 200;
const DEFAULT_EVENT_PAGE: i32 = 100;
const MAX_EVENT_PAGE: i32 = 500;

type ApiResponse<T> = Result<T, Response>;

pub fn routes(state: ChannelApiState) -> Router {
    Router::new()
        .route("/v1/channels/{channel_id}", get(agent_api_get_card))
        .merge(work_chat::routes())
        .route(
            "/v1/channels/{channel_id}/sessions",
            get(agent_api_list_sessions).post(agent_api_create_session),
        )
        .route(
            "/v1/channels/{channel_id}/sessions/{session_id}",
            get(agent_api_get_session),
        )
        .route(
            "/v1/channels/{channel_id}/sessions/{session_id}/messages",
            post(agent_api_send_message),
        )
        .route(
            "/v1/channels/{channel_id}/sessions/{session_id}/cancel",
            post(agent_api_cancel),
        )
        .route(
            "/v1/e/{channel_id}/sessions",
            post(agent_api_create_session),
        )
        .route(
            "/v1/e/{channel_id}/sessions/{session_id}",
            get(agent_api_get_session),
        )
        .route(
            "/v1/e/{channel_id}/sessions/{session_id}/messages",
            post(agent_api_send_message),
        )
        .route(
            "/v1/e/{channel_id}/sessions/{session_id}/cancel",
            post(agent_api_cancel),
        )
        .route(
            "/v1/channels/{channel_id}/sessions/{session_id}/events",
            get(agent_api_list_events),
        )
        .route(
            "/v1/channels/{channel_id}/sessions/{session_id}/sse",
            get(agent_api_stream_events),
        )
        .route(
            "/v1/channels/{channel_id}/sessions/{session_id}/question-answers",
            post(agent_api_answer_questions),
        )
        .route(
            "/v1/channels/{channel_id}/sessions/{session_id}/tool-approvals",
            post(agent_api_submit_tool_approvals),
        )
        .route(
            "/v1/channels/{channel_id}/sessions/{session_id}/secret-answer",
            post(agent_api_answer_secret),
        )
        .route(
            "/v1/channels/{channel_id}/sessions/{session_id}/messages/{message_id}/reactions/{emoji}",
            axum::routing::put(agent_api_add_reaction).delete(agent_api_remove_reaction),
        )
        .route(
            "/v1/channels/{channel_id}/sessions/{session_id}/reactions",
            get(agent_api_list_reactions),
        )
        .layer(axum::extract::DefaultBodyLimit::max(6 * 1024 * 1024))
        .with_state(state)
}

/// A request that passed the channel, liveness, key and rate-limit gates.
struct Authorized {
    context: IngressContext,
    channel: IngressChannel,
    caller: ApiCaller,
}

/// The channel when it is an `api` channel, `None` for any other type.
async fn resolve_api_channel(
    state: &ChannelApiState,
    channel_id: &str,
) -> ApiResponse<(IngressContext, IngressChannel)> {
    match resolve_channel(&state.db, state.encryption.as_ref(), channel_id).await {
        Ok(Some((context, channel)))
            if matches!(
                channel.channel_type,
                ChannelType::Api | ChannelType::WorkChat
            ) =>
        {
            Ok((context, channel))
        }
        Ok(_) => Err(not_found()),
        Err(error) => Err(internal_error(error)),
    }
}

/// Liveness, then the agent key, then the rate limit.
async fn authorize(
    state: &ChannelApiState,
    context: IngressContext,
    channel: IngressChannel,
    headers: &HeaderMap,
    peer: Option<std::net::SocketAddr>,
) -> ApiResponse<Authorized> {
    // THREAT[TM-AGENTKEY-005]: liveness before the key, with a generic answer.
    if channel_liveness(&context, &channel).is_err() {
        return Err(error(StatusCode::FORBIDDEN, "This agent is not available"));
    }
    let checks = CallerChecks {
        db: &state.db,
        verifier: &state.auth_verifier,
        runtime_auth: state.runtime_auth.as_ref(),
    };
    let caller = match resolve_caller(&checks, &context, &channel, headers).await {
        Ok(Ok(caller)) => caller,
        Ok(Err(ApiAuthError::Unauthorized)) => {
            return Err(error(
                StatusCode::UNAUTHORIZED,
                "Invalid or missing credentials",
            ));
        }
        Ok(Err(ApiAuthError::Forbidden)) => {
            return Err(error(
                StatusCode::FORBIDDEN,
                "This credential may not act for an end user",
            ));
        }
        Ok(Err(ApiAuthError::NotAdmitted)) => {
            return Err(error(
                StatusCode::FORBIDDEN,
                "You do not have access to this chat",
            ));
        }
        Ok(Err(ApiAuthError::Misconfigured)) => {
            return Err(error(StatusCode::FORBIDDEN, "This agent is misconfigured"));
        }
        Ok(Err(ApiAuthError::InsufficientScope)) => {
            return Err(crate::auth::middleware::AuthError::insufficient_scope().into_response());
        }
        Err(err) => return Err(internal_error(err)),
    };
    // THREAT[TM-AGENTKEY-004]: per caller and IP, after the credential check so
    // an unauthenticated caller cannot grow the limiter or probe channels.
    if let Some(limit) = caller.config.rate_limit_per_minute.filter(|l| *l > 0) {
        let scope = format!("api:{}:{}", channel.public_id, caller.rate_scope());
        let ip = extract_client_ip_from_parts(peer, headers);
        if state.rate_limiter.check(&scope, ip, limit).await.is_err() {
            return Err(error(StatusCode::TOO_MANY_REQUESTS, "Rate limit exceeded"));
        }
    }
    if channel.channel_type == ChannelType::WorkChat {
        if caller.end_user_id().is_none() {
            return Err(error(StatusCode::UNAUTHORIZED, "Consumer sign-in required"));
        }
        work_chat::validate_agent(state, &context, &channel).await?;
    }
    Ok(Authorized {
        context,
        channel,
        caller,
    })
}

async fn authorize_by_id(
    state: &ChannelApiState,
    channel_id: &str,
    headers: &HeaderMap,
    connect_info: Option<Extension<ConnectInfo<std::net::SocketAddr>>>,
) -> ApiResponse<Authorized> {
    let (context, channel) = resolve_api_channel(state, channel_id).await?;
    authorize(state, context, channel, headers, peer(connect_info)).await
}

fn peer(
    connect_info: Option<Extension<ConnectInfo<std::net::SocketAddr>>>,
) -> Option<std::net::SocketAddr> {
    connect_info.map(|Extension(ConnectInfo(addr))| addr)
}

/// The caller's session `session_id`, or the generic 404.
async fn callers_session(
    state: &ChannelApiState,
    auth: &Authorized,
    session_id: &str,
) -> ApiResponse<SessionRow> {
    let id = session_id.parse::<SessionId>().map_err(|_| not_found())?;
    match state.db.get_session(auth.context.org_id, id).await {
        Ok(Some(session)) if session_is_callers(&session, &auth.channel, &auth.caller) => {
            Ok(session)
        }
        Ok(_) => Err(not_found()),
        Err(err) => Err(internal_error(err)),
    }
}

#[utoipa::path(
    description = "Agent card of an api channel: what a caller needs to start talking to the agent.",
    get,
    path = "/v1/channels/{channel_id}",
    params(("channel_id" = String, Path, description = "api channel ID")),
    responses(
        (status = 200, description = "Agent card", body = AgentCard),
        (status = 401, description = "Missing or invalid agent key", body = ErrorResponse),
        (status = 403, description = "Agent not available", body = ErrorResponse),
        (status = 404, description = "Channel not found", body = ErrorResponse)
    ),
    tag = "agent-execution"
)]
pub async fn agent_api_get_card(
    State(state): State<ChannelApiState>,
    Path(channel_id): Path<String>,
    headers: HeaderMap,
    connect_info: Option<Extension<ConnectInfo<std::net::SocketAddr>>>,
) -> Response {
    let auth = match authorize_by_id(&state, &channel_id, &headers, connect_info).await {
        Ok(auth) => auth,
        Err(response) => return response,
    };
    Json(AgentCard {
        name: auth.context.name.clone(),
        description: auth.context.description.clone(),
        streaming: true,
        input: AgentCardInput::ALL,
        auth: card_auth(&auth.caller.config),
        conversation_starters: Vec::new(),
        links: AgentCardLinks {
            sessions: format!("/api/v1/channels/{}/sessions", auth.channel.public_id),
            ag_ui: None,
            a2a: None,
        },
    })
    .into_response()
}

#[utoipa::path(
    description = "Start a session on an api channel. The session starts idle; send a message to start a turn.",
    post,
    path = "/v1/channels/{channel_id}/sessions",
    params(("channel_id" = String, Path, description = "api channel ID")),
    request_body(content = CreateAgentSessionRequest, description = "Optional title. May be empty."),
    responses(
        (status = 201, description = "Session started", body = AgentSessionView),
        (status = 400, description = "Invalid body, or the retired api_endpoint body `{\"message\": …}`", body = ErrorResponse),
        (status = 401, description = "Missing or invalid credentials", body = ErrorResponse),
        (status = 403, description = "Agent not available", body = ErrorResponse),
        (status = 404, description = "Channel not found", body = ErrorResponse),
        (status = 429, description = "Rate or daily spending limit reached", body = ErrorResponse)
    ),
    tag = "agent-execution"
)]
pub async fn agent_api_create_session(
    State(state): State<ChannelApiState>,
    Path(channel_id): Path<String>,
    headers: HeaderMap,
    connect_info: Option<Extension<ConnectInfo<std::net::SocketAddr>>>,
    body: Bytes,
) -> Response {
    match authorize_by_id(&state, &channel_id, &headers, connect_info).await {
        Ok(auth) => create_session(&state, auth, &headers, &body).await,
        Err(response) => response,
    }
}

#[utoipa::path(
    description = "One of the caller's sessions on an api channel, with the questions and approvals it waits on.",
    get,
    path = "/v1/channels/{channel_id}/sessions/{session_id}",
    params(
        ("channel_id" = String, Path, description = "api channel ID"),
        ("session_id" = String, Path, description = "Session ID")
    ),
    responses(
        (status = 200, description = "The session", body = AgentSessionView),
        (status = 401, description = "Missing or invalid credentials", body = ErrorResponse),
        (status = 403, description = "Agent not available", body = ErrorResponse),
        (status = 404, description = "Channel or session not found", body = ErrorResponse)
    ),
    tag = "agent-execution"
)]
pub async fn agent_api_get_session(
    State(state): State<ChannelApiState>,
    Path((channel_id, session_id)): Path<(String, String)>,
    headers: HeaderMap,
    connect_info: Option<Extension<ConnectInfo<std::net::SocketAddr>>>,
) -> Response {
    match authorize_by_id(&state, &channel_id, &headers, connect_info).await {
        Ok(auth) => get_session(&state, auth, &session_id).await,
        Err(response) => response,
    }
}

#[utoipa::path(
    description = "Send a user message to one of the caller's sessions: starts a turn, or steers the running one.",
    post,
    path = "/v1/channels/{channel_id}/sessions/{session_id}/messages",
    params(
        ("channel_id" = String, Path, description = "api channel ID"),
        ("session_id" = String, Path, description = "Session ID")
    ),
    request_body(content = Value, description = "`{\"message\": {\"role\": \"user\", \"content\": [{\"type\": \"text\", \"text\": …}]}, \"files\": [MessageFile]}`. Content holds text and image parts; `files` (optional) carries files as base64 `data` or a public https `url`, each kept in the session's `/attachments`."),
    responses(
        (status = 201, description = "Message stored", body = Value),
        (status = 400, description = "Invalid body, or the retired api_endpoint body `{\"message\": \"text\"}`", body = ErrorResponse),
        (status = 401, description = "Missing or invalid credentials", body = ErrorResponse),
        (status = 403, description = "Agent not available", body = ErrorResponse),
        (status = 404, description = "Channel or session not found", body = ErrorResponse),
        (status = 429, description = "Rate or daily spending limit reached", body = ErrorResponse)
    ),
    tag = "agent-execution"
)]
pub async fn agent_api_send_message(
    State(state): State<ChannelApiState>,
    Path((channel_id, session_id)): Path<(String, String)>,
    req_id: Option<Extension<crate::middleware::RequestId>>,
    headers: HeaderMap,
    connect_info: Option<Extension<ConnectInfo<std::net::SocketAddr>>>,
    body: Bytes,
) -> Response {
    match authorize_by_id(&state, &channel_id, &headers, connect_info).await {
        Ok(auth) => {
            let request_id = req_id.map(|Extension(id)| id.0);
            send_message(&state, auth, &session_id, request_id, &headers, &body).await
        }
        Err(response) => response,
    }
}

#[utoipa::path(
    description = "Cancel the running turn of one of the caller's sessions.",
    post,
    path = "/v1/channels/{channel_id}/sessions/{session_id}/cancel",
    params(
        ("channel_id" = String, Path, description = "api channel ID"),
        ("session_id" = String, Path, description = "Session ID")
    ),
    responses(
        (status = 200, description = "Turn cancelled", body = Value),
        (status = 401, description = "Missing or invalid credentials", body = ErrorResponse),
        (status = 403, description = "Agent not available", body = ErrorResponse),
        (status = 404, description = "Channel or session not found", body = ErrorResponse)
    ),
    tag = "agent-execution"
)]
pub async fn agent_api_cancel(
    State(state): State<ChannelApiState>,
    Path((channel_id, session_id)): Path<(String, String)>,
    headers: HeaderMap,
    connect_info: Option<Extension<ConnectInfo<std::net::SocketAddr>>>,
) -> Response {
    match authorize_by_id(&state, &channel_id, &headers, connect_info).await {
        Ok(auth) => cancel(&state, auth, &session_id).await,
        Err(response) => response,
    }
}

/// A body in the wire shape of the retired `api_endpoint` routes, which put
/// the text in a string `message`: `POST …/sessions` took it to start a turn,
/// `…/messages` to continue one. Here the first would start an empty session
/// and drop the text, so both are refused with a pointer to the new shape.
fn retired_shape(body: &[u8], creating: bool) -> Option<Response> {
    let value: Value = serde_json::from_slice(body).ok()?;
    let message = value.as_object()?.get("message")?;
    let detail = if creating {
        "This channel now serves the Agent API, where starting a session takes no message. \
         Create the session, then send {\"message\": {\"role\": \"user\", \"content\": \
         [{\"type\": \"text\", \"text\": \"...\"}]}} to …/sessions/{session_id}/messages."
    } else if message.is_string() {
        "This channel now serves the Agent API, where a message is an object: \
         {\"message\": {\"role\": \"user\", \"content\": [{\"type\": \"text\", \"text\": \"...\"}]}}."
    } else {
        return None;
    };
    Some(super::channel_api::retired_api_endpoint_problem(
        StatusCode::BAD_REQUEST,
        detail,
    ))
}

/// The credentials the agent card advertises: agent keys and runtime tokens
/// always, then each identity provider of the channel.
fn card_auth(config: &AgentApiChannelConfig) -> Vec<AgentCardAuth> {
    use crate::domains::agent_channels::record::{ChannelAuthMode, ChannelAuthProviderConfig};
    let mut auth = vec![AgentCardAuth::AgentKey, AgentCardAuth::RuntimeToken];
    if config.org_members {
        auth.push(AgentCardAuth::PersonalAccessToken);
    }
    for method in &config.auth_methods {
        let entry = match (&method.mode, &method.provider) {
            (ChannelAuthMode::OAuth2Introspection, _) => AgentCardAuth::OAuth2,
            (_, Some(ChannelAuthProviderConfig::Oidc { issuer, .. })) => AgentCardAuth::Oidc {
                issuer: issuer.clone(),
            },
            (ChannelAuthMode::GoogleOidc, _) => AgentCardAuth::Oidc {
                issuer: "https://accounts.google.com".to_string(),
            },
            _ => continue,
        };
        if !auth.contains(&entry) {
            auth.push(entry);
        }
    }
    auth
}

/// `POST …/sessions` on an api channel.
async fn create_session(
    state: &ChannelApiState,
    auth: Authorized,
    headers: &HeaderMap,
    body: &Bytes,
) -> Response {
    let retry = Retryable {
        org_id: auth.context.org_id,
        caller: &auth.caller,
        operation: "agent_api.create_session",
        target: auth.channel.public_id.to_string(),
        body,
    };
    run_once(
        state,
        headers,
        retry,
        create_session_now(state, &auth, body),
    )
    .await
}

async fn create_session_now(state: &ChannelApiState, auth: &Authorized, body: &Bytes) -> Response {
    if auth.channel.channel_type == ChannelType::WorkChat
        && auth.channel.channel_config["interface_mode"] == "single_with_threads"
    {
        return error(
            StatusCode::CONFLICT,
            "Use chat/main for this channel's main conversation",
        );
    }
    if let Some(response) = retired_shape(body, true) {
        return response;
    }
    if let Err(response) = within_spend_limit(state, auth).await {
        return response;
    }
    let request: CreateAgentSessionRequest = if body.iter().all(u8::is_ascii_whitespace) {
        CreateAgentSessionRequest::default()
    } else {
        match serde_json::from_slice(body) {
            Ok(request) => request,
            Err(err) => return error(StatusCode::BAD_REQUEST, &format!("Invalid body: {err}")),
        }
    };
    if request.metadata.is_some() {
        return error(
            StatusCode::BAD_REQUEST,
            "Session metadata is not supported by this host",
        );
    }
    match create_api_session(
        &state.db,
        &state.session_service,
        &auth.context,
        &auth.channel,
        &auth.caller,
        request.title,
    )
    .await
    {
        Ok(session) => (
            StatusCode::CREATED,
            [(
                header::LOCATION,
                format!(
                    "/api/v1/channels/{}/sessions/{}",
                    auth.channel.public_id, session.id
                ),
            )],
            Json(AgentSessionView::from(&session)),
        )
            .into_response(),
        Err(err) => super::channel_api::command_error_response(err).into_response(),
    }
}

#[derive(Debug, Deserialize, utoipa::IntoParams)]
pub struct ListSessionsQuery {
    /// Page size, 1 to 200 (default 50).
    #[serde(default)]
    limit: Option<u32>,
    /// `next_page_token` of the previous page.
    #[serde(default)]
    page_token: Option<String>,
    #[serde(default)]
    include_archived: bool,
}

#[utoipa::path(
    description = "The calling key's sessions on an api channel, most recently active first.",
    get,
    path = "/v1/channels/{channel_id}/sessions",
    params(("channel_id" = String, Path, description = "api channel ID"), ListSessionsQuery),
    responses(
        (status = 200, description = "One page of sessions: `{data, next_page_token?}`", body = Value),
        (status = 400, description = "Invalid page size or token", body = ErrorResponse),
        (status = 401, description = "Missing or invalid agent key", body = ErrorResponse),
        (status = 404, description = "Channel not found", body = ErrorResponse)
    ),
    tag = "agent-execution"
)]
pub async fn agent_api_list_sessions(
    State(state): State<ChannelApiState>,
    Path(channel_id): Path<String>,
    Query(query): Query<ListSessionsQuery>,
    headers: HeaderMap,
    connect_info: Option<Extension<ConnectInfo<std::net::SocketAddr>>>,
) -> Response {
    let auth = match authorize_by_id(&state, &channel_id, &headers, connect_info).await {
        Ok(auth) => auth,
        Err(response) => return response,
    };
    let limit = query.limit.unwrap_or(DEFAULT_SESSION_PAGE);
    if !(1..=MAX_SESSION_PAGE).contains(&limit) {
        return error(
            StatusCode::BAD_REQUEST,
            &format!("limit must be between 1 and {MAX_SESSION_PAGE}"),
        );
    }
    let after = match query.page_token.as_deref().map(decode_page_token) {
        None => None,
        Some(Some(after)) => Some(after),
        Some(None) => return error(StatusCode::BAD_REQUEST, "Invalid page_token"),
    };
    let tags = auth.caller.session_tags(&auth.channel);
    let rows = match state
        .db
        .list_sessions_by_tags_with_archive(
            auth.context.org_id,
            &tags,
            &[],
            None,
            after,
            limit,
            query.include_archived && auth.channel.channel_type == ChannelType::WorkChat,
        )
        .await
    {
        Ok((rows, _total)) => rows,
        Err(err) => return internal_error(err),
    };
    let next_page_token = (rows.len() == limit as usize)
        .then(|| rows.last().map(encode_page_token))
        .flatten();
    let data: Vec<AgentSessionView> = rows
        .iter()
        .filter(|row| session_is_callers(row, &auth.channel, &auth.caller))
        .map(AgentSessionView::from)
        .collect();
    let mut body = json!({ "data": data });
    if let Some(token) = next_page_token {
        body["next_page_token"] = json!(token);
    }
    Json(body).into_response()
}

fn encode_page_token(row: &SessionRow) -> String {
    format!(
        "{}_{}",
        row.updated_at.timestamp_micros(),
        row.id.uuid().simple()
    )
}

fn decode_page_token(token: &str) -> Option<(chrono::DateTime<chrono::Utc>, uuid::Uuid)> {
    let (micros, id) = token.split_once('_')?;
    let at = chrono::DateTime::from_timestamp_micros(micros.parse().ok()?)?;
    Some((at, uuid::Uuid::parse_str(id).ok()?))
}

/// `GET …/sessions/{id}` on an api channel.
async fn get_session(state: &ChannelApiState, auth: Authorized, session_id: &str) -> Response {
    let session = match callers_session(state, &auth, session_id).await {
        Ok(session) => session,
        Err(response) => return response,
    };
    let pending = match run_pending_input(&state.db, &session).await {
        Ok(pending) => pending,
        Err(err) => return internal_error(err),
    };
    let work = match turn_work_report(&state.event_service, session.id, None).await {
        Ok(work) => work,
        Err(err) => return internal_error(err),
    };
    let mut view = AgentSessionView::from(&session).with_pending(pending);
    // A published chat cannot pause on a Connect card either; it shows one
    // from the latest turn's sign-ins. Consumers get no console links.
    if crate::domains::sessions::record::SessionStatus::from(session.status.as_str())
        != crate::domains::sessions::record::SessionStatus::WaitingForToolResults
    {
        match crate::domains::sessions::sign_in::latest_turn_sign_ins(&state.db, &session, None)
            .await
        {
            Ok(sign_ins) if !sign_ins.is_empty() => view.sign_in_needed = Some(sign_ins),
            Ok(_) => {}
            Err(err) => {
                tracing::warn!(error = %err.with_causes(), "could not read the turn's sign-ins")
            }
        }
    }
    view.work = work.map(|report| match auth.caller.config.visibility {
        ApiVisibility::Full => report,
        ApiVisibility::Messages | ApiVisibility::Activity => report.public_view(),
    });
    Json(view).into_response()
}

/// Body of `POST …/sessions/{id}/messages`: the `/v1/platform/sessions/{id}/messages`
/// body. Tags and participants remain caller-inaccessible. Work Chat accepts
/// reasoning effort and refuses a caller-selected model. Other execution
/// channels ignore controls. `files` carries files
/// inline or by URL, since an execution caller has no upload route.
#[derive(Debug, Deserialize)]
struct SendMessageBody {
    #[serde(default)]
    controls: Option<Value>,
    message: InputMessage,
    #[serde(default)]
    files: Vec<MessageFile>,
}

/// `POST …/sessions/{id}/messages` on an api channel.
async fn send_message(
    state: &ChannelApiState,
    auth: Authorized,
    session_id: &str,
    request_id: Option<String>,
    headers: &HeaderMap,
    body: &Bytes,
) -> Response {
    let retry = Retryable {
        org_id: auth.context.org_id,
        caller: &auth.caller,
        operation: "agent_api.send_message",
        target: format!("{}/{session_id}", auth.channel.public_id),
        body,
    };
    // Message submission carries a large service future in debug builds. Keep
    // it off the HTTP task state so ordinary Tokio worker stacks remain safe.
    let send = Box::pin(send_message_now(state, &auth, session_id, request_id, body));
    run_once(state, headers, retry, send).await
}

async fn send_message_now(
    state: &ChannelApiState,
    auth: &Authorized,
    session_id: &str,
    request_id: Option<String>,
    body: &Bytes,
) -> Response {
    if let Some(response) = retired_shape(body, false) {
        return response;
    }
    let body: SendMessageBody = match serde_json::from_slice(body) {
        Ok(body) => body,
        Err(err) => return error(StatusCode::BAD_REQUEST, &format!("Invalid body: {err}")),
    };
    let session = match callers_session(state, auth, session_id).await {
        Ok(session) => session,
        Err(response) => return response,
    };
    if auth.channel.channel_type == ChannelType::WorkChat && session.archived_at.is_some() {
        return error(
            StatusCode::CONFLICT,
            "Reopen this conversation before sending",
        );
    }
    let controls = match work_chat::experience::controls(auth, body.controls) {
        Ok(controls) => controls,
        Err(response) => return response,
    };
    if let Err(response) = within_spend_limit(state, auth).await {
        return response;
    }
    if let Err(err) = check_api_message(&body.message, !body.files.is_empty()) {
        return super::channel_api::command_error_response(err).into_response();
    }
    let files = receive_files(
        &state.db,
        state.egress.as_ref(),
        auth.context.org_id,
        "api",
        body.files,
    )
    .await;
    let mut context = auth.context.clone();
    if auth.channel.channel_type == ChannelType::WorkChat {
        if let Some(agent) = session.agent_id {
            context.agent_internal_id = agent.uuid();
            context.agent_id = match state.db.get_agent(context.org_id, agent).await {
                Ok(Some(row)) => row.public_id.parse().ok(),
                _ => return not_found(),
            };
        }
        if let Some(harness) = session.harness_id {
            context.harness_id = harness;
        }
    }
    match send_api_message(
        &state.db,
        &state.message_service,
        &context,
        &auth.channel,
        &auth.caller,
        session.id,
        body.message,
        files,
        request_id,
        controls,
    )
    .await
    {
        Ok(message) => (StatusCode::CREATED, Json(message)).into_response(),
        Err(err) => super::channel_api::command_error_response(err).into_response(),
    }
}

/// `POST …/sessions/{id}/cancel` on an api channel.
async fn cancel(state: &ChannelApiState, auth: Authorized, session_id: &str) -> Response {
    let session = match callers_session(state, &auth, session_id).await {
        Ok(session) => session,
        Err(response) => return response,
    };
    if let Err(err) = super::channel_api::cancel_session_turn_for(
        &state.db,
        &state.message_service,
        session.id,
        "api channel cancel",
    )
    .await
    {
        return internal_error(err);
    }
    Json(json!({ "status": "cancelled", "message": "Turn cancelled" })).into_response()
}

#[derive(Debug, Deserialize, utoipa::IntoParams)]
pub struct ListEventsQuery {
    /// Return events after this sequence number (exclusive).
    #[serde(default)]
    after_sequence: Option<i32>,
    /// Page size, 1 to 500 (default 100).
    #[serde(default)]
    limit: Option<i32>,
}

#[utoipa::path(
    description = "A session's events, oldest first, as the channel's visibility allows.",
    get,
    path = "/v1/channels/{channel_id}/sessions/{session_id}/events",
    params(
        ("channel_id" = String, Path, description = "api channel ID"),
        ("session_id" = String, Path, description = "Session ID"),
        ListEventsQuery
    ),
    responses(
        (status = 200, description = "Events: `{data}`, each in the canonical event envelope", body = Value),
        (status = 400, description = "Invalid page size", body = ErrorResponse),
        (status = 401, description = "Missing or invalid agent key", body = ErrorResponse),
        (status = 404, description = "Channel or session not found", body = ErrorResponse)
    ),
    tag = "agent-execution"
)]
pub async fn agent_api_list_events(
    State(state): State<ChannelApiState>,
    Path((channel_id, session_id)): Path<(String, String)>,
    Query(query): Query<ListEventsQuery>,
    headers: HeaderMap,
    connect_info: Option<Extension<ConnectInfo<std::net::SocketAddr>>>,
) -> Response {
    let auth = match authorize_by_id(&state, &channel_id, &headers, connect_info).await {
        Ok(auth) => auth,
        Err(response) => return response,
    };
    let limit = query.limit.unwrap_or(DEFAULT_EVENT_PAGE);
    if !(1..=MAX_EVENT_PAGE).contains(&limit) {
        return error(
            StatusCode::BAD_REQUEST,
            &format!("limit must be between 1 and {MAX_EVENT_PAGE}"),
        );
    }
    let session = match callers_session(&state, &auth, &session_id).await {
        Ok(session) => session,
        Err(response) => return response,
    };
    let params = crate::storage::ListEventsParams {
        session_id: session.id,
        after_sequence: query.after_sequence,
        filter_types: if auth.channel.channel_type == ChannelType::WorkChat {
            Vec::new()
        } else {
            visible_event_types(auth.caller.config.visibility).unwrap_or_default()
        },
        limit: Some(limit),
        ..Default::default()
    };
    let (events, next_sequence, has_more) =
        match state.event_service.list_advanced_page(&params).await {
            Ok(events) => events,
            Err(err) => return internal_error(err),
        };
    let data: Vec<Value> = events
        .iter()
        .filter_map(|event| {
            let event = public_event_json(event)?;
            if auth.channel.channel_type == ChannelType::WorkChat {
                work_chat::project(event, &auth.caller.config)
            } else {
                project_event(event, &auth.caller.config)
            }
        })
        .collect();
    Json(json!({ "data": data, "next_sequence": next_sequence, "has_more": has_more }))
        .into_response()
}

#[derive(Debug, Deserialize, utoipa::IntoParams)]
pub struct StreamEventsQuery {
    /// Resume after this event (the last `id:` received).
    #[serde(default)]
    since_id: Option<EventId>,
    /// Replay events after this sequence first. `0` replays the whole session.
    #[serde(default)]
    after_sequence: Option<i32>,
}

#[utoipa::path(
    description = "Follow a session's events live, as the channel's visibility allows. \
        Same framing as `/v1/platform/sessions/{id}/sse`: `connected`, `id:` on durable events \
        (resume with `since_id`), a heartbeat, and `disconnecting` before the server \
        cycles the connection.",
    get,
    path = "/v1/channels/{channel_id}/sessions/{session_id}/sse",
    params(
        ("channel_id" = String, Path, description = "api channel ID"),
        ("session_id" = String, Path, description = "Session ID"),
        StreamEventsQuery
    ),
    responses(
        (status = 200, description = "Server-Sent Events stream of canonical event envelopes", content_type = "text/event-stream", body = Value),
        (status = 401, description = "Missing or invalid agent key", body = ErrorResponse),
        (status = 404, description = "Channel or session not found", body = ErrorResponse),
        (status = 429, description = "Too many open streams", body = ErrorResponse)
    ),
    tag = "agent-execution"
)]
pub async fn agent_api_stream_events(
    State(state): State<ChannelApiState>,
    Path((channel_id, session_id)): Path<(String, String)>,
    Query(query): Query<StreamEventsQuery>,
    headers: HeaderMap,
    connect_info: Option<Extension<ConnectInfo<std::net::SocketAddr>>>,
) -> Response {
    let auth = match authorize_by_id(&state, &channel_id, &headers, connect_info).await {
        Ok(auth) => auth,
        Err(response) => return response,
    };
    let session = match callers_session(&state, &auth, &session_id).await {
        Ok(session) => session,
        Err(response) => return response,
    };
    // THREAT[TM-DOS-003]: the same per-org and per-session stream caps as `/v1`.
    let guard = match state
        .sse_tracker
        .try_acquire(auth.context.org_id, session.id.uuid())
    {
        Ok(guard) => guard,
        Err(rejection) => {
            let message = rejection.report("api_channel_events", auth.context.org_id, &session.id);
            return error(StatusCode::TOO_MANY_REQUESTS, &message);
        }
    };
    let is_work_chat = auth.channel.channel_type == ChannelType::WorkChat;
    let config = auth.caller.config.clone();
    // Visibility applies to every frame, replayed or live, before it is written.
    let render: SseRender = Arc::new(move |event, retry| {
        let event_json = public_event_json(event)?;
        let projected = if is_work_chat {
            work_chat::project(event_json, &config)?
        } else {
            project_event(event_json, &config)?
        };
        Some(sse_frame(event, projected.to_string(), retry))
    });
    session_event_sse(SessionEventStream {
        event_service: state.event_service.clone(),
        session_id: session.id.uuid(),
        since_id: query.since_id.map(|id| id.uuid()),
        after_sequence: query.after_sequence,
        filter_types: if auth.channel.channel_type == ChannelType::WorkChat {
            Vec::new()
        } else {
            visible_event_types(auth.caller.config.visibility).unwrap_or_default()
        },
        exclude_types: Vec::new(),
        guard,
        render,
    })
    .await
    .into_response()
}

#[utoipa::path(
    description = "Answer the question set the agent asked with `ask_user`, and resume the turn.",
    post,
    path = "/v1/channels/{channel_id}/sessions/{session_id}/question-answers",
    params(
        ("channel_id" = String, Path, description = "api channel ID"),
        ("session_id" = String, Path, description = "Session ID")
    ),
    request_body = QuestionAnswersRequest,
    responses(
        (status = 200, description = "Answer recorded and turn resumed", body = QuestionAnswersResponse),
        (status = 400, description = "Answers that do not match what was asked, or a credential", body = ErrorResponse),
        (status = 401, description = "Missing or invalid agent key", body = ErrorResponse),
        (status = 404, description = "Channel, session or pending question set not found", body = ErrorResponse),
        (status = 409, description = "Not waiting, or already answered", body = ErrorResponse)
    ),
    tag = "agent-execution"
)]
pub async fn agent_api_answer_questions(
    State(state): State<ChannelApiState>,
    Path((channel_id, session_id)): Path<(String, String)>,
    headers: HeaderMap,
    connect_info: Option<Extension<ConnectInfo<std::net::SocketAddr>>>,
    body: Bytes,
) -> Response {
    let auth = match authorize_by_id(&state, &channel_id, &headers, connect_info).await {
        Ok(auth) => auth,
        Err(response) => return response,
    };
    let request: QuestionAnswersRequest = match serde_json::from_slice(&body) {
        Ok(request) => request,
        Err(err) => return error(StatusCode::BAD_REQUEST, &format!("Invalid body: {err}")),
    };
    let session = match callers_session(&state, &auth, &session_id).await {
        Ok(session) => session,
        Err(response) => return response,
    };
    // THREAT[TM-AGENT-016]: a credential never travels over the execution API.
    // A secret question can be declined here; a person completes it in Everruns.
    if request
        .answers
        .iter()
        .any(|answer| answer.secret_ref.is_some())
    {
        return error(
            StatusCode::BAD_REQUEST,
            "secret_ref is not accepted here. Decline the question, or have a person \
             complete it in Everruns",
        );
    }
    let status = match request.status {
        SubmittedStatus::Answered => AskUserStatus::Answered,
        SubmittedStatus::Declined => AskUserStatus::Declined,
    };
    let answers: Vec<AskUserAnswer> = request.answers.into_iter().map(Into::into).collect();
    // THREAT[TM-AGENT-039]: the caller's own session, or an agent its session
    // handed work to; the asking session's own validation decides.
    let target = match request.tool_call_id.as_deref() {
        Some(id) => match run_answer_target(&state, &session, &[id]).await {
            Ok(target) => target,
            Err(response) => return response,
        },
        None => session.id,
    };
    let resolver = QuestionResolver {
        db: &state.db,
        session_service: &state.session_service,
        event_service: &state.event_service,
        runner: state.message_service.runner().clone(),
    };
    // Attribution is the channel's, as on A2A and AG-UI: the answer came from
    // a key holder, which is what `Caller::internal` records.
    let caller = everruns_core::Caller::internal(auth.context.org_id);
    match resolve_question_answers(
        &resolver,
        &caller,
        target,
        request.tool_call_id.as_deref(),
        status,
        &answers,
    )
    .await
    {
        Ok(result) => question_answers_response(&result).into_response(),
        Err(err) => resolve_error_response(err).into_response(),
    }
}

/// Body of `POST …/sessions/{id}/secret-answer`.
#[derive(Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SecretAnswerRequest {
    /// The `ask_user` call that asked.
    pub tool_call_id: String,
    /// The secret question's `id`.
    pub question_id: String,
    /// The credential. Stored encrypted as the session secret the question
    /// names; never returned, never written to an event or a tool result.
    pub value: String,
}

#[utoipa::path(
    description = "Answer a secret question in a published Work Chat: store the value as the \
        session secret the question names, then answer the question with a reference to it. \
        Only a person signed in to the chat may call it.",
    post,
    path = "/v1/channels/{channel_id}/sessions/{session_id}/secret-answer",
    params(
        ("channel_id" = String, Path, description = "work_chat channel ID"),
        ("session_id" = String, Path, description = "Session ID")
    ),
    request_body = SecretAnswerRequest,
    responses(
        (status = 200, description = "Stored and the turn resumed", body = QuestionAnswersResponse),
        (status = 400, description = "Not a secret question, or an empty value", body = ErrorResponse),
        (status = 403, description = "Not a person in a Work Chat", body = ErrorResponse),
        (status = 404, description = "Channel, session or pending question not found", body = ErrorResponse),
        (status = 409, description = "Not waiting, or already answered", body = ErrorResponse)
    ),
    tag = "agent-execution"
)]
pub async fn agent_api_answer_secret(
    State(state): State<ChannelApiState>,
    Path((channel_id, session_id)): Path<(String, String)>,
    headers: HeaderMap,
    connect_info: Option<Extension<ConnectInfo<std::net::SocketAddr>>>,
    body: Bytes,
) -> Response {
    use crate::domains::agent_channels::api_sessions::CallerIdentity;
    let auth = match authorize_by_id(&state, &channel_id, &headers, connect_info).await {
        Ok(auth) => auth,
        Err(response) => return response,
    };
    // THREAT[TM-AGENT-016]: a credential never travels over the execution
    // API from a program. A published Work Chat is a person typing into a
    // password field in their own browser, signed in with a runtime token
    // (no agent key behind it); that is the one caller this route serves.
    let person_in_chat = auth.channel.channel_type == ChannelType::WorkChat
        && matches!(
            auth.caller.identity,
            CallerIdentity::EndUser { key_id: None, .. }
        );
    if !person_in_chat {
        return error(
            StatusCode::FORBIDDEN,
            "Secrets are entered by a person in a Work Chat only",
        );
    }
    let request: SecretAnswerRequest = match serde_json::from_slice(&body) {
        Ok(request) => request,
        Err(err) => return error(StatusCode::BAD_REQUEST, &format!("Invalid body: {err}")),
    };
    if request.value.is_empty() {
        return error(
            StatusCode::BAD_REQUEST,
            "Enter a value, or decline the question",
        );
    }
    let session = match callers_session(&state, &auth, &session_id).await {
        Ok(session) => session,
        Err(response) => return response,
    };
    let pending = match crate::domains::agent_channels::api_sessions::session_pending_input(
        &state.db, &session,
    )
    .await
    {
        Ok(pending) => pending,
        Err(err) => return internal_error(err),
    };
    // The question names the secret; the caller does not get to choose one.
    let Some(secret_name) = pending
        .pending_questions
        .iter()
        .filter(|asked| asked.tool_call_id == request.tool_call_id)
        .flat_map(|asked| asked.questions.as_array().cloned().unwrap_or_default())
        .find(|question| question["id"] == request.question_id.as_str())
        .and_then(|question| {
            (question["kind"] == "secret")
                .then(|| question["secret_name"].as_str().map(str::to_string))
                .flatten()
        })
    else {
        return error(
            StatusCode::NOT_FOUND,
            "No secret question with that id is waiting",
        );
    };
    let resolver = state
        .runtime_auth
        .as_ref()
        .map(|auth| auth.permission_resolver.clone())
        .unwrap_or_else(|| Arc::new(everruns_core::DefaultPermissionResolver));
    let ctx = crate::domains::common::Ctx::minimal(
        everruns_core::Caller::internal(auth.context.org_id),
        state.db.clone(),
        state.encryption.clone(),
        resolver,
    );
    let stored = crate::domains::session_storage::BatchSetSessionSecrets {
        session_id: session.id.to_string(),
        secrets: std::collections::HashMap::from([(secret_name.clone(), request.value)]),
        bindings: Default::default(),
    };
    if let Err(err) = crate::domains::common::Command::execute(stored, &ctx).await {
        // The value is in the error's blast radius, so say nothing about it.
        tracing::error!(error = %err.with_causes(), "Failed to store a Work Chat secret answer");
        return error(err.status(), "The secret could not be stored. Try again.");
    }
    let resolver = QuestionResolver {
        db: &state.db,
        session_service: &state.session_service,
        event_service: &state.event_service,
        runner: state.message_service.runner().clone(),
    };
    let answers = [AskUserAnswer {
        id: request.question_id,
        selected: Vec::new(),
        other_text: None,
        secret_ref: Some(everruns_core::builtins::session_secret_ref(&secret_name)),
    }];
    let caller = everruns_core::Caller::internal(auth.context.org_id);
    match resolve_question_answers(
        &resolver,
        &caller,
        session.id,
        Some(request.tool_call_id.as_str()),
        AskUserStatus::Answered,
        &answers,
    )
    .await
    {
        Ok(result) => question_answers_response(&result).into_response(),
        Err(err) => resolve_error_response(err).into_response(),
    }
}

#[utoipa::path(
    description = "Allow or reject tool calls the agent's approval gate held back, and resume \
        the turn. The person using the agent answers its approvals.",
    post,
    path = "/v1/channels/{channel_id}/sessions/{session_id}/tool-approvals",
    params(
        ("channel_id" = String, Path, description = "api channel ID"),
        ("session_id" = String, Path, description = "Session ID")
    ),
    request_body = SubmitToolApprovalsRequest,
    responses(
        (status = 200, description = "Decisions recorded and turn resumed", body = SubmitToolApprovalsResponse),
        (status = 400, description = "Invalid decisions", body = ErrorResponse),
        (status = 401, description = "Missing or invalid agent key", body = ErrorResponse),
        (status = 404, description = "Channel, session or pending request not found", body = ErrorResponse),
        (status = 409, description = "Not waiting, expired, or already answered", body = ErrorResponse)
    ),
    tag = "agent-execution"
)]
pub async fn agent_api_submit_tool_approvals(
    State(state): State<ChannelApiState>,
    Path((channel_id, session_id)): Path<(String, String)>,
    headers: HeaderMap,
    connect_info: Option<Extension<ConnectInfo<std::net::SocketAddr>>>,
    body: Bytes,
) -> Response {
    let auth = match authorize_by_id(&state, &channel_id, &headers, connect_info).await {
        Ok(auth) => auth,
        Err(response) => return response,
    };
    let request: SubmitToolApprovalsRequest = match serde_json::from_slice(&body) {
        Ok(request) => request,
        Err(err) => return error(StatusCode::BAD_REQUEST, &format!("Invalid body: {err}")),
    };
    let session = match callers_session(&state, &auth, &session_id).await {
        Ok(session) => session,
        Err(response) => return response,
    };
    // THREAT[TM-AGENTKEY-006]: the caller answers only its own session's
    // pending requests, through the same validation and single-claim resume
    // as `/v1`.
    let named: Vec<&str> = request
        .decisions
        .iter()
        .map(|answer| answer.tool_call_id.as_str())
        .collect();
    let target = match run_answer_target(&state, &session, &named).await {
        Ok(target) => target,
        Err(response) => return response,
    };
    let pending = match pending_tool_approvals(&state.db, target).await {
        Ok(pending) => pending,
        Err(err) => return internal_error(err),
    };
    let outcomes = match validate_decisions(&pending, &request.decisions, chrono::Utc::now()) {
        Ok(outcomes) => outcomes,
        Err(err) => return approval_error_response(err).into_response(),
    };
    let approver = match channel_approver(
        &state.db,
        auth.context.org_id,
        target,
        &pending,
        &request.decisions,
    )
    .await
    {
        Ok(approver) => approver,
        Err(err) => return approval_error_response(err).into_response(),
    };
    match resolve_tool_approvals(
        &ApprovalServices {
            db: &state.db,
            event_service: &state.event_service,
            runner: state.message_service.runner(),
            credential_authorizer: None,
            approver,
            answers: &request.decisions,
            partial: request.partial,
        },
        auth.context.org_id,
        target,
        &pending,
        &outcomes,
        ApprovalOutcome::NotApproved,
        "api_channel",
    )
    .await
    {
        Ok(resolved) => Json(SubmitToolApprovalsResponse {
            resolved,
            status: "active".to_string(),
        })
        .into_response(),
        Err(err) => approval_error_response(err).into_response(),
    }
}

/// The session in the caller's run that waits on `tool_call_ids`.
async fn run_answer_target(
    state: &ChannelApiState,
    session: &SessionRow,
    tool_call_ids: &[&str],
) -> Result<SessionId, Response> {
    crate::domains::sessions::run_requests::answer_target(
        &state.db,
        session.org_id,
        session.id,
        session.parent_session_id.is_none(),
        tool_call_ids,
    )
    .await
    .map_err(|error| crate::api::run_requests::answer_target_error(error).into_response())
}

/// THREAT[TM-AGENTKEY-009]: one caller cannot run up the owner's bill past
/// the channel's per-caller daily limit. Checked before new work starts, so
/// the turn that crosses the limit still finishes.
async fn within_spend_limit(state: &ChannelApiState, auth: &Authorized) -> ApiResponse<()> {
    let Some(limit) = auth.caller.config.daily_spend_limit_usd else {
        return Ok(());
    };
    let since = chrono::Utc::now()
        .date_naive()
        .and_hms_opt(0, 0, 0)
        .map(|midnight| midnight.and_utc())
        .unwrap_or_else(chrono::Utc::now);
    let spent = state
        .db
        .api_caller_spend_since(
            auth.context.org_id,
            auth.channel.internal_id,
            &auth.caller.session_tags(&auth.channel),
            since,
        )
        .await
        .map_err(internal_error)?;
    if spent >= limit {
        return Err(error(
            StatusCode::TOO_MANY_REQUESTS,
            "This caller reached today's spending limit for this agent",
        ));
    }
    Ok(())
}

fn error(status: StatusCode, message: &str) -> Response {
    ErrorResponse::new(message.to_string())
        .into_response(status)
        .into_response()
}

fn not_found() -> Response {
    error(StatusCode::NOT_FOUND, "Channel or session not found")
}

fn internal_error(err: anyhow::Error) -> Response {
    tracing::error!(error = %err.with_causes(), "Failed to handle agent execution API request");
    error(StatusCode::INTERNAL_SERVER_ERROR, "Internal server error")
}
