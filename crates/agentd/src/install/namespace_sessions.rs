//! A namespace's sessions as a controller drives them
//! (`/v1/namespaces/{ns}/sessions/...`): declared commands and reads
//! ([`everruns_contracts::session_commands`]) and the session's history by
//! stream pointer, each checked against the session's namespace.
//!
//! Decisions:
//! - The namespace in the path is the ownership check: a session of
//!   another namespace reads as missing, so a controller that serves many
//!   namespaces cannot reach the wrong one's session by a stale id.
//! - Commands take bodies as large as a shard holds ([`COMMAND_MAX`]): a
//!   whole file or SQL database, base64 encoded, is one command.
//! - A session's own declaration on create (`agent` beside `agent_id`) is
//!   checked with the codec a node runs it with ([`crate::host::package`]),
//!   not the import rules of `RuntimeAgent::validate`: it is the
//!   controller's own compile, which names each OAuth MCP server's grant
//!   by its provider id (`mcp.rs` fills it per call). The import rules
//!   refuse that id, so every session with its own settings on an agent
//!   with an OAuth MCP server was refused while the same agent by
//!   reference ran (seen moving prod orgs to v2 on 2026-12-02).

use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use everruns_contracts::session_commands::{self, Kind};
use everruns_contracts::typed_id::SessionId;

use crate::gateway::Gateway;
use crate::gateway_dp::COMMAND_MAX;

type ApiError = (StatusCode, String);

pub fn routes() -> Router<Arc<Gateway>> {
    Router::new()
        // A storage import batch has its own, smaller, cap: over it is a 413
        // before the body is read, as for any one command too big to take.
        .route(
            "/v1/namespaces/{ns}/sessions/{session}/commands/storage-batch",
            post(storage_batch).layer(axum::extract::DefaultBodyLimit::max(
                session_commands::STORAGE_BATCH_MAX_BYTES,
            )),
        )
        .route(
            "/v1/namespaces/{ns}/sessions/{session}/commands/{command}",
            post(command).layer(axum::extract::DefaultBodyLimit::max(COMMAND_MAX)),
        )
        .route(
            "/v1/namespaces/{ns}/sessions/{session}/reads/{read}",
            get(read),
        )
        .route(
            "/v1/namespaces/{ns}/sessions/{session}/history",
            get(crate::deleted_history::gateway_http),
        )
        .route("/v1/namespaces/{ns}/sessions/{session}/sse", get(sse))
}

/// `GET /v1/namespaces/{ns}/sessions/{session}/sse`: the session's
/// committed events after `after_sequence`, then live.
async fn sse(
    State(gateway): State<Arc<Gateway>>,
    Path((ns, session)): Path<(String, String)>,
    axum::extract::RawQuery(raw): axum::extract::RawQuery,
) -> Result<axum::response::Response, ApiError> {
    let id = owned_session(&gateway, &ns, &session).await?;
    crate::gateway_sse::stream(&gateway, &id.to_string(), raw.as_deref()).await
}

/// The namespace's session `session`, or 404.
pub(crate) async fn owned_session(
    gateway: &Gateway,
    ns: &str,
    session: &str,
) -> Result<SessionId, ApiError> {
    let session =
        SessionId::parse(session).map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    // THREAT[TM-TENANT]: the install key authenticates the controller, not
    // the namespace; a session of another namespace reads as missing.
    if gateway.session_tenant(session).await?.as_deref() != Some(ns) {
        return Err((StatusCode::NOT_FOUND, "session not found".into()));
    }
    Ok(session)
}

/// `POST /v1/namespaces/{ns}/sessions/{session}/commands/{command}`: one
/// declared session command on one of the namespace's sessions. The shard
/// checks each body.
async fn command(
    State(gateway): State<Arc<Gateway>>,
    Path((ns, session, command)): Path<(String, String, String)>,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<serde_json::Value>, ApiError> {
    if session_commands::find(Kind::Command, &command).is_none() {
        return Err((
            StatusCode::NOT_FOUND,
            format!("no session command {command}"),
        ));
    }
    let session = owned_session(&gateway, &ns, &session).await?;
    let body = if command == session_commands::DEFINITION.name {
        redefinition(&gateway, &ns, body).await?
    } else {
        body
    };
    Ok(Json(
        gateway.session_command(session, &command, &body).await?,
    ))
}

/// `POST /v1/namespaces/{ns}/sessions/{session}/commands/storage-batch`.
async fn storage_batch(
    State(gateway): State<Arc<Gateway>>,
    Path((ns, session)): Path<(String, String)>,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let session = owned_session(&gateway, &ns, &session).await?;
    crate::gateway::storage_batch::apply(&gateway, session, body)
        .await
        .map(Json)
}

/// `GET /v1/namespaces/{ns}/sessions/{session}/reads/{read}`: one declared
/// session read.
async fn read(
    State(gateway): State<Arc<Gateway>>,
    Path((ns, session, read)): Path<(String, String, String)>,
    axum::extract::RawQuery(raw): axum::extract::RawQuery,
) -> Result<Json<serde_json::Value>, ApiError> {
    if session_commands::find(Kind::Read, &read).is_none() {
        return Err((StatusCode::NOT_FOUND, format!("no session read {read}")));
    }
    let session = owned_session(&gateway, &ns, &session).await?;
    Ok(Json(
        crate::gateway_reads::read(&gateway, session, &read, raw.as_deref()).await?,
    ))
}

/// The `definition` command's body for the shard: the controller sends
/// what a create of the session would (its agent, its own declaration, its
/// sandbox), prepared and checked as the create is, so a session runs the
/// same package whether it was created or redefined.
async fn redefinition(
    gateway: &Gateway,
    ns: &str,
    body: serde_json::Value,
) -> Result<serde_json::Value, ApiError> {
    let body: crate::install::CreateBody = serde_json::from_value(body)
        .map_err(|e| (StatusCode::BAD_REQUEST, format!("definition: {e}")))?;
    let (package, _) = prepared(gateway, ns, &body).await?;
    Ok(serde_json::json!({ "definition": package }))
}

/// What a create runs: the namespace's agent (or the session's own
/// declaration of it) with its pinned sandbox, checked as a node runs it,
/// and its starter files. Shared by the create, its dry run and a
/// redefinition, so what one takes the others take.
pub(crate) async fn prepared(
    gateway: &Gateway,
    ns: &str,
    body: &crate::install::CreateBody,
) -> Result<
    (
        serde_json::Value,
        Vec<everruns_core::session_file::InitialFile>,
    ),
    ApiError,
> {
    let mut package = match (&body.agent, &body.agent_id) {
        (Some(definition), _) => definition.clone(),
        (None, Some(agent)) => gateway.agent_revision(ns, agent).await?.package,
        (None, None) => {
            return Err((
                StatusCode::BAD_REQUEST,
                "give `agent_id` (a pushed agent) or `agent` (a definition)".into(),
            ));
        }
    };
    if let Some(sandbox) = &body.sandbox {
        let entry = crate::sandbox::capability_entry(sandbox).ok_or((
            StatusCode::BAD_REQUEST,
            "sandbox: not a session_sandbox capability entry".to_string(),
        ))?;
        crate::gateway_dp::with_capability(&mut package, entry);
    }
    if let Some(mount) = body
        .memory
        .iter()
        .find(|mount| !crate::memory::allowed_mount(mount))
    {
        return Err((
            StatusCode::BAD_REQUEST,
            format!("memory: {mount} is not a remote mount"),
        ));
    }
    crate::host::package(&package).map_err(|e| (StatusCode::BAD_REQUEST, format!("agent: {e}")))?;
    // The session's own starter files, then its capabilities' inline files
    // (`capability_files.rs`), both written only where absent.
    let mut initial_files = body.initial_files.clone();
    initial_files.extend(crate::capabilities::capability_files::starter_files(
        &package,
        &gateway.capability_registry(),
    ));
    Ok((package, initial_files))
}
