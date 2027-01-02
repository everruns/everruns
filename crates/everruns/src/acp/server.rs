//! Connection handling: requests in, session state, teardown.
//!
//! The agent reads newline-delimited JSON-RPC 2.0 messages from a client
//! through the official SDK and drives the host's sessions in response.
//! [`serve`] takes byte streams, so a program wires it to stdin and stdout
//! while tests use in-memory pipes.
//!
//! Concurrency: the SDK serialises outbound lines, dispatches typed requests
//! and correlates responses. `session/prompt` runs in its own task, so
//! `session/cancel` keeps flowing while a turn is in progress.

use everruns_contracts::error_causes::WithCauses as _;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex};

#[cfg(feature = "acp-v2")]
use agent_client_protocol::ConnectTo;
use agent_client_protocol::v1::ConnectionTo;
use agent_client_protocol::{Agent, Client, Lines};
use everruns_core::{McpServerTransportType, ScopedMcpServer, ScopedMcpServers};
use futures::{AsyncBufReadExt, AsyncWriteExt};
use serde_json::Value;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{oneshot, watch};
use tokio::task::JoinHandle;
use tokio_util::compat::{TokioAsyncReadCompatExt, TokioAsyncWriteCompatExt};

#[cfg(feature = "builtins")]
use super::approvals::AcpApprover;
use super::bridge::Translator;
use super::client::{ClientHandle, Peer, PeerLink};
use super::commands::{self, AcpCommand};
use super::host::{
    AcpHost, AcpSession, ClientInfo, ClientSystemPrompt, OpenError, OpenSession, ToolObserver,
    WakeSource,
};
use super::protocol::{
    self, AgentCapabilities, AuthenticateParams, AuthenticateResult, ConfigOptionUpdate,
    CurrentModeUpdate, Implementation, InitializeParams, InitializeResult, LoadSessionParams,
    LoadSessionResult, McpCapabilities, McpServer, NewSessionParams, NewSessionResult,
    PromptCapabilities, PromptParams, PromptResult, SessionConfigOption, SessionUpdate,
    SetSessionConfigOptionRequest, SetSessionConfigOptionResponse, SetSessionModeParams,
    SetSessionModeResult,
};
use super::questions::AcpQuestions;
use super::{internal_error, invalid_params, turn};
use crate::SessionId;

mod children;
pub(super) mod history;
mod presentation;
use agent_client_protocol::v1::schema as wire;
pub(super) use presentation::Features;
use presentation::Presentation;
type Result<T> = std::result::Result<T, agent_client_protocol::Error>;

/// What a v2 client adds to a session beyond v1.
#[derive(Default)]
pub(super) struct Extras {
    pub tool_observer: Option<ToolObserver>,
    pub system_prompt: Option<ClientSystemPrompt>,
    pub additional_directories: Vec<PathBuf>,
}

/// State of one open session.
pub(super) struct Live {
    pub acp_id: String,
    pub view: Arc<Presentation>,
    cursors: Mutex<HashMap<String, String>>,
    children: tokio::sync::Mutex<HashMap<String, children::Child>>,
    pub host: Arc<dyn AcpSession>,
    pub commands: Mutex<Vec<AcpCommand>>,
    /// Armed for the duration of each prompt.
    cancel: Mutex<Option<oneshot::Sender<()>>>,
    /// The mode the client last heard of. Compared after each turn, so a mode
    /// changed by a tool or a command reaches the client's picker.
    last_mode: Mutex<Option<String>>,
    /// The options the client last received. `None` until the response to
    /// `session/new` is out, so nothing is reported before it.
    pub last_config_options: Mutex<Option<Vec<SessionConfigOption>>>,
    /// Serializes turns: a client prompt and a wake both take it.
    pub turn_lock: tokio::sync::Mutex<()>,
    /// Set by v2 `session/close`: queued prompts and wakes stop instead of
    /// running against a session the client has let go of.
    pub closed: AtomicBool,
}

impl Live {
    pub(super) fn notice(&self, peer: &Peer, message: String) {
        let update = if self.view.features.notices {
            SessionUpdate::Notice(wire::Notice::new(wire::NoticeSeverity::Info, message))
        } else {
            SessionUpdate::AgentMessageChunk(protocol::text_chunk(message))
        };
        peer.session_update(&self.acp_id, update);
    }

    /// Arm a fresh cancel channel for a new prompt, replacing a stale one.
    pub(super) fn arm_cancel(&self) -> oneshot::Receiver<()> {
        let (sender, receiver) = oneshot::channel();
        *self.cancel.lock().unwrap() = Some(sender);
        receiver
    }

    pub(super) fn trigger_cancel(&self) {
        if let Some(sender) = self.cancel.lock().unwrap().take() {
            let _ = sender.send(());
        }
    }

    pub(super) fn known_commands(&self) -> Vec<AcpCommand> {
        self.commands.lock().unwrap().clone()
    }

    fn current_mode(&self) -> Option<String> {
        self.host
            .modes()
            .map(|modes| modes.current_mode_id.to_string())
    }
}

pub(super) struct Server {
    pub host: Arc<dyn AcpHost>,
    pub live: Mutex<HashMap<String, Arc<Live>>>,
    /// Turns `true` when the connection winds down, so every wake drain exits
    /// instead of looping against a client that is gone.
    pub shutdown: watch::Receiver<bool>,
    /// The wake drains. [`serve`] waits for them on teardown, so each lets go
    /// of its session *before* `serve` returns. Without that, a drain could
    /// hold a session open while a later `serve` loads the same one from disk.
    pub drains: Mutex<HashMap<String, JoinHandle<()>>>,
    /// Whether the settings watcher runs: one per connection.
    watching: AtomicBool,
    /// Whether the client can show forms, which is what lets questions reach
    /// the person.
    pub features: Mutex<Features>,
    pub forms: Arc<AtomicBool>,
}

impl Server {
    pub(super) fn session(&self, id: &str) -> Option<Arc<Live>> {
        self.live.lock().unwrap().get(id).cloned()
    }

    pub(super) fn sessions(&self) -> Vec<Arc<Live>> {
        self.live.lock().unwrap().values().cloned().collect()
    }

    pub(super) fn offers_auth_method(&self, method_id: &str) -> bool {
        self.host.auth_methods().iter().any(|method| match method {
            // The client runs these itself.
            wire::AuthMethod::Terminal(_) => false,
            method => method.id().to_string() == method_id,
        })
    }

    pub(super) fn client(self: &Arc<Self>, peer: &Arc<Peer>, session: &Live) -> ClientHandle {
        ClientHandle {
            server: self.clone(),
            peer: peer.clone(),
            session_id: session.acp_id.clone(),
        }
    }

    /// Let every session react to a sign-in, then send its settings.
    pub(super) async fn signed_in(self: &Arc<Self>, peer: &Arc<Peer>, method_id: &str) {
        for session in self.sessions() {
            let client = self.client(peer, &session);
            session.host.signed_in(Some(method_id), &client).await;
            emit_config_options(peer, &session).await;
        }
    }
}

/// Serve `host` on the given streams until the client closes its end.
///
/// Nothing else may write to `writer`: on stdout, print logs to stderr.
pub async fn serve<R, W>(host: Arc<dyn AcpHost>, reader: R, writer: W) -> Result<()>
where
    R: AsyncRead + Unpin + Send + 'static,
    W: AsyncWrite + Unpin + Send + 'static,
{
    let (shutdown_tx, shutdown) = watch::channel(false);
    let name = host.info().name;
    let server = Arc::new(Server {
        host,
        live: Mutex::new(HashMap::new()),
        shutdown,
        drains: Mutex::new(HashMap::new()),
        watching: AtomicBool::new(false),
        features: Mutex::default(),
        forms: Arc::new(AtomicBool::new(false)),
    });
    let next_id = Arc::new(AtomicI64::new(1));
    let incoming = futures::io::BufReader::new(reader.compat()).lines();
    let outgoing = futures::sink::unfold(
        writer.compat_write(),
        async move |mut writer, line: String| {
            writer.write_all(line.as_bytes()).await?;
            writer.write_all(b"\n").await?;
            writer.flush().await?;
            Ok::<_, std::io::Error>(writer)
        },
    );
    let transport = Lines::new(outgoing, incoming);

    #[cfg(feature = "acp-v2")]
    let v2_agent = super::v2::agent(server.clone(), next_id.clone());
    let peer_for = move |connection: &ConnectionTo<Client>| {
        Arc::new(Peer::new(PeerLink::V1(connection.clone()), next_id.clone()))
    };
    let v1_agent = Agent
        .v1()
        .name(name)
        .on_receive_request(
            {
                let server = server.clone();
                let peer_for = peer_for.clone();
                async move |params: InitializeParams, responder, cx| {
                    let client = params.client_info.as_ref();
                    server.host.client_connected(&ClientInfo {
                        name: client.map(|client| client.name.clone()),
                        version: client.map(|client| client.version.clone()),
                        meta: params.meta.clone(),
                    });
                    let forms = params
                        .client_capabilities
                        .elicitation
                        .as_ref()
                        .is_some_and(|elicitation| elicitation.supports_form());
                    let caps = &params.client_capabilities;
                    *server.features.lock().unwrap() = Features {
                        notices: caps.session.as_ref().is_some_and(|s| s.notices.is_some()),
                        compaction: caps
                            .session
                            .as_ref()
                            .is_some_and(|s| s.compaction.is_some()),
                        children: server.host.features().children && caps.subagents.is_some(),
                        plans: caps.plan.is_some(),
                        cursors: server.host.features().history
                            && caps.session.as_ref().is_some_and(|s| s.cursors.is_some()),
                        #[cfg(feature = "acp-v2")]
                        rewind: false,
                        editor: server.host.features().editor_activity,
                    };
                    server.forms.store(forms, Ordering::Release);
                    responder.respond(initialize(&params, server.host.as_ref()))?;
                    watch_settings(&server, &peer_for(&cx));
                    Ok(())
                }
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            {
                let server = server.clone();
                async move |_: wire::AuthStatusRequest, responder, _cx| match server
                    .host
                    .auth_status()
                {
                    Some(status) => responder.respond(status),
                    None => responder
                        .respond_with_error(agent_client_protocol::Error::method_not_found()),
                }
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            {
                let server = server.clone();
                let peer_for = peer_for.clone();
                async move |_: wire::LogoutRequest, responder, cx| {
                    if let Err(error) = server.host.logout().await {
                        return responder
                            .respond_with_error(internal_error(format!("logout: {error}")));
                    }
                    responder.respond(wire::LogoutResponse::new())?;
                    let peer = peer_for(&cx);
                    for session in server.sessions() {
                        emit_config_options(&peer, &session).await;
                    }
                    Ok(())
                }
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            {
                let server = server.clone();
                let peer_for = peer_for.clone();
                async move |params: AuthenticateParams, responder, cx| {
                    let method_id = params.method_id.to_string();
                    if !server.offers_auth_method(&method_id) {
                        return responder.respond_with_error(invalid_params(format!(
                            "unknown authentication method `{method_id}`"
                        )));
                    }
                    if let Err(error) = server.host.authenticate(&method_id).await {
                        return responder
                            .respond_with_error(internal_error(format!("authenticate: {error}")));
                    }
                    responder.respond(AuthenticateResult::new())?;
                    server.signed_in(&peer_for(&cx), &method_id).await;
                    Ok(())
                }
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            {
                let server = server.clone();
                let peer_for = peer_for.clone();
                async move |params: NewSessionParams, responder, cx| {
                    let peer = peer_for(&cx);
                    let session = match new_session(&server, &peer, params).await {
                        Ok(session) => session,
                        Err(error) => return responder.respond_with_error(error),
                    };
                    let options = session.host.config_options().await;
                    responder.respond(
                        NewSessionResult::new(session.acp_id.clone())
                            .modes(session.host.modes())
                            .config_options((!options.is_empty()).then(|| options.clone())),
                    )?;
                    *session.last_config_options.lock().unwrap() = Some(options);
                    notify_commands(&peer, &session);
                    session.host.opened(server.client(&peer, &session)).await;
                    Ok(())
                }
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            {
                let server = server.clone();
                let peer_for = peer_for.clone();
                async move |params: wire::ForkSessionRequest, responder, cx| {
                    let peer = peer_for(&cx);
                    if !params.additional_directories.is_empty() || params.system_prompt.is_some() {
                        return responder
                            .respond_with_error(invalid_params("unsupported v1 fork environment"));
                    }
                    let mcp = match mcp_servers(&params.mcp_servers) {
                        Ok(mcp) => mcp,
                        Err(e) => return responder.respond_with_error(e),
                    };
                    match history::fork(
                        &server,
                        &peer,
                        params.session_id.to_string(),
                        params.cursor_id.map(|id| id.to_string()),
                        params.cwd,
                        mcp,
                        Extras::default(),
                    )
                    .await
                    {
                        Ok(session) => {
                            let response = wire::ForkSessionResponse::new(session.acp_id.clone())
                                .modes(session.host.modes())
                                .config_options(session.host.config_options().await);
                            responder.respond(response)?;
                            notify_commands(&peer, &session);
                            Ok(())
                        }
                        Err(e) => responder.respond_with_error(e),
                    }
                }
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            {
                let server = server.clone();
                async move |params: wire::ListSessionsRequest, responder, _cx| {
                    if !server.host.features().load_sessions {
                        return responder
                            .respond_with_error(invalid_params("session listing unavailable"));
                    }
                    let sessions = server
                        .host
                        .list_sessions(params.cwd.as_deref())
                        .await
                        .into_iter()
                        .map(|saved| {
                            let mut info =
                                wire::SessionInfo::new(saved.session_id.to_string(), saved.cwd)
                                    .title(saved.title);
                            if let Some(time) = saved.updated_at {
                                let updated: chrono::DateTime<chrono::Utc> = time.into();
                                info = info.updated_at(
                                    updated.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
                                );
                            }
                            info
                        })
                        .collect();
                    responder.respond(wire::ListSessionsResponse::new(sessions))
                }
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            {
                let server = server.clone();
                let peer_for = peer_for.clone();
                async move |params: LoadSessionParams, responder, cx| {
                    let peer = peer_for(&cx);
                    let session = match load_session(&server, &peer, params).await {
                        Ok(session) => session,
                        Err(error) => return responder.respond_with_error(error),
                    };
                    let options = session.host.config_options().await;
                    responder.respond(
                        LoadSessionResult::new()
                            .modes(session.host.modes())
                            .config_options((!options.is_empty()).then(|| options.clone())),
                    )?;
                    *session.last_config_options.lock().unwrap() = Some(options);
                    notify_commands(&peer, &session);
                    session.host.reopened(server.client(&peer, &session)).await;
                    Ok(())
                }
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            {
                let server = server.clone();
                let peer_for = peer_for.clone();
                async move |params: PromptParams, responder, cx| {
                    let peer = peer_for(&cx);
                    let server = server.clone();
                    tokio::spawn(async move {
                        let _ = match prompt(&server, peer, params).await {
                            Ok(result) => responder.respond(result),
                            Err(error) => responder.respond_with_error(error),
                        };
                    });
                    Ok(())
                }
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            {
                let server = server.clone();
                async move |params: SetSessionModeParams, responder, _cx| {
                    let result =
                        live(&server, &params.session_id.to_string()).and_then(|session| {
                            session.host.set_mode(&params.mode_id.to_string())?;
                            // The client made this change, so it needs no echo.
                            *session.last_mode.lock().unwrap() = session.current_mode();
                            Ok(())
                        });
                    match result {
                        Ok(()) => responder.respond(SetSessionModeResult::new()),
                        Err(error) => responder.respond_with_error(error),
                    }
                }
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            {
                let server = server.clone();
                async move |params: SetSessionConfigOptionRequest, responder, _cx| {
                    let result = async {
                        let session = live(&server, &params.session_id.to_string())?;
                        let value = params.value.as_value_id().ok_or_else(|| {
                            invalid_params("session config option requires a value id")
                        })?;
                        set_config_option(&session, params.config_id.0.as_ref(), value.0.as_ref())
                            .await
                    }
                    .await;
                    match result {
                        Ok(options) => {
                            responder.respond(SetSessionConfigOptionResponse::new(options))
                        }
                        Err(error) => responder.respond_with_error(error),
                    }
                }
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_notification(
            {
                let server = server.clone();
                async move |params: protocol::CancelNotification, _cx| {
                    if let Some(session) = server.session(&params.session_id.to_string()) {
                        session.trigger_cancel();
                    } else {
                        server.cancel_child(&params.session_id.to_string()).await;
                    }
                    Ok(())
                }
            },
            agent_client_protocol::on_receive_notification!(),
        );
    // The router reads the first `initialize` and hands the connection to the
    // implementation for the requested version: v2 and newer to `v2_agent`,
    // everything else to `v1_agent`.
    #[cfg(feature = "acp-v2")]
    let result = Agent
        .protocol_router()
        .with_v1(v1_agent)
        .with_v2(v2_agent)
        .connect_to(transport)
        .await;
    #[cfg(not(feature = "acp-v2"))]
    let result = v1_agent.connect_to(transport).await;

    let _ = shutdown_tx.send(true);
    let drains: Vec<_> = server.drains.lock().unwrap().drain().collect();
    for (_, drain) in drains {
        let _ = drain.await;
    }
    for session in server.sessions() {
        session.host.close().await;
    }

    match result {
        Err(error) if is_disconnect(&error) => {
            tracing::debug!(error = %error.with_causes(), "acp: the client disconnected while the transport was closing");
            Ok(())
        }
        result => result,
    }
}

fn is_disconnect(error: &agent_client_protocol::Error) -> bool {
    fn mentions_broken_pipe(value: &Value) -> bool {
        match value {
            Value::String(text) => text.to_ascii_lowercase().contains("broken pipe"),
            Value::Array(values) => values.iter().any(mentions_broken_pipe),
            Value::Object(map) => map.values().any(mentions_broken_pipe),
            _ => false,
        }
    }
    error.code == agent_client_protocol::ErrorCode::INTERNAL_ERROR
        && error.data.as_ref().is_some_and(mentions_broken_pipe)
}

fn initialize(params: &InitializeParams, host: &dyn AcpHost) -> InitializeResult {
    // Answer with the requested version when it is one we speak, and with our
    // own otherwise.
    let version = if params.protocol_version == protocol::PROTOCOL_VERSION {
        params.protocol_version
    } else {
        protocol::PROTOCOL_VERSION
    };
    let info = host.info();
    let auth_methods = offered_auth_methods(host, params.client_capabilities.auth.terminal);
    let mut auth = wire::AgentAuthCapabilities::new();
    if !auth_methods.is_empty() {
        auth = auth.logout(wire::LogoutCapabilities::new());
    }
    if host.auth_status().is_some() {
        auth = auth.status(wire::AuthStatusCapabilities::new());
    }
    InitializeResult::new(version)
        .agent_info(Implementation::new(info.name, info.version).title(info.title))
        .auth_methods(auth_methods)
        .agent_capabilities(
            AgentCapabilities::new()
                .auth(auth)
                .load_session(host.features().load_sessions)
                .session_capabilities({
                    let mut caps = wire::SessionCapabilities::new();
                    if host.features().load_sessions {
                        caps = caps.list(wire::SessionListCapabilities::new());
                    }
                    if host.features().history {
                        caps = caps.fork(wire::SessionForkCapabilities::new());
                    }
                    caps
                })
                .prompt_capabilities(
                    PromptCapabilities::new()
                        .image(true)
                        .audio(false)
                        .embedded_context(true),
                )
                // Every agent must take stdio servers, so only `http` needs a
                // flag. There is no SSE transport.
                .mcp_capabilities(McpCapabilities::new().http(true))
                .meta(host.capabilities_meta()),
        )
}

/// The host's sign-in methods this client can run.
pub(super) fn offered_auth_methods(host: &dyn AcpHost, terminal: bool) -> Vec<wire::AuthMethod> {
    let mut methods = host.auth_methods();
    methods.retain(|method| terminal || !matches!(method, wire::AuthMethod::Terminal(_)));
    methods
}

/// MCP servers from the client. Values are literal: the client has resolved
/// its own placeholders. Another transport is refused, so that a client which
/// ignored our capabilities hears about it instead of missing a server.
fn mcp_servers(servers: &[McpServer]) -> Result<ScopedMcpServers> {
    let mut scoped = ScopedMcpServers::new();
    for server in servers {
        match server {
            McpServer::Http(http) => {
                let headers = http.headers.iter();
                scoped.insert(
                    http.name.clone(),
                    http_server(
                        &http.url,
                        headers.map(|header| (header.name.clone(), header.value.clone())),
                    ),
                );
            }
            McpServer::Stdio(stdio) => {
                let env = stdio.env.iter();
                scoped.insert(
                    stdio.name.clone(),
                    stdio_server(
                        &stdio.command,
                        &stdio.args,
                        env.map(|variable| (variable.name.clone(), variable.value.clone())),
                    ),
                );
            }
            // The server's own fields may hold credentials, so name only the
            // problem.
            _ => return Err(invalid_params("unsupported MCP server transport")),
        }
    }
    Ok(scoped)
}

pub(super) fn http_server(
    url: &str,
    headers: impl Iterator<Item = (String, String)>,
) -> ScopedMcpServer {
    ScopedMcpServer {
        transport_type: McpServerTransportType::Http,
        url: url.to_string(),
        headers: headers.collect(),
        ..ScopedMcpServer::default()
    }
}

pub(super) fn stdio_server(
    command: &std::path::Path,
    args: &[String],
    env: impl Iterator<Item = (String, String)>,
) -> ScopedMcpServer {
    ScopedMcpServer {
        transport_type: McpServerTransportType::Stdio,
        command: Some(command.to_string_lossy().into_owned()),
        args: args.to_vec(),
        env: env.collect(),
        ..ScopedMcpServer::default()
    }
}

async fn new_session(
    server: &Arc<Server>,
    peer: &Arc<Peer>,
    params: NewSessionParams,
) -> Result<Arc<Live>> {
    let servers = mcp_servers(&params.mcp_servers)?;
    open_session(server, peer, params.cwd, servers, Extras::default()).await
}

async fn load_session(
    server: &Arc<Server>,
    peer: &Arc<Peer>,
    params: LoadSessionParams,
) -> Result<Arc<Live>> {
    let servers = mcp_servers(&params.mcp_servers)?;
    let requested = params.session_id.to_string();
    let id = requested
        .parse::<SessionId>()
        .map_err(|error| invalid_params(format!("invalid session id `{requested}`: {error}")))?;
    let extras = Extras::default();
    let session = reopen_session(server, peer, id, params.cwd, servers, extras)
        .await?
        .ok_or_else(|| invalid_params(format!("unknown session id `{requested}`")))?;
    replay(peer, &session).await?;
    Ok(session)
}

fn open_request(
    server: &Server,
    peer: &Peer,
    cwd: PathBuf,
    resume: Option<SessionId>,
    mcp_servers: ScopedMcpServers,
    extras: Extras,
) -> OpenSession {
    OpenSession {
        cwd,
        resume,
        mcp_servers,
        questions: AcpQuestions {
            link: peer.link.clone(),
            forms: server.forms.clone(),
        },
        #[cfg(feature = "builtins")]
        approver: AcpApprover {
            link: peer.link.clone(),
        },
        tool_observer: extras.tool_observer,
        system_prompt: extras.system_prompt,
        additional_directories: extras.additional_directories,
    }
}

/// Open and register a new session.
pub(super) async fn open_session(
    server: &Arc<Server>,
    peer: &Arc<Peer>,
    cwd: PathBuf,
    mcp_servers: ScopedMcpServers,
    extras: Extras,
) -> Result<Arc<Live>> {
    let mut extras = extras;
    let view = Presentation::attach(*server.features.lock().unwrap(), &mut extras);
    let open = open_request(server, peer, cwd, None, mcp_servers, extras);
    match server.host.open(open).await {
        Ok(session) => Ok(register(server, peer, session, view).await),
        Err(OpenError::NotFound) => Err(internal_error("build runtime: session not found")),
        Err(OpenError::Failed(error)) => Err(internal_error(format!("build runtime: {error}"))),
    }
}

/// Find an open session or open a saved one; `None` when there is none.
/// Shared by v1 `session/load` and v2 `session/resume`.
pub(super) async fn reopen_session(
    server: &Arc<Server>,
    peer: &Arc<Peer>,
    id: SessionId,
    cwd: PathBuf,
    mcp_servers: ScopedMcpServers,
    extras: Extras,
) -> Result<Option<Arc<Live>>> {
    if let Some(session) = server.session(&id.to_string()) {
        return Ok(Some(session));
    }
    if !server.host.session_exists(id).await {
        return Ok(None);
    }
    let mut extras = extras;
    let view = Presentation::attach(*server.features.lock().unwrap(), &mut extras);
    let open = open_request(server, peer, cwd, Some(id), mcp_servers, extras);
    match server.host.open(open).await {
        Ok(session) => Ok(Some(register(server, peer, session, view).await)),
        Err(OpenError::NotFound) => Ok(None),
        Err(OpenError::Failed(error)) => Err(internal_error(format!("load runtime: {error}"))),
    }
}

async fn register(
    server: &Arc<Server>,
    peer: &Arc<Peer>,
    host: Arc<dyn AcpSession>,
    view: Arc<Presentation>,
) -> Arc<Live> {
    let _ = view.worktree.set(Arc::downgrade(&host));
    let acp_id = host.session().id();
    let commands = host.commands().await.unwrap_or_else(|error| {
        tracing::warn!(error = %error.with_causes(), "acp: the session's commands are unavailable");
        Vec::new()
    });
    let wakes = host.wakes();
    let session = Arc::new(Live {
        acp_id: acp_id.clone(),
        view,
        children: Default::default(),
        cursors: Default::default(),
        commands: Mutex::new(commands),
        cancel: Mutex::new(None),
        last_mode: Mutex::new(None),
        last_config_options: Mutex::new(None),
        turn_lock: tokio::sync::Mutex::new(()),
        closed: AtomicBool::new(false),
        host,
    });
    *session.last_mode.lock().unwrap() = session.current_mode();
    server
        .live
        .lock()
        .unwrap()
        .insert(acp_id.clone(), session.clone());
    #[cfg(feature = "acp-v2")]
    if let PeerLink::V2(link) = &peer.link {
        link.register(&acp_id, &session.host);
    }
    if let Some(wakes) = wakes {
        let drain = drain_wakes(
            session.clone(),
            peer.clone(),
            wakes,
            server.shutdown.clone(),
        );
        server.drains.lock().unwrap().insert(acp_id, drain);
    }
    session
}

/// Handle work that arrives while no prompt runs. Takes the same `turn_lock`
/// as client prompts, so two turns never overlap.
fn drain_wakes(
    session: Arc<Live>,
    peer: Arc<Peer>,
    mut wakes: Box<dyn WakeSource>,
    mut shutdown: watch::Receiver<bool>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            let more = tokio::select! {
                            _ = shutdown.changed() => break,
                                            _ = tokio::time::sleep(std::time::Duration::from_secs(1)), if session.view.live_children.load(Ordering::Acquire) => {
                                if let Ok(_turn) = session.turn_lock.try_lock() {
                                    if session.closed.load(Ordering::Acquire) {break}
                                    session.refresh_children(&peer,false).await;
                                    if !session.view.live_children.load(Ordering::Acquire) {
                                        peer.background_changed(&session.acp_id).await;
                                    }
                                }
            continue;}
             more = wakes.ready() => more,
                        };
            if !more || *shutdown.borrow() {
                break;
            }
            let _turn = session.turn_lock.lock().await;
            if session.closed.load(Ordering::Acquire) {
                break;
            }
            // Read under the lock: wakes that piled up while a turn ran are
            // one thing to react to, not one turn each.
            let wake = wakes.take().await;
            session.refresh_children(&peer, false).await;
            peer.background_changed(&session.acp_id).await;
            // The notice goes first: the client shows what happened even when
            // the turn says nothing itself.
            if let Some(notice) = wake.notice {
                session.notice(&peer, notice);
            }
            if let Some(input) = wake.input {
                peer.work_started(&session.acp_id).await;
                let admitted = match wake.admission {
                    Some(id) => Some(turn::Admitted {
                        id,
                        watch: turn::Watch::from_message(session.host.as_ref(), id).await,
                    }),
                    None => None,
                };
                let stop = turn::run(&peer, &session, input, admitted).await;
                peer.work_finished(&session.acp_id, stop).await;
            }
        }
    })
}

pub(super) async fn replay(peer: &Arc<Peer>, session: &Arc<Live>) -> Result<()> {
    let events = session
        .host
        .events_since(0)
        .await
        .map_err(|error| internal_error(format!("load session history: {error}")))?;
    let mut translator = Translator::for_replay(session.host.turn_text());
    let id = session.host.session().session_id();
    for event in events.iter().filter(|event| event.session_id == id) {
        turn::forward(peer, session, &mut translator, event);
    }
    session.announce_cursors(peer, true, &events);
    session.refresh_children(peer, true).await;
    Ok(())
}

pub(super) fn live(server: &Server, session_id: &str) -> Result<Arc<Live>> {
    server
        .session(session_id)
        .ok_or_else(|| invalid_params("unknown session id"))
}

/// Change one option and return all of them, as the response repeats them.
pub(super) async fn set_config_option(
    session: &Live,
    config_id: &str,
    value: &str,
) -> Result<Vec<SessionConfigOption>> {
    session.host.set_config_option(config_id, value).await?;
    *session.last_mode.lock().unwrap() = session.current_mode();
    let options = session.host.config_options().await;
    *session.last_config_options.lock().unwrap() = Some(options.clone());
    Ok(options)
}

async fn prompt(
    server: &Arc<Server>,
    peer: Arc<Peer>,
    params: PromptParams,
) -> Result<PromptResult> {
    let session = live(server, &params.session_id.to_string())?;
    if let Some(reason) = session
        .host
        .reject_prompt(&protocol::prompt_text(&params.prompt))
    {
        peer.say(&session.acp_id, reason);
        return Ok(PromptResult::new(protocol::StopReason::EndTurn));
    }
    let input = turn::prompt_input(session.host.as_ref(), &params.prompt)
        .map_err(|error| invalid_params(format!("invalid prompt image: {error}")))?;
    let _turn = session.turn_lock.lock().await;
    let stop = turn::run_prompt(server, &peer, &session, &params.prompt, input, None).await;
    Ok(PromptResult::new(stop))
}

/// Tell the client when the mode or the options changed since it last heard
/// of them.
pub(super) async fn emit_changes(peer: &Peer, session: &Live) {
    let current = session.current_mode();
    let mode = {
        let mut last = session.last_mode.lock().unwrap();
        let changed = *last != current;
        last.clone_from(&current);
        current.filter(|_| changed)
    };
    if let Some(mode) = mode {
        peer.session_update(
            &session.acp_id,
            SessionUpdate::CurrentModeUpdate(CurrentModeUpdate::new(mode)),
        );
    }
    let options = session.host.config_options().await;
    let changed = {
        let mut last = session.last_config_options.lock().unwrap();
        let changed = last.as_ref().is_some_and(|last| *last != options);
        if changed {
            *last = Some(options.clone());
        }
        changed
    };
    if changed {
        send_config_options(peer, session, options);
    }
}

pub(super) async fn emit_config_options(peer: &Peer, session: &Live) {
    let options = session.host.config_options().await;
    let known = session
        .last_config_options
        .lock()
        .unwrap()
        .replace(options.clone())
        .is_some_and(|last| !last.is_empty());
    // A host without options has nothing to say.
    if known || !options.is_empty() {
        send_config_options(peer, session, options);
    }
}

fn send_config_options(peer: &Peer, session: &Live, options: Vec<SessionConfigOption>) {
    peer.session_update(
        &session.acp_id,
        SessionUpdate::ConfigOptionUpdate(ConfigOptionUpdate::new(options)),
    );
}

/// Look for a sign-in and options changed outside the client. Options are
/// compared with what the client last received, also when they change before
/// this task first runs.
pub(super) fn watch_settings(server: &Arc<Server>, peer: &Arc<Peer>) {
    let Some(every) = server.host.config_refresh_interval() else {
        return;
    };
    if server.watching.swap(true, Ordering::Relaxed) {
        return;
    }
    let server = server.clone();
    let peer = peer.clone();
    let mut shutdown = server.shutdown.clone();
    let mut status = server.host.auth_status();
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(every);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                _ = shutdown.wait_for(|done| *done) => break,
                _ = interval.tick() => {}
            }
            let current = server.host.auth_status();
            let changed = current != status;
            if changed {
                status = current;
                if let Some(status) = &status {
                    peer.auth_status(status);
                }
            }
            let signed_in = changed
                && status
                    .as_ref()
                    .is_some_and(|status| status.state == wire::AuthState::Authenticated);
            for session in server.sessions() {
                if signed_in {
                    let client = server.client(&peer, &session);
                    session.host.signed_in(None, &client).await;
                }
                let options = session.host.config_options().await;
                let mut last = session.last_config_options.lock().unwrap();
                if last.as_ref().is_some_and(|last| *last != options) {
                    *last = Some(options.clone());
                    send_config_options(&peer, &session, options);
                }
            }
        }
    });
}

pub(super) fn notify_commands(peer: &Peer, session: &Live) {
    let commands = commands::available(&session.commands.lock().unwrap());
    peer.session_update(
        &session.acp_id,
        SessionUpdate::AvailableCommandsUpdate(
            protocol::AvailableCommandsUpdate::new(commands).meta(session.host.commands_meta()),
        ),
    );
}

pub(super) async fn refresh_commands(peer: &Peer, session: &Live) {
    match session.host.commands().await {
        Ok(commands) => {
            *session.commands.lock().unwrap() = commands;
            notify_commands(peer, session);
        }
        Err(error) => tracing::warn!(error = %error.with_causes(), "acp: command refresh failed"),
    }
}

#[cfg(test)]
mod tests {
    use everruns_core::McpServerTransportType;
    use serde_json::json;

    use super::*;

    #[test]
    fn http_and_stdio_mcp_servers_keep_their_settings() {
        let servers: Vec<McpServer> = serde_json::from_value(json!([
            {
                "type": "http",
                "name": "docs",
                "url": "https://example.com/mcp",
                "headers": [{ "name": "Authorization", "value": "Bearer t" }]
            },
            {
                "name": "fs",
                "command": "/usr/bin/mcp-fs",
                "args": ["--root", "/tmp"],
                "env": [{ "name": "RUST_LOG", "value": "info" }]
            }
        ]))
        .unwrap();
        let scoped = mcp_servers(&servers).unwrap();

        let docs = &scoped["docs"];
        assert_eq!(docs.transport_type, McpServerTransportType::Http);
        assert_eq!(docs.url, "https://example.com/mcp");
        assert_eq!(docs.headers["Authorization"], "Bearer t");

        let fs = &scoped["fs"];
        assert_eq!(fs.transport_type, McpServerTransportType::Stdio);
        assert_eq!(fs.command.as_deref(), Some("/usr/bin/mcp-fs"));
        assert_eq!(fs.args, ["--root", "/tmp"]);
        assert_eq!(fs.env["RUST_LOG"], "info");
    }

    #[test]
    fn sse_mcp_servers_are_invalid_params() {
        let servers: Vec<McpServer> = serde_json::from_value(json!([
            { "type": "sse", "name": "stream", "url": "https://example.com/sse", "headers": [] }
        ]))
        .unwrap();
        let error = mcp_servers(&servers).unwrap_err();
        assert_eq!(error.code, agent_client_protocol::ErrorCode::INVALID_PARAMS);
    }
}
