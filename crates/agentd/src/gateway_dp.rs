//! The data plane's side of `/dp/v1` config (cp-dp-protocol.md), served by
//! every gateway, and the directory shard's reads behind it.
//!
//! Decisions:
//! - A config update is one command in the directory shard's Raft; the
//!   gateway only forwards it and returns the shard's `ConfigAck`.
//! - A session created by agent reference (`org` + `agent_ref`) copies the
//!   agent's current revision when it is created and is billed to the org,
//!   so later revisions and removals never change it.
//! - The directory reads behind these are answered by its leader only (a
//!   follower answers 503 and the gateway tries the next member), so a
//!   create right after a config update sees that update.
//! - Org admin commands are, like config, commands in the directory shard's
//!   Raft, idempotent by `command_id`. They are served by nodes (not
//!   standalone gateways) because an export writes to the object store.
//! - `ConfigDiff` takes what the restored control plane knows in the
//!   request body (`POST .../config/unknown`): the data plane can't tell
//!   on its own which of its revisions a restored database lost.
//! - An export is one tar (zstd) per org at
//!   `orgs/{org}/exports/{export_id}.tar.zst`: the org's config without its
//!   data key, then every session's full log. The node that accepted the
//!   command writes it and reports progress through the directory shard.

use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{get, post, put};
use axum::{Json, Router};
use everruns_contracts::session_commands::{self, Kind};

use crate::control::AdminCommand;
use crate::dp::{
    AgentDefinition, ClearLeftovers, CommandAck, CommandStatus, ConfigAck, ConfigDiff, ConfigKnown,
    ConfigLeftovers, ConfigPosition, ConfigUpdate, OrgDelete, OrgEnable, OrgExport,
    OrgStateCommand, SealedSecret,
};
use crate::gateway::Gateway;
use crate::node::{Node, now_ms};

/// The largest session command body: a whole file or database, base64
/// encoded (a third larger), with room for the JSON around it.
pub(crate) const COMMAND_MAX: usize = {
    let file = crate::api_files::FILE_MAX * 2;
    let database =
        (everruns::database::runtime::limits::MAX_DB_SIZE_BYTES as usize) / 3 * 4 + (1 << 20);
    if file > database { file } else { database }
};
use crate::state::{Command, Response};

type ApiError = (StatusCode, String);

/// `/dp/v1` on a gateway.
pub fn router(gateway: Arc<Gateway>) -> Router {
    Router::new()
        .route("/dp/v1/capabilities", get(capabilities))
        .route("/dp/v1/orgs/{org}/config", get(position))
        .route("/dp/v1/orgs/{org}/config/{epoch}/{version}", put(config))
        .route("/dp/v1/orgs/{org}/sessions", post(org_session))
        .route("/dp/v1/orgs/{org}/session-checks", post(org_session_check))
        .route(
            "/dp/v1/orgs/{org}/sessions/{session}/feed-events",
            get(crate::deleted_history::gateway_http),
        )
        .route(
            "/dp/v1/orgs/{org}/sessions/{session}/storage-batch",
            post(org_session_storage_batch).layer(axum::extract::DefaultBodyLimit::max(
                session_commands::STORAGE_BATCH_MAX_BYTES,
            )),
        )
        .route(
            "/dp/v1/orgs/{org}/sessions/{session}/sse",
            get(org_session_sse),
        )
        // A session command may carry a whole file (`fs`: a moved v1
        // session's files, one per call when large; `sqldb`: one of its
        // databases), as big as a shard holds, base64 encoded. Only the
        // control plane reaches these routes (the link token).
        .route(
            "/dp/v1/orgs/{org}/sessions/{session}/{command}",
            post(org_session_command)
                .get(org_session_read)
                .layer(axum::extract::DefaultBodyLimit::max(COMMAND_MAX)),
        )
        .layer(axum::middleware::from_fn_with_state(
            gateway.link_token(),
            crate::node_control::require_link_token,
        ))
        .with_state(gateway)
}

pub(crate) async fn capabilities(
    State(gateway): State<Arc<Gateway>>,
) -> Json<crate::dp::LinkCapabilities> {
    let mut capabilities = crate::dp::LinkCapabilities::data_plane();
    if gateway.install().is_some() {
        // A standalone gateway also consumes its nodes' feed. Keep one route
        // owner and advertise only the install consumer's implemented methods.
        capabilities
            .features
            .extend(crate::install_stream::control_capabilities(&gateway).features);
    }
    if runtime_ready::fleet(&gateway).await {
        capabilities
            .features
            .insert(crate::dp::INJECTED_RUNTIME_SERVICES.into());
    }
    Json(capabilities)
}

#[path = "runtime_ready.rs"]
mod runtime_ready;

/// The directory shard's reads, and `/dp/v1` org admin, on a node.
pub fn shard_router(node: Arc<Node>) -> Router {
    Router::new()
        .route("/shard/orgs/{org}/config", get(shard_position))
        .route("/shard/orgs/{org}/agents/{agent}", get(shard_agent))
        .route(
            "/shard/orgs/{org}/catalog/agents/{agent}",
            get(shard_catalog_agent),
        )
        .route(
            "/shard/orgs/{org}/catalog/harnesses/{harness}",
            get(shard_catalog_harness),
        )
        .route("/shard/orgs/{org}/full", get(shard_full))
        .route("/shard/orgs/{org}/taps", get(shard_taps))
        .route("/shard/orgs/{org}/commands/{command}", get(shard_command))
        .route("/shard/orgs/{org}/diff", post(shard_diff))
        .route("/shard/orgs/{org}/leftovers", get(shard_leftovers))
        .route(
            "/shard/orgs/{org}/secrets/{secret}",
            get(shard_secret).post(shard_secret),
        )
        .route(
            "/shard/orgs/{org}/data-key",
            get(shard_data_key).post(shard_data_key),
        )
        .route(
            "/shard/orgs/{org}/runtime-policy",
            get(shard_runtime_policy).post(shard_runtime_policy),
        )
        .route(
            "/shard/orgs/{org}/connections/{connection}",
            get(shard_connection).post(shard_connection),
        )
        .route("/shard/orgs/{org}/sessions", get(shard_org_sessions))
        .route("/shard/orgs/{org}/session-ids", get(shard_org_session_ids))
        .route(
            "/shard/sessions/labelled",
            post(crate::install::shard_labelled),
        )
        .route("/shard/tenants", get(shard_tenants).post(shard_tenants))
        .route("/shard/orgs", get(shard_orgs))
        .with_state(node.clone())
        .merge(admin_router(node))
}

/// The directory's live namespaces (orgs with a data key, not dropped).
async fn shard_orgs(State(node): State<Arc<Node>>) -> Result<Json<Vec<String>>, ApiError> {
    leader_only(&node)?;
    let state = node.shared.state.read();
    Ok(Json(
        state
            .orgs
            .orgs
            .iter()
            .filter(|(_, c)| !c.deleted && c.data_key.is_some())
            .map(|(org, _)| org.clone())
            .collect(),
    ))
}

/// `/dp/v1` org admin and feed replay on a node, behind the link's token.
fn admin_router(node: Arc<Node>) -> Router {
    Router::new()
        .route("/dp/v1/orgs/{org}", put(enable).delete(delete))
        .route("/dp/v1/orgs/{org}/state", post(set_state))
        .route("/dp/v1/orgs/{org}/exports", post(export))
        .route("/dp/v1/orgs/{org}/commands/{command}", get(command_status))
        .route("/dp/v1/orgs/{org}/config/unknown", post(unknown))
        .route(
            "/dp/v1/orgs/{org}/config/leftovers",
            get(leftovers).post(clear_leftovers),
        )
        .route("/dp/v1/feed/replay", post(replay))
        .layer(axum::middleware::from_fn_with_state(
            node.cfg
                .control_plane
                .as_ref()
                .map_or_else(crate::node_control::link_token, |cp| cp.token.clone())
                .map(Arc::from),
            crate::node_control::require_link_token,
        ))
        .with_state(node)
}

/// `POST /dp/v1/feed/replay`: resend archived feed records.
async fn replay(
    State(node): State<Arc<Node>>,
    Json(replay): Json<crate::dp::FeedReplay>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let resent = node
        .replay_feed(&replay.source, replay.incarnation, replay.from_index)
        .await
        .map_err(|e| (StatusCode::BAD_GATEWAY, e.to_string()))?;
    Ok(Json(serde_json::json!({
        "command_id": replay.command_id,
        "resent": resent,
    })))
}

async fn config(
    State(gateway): State<Arc<Gateway>>,
    Path((org, epoch, version)): Path<(String, u64, u64)>,
    Json(update): Json<ConfigUpdate>,
) -> Result<Json<ConfigAck>, ApiError> {
    if update.epoch != epoch || update.version != version {
        return Err((
            StatusCode::BAD_REQUEST,
            "the path's epoch and version must match the body's".into(),
        ));
    }
    for change in update.changes.iter().filter(|change| {
        change.get("kind").and_then(serde_json::Value::as_str) == Some("RuntimePolicy")
    }) {
        let _: crate::dp::ConfigChange = serde_json::from_value(change.clone()).map_err(|_| {
            (
                StatusCode::BAD_REQUEST,
                "invalid typed runtime policy".into(),
            )
        })?;
    }
    let directory = gateway.directory_shard()?;
    let command = Command::Config {
        org,
        update,
        now_ms: now_ms(),
    };
    match gateway.propose(directory, &command).await? {
        Response::Value { value } => serde_json::from_value(value)
            .map(Json)
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string())),
        other => Err((StatusCode::CONFLICT, format!("{other:?}"))),
    }
}

/// A session the control plane creates for an org on the data plane.
#[derive(serde::Deserialize)]
struct OrgSession {
    /// The control plane's id for it, so its record and the data plane's
    /// session are one session; creating again is a no-op.
    id: everruns_contracts::typed_id::SessionId,
    /// The person who owns it ([`crate::platform::Platform::owner`]).
    #[serde(default)]
    owner: Option<String>,
    /// The org's agent, at its current revision.
    agent_ref: String,
    /// Or the session's own declaration of that agent: the agent with the
    /// session's own settings (prompt, client tools, MCP servers, network
    /// access, iteration controls, capabilities) on top, compiled by the
    /// control plane like any agent revision (parity gap 4). Sent with the
    /// create rather than published as org config, so the org's config does
    /// not grow with its sessions.
    #[serde(default)]
    definition: Option<serde_json::Value>,
    /// The session's own starter files, written where absent.
    #[serde(default)]
    initial_files: Vec<everruns_core::session_file::InitialFile>,
    /// The managed sandbox the control plane pinned for the session, as a
    /// `session_sandbox` capability entry (`sandbox.rs`). Its provider key
    /// is a sealed org secret, so the entry names no credential value.
    #[serde(default)]
    sandbox: Option<serde_json::Value>,
    /// The control plane's Memory mounts the session has, whose files stay
    /// there (`memory.rs`).
    #[serde(default)]
    memory: Vec<String>,
    /// A moved v1 session the control plane imports into it: closed to
    /// messages until it is activated.
    #[serde(default)]
    importing: bool,
    /// The control plane's servers the session calls with a session token
    /// (Memory's files, platform commands), by name.
    #[serde(default)]
    servers: crate::platform::Servers,
}

/// A session's own declaration, checked with the codec a node runs it with
/// ([`crate::host::package`]), as the org's published revisions are.
///
/// Decision: not the import rules of `RuntimeAgent::validate`. This route
/// takes the control plane's token, and the declaration is the control
/// plane's own compile with its data plane preparation, which names each
/// OAuth MCP server's grant by its provider id (`mcp.rs` fills it per call).
/// The import rules refuse that id as a resource id, so every session with
/// its own settings on an agent with an OAuth MCP server was refused (HTTP
/// 400) while the same agent by reference ran: seen moving prod orgs to v2
/// on 2026-12-02.
fn session_definition(definition: serde_json::Value) -> Result<serde_json::Value, ApiError> {
    crate::host::package(&definition)
        .map_err(|e| (StatusCode::BAD_REQUEST, format!("definition: {e}")))?;
    Ok(definition)
}

/// What a create runs: `body`'s package with its sandbox, checked as a node
/// runs it, and its starter files. Shared by the create and its check, so a
/// session the check passes is one the create takes.
async fn prepared(
    gateway: &Gateway,
    org: &str,
    body: &OrgSession,
) -> Result<
    (
        serde_json::Value,
        Vec<everruns_core::session_file::InitialFile>,
    ),
    ApiError,
> {
    let mut package = match &body.definition {
        Some(definition) => session_definition(definition.clone())?,
        None => gateway.agent_revision(org, &body.agent_ref).await?.package,
    };
    if let Some(sandbox) = &body.sandbox {
        let entry = crate::sandbox::capability_entry(sandbox).ok_or((
            StatusCode::BAD_REQUEST,
            "sandbox: not a session_sandbox capability entry".to_string(),
        ))?;
        with_capability(&mut package, entry);
    }
    if let Some(mount) = body
        .memory
        .iter()
        .find(|mount| !crate::memory::allowed_mount(mount))
    {
        return Err((
            StatusCode::BAD_REQUEST,
            format!("memory: {mount} is not a Memory mount"),
        ));
    }
    // The session's own starter files, then its capabilities' inline files
    // (`capability_files.rs`), both written only where absent.
    let mut initial_files = body.initial_files.clone();
    initial_files.extend(crate::capability_files::starter_files(
        &package,
        &gateway.capability_registry(),
    ));
    Ok((package, initial_files))
}

/// `POST /dp/v1/orgs/{org}/session-checks`: whether the create with this
/// body would be taken, changing nothing (no placement, no session). The
/// control plane asks before it moves a v1 session (`moves.rs`), so a session
/// the data plane would refuse stays on v1, untouched, instead of being
/// switched and left closed.
async fn org_session_check(
    State(gateway): State<Arc<Gateway>>,
    Path(org): Path<String>,
    Json(body): Json<OrgSession>,
) -> Result<StatusCode, ApiError> {
    let (package, _) = prepared(&gateway, &org, &body).await?;
    // What `create_running` refuses before it places the session.
    crate::host::package(&package)
        .map_err(|error| (StatusCode::BAD_REQUEST, format!("agent: {error}")))?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /dp/v1/orgs/{org}/sessions`: the control plane creating an org's
/// session (its `POST /v1/sessions` for an org on a data plane).
async fn org_session(
    State(gateway): State<Arc<Gateway>>,
    Path(org): Path<String>,
    Json(body): Json<OrgSession>,
) -> Result<(StatusCode, Json<serde_json::Value>), ApiError> {
    let (package, initial_files) = prepared(&gateway, &org, &body).await?;
    let created = gateway
        .create_running(
            package,
            None,
            Some(body.id),
            Some(org),
            Some(body.agent_ref),
            crate::gateway::Joining {
                memory: body.memory,
                servers: body.servers,
                importing: body.importing,
                subagent: None,
                owner: body.owner,
                ..Default::default()
            },
        )
        .await?;
    if !initial_files.is_empty() {
        let seed = crate::api_files::FsOp::Seed {
            files: initial_files,
        };
        let seed = serde_json::to_value(seed)
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        let reply = gateway.session_command(body.id, "fs", &seed).await?;
        if let Ok(crate::api_files::FsResult::Failed { status, message }) =
            serde_json::from_value(reply)
        {
            return Err((
                StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_REQUEST),
                message,
            ));
        }
    }
    Ok((StatusCode::CREATED, Json(created)))
}

/// The org's session `session`, or 404.
async fn owned_session(
    gateway: &Gateway,
    org: &str,
    session: &str,
) -> Result<everruns_contracts::typed_id::SessionId, ApiError> {
    let session = everruns_contracts::typed_id::SessionId::parse(session)
        .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    // THREAT[TM-TENANT]: the link authenticates the control plane, not the
    // org; a session of another org reads as missing.
    if gateway.session_tenant(session).await?.as_deref() != Some(org) {
        return Err((StatusCode::NOT_FOUND, "session not found".into()));
    }
    Ok(session)
}

/// `POST /dp/v1/orgs/{org}/sessions/{session}/{command}`: one of
/// a declared session command
/// ([`everruns_contracts::session_commands::SESSION_COMMANDS`]) on one of
/// the org's sessions. The shard checks each body.
async fn org_session_command(
    State(gateway): State<Arc<Gateway>>,
    Path((org, session, command)): Path<(String, String, String)>,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<serde_json::Value>, ApiError> {
    if session_commands::find(Kind::Command, &command).is_none() {
        return Err((
            StatusCode::NOT_FOUND,
            format!("no session command {command}"),
        ));
    }
    let session = owned_session(&gateway, &org, &session).await?;
    if command == session_commands::STORAGE_BATCH.name {
        return crate::gateway_storage_batch::apply(&gateway, session, body)
            .await
            .map(Json);
    }
    let body = if command == session_commands::DEFINITION.name {
        redefinition(&gateway, &org, session, body).await?
    } else {
        body
    };
    Ok(Json(
        gateway.session_command(session, &command, &body).await?,
    ))
}

async fn org_session_storage_batch(
    State(gateway): State<Arc<Gateway>>,
    Path((org, session)): Path<(String, String)>,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let session = owned_session(&gateway, &org, &session).await?;
    crate::gateway_storage_batch::apply(&gateway, session, body)
        .await
        .map(Json)
}

/// The `definition` command's body for the shard: the control plane sends
/// what a create of the session would (its agent, its own declaration, its
/// sandbox), prepared and checked as the create is, so a session runs the
/// same package whether it was created or redefined.
async fn redefinition(
    gateway: &Gateway,
    org: &str,
    session: everruns_contracts::typed_id::SessionId,
    mut body: serde_json::Value,
) -> Result<serde_json::Value, ApiError> {
    body["id"] = serde_json::json!(session);
    let body: OrgSession = serde_json::from_value(body)
        .map_err(|e| (StatusCode::BAD_REQUEST, format!("definition: {e}")))?;
    let (package, _) = prepared(gateway, org, &body).await?;
    crate::host::package(&package)
        .map_err(|error| (StatusCode::BAD_REQUEST, format!("agent: {error}")))?;
    Ok(serde_json::json!({ "definition": package }))
}

/// `GET /dp/v1/orgs/{org}/sessions/{session}/{read}`: one of
/// a declared session read on one of the org's sessions (step 11.6).
async fn org_session_read(
    State(gateway): State<Arc<Gateway>>,
    Path((org, session, read)): Path<(String, String, String)>,
    axum::extract::RawQuery(raw): axum::extract::RawQuery,
) -> Result<Json<serde_json::Value>, ApiError> {
    if session_commands::find(Kind::Read, &read).is_none() {
        return Err((StatusCode::NOT_FOUND, format!("no session read {read}")));
    }
    let session = owned_session(&gateway, &org, &session).await?;
    Ok(Json(
        crate::gateway_reads::read(&gateway, session, &read, raw.as_deref()).await?,
    ))
}

/// `GET /dp/v1/orgs/{org}/sessions/{session}/sse`: the session's live
/// stream for the control plane (a channel delivering a reply, step 11.5),
/// in the shape the console's stream has.
async fn org_session_sse(
    State(gateway): State<Arc<Gateway>>,
    Path((org, session)): Path<(String, String)>,
    axum::extract::RawQuery(raw): axum::extract::RawQuery,
) -> Result<axum::response::Response, ApiError> {
    let id = owned_session(&gateway, &org, &session).await?;
    crate::gateway_sse::stream(&gateway, &id.to_string(), raw.as_deref()).await
}

/// `definition` running the pinned sandbox `entry`: it replaces the
/// agent's other compute (a shell, the workspace's own file tools), as the
/// platform's workers apply a managed sandbox.
pub(crate) fn with_capability(definition: &mut serde_json::Value, entry: serde_json::Value) {
    if !definition["capabilities"].is_array() {
        definition["capabilities"] = serde_json::json!([]);
    }
    if let Some(capabilities) = definition["capabilities"].as_array_mut() {
        capabilities.retain(|c| {
            let id = c["ref"].as_str().or_else(|| c.as_str()).unwrap_or_default();
            !crate::sandbox::REPLACED.contains(&id)
        });
        capabilities.push(entry);
    }
}

async fn position(
    State(gateway): State<Arc<Gateway>>,
    Path(org): Path<String>,
) -> Result<Json<ConfigPosition>, ApiError> {
    let directory = gateway.directory_shard()?;
    Ok(Json(
        gateway
            .call(directory, &format!("/shard/orgs/{org}/config"), None)
            .await?,
    ))
}

impl Gateway {
    /// `org`'s current revision of `agent`.
    /// The org's agent whose card names the host's agent `agent`, if any.
    pub async fn catalog_agent(
        &self,
        org: &str,
        agent: &str,
    ) -> Result<Option<AgentDefinition>, ApiError> {
        let directory = self.directory_shard()?;
        self.call(
            directory,
            &format!("/shard/orgs/{org}/catalog/agents/{agent}"),
            None,
        )
        .await
    }

    /// The host's harness `harness`, as the org's catalog carries it.
    pub async fn catalog_harness(
        &self,
        org: &str,
        harness: &str,
    ) -> Result<Option<serde_json::Value>, ApiError> {
        let directory = self.directory_shard()?;
        self.call(
            directory,
            &format!("/shard/orgs/{org}/catalog/harnesses/{harness}"),
            None,
        )
        .await
    }

    pub async fn agent_revision(
        &self,
        org: &str,
        agent: &str,
    ) -> Result<AgentDefinition, ApiError> {
        let directory = self.directory_shard()?;
        let found: Option<AgentDefinition> = self
            .call(
                directory,
                &format!("/shard/orgs/{org}/agents/{agent}"),
                None,
            )
            .await?;
        found.ok_or((
            StatusCode::NOT_FOUND,
            format!("org {org} has no agent {agent}"),
        ))
    }
}

fn leader_only(node: &Node) -> Result<(), ApiError> {
    if node.is_leader() {
        Ok(())
    } else {
        Err((StatusCode::SERVICE_UNAVAILABLE, "not the leader".into()))
    }
}

async fn shard_position(
    State(node): State<Arc<Node>>,
    Path(org): Path<String>,
) -> Result<Json<ConfigPosition>, ApiError> {
    leader_only(&node)?;
    let state = node.shared.state.read();
    Ok(Json(
        state
            .orgs
            .orgs
            .get(&org)
            .map(|c| ConfigPosition {
                epoch: c.epoch,
                applied_version: c.applied_version,
            })
            .unwrap_or_default(),
    ))
}

async fn shard_agent(
    State(node): State<Arc<Node>>,
    Path((org, agent)): Path<(String, String)>,
) -> Result<Json<Option<AgentDefinition>>, ApiError> {
    leader_only(&node)?;
    let state = node.shared.state.read();
    Ok(Json(
        state
            .orgs
            .orgs
            .get(&org)
            .and_then(|c| c.agents.get(&agent))
            .cloned(),
    ))
}

/// The org's agent whose card names the host's agent `agent` (parity gap
/// 9): the agent on its own harness.
async fn shard_catalog_agent(
    State(node): State<Arc<Node>>,
    Path((org, agent)): Path<(String, String)>,
) -> Result<Json<Option<AgentDefinition>>, ApiError> {
    leader_only(&node)?;
    let state = node.shared.state.read();
    Ok(Json(state.orgs.orgs.get(&org).and_then(|c| {
        c.agents
            .values()
            .find(|a| a.card.as_ref().is_some_and(|card| card.agent_id == agent))
            .cloned()
    })))
}

/// The host's harness `harness` as a card of one of the org's agents
/// carries it, inheritance resolved.
async fn shard_catalog_harness(
    State(node): State<Arc<Node>>,
    Path((org, harness)): Path<(String, String)>,
) -> Result<Json<Option<serde_json::Value>>, ApiError> {
    leader_only(&node)?;
    let state = node.shared.state.read();
    Ok(Json(state.orgs.orgs.get(&org).and_then(|c| {
        c.agents
            .values()
            .filter_map(|a| a.card.as_ref())
            .find(|card| card.harness_id == harness)
            .map(|card| card.harness.clone())
    })))
}

// ------------------------------------------------------------ org admin

fn gateway_of(node: &Node) -> Result<Arc<Gateway>, ApiError> {
    node.gateway
        .get()
        .cloned()
        .ok_or((StatusCode::SERVICE_UNAVAILABLE, "starting".into()))
}

/// Propose `command` for `org` in the directory shard.
async fn admin(node: &Node, org: String, command: AdminCommand) -> Result<CommandAck, ApiError> {
    let gateway = gateway_of(node)?;
    let directory = gateway.directory_shard()?;
    let command = Command::Admin {
        org,
        command,
        now_ms: now_ms(),
    };
    match gateway.propose(directory, &command).await? {
        Response::Value { value } => serde_json::from_value(value)
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string())),
        other => Err((StatusCode::CONFLICT, format!("{other:?}"))),
    }
}

async fn enable(
    State(node): State<Arc<Node>>,
    Path(org): Path<String>,
    Json(body): Json<OrgEnable>,
) -> Result<Json<CommandAck>, ApiError> {
    admin(&node, org, AdminCommand::Enable(body))
        .await
        .map(Json)
}

async fn set_state(
    State(node): State<Arc<Node>>,
    Path(org): Path<String>,
    Json(body): Json<OrgStateCommand>,
) -> Result<Json<CommandAck>, ApiError> {
    admin(&node, org, AdminCommand::State(body)).await.map(Json)
}

async fn delete(
    State(node): State<Arc<Node>>,
    Path(org): Path<String>,
    Json(body): Json<OrgDelete>,
) -> Result<Json<CommandAck>, ApiError> {
    admin(&node, org, AdminCommand::Delete(body))
        .await
        .map(Json)
}

async fn export(
    State(node): State<Arc<Node>>,
    Path(org): Path<String>,
    Json(body): Json<OrgExport>,
) -> Result<Json<CommandAck>, ApiError> {
    let gateway = gateway_of(&node)?;
    let directory = gateway.directory_shard()?;
    let before: Option<CommandStatus> = gateway
        .call(
            directory,
            &format!("/shard/orgs/{org}/commands/{}", body.command_id),
            None,
        )
        .await?;
    let ack = admin(&node, org.clone(), AdminCommand::Export(body.clone())).await?;
    // Only the call that started the command runs it; a retried one
    // (already recorded) only gets the acknowledgement again.
    if ack.accepted && before.is_none() {
        let store = node.cfg.store.clone();
        tokio::spawn(async move {
            let status = match write_export(
                gateway.clone(),
                store.clone(),
                org.clone(),
                body.export_id.clone(),
            )
            .await
            {
                Ok(()) => CommandStatus {
                    command_id: body.command_id.clone(),
                    state: "done".into(),
                    progress: Some(1.0),
                    error: None,
                },
                Err(error) => CommandStatus {
                    command_id: body.command_id.clone(),
                    state: "failed".into(),
                    progress: None,
                    error: Some(format!("{error:?}")),
                },
            };
            let command = Command::Admin {
                org,
                command: AdminCommand::Progress(status),
                now_ms: now_ms(),
            };
            if let Err(error) = gateway.propose(directory, &command).await {
                tracing::warn!(?error, "export status not recorded");
            }
        });
    }
    Ok(Json(ack))
}

/// One session in an export.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct ExportedSession {
    pub session: everruns_contracts::typed_id::SessionId,
    pub events: Vec<everruns_core::events::Event>,
}

#[derive(serde::Deserialize)]
struct OrgSessionIdsQuery {
    after: Option<String>,
    #[serde(default = "org_session_page_limit")]
    limit: usize,
}

fn org_session_page_limit() -> usize {
    128
}

#[derive(serde::Serialize, serde::Deserialize)]
struct OrgSessionIdsPage {
    sessions: Vec<everruns_contracts::typed_id::SessionId>,
    next_cursor: Option<String>,
}

fn page_org_session_ids(
    ids: impl IntoIterator<Item = everruns_contracts::typed_id::SessionId>,
    after: Option<&str>,
    limit: usize,
) -> OrgSessionIdsPage {
    let mut page = std::collections::BTreeMap::new();
    let mut more = false;
    for id in ids {
        let key = id.to_string();
        if after.is_some_and(|after| key.as_str() <= after) {
            continue;
        }
        page.insert(key, id);
        if page.len() > limit {
            page.pop_last();
            more = true;
        }
    }
    let next_cursor = more
        .then(|| page.last_key_value().map(|(id, _)| id.clone()))
        .flatten();
    OrgSessionIdsPage {
        sessions: page.into_values().collect(),
        next_cursor,
    }
}

#[cfg(test)]
mod export_page_tests {
    use super::*;

    #[test]
    fn session_id_pages_cover_each_session_once() {
        let ids: Vec<_> = (0..300)
            .map(|_| everruns_contracts::typed_id::SessionId::new())
            .collect();
        let mut seen = std::collections::HashSet::new();
        let mut cursor = None;
        loop {
            let page = page_org_session_ids(ids.clone(), cursor.as_deref(), 128);
            assert!(page.sessions.len() <= 128);
            for id in page.sessions {
                assert!(seen.insert(id));
            }
            match page.next_cursor {
                Some(next) => cursor = Some(next),
                None => break,
            }
        }
        assert_eq!(seen.len(), ids.len());
    }
}

/// A bounded page of an org's session ids. Export reads each session's
/// events through the byte-bounded event-page route, not this listing.
async fn shard_org_session_ids(
    State(node): State<Arc<Node>>,
    Path(org): Path<String>,
    Query(query): Query<OrgSessionIdsQuery>,
) -> Result<Json<OrgSessionIdsPage>, ApiError> {
    leader_only(&node)?;
    let after = query
        .after
        .as_deref()
        .map(everruns_contracts::typed_id::SessionId::parse)
        .transpose()
        .map_err(|error| (StatusCode::BAD_REQUEST, error.to_string()))?
        .map(|id| id.to_string());
    let limit = query.limit.clamp(1, 128);
    let state = node.shared.state.read();
    let ids = state
        .sessions
        .iter()
        .filter(|(_, session)| session.tenant.as_deref() == Some(org.as_str()))
        .map(|(id, _)| *id);
    Ok(Json(page_org_session_ids(ids, after.as_deref(), limit)))
}

async fn write_export(
    gateway: Arc<Gateway>,
    store: crate::store::Store,
    org: String,
    export_id: String,
) -> anyhow::Result<()> {
    let runtime = tokio::runtime::Handle::current();
    tokio::task::spawn_blocking(move || {
        write_export_blocking(&runtime, &gateway, &store, &org, &export_id)
    })
    .await?
}

/// Export uses one blocking worker for tar/zstd and disk I/O. The worker
/// enters the async runtime only for bounded shard pages and the multipart
/// upload; it never holds the whole org or archive in memory.
fn write_export_blocking(
    runtime: &tokio::runtime::Handle,
    gateway: &Gateway,
    store: &crate::store::Store,
    org: &str,
    export_id: &str,
) -> anyhow::Result<()> {
    use std::io::{Seek, Write};

    let topology = gateway.topology().map_err(|(_, e)| anyhow::anyhow!(e))?;
    let directory = topology.directory_shard;
    let config: Option<serde_json::Value> = runtime
        .block_on(gateway.call(directory, &format!("/shard/orgs/{org}/full"), None))
        .map_err(|(_, e)| anyhow::anyhow!(e))?;
    let compressed = tempfile::tempfile()?;
    let mut tar = tar::Builder::new(zstd::Encoder::new(compressed, 3)?);
    let config_bytes = serde_json::to_vec(&config)?;
    let mut header = tar::Header::new_gnu();
    header.set_size(config_bytes.len() as u64);
    header.set_mode(0o644);
    header.set_cksum();
    tar.append_data(&mut header, "config.json", config_bytes.as_slice())?;
    for shard in topology.shards.keys() {
        let mut cursor: Option<String> = None;
        loop {
            let path = match &cursor {
                Some(cursor) => format!("/shard/orgs/{org}/session-ids?after={cursor}"),
                None => format!("/shard/orgs/{org}/session-ids"),
            };
            let page: OrgSessionIdsPage = match runtime.block_on(gateway.call(*shard, &path, None))
            {
                Ok(page) => page,
                Err((_, error)) if cursor.is_none() && error.contains("404 Not Found") => {
                    // Older shard binaries have only the full-session route.
                    // Keep exports working during a rolling upgrade; once
                    // every shard is new, the path above stays bounded.
                    tracing::warn!(shard = *shard, "org export using legacy session read");
                    let sessions: Vec<ExportedSession> = runtime
                        .block_on(gateway.call(
                            *shard,
                            &format!("/shard/orgs/{org}/sessions"),
                            None,
                        ))
                        .map_err(|(_, e)| anyhow::anyhow!(e))?;
                    for session in sessions {
                        let bytes = serde_json::to_vec(&session.events)?;
                        let mut header = tar::Header::new_gnu();
                        header.set_size(bytes.len() as u64);
                        header.set_mode(0o644);
                        header.set_cksum();
                        tar.append_data(
                            &mut header,
                            format!("sessions/{}.json", session.session),
                            bytes.as_slice(),
                        )?;
                    }
                    break;
                }
                Err((_, error)) => return Err(anyhow::anyhow!(error)),
            };
            for session in page.sessions {
                let view: crate::api::Lookup<crate::api::SessionView> = runtime
                    .block_on(gateway.call(*shard, &format!("/shard/sessions/{session}"), None))
                    .map_err(|(_, e)| anyhow::anyhow!(e))?;
                let crate::api::Lookup::Here(view) = view else {
                    anyhow::bail!("session {session} moved during org export");
                };
                let to = view.last_sequence;
                let mut events_file = tempfile::tempfile()?;
                events_file.write_all(b"[")?;
                let mut after = 0;
                let mut first = true;
                loop {
                    let path =
                        format!("/shard/sessions/{session}/events/page?after={after}&to={to}");
                    let reply: crate::api::Lookup<crate::event_pages::EventPage> = runtime
                        .block_on(gateway.call(*shard, &path, None))
                        .map_err(|(_, e)| anyhow::anyhow!(e))?;
                    let crate::api::Lookup::Here(events) = reply else {
                        anyhow::bail!("session {session} moved during org export");
                    };
                    let last = events.events.last().and_then(|event| event.sequence);
                    for event in events.events {
                        if !first {
                            events_file.write_all(b",")?;
                        }
                        serde_json::to_writer(&mut events_file, &event)?;
                        first = false;
                    }
                    if !events.more {
                        anyhow::ensure!(
                            last.unwrap_or(after) >= to,
                            "event page for {session} ended before sequence {to}"
                        );
                        break;
                    }
                    anyhow::ensure!(
                        last.is_some_and(|last| last > after),
                        "event page for {session} did not advance"
                    );
                    after = last.unwrap_or(after);
                }
                events_file.write_all(b"]")?;
                let len = events_file.stream_position()?;
                events_file.rewind()?;
                let mut header = tar::Header::new_gnu();
                header.set_size(len);
                header.set_mode(0o644);
                header.set_cksum();
                tar.append_data(
                    &mut header,
                    format!("sessions/{session}.json"),
                    &mut events_file,
                )?;
            }
            match page.next_cursor {
                Some(next) if cursor.as_ref() != Some(&next) => cursor = Some(next),
                Some(_) => anyhow::bail!("org session page did not advance"),
                None => break,
            }
        }
    }
    let mut compressed = tar.into_inner()?.finish()?;
    compressed.rewind()?;
    runtime.block_on(store.put_object_file(
        &format!("orgs/{org}/exports/{export_id}.tar.zst"),
        tokio::fs::File::from_std(compressed),
    ))
}

async fn command_status(
    State(node): State<Arc<Node>>,
    Path((org, command)): Path<(String, String)>,
) -> Result<Json<CommandStatus>, ApiError> {
    let gateway = gateway_of(&node)?;
    let directory = gateway.directory_shard()?;
    let status: Option<CommandStatus> = gateway
        .call(
            directory,
            &format!("/shard/orgs/{org}/commands/{command}"),
            None,
        )
        .await?;
    status
        .map(Json)
        .ok_or((StatusCode::NOT_FOUND, format!("no command {command}")))
}

async fn unknown(
    State(node): State<Arc<Node>>,
    Path(org): Path<String>,
    Json(known): Json<ConfigKnown>,
) -> Result<Json<ConfigDiff>, ApiError> {
    let gateway = gateway_of(&node)?;
    let directory = gateway.directory_shard()?;
    let body =
        serde_json::to_value(&known).map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(Json(
        gateway
            .call(directory, &format!("/shard/orgs/{org}/diff"), Some(&body))
            .await?,
    ))
}

/// `GET /dp/v1/orgs/{org}/config/leftovers`: what a restored control
/// plane's first snapshot lacked (`control::OrgConfig::leftovers`).
async fn leftovers(
    State(node): State<Arc<Node>>,
    Path(org): Path<String>,
) -> Result<Json<Option<ConfigLeftovers>>, ApiError> {
    let gateway = gateway_of(&node)?;
    let directory = gateway.directory_shard()?;
    Ok(Json(
        gateway
            .call(directory, &format!("/shard/orgs/{org}/leftovers"), None)
            .await?,
    ))
}

/// `POST /dp/v1/orgs/{org}/config/leftovers`: forget them (the control
/// plane either sent them again as config or dropped them).
async fn clear_leftovers(
    State(node): State<Arc<Node>>,
    Path(org): Path<String>,
    Json(body): Json<ClearLeftovers>,
) -> Result<Json<CommandAck>, ApiError> {
    admin(&node, org, AdminCommand::ClearLeftovers(body))
        .await
        .map(Json)
}

async fn shard_leftovers(
    State(node): State<Arc<Node>>,
    Path(org): Path<String>,
) -> Result<Json<Option<ConfigLeftovers>>, ApiError> {
    leader_only(&node)?;
    let state = node.shared.state.read();
    Ok(Json(
        state.orgs.orgs.get(&org).and_then(|c| c.leftovers.clone()),
    ))
}

/// A bounded local applied snapshot, not the directory's desired policy.
/// Poll each replica when qualifying propagation; this read never finalizes,
/// proposes or waits for a leader's read index. The enclosing node listener
/// applies its existing private fleet-token check to every /shard route.
async fn shard_taps(
    State(node): State<Arc<Node>>,
    Path(org): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    if org.len() > 1024 {
        return Err((
            StatusCode::BAD_REQUEST,
            "organization id exceeds diagnostic bound".into(),
        ));
    }
    let state = node.shared.state.read();
    let types = applied_tap_types(&state, &org)?;
    Ok(Json(
        serde_json::json!({"shard":node.cfg.shard,"node":node.cfg.node_id,
        "applied":state.last_applied.map_or(0,|id|id.index),"types":types}),
    ))
}

fn applied_tap_types(state: &crate::state::ShardState, org: &str) -> Result<Vec<String>, ApiError> {
    let types = state
        .orgs
        .taps
        .get(org)
        .map(Vec::as_slice)
        .unwrap_or_default();
    // THREAT[TM-DOS-064]: do not clone arbitrary authenticated config payloads.
    // Refusal changes no policy and emits no incomplete readiness snapshot.
    if types.len() > 256
        || types
            .iter()
            .try_fold(0usize, |bytes, name| bytes.checked_add(name.len()))
            .is_none_or(|bytes| bytes > 64 * 1024)
    {
        return Err((
            StatusCode::PAYLOAD_TOO_LARGE,
            "applied tap snapshot exceeds diagnostic bounds".into(),
        ));
    }
    Ok(types.to_vec())
}

#[cfg(test)]
mod applied_tap_tests {
    use super::*;

    #[test]
    fn desired_policy_does_not_masquerade_as_applied_taps_or_leak_other_orgs() {
        let mut state = crate::state::ShardState::default();
        let mut config = crate::control::OrgConfig::default();
        config.policy.events = vec!["turn.completed".into()];
        state.orgs.orgs.insert("org-a".into(), config);
        state
            .orgs
            .taps
            .insert("org-b".into(), vec!["tool.completed".into()]);
        assert!(applied_tap_types(&state, "org-a").unwrap().is_empty());
        state
            .orgs
            .taps
            .insert("org-a".into(), vec!["turn.completed".into()]);
        assert_eq!(
            applied_tap_types(&state, "org-a").unwrap(),
            vec!["turn.completed"]
        );
        assert!(applied_tap_types(&state, "missing").unwrap().is_empty());
    }

    #[test]
    fn oversized_applied_policies_are_refused_without_a_partial_snapshot() {
        let mut state = crate::state::ShardState::default();
        for types in [vec!["x".to_owned(); 257], vec!["x".repeat(64 * 1024 + 1)]] {
            state.orgs.taps.insert("org-a".into(), types);
            assert_eq!(
                applied_tap_types(&state, "org-a").unwrap_err().0,
                StatusCode::PAYLOAD_TOO_LARGE
            );
        }
    }
}

/// `org`'s whole config without its data key (an export).
async fn shard_full(
    State(node): State<Arc<Node>>,
    Path(org): Path<String>,
) -> Result<Json<Option<crate::control::OrgConfig>>, ApiError> {
    leader_only(&node)?;
    let state = node.shared.state.read();
    Ok(Json(state.orgs.orgs.get(&org).cloned().map(|mut c| {
        c.data_key = None;
        c
    })))
}

async fn shard_command(
    State(node): State<Arc<Node>>,
    Path((org, command)): Path<(String, String)>,
) -> Result<Json<Option<CommandStatus>>, ApiError> {
    leader_only(&node)?;
    let state = node.shared.state.read();
    Ok(Json(
        state
            .orgs
            .orgs
            .get(&org)
            .and_then(|c| c.command(&command))
            .cloned(),
    ))
}

async fn shard_diff(
    State(node): State<Arc<Node>>,
    Path(org): Path<String>,
    Json(known): Json<ConfigKnown>,
) -> Result<Json<ConfigDiff>, ApiError> {
    leader_only(&node)?;
    let state = node.shared.state.read();
    Ok(Json(
        state
            .orgs
            .orgs
            .get(&org)
            .map(|c| c.diff(&known))
            .unwrap_or_default(),
    ))
}

/// A sealed secret and the org's wrapped data key: what an executor needs
/// to unseal it in memory.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SecretForExecutor {
    pub secret: SealedSecret,
    pub data_key: crate::control::WrappedKey,
}

impl SecretForExecutor {
    /// Open the secret in memory with the data plane's key.
    pub fn open(
        &self,
        org: &str,
        dp_key: &everruns_contracts::dataplane_seal::Key,
    ) -> Result<Vec<u8>, everruns_contracts::dataplane_seal::SealError> {
        use everruns_contracts::dataplane_seal::{SealError, unseal, unwrap_data_key};
        if self.secret.data_key_id != self.data_key.data_key_id {
            return Err(SealError(format!(
                "the secret is sealed under {}, the org's key is {}",
                self.secret.data_key_id, self.data_key.data_key_id
            )));
        }
        let key = unwrap_data_key(
            dp_key,
            org,
            &self.data_key.data_key_id,
            &self.data_key.wrapped,
        )?;
        unseal(&key, org, &self.secret)
    }
}

async fn shard_secret(
    State(node): State<Arc<Node>>,
    Path((org, secret)): Path<(String, String)>,
) -> Result<Json<Option<SecretForExecutor>>, ApiError> {
    leader_only(&node)?;
    let state = node.shared.state.read();
    Ok(Json(state.orgs.orgs.get(&org).and_then(|c| {
        Some(SecretForExecutor {
            secret: c.secrets.get(&secret)?.clone(),
            data_key: c.data_key.clone()?,
        })
    })))
}

/// `org`'s data key, wrapped under the data plane's key: what an executor
/// seals and opens the org's session secrets with (`session_secrets.rs`).
async fn shard_data_key(
    State(node): State<Arc<Node>>,
    Path(org): Path<String>,
) -> Result<Json<Option<crate::control::WrappedKey>>, ApiError> {
    leader_only(&node)?;
    let state = node.shared.state.read();
    Ok(Json(
        state.orgs.orgs.get(&org).and_then(|c| c.data_key.clone()),
    ))
}

/// `org`'s connection, for the executor that runs a turn needing it (its
/// token stays sealed: the executor opens it with `secrets`).
async fn shard_connection(
    State(node): State<Arc<Node>>,
    Path((org, connection)): Path<(String, String)>,
) -> Result<Json<Option<everruns_contracts::dataplane::Connection>>, ApiError> {
    leader_only(&node)?;
    let state = node.shared.state.read();
    Ok(Json(
        state
            .orgs
            .orgs
            .get(&org)
            .and_then(|c| c.connections.get(&connection).cloned()),
    ))
}

/// Every session of `org` in this shard, with its full log (an export).
async fn shard_org_sessions(
    State(node): State<Arc<Node>>,
    Path(org): Path<String>,
) -> Result<Json<Vec<ExportedSession>>, ApiError> {
    leader_only(&node)?;
    let ids: Vec<everruns_contracts::typed_id::SessionId> = {
        let state = node.shared.state.read();
        state
            .sessions
            .iter()
            .filter(|(_, s)| s.tenant.as_deref() == Some(org.as_str()))
            .map(|(id, _)| *id)
            .collect()
    };
    let mut out = Vec::with_capacity(ids.len());
    for session in ids {
        match node.shared.read_events(session, 0).await {
            Some(Ok(mut events)) => {
                node.shared
                    .resolved(session, &mut events)
                    .await
                    .map_err(|error| (StatusCode::SERVICE_UNAVAILABLE, error.to_string()))?;
                out.push(ExportedSession { session, events })
            }
            Some(Err(error)) => {
                return Err((StatusCode::SERVICE_UNAVAILABLE, error.to_string()));
            }
            // Moved away since the listing: its new shard exports it.
            None => {}
        }
    }
    Ok(Json(out))
}

/// The tenants that may not start turns; shard leaders and executors poll
/// it (see `tenants.rs`).
async fn shard_tenants(
    State(node): State<Arc<Node>>,
) -> Result<Json<crate::tenants::Tenants>, ApiError> {
    leader_only(&node)?;
    let state = node.shared.state.read();
    Ok(Json(crate::tenants::Tenants {
        stopped: state.orgs.stopped(),
        taps: state.orgs.policy_taps(),
        limits: state.orgs.turn_limits(),
    }))
}

#[cfg(test)]
mod session_definition_tests {
    use super::*;

    /// The shape prod's control plane sent for main-ci-watcher with a
    /// session model override: an OAuth MCP server named by its provider id.
    fn with_oauth_server() -> serde_json::Value {
        serde_json::json!({
            "schema_version": 1,
            "name": "main-ci-watcher",
            "instructions": "Watch CI.",
            "mcp_servers": {
                "visti": {
                    "type": "http",
                    "url": "https://visti.sh/mcp",
                    "actsAs": "service",
                    "auth_mode": "oauth",
                    "oauth_provider_id": "mcp_oauth_01a1220d-12a2-739e-af2a-d5fdfb64c7d5"
                }
            }
        })
    }

    #[test]
    fn a_control_plane_declaration_naming_an_oauth_grant_is_accepted() {
        let definition = with_oauth_server();
        // The import rules refuse it; that is what the route used to apply.
        assert!(
            everruns::hosting::RuntimeAgent::new(definition.clone())
                .validate()
                .is_err()
        );
        assert_eq!(session_definition(definition.clone()).unwrap(), definition);
    }

    /// A gateway whose only shard nobody listens on: anything that reaches
    /// a shard fails.
    fn unreachable_gateway() -> (Arc<Gateway>, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("topology.json");
        let topology = crate::cluster::Topology {
            directory_shard: 0,
            shards: std::collections::BTreeMap::from([(
                0,
                std::collections::BTreeMap::from([(1, "127.0.0.1:1".to_owned())]),
            )]),
        };
        std::fs::write(&path, serde_json::to_vec(&topology).unwrap()).unwrap();
        (Gateway::new(crate::cluster::TopologySource { path }), dir)
    }

    fn check_body(definition: serde_json::Value) -> OrgSession {
        serde_json::from_value(serde_json::json!({
            "id": everruns_contracts::typed_id::SessionId::new(),
            "agent_ref": "agent_main-ci-watcher",
            "definition": definition,
            "importing": true,
        }))
        .unwrap()
    }

    #[tokio::test]
    async fn a_check_answers_without_placing_or_creating_the_session() {
        let (gateway, _dir) = unreachable_gateway();
        // No shard answers, so a check that tried to place or create would
        // fail rather than pass.
        let status = org_session_check(
            State(gateway.clone()),
            Path("org_1".into()),
            Json(check_body(with_oauth_server())),
        )
        .await
        .unwrap();
        assert_eq!(status, StatusCode::NO_CONTENT);

        let mut bad = with_oauth_server();
        bad["mcp_servers"]["visti"]["password"] = serde_json::json!("x");
        let (status, message) =
            org_session_check(State(gateway), Path("org_1".into()), Json(check_body(bad)))
                .await
                .unwrap_err();
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(message.starts_with("definition: "), "{message}");
    }

    #[test]
    fn an_unreadable_declaration_is_still_refused() {
        let mut definition = with_oauth_server();
        definition["mcp_servers"]["visti"]["password"] = serde_json::json!("x");
        let (status, message) = session_definition(definition).unwrap_err();
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(message.starts_with("definition: "), "{message}");
    }
}

/// Whole typed runtime policy; never decoded from a connection identifier.
async fn shard_runtime_policy(
    State(node): State<Arc<Node>>,
    Path(org): Path<String>,
) -> Result<Json<Option<everruns_contracts::runtime::runtime_policy::RuntimePolicy>>, ApiError> {
    leader_only(&node)?;
    Ok(Json(
        node.shared
            .state
            .read()
            .orgs
            .orgs
            .get(&org)
            .and_then(|config| config.runtime_policy.clone()),
    ))
}
