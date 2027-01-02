//! ACP protocol v2 front end.
//!
//! Protocol v2 (draft) changes the lifecycle more than the payloads:
//! `session/prompt` answers with a `messageId` as soon as the message is
//! inserted, and the turn's progress and end travel as `state_update`
//! notifications (`running`, `requires_action`, `idle` with a stop reason), so
//! an agent can work before, between and after prompts. Messages carry ids,
//! tool calls are upserts, plans have ids, modes became a `mode` config
//! option, and the client no longer offers files or terminals.
//!
//! Decision: v2 is a translation layer over the v1 session core in
//! [`super::server`], not a second turn loop. Handlers here map v2 requests
//! onto the shared helpers, and [`Link`] translates every v1 `session/update`
//! the core emits. The SDK's protocol router picks this implementation for
//! clients that request v2 or newer; v1 clients never reach it.

mod activity;
mod link;
mod prompts;
mod translate;

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};

use agent_client_protocol::schema::ProtocolVersion;
use agent_client_protocol::v1::schema as v1s;
use agent_client_protocol::v2::schema as s;
use agent_client_protocol::v2::{self as acp2, ConnectionTo};
use agent_client_protocol::{Agent, Client, ConnectTo};
use serde_json::json;

pub(super) use link::Link;
use translate::{available_commands, config_options, scoped_mcp_servers};

use super::client::{Peer, PeerLink};
use super::commands;
use super::host::{AcpHost, ClientInfo, ClientSystemPrompt, HostError, SavedSession, ToolObserver};
use super::server::{
    Extras, Live, Server, emit_config_options, offered_auth_methods, open_session, reopen_session,
    replay, set_config_option, watch_settings,
};
use super::{internal_error, invalid_params};
use crate::{MessageId, SessionId, ToolCall};

/// `-32002`: the session is unknown or no longer active on this connection.
const SESSION_NOT_FOUND: i32 = -32002;

fn session_not_found(session_id: &str) -> agent_client_protocol::Error {
    agent_client_protocol::Error::new(SESSION_NOT_FOUND, "Session not found")
        .data(json!({ "sessionId": session_id }))
}

fn initialize_response(host: &dyn AcpHost, terminal: bool) -> s::InitializeResponse {
    let auth_methods = offered_auth_methods(host, terminal)
        .into_iter()
        .filter_map(|method| match method {
            v1s::AuthMethod::Agent(agent) => Some(s::AuthMethod::Agent(
                s::AuthMethodAgent::new(agent.id.to_string(), agent.name)
                    .description(agent.description)
                    .meta(agent.meta),
            )),
            v1s::AuthMethod::Terminal(terminal) => Some(s::AuthMethod::Terminal(
                s::AuthMethodTerminal::new(terminal.id.to_string(), terminal.name)
                    .description(terminal.description)
                    .args(terminal.args)
                    .env(
                        terminal
                            .env
                            .into_iter()
                            .map(|(name, value)| s::EnvVariable::new(name, value))
                            .collect::<Vec<_>>(),
                    )
                    .meta(terminal.meta),
            )),
            method => {
                tracing::warn!(id = %method.id(), "acp v2: skipping unknown auth method");
                None
            }
        })
        .collect();
    let mut auth = s::AgentAuthCapabilities::new();
    if host.auth_status().is_some() {
        auth = auth.status(s::AuthStatusCapabilities::new());
    }
    let features = host.features();
    let mut session = s::SessionCapabilities::new()
        .prompt(
            s::PromptCapabilities::new()
                .image(s::PromptImageCapabilities::new())
                .embedded_context(s::PromptEmbeddedContextCapabilities::new()),
        )
        .mcp(
            s::McpCapabilities::new()
                .stdio(s::McpStdioCapabilities::new())
                .http(s::McpHttpCapabilities::new()),
        );
    if features.history {
        session = session.fork(s::SessionForkCapabilities::new());
    }
    if features.delete_sessions {
        session = session.delete(s::SessionDeleteCapabilities::new());
    }
    if features.additional_directories {
        session =
            session.additional_directories(s::SessionAdditionalDirectoriesCapabilities::new());
    }
    if features.system_prompt {
        session = session.system_prompt(
            s::SessionSystemPromptCapabilities::new().mode(
                s::SessionSystemPromptModeCapabilities::new()
                    .override_(s::SessionSystemPromptOverrideCapabilities::new()),
            ),
        );
    }
    let info = host.info();
    s::InitializeResponse::new(
        ProtocolVersion::V2,
        s::Implementation::new(info.name, info.version).title(info.title),
    )
    .auth_methods(auth_methods)
    .capabilities(s::AgentCapabilities::new().auth(auth).session(session))
}

/// The protocol v2 agent. Handlers capture the same [`Server`] the v1 agent
/// does; the router runs only one of them on a connection.
pub(super) fn agent(server: Arc<Server>, next_tool_id: Arc<AtomicI64>) -> impl ConnectTo<Client> {
    // The SDK hands every handler the same connection, but only once one is
    // running; the link is built from the first handler that needs it.
    let link: Arc<StdMutex<Option<Arc<Link>>>> = Arc::new(StdMutex::new(None));
    let peer_for = {
        let link = link.clone();
        move |cx: &ConnectionTo<Client>| -> (Arc<Link>, Arc<Peer>) {
            let link = link
                .lock()
                .unwrap()
                .get_or_insert_with(|| Arc::new(Link::new(cx.clone())))
                .clone();
            let peer = Arc::new(Peer::new(PeerLink::V2(link.clone()), next_tool_id.clone()));
            (link, peer)
        }
    };

    let name = server.host.info().name;
    Agent
        .v2()
        .name(name)
        .on_receive_request(
            {
                let server = server.clone();
                let peer_for = peer_for.clone();
                async move |params: s::InitializeRequest, responder: acp2::Responder<_>, cx| {
                    server.host.client_connected(&ClientInfo {
                        name: Some(params.info.name.clone()),
                        version: Some(params.info.version.clone()),
                        meta: params.meta.clone(),
                    });
                    let forms = params
                        .capabilities
                        .elicitation
                        .as_ref()
                        .is_some_and(|elicitation| elicitation.form.is_some());
                    *server.features.lock().unwrap() = super::server::Features {
                        notices: true,
                        compaction: true,
                        plans: true,
                        cursors: server.host.features().history,
                        rewind: params
                            .capabilities
                            .session
                            .as_ref()
                            .is_some_and(|c| c.rewind.is_some()),
                        children: server.host.features().children,
                        editor: server.host.features().editor_activity,
                    };
                    server.forms.store(forms, Ordering::Release);
                    let terminal = params
                        .capabilities
                        .auth
                        .as_ref()
                        .is_some_and(|auth| auth.terminal.is_some());
                    responder.respond(initialize_response(server.host.as_ref(), terminal))?;
                    let (_, peer) = peer_for(&cx);
                    watch_settings(&server, &peer);
                    Ok(())
                }
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            {
                let server = server.clone();
                async move |_: s::AuthStatusRequest, responder: acp2::Responder<_>, _cx| {
                    let Some(status) = server.host.auth_status() else {
                        return responder
                            .respond_with_error(agent_client_protocol::Error::method_not_found());
                    };
                    match translate::convert::<_, s::AuthStatusResponse>(&status) {
                        Ok(status) => responder.respond(status),
                        Err(error) => responder.respond_with_error(error),
                    }
                }
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            {
                let server = server.clone();
                let peer_for = peer_for.clone();
                async move |params: s::LoginAuthRequest, responder: acp2::Responder<_>, cx| {
                    let method_id = params.method_id.to_string();
                    if !server.offers_auth_method(&method_id) {
                        return responder.respond_with_error(invalid_params(format!(
                            "unknown authentication method `{method_id}`"
                        )));
                    }
                    match server.host.authenticate(&method_id).await {
                        Ok(()) => {
                            responder.respond(s::LoginAuthResponse::new())?;
                            let (_, peer) = peer_for(&cx);
                            server.signed_in(&peer, &method_id).await;
                            Ok(())
                        }
                        Err(err) => responder
                            .respond_with_error(internal_error(format!("auth/login: {err}"))),
                    }
                }
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            {
                let server = server.clone();
                let peer_for = peer_for.clone();
                async move |_params: s::LogoutAuthRequest, responder: acp2::Responder<_>, cx| {
                    match server.host.logout().await {
                        Ok(()) => {
                            responder.respond(s::LogoutAuthResponse::new())?;
                            let (_, peer) = peer_for(&cx);
                            for session in server.sessions() {
                                emit_config_options(&peer, &session).await;
                            }
                            Ok(())
                        }
                        Err(err) => responder
                            .respond_with_error(internal_error(format!("auth/logout: {err}"))),
                    }
                }
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            {
                let server = server.clone();
                let peer_for = peer_for.clone();
                async move |params: s::NewSessionRequest, responder: acp2::Responder<_>, cx| {
                    let (link, peer) = peer_for(&cx);
                    let environment = json!({
                        "cwd": params.cwd, "mcpServers": params.mcp_servers,
                        "systemPrompt": params.system_prompt,
                        "additionalDirectories": params.additional_directories,
                    });
                    let mcp = match scoped_mcp_servers(&params.mcp_servers) {
                        Ok(mcp) => mcp,
                        Err(err) => return responder.respond_with_error(err),
                    };
                    let extras = match session_extras(
                        &link,
                        params.system_prompt.as_ref(),
                        &params.additional_directories,
                    ) {
                        Ok(extras) => extras,
                        Err(err) => return responder.respond_with_error(err),
                    };
                    let directories = extras.additional_directories.clone();
                    let session =
                        match open_session(&server, &peer, params.cwd.0, mcp, extras).await {
                            Ok(session) => session,
                            Err(err) => return responder.respond_with_error(err),
                        };
                    link.set_directories(&session.acp_id, directories);
                    link.with_state(&session.acp_id, |state| {
                        state.environment = Some(environment)
                    });
                    let options = session.host.config_options().await;
                    *session.last_config_options.lock().unwrap() = Some(options.clone());
                    let commands = commands::available(&session.known_commands());
                    responder.respond(
                        s::NewSessionResponse::new(session.acp_id.clone())
                            .config_options(config_options(options))
                            .available_commands(available_commands(commands)),
                    )?;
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
                async move |params: s::ForkSessionRequest, responder: acp2::Responder<_>, cx| {
                    let (link, peer) = peer_for(&cx);
                    let environment = json!({
                        "cwd": params.cwd, "mcpServers": params.mcp_servers,
                        "additionalDirectories": params.additional_directories,
                        "systemPrompt": params.system_prompt,
                    });
                    let extras = match session_extras(
                        &link,
                        params.system_prompt.as_ref(),
                        &params.additional_directories,
                    ) {
                        Ok(extras) => extras,
                        Err(e) => return responder.respond_with_error(e),
                    };
                    let mcp = match scoped_mcp_servers(&params.mcp_servers) {
                        Ok(mcp) => mcp,
                        Err(e) => return responder.respond_with_error(e),
                    };
                    let directories = extras.additional_directories.clone();
                    match super::server::history::fork(
                        &server,
                        &peer,
                        params.session_id.to_string(),
                        params.cursor_id.map(|id| id.to_string()),
                        params.cwd.0,
                        mcp,
                        extras,
                    )
                    .await
                    {
                        Ok(session) => {
                            link.set_directories(&session.acp_id, directories);
                            link.with_state(&session.acp_id, |state| {
                                state.environment = Some(environment)
                            });
                            let options = session.host.config_options().await;
                            *session.last_config_options.lock().unwrap() = Some(options.clone());
                            let commands = session.commands.lock().unwrap().clone();
                            responder.respond(
                                s::ForkSessionResponse::new(session.acp_id.clone())
                                    .config_options(config_options(options))
                                    .available_commands(available_commands(commands::available(
                                        &commands,
                                    ))),
                            )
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
                let peer_for = peer_for.clone();
                async move |params: s::RewindSessionRequest, responder: acp2::Responder<_>, cx| {
                    let (link, peer) = peer_for(&cx);
                    let id = params.session_id.to_string();
                    let Some(session) = server.session(&id) else {
                        return responder.respond_with_error(session_not_found(&id));
                    };
                    let gate = link.with_state(&id, |s| s.enqueue_gate.clone());
                    let _gate = gate.lock().await;
                    match session.rewind(&peer, params.cursor_id.to_string()).await {
                        Ok(()) => {
                            link.close_messages(&id);
                            link.state_snapshot(&id).await;
                            responder.respond(s::RewindSessionResponse::new())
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
                let peer_for = peer_for.clone();
                async move |params: s::ResumeSessionRequest, responder: acp2::Responder<_>, cx| {
                    let (link, peer) = peer_for(&cx);
                    let environment = json!({
                        "cwd": params.cwd, "mcpServers": params.mcp_servers,
                        "systemPrompt": params.system_prompt,
                        "additionalDirectories": params.additional_directories,
                    });
                    let session_id = params.session_id.to_string();
                    let wants_replay = match &params.replay_from {
                        None => false,
                        Some(s::ReplayFrom::Start(_)) => true,
                        Some(_) => {
                            return responder.respond_with_error(invalid_params(
                                "unsupported replayFrom cursor; only `start` is supported",
                            ));
                        }
                    };
                    let mcp = match scoped_mcp_servers(&params.mcp_servers) {
                        Ok(mcp) => mcp,
                        Err(err) => return responder.respond_with_error(err),
                    };
                    let extras = match session_extras(
                        &link,
                        params.system_prompt.as_ref(),
                        &params.additional_directories,
                    ) {
                        Ok(extras) => extras,
                        Err(err) => return responder.respond_with_error(err),
                    };
                    let directories = extras.additional_directories.clone();
                    // v2 answers an unknown session with `-32002`, so check
                    // before `reopen_session`, whose v1 error is invalid params.
                    let Ok(id) = session_id.parse::<SessionId>() else {
                        return responder.respond_with_error(session_not_found(&session_id));
                    };
                    if server.session(&session_id).is_none()
                        && !server.host.session_exists(id).await
                    {
                        return responder.respond_with_error(session_not_found(&session_id));
                    }
                    // The request's folders are the session's complete list.
                    // A live session built with others is rebuilt with these.
                    let command_messages = if let Some(live) = server.session(&session_id)
                        && link.with_state(&session_id, |state| {
                            state.environment.as_ref() != Some(&environment)
                        }) {
                        match close_live_session(&server, &link, &live).await {
                            Ok(commands) => commands,
                            Err(error) => return responder.respond_with_error(error),
                        }
                    } else {
                        HashSet::new()
                    };
                    let session =
                        match reopen_session(&server, &peer, id, params.cwd.0, mcp, extras).await {
                            Ok(Some(session)) => session,
                            Ok(None) => {
                                return responder
                                    .respond_with_error(session_not_found(&session_id));
                            }
                            Err(err) => return responder.respond_with_error(err),
                        };
                    session.closed.store(false, Ordering::Release);
                    // Rebuilding environment services is not an external
                    // close: live-only command keys remain recorded here.
                    link.with_state(&session_id, |state| {
                        state.command_messages.extend(command_messages)
                    });
                    link.set_directories(&session_id, directories);
                    link.with_state(&session_id, |state| state.environment = Some(environment));
                    if wants_replay {
                        let _turn = session.turn_lock.lock().await;
                        link.set_replaying(&session_id, true);
                        let replayed = replay(&peer, &session).await;
                        link.set_replaying(&session_id, false);
                        if let Err(err) = replayed {
                            return responder.respond_with_error(err);
                        }
                        link.send(
                            &session_id,
                            s::SessionUpdate::ReplayComplete(s::ReplayComplete::new()),
                        );
                    }
                    if !wants_replay {
                        session.refresh_children(&peer, false).await;
                    }
                    // Current state, never history: the snapshot follows the
                    // replay and precedes the response.
                    link.state_snapshot(&session_id).await;
                    let options = session.host.config_options().await;
                    *session.last_config_options.lock().unwrap() = Some(options.clone());
                    let commands = commands::available(&session.known_commands());
                    responder.respond(
                        s::ResumeSessionResponse::new()
                            .config_options(config_options(options))
                            .available_commands(available_commands(commands)),
                    )?;
                    session.host.reopened(server.client(&peer, &session)).await;
                    Ok(())
                }
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            {
                let server = server.clone();
                async move |params: s::ListSessionsRequest, responder: acp2::Responder<_>, _cx| {
                    let cwd = params.cwd.as_ref().map(|cwd| cwd.0.clone());
                    let sessions = server
                        .host
                        .list_sessions(cwd.as_deref())
                        .await
                        .into_iter()
                        .map(session_info)
                        .collect();
                    responder.respond(s::ListSessionsResponse::new(sessions))
                }
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            {
                let server = server.clone();
                let peer_for = peer_for.clone();
                async move |params: s::CloseSessionRequest, responder: acp2::Responder<_>, cx| {
                    let (link, _) = peer_for(&cx);
                    let session_id = params.session_id.to_string();
                    let Some(session) = server.session(&session_id) else {
                        return responder.respond_with_error(session_not_found(&session_id));
                    };
                    if let Err(error) = close_live_session(&server, &link, &session).await {
                        return responder.respond_with_error(error);
                    }
                    responder.respond(s::CloseSessionResponse::new())
                }
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            {
                let server = server.clone();
                let peer_for = peer_for.clone();
                async move |params: s::DeleteSessionRequest, responder: acp2::Responder<_>, cx| {
                    let (link, _) = peer_for(&cx);
                    let session_id = params.session_id.to_string();
                    let Ok(runtime_id) = session_id.parse::<SessionId>() else {
                        return responder.respond_with_error(session_not_found(&session_id));
                    };
                    let live = server.session(&session_id);
                    if live.is_none() && !server.host.session_exists(runtime_id).await {
                        return responder.respond_with_error(session_not_found(&session_id));
                    }
                    // Deleting an active session closes it first, the same way
                    // `session/close` does.
                    if let Some(session) = live
                        && let Err(error) = close_live_session(&server, &link, &session).await
                    {
                        return responder.respond_with_error(error);
                    }
                    match server.host.delete_session(runtime_id).await {
                        Ok(()) => responder.respond(s::DeleteSessionResponse::new()),
                        Err(err) => responder
                            .respond_with_error(internal_error(format!("session/delete: {err}"))),
                    }
                }
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            {
                let server = server.clone();
                let peer_for = peer_for.clone();
                async move |params: s::PromptRequest, responder: acp2::Responder<_>, cx| {
                    let (link, peer) = peer_for(&cx);
                    let session_id = params.session_id.to_string();
                    let Some(session) = server.session(&session_id) else {
                        return responder.respond_with_error(session_not_found(&session_id));
                    };
                    prompts::enqueue(&server, link, peer, session, params, responder).await;
                    Ok(())
                }
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            {
                let server = server.clone();
                async move |params: s::SetSessionConfigOptionRequest,
                            responder: acp2::Responder<_>,
                            _cx| {
                    let session_id = params.session_id.to_string();
                    let Some(session) = server.session(&session_id) else {
                        return responder.respond_with_error(session_not_found(&session_id));
                    };
                    let s::SessionConfigOptionValue::Id { value } = &params.value else {
                        return responder.respond_with_error(invalid_params(
                            "session config options take a value id",
                        ));
                    };
                    let changed = set_config_option(
                        &session,
                        &params.config_id.to_string(),
                        &value.to_string(),
                    )
                    .await;
                    match changed {
                        Ok(options) => responder.respond(s::SetSessionConfigOptionResponse::new(
                            config_options(options),
                        )),
                        Err(err) => responder.respond_with_error(err),
                    }
                }
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            {
                let peer_for = peer_for.clone();
                async move |params: s::CancelToolCallRequest, responder: acp2::Responder<_>, cx| {
                    let (link, _) = peer_for(&cx);
                    let session_id = params.session_id.to_string();
                    if !link.sessions.lock().unwrap().contains_key(&session_id) {
                        return responder.respond_with_error(session_not_found(&session_id));
                    }
                    let tool_call_id = params.tool_call_id.to_string();
                    if link.cancel_call(&session_id, &tool_call_id) {
                        responder.respond(s::CancelToolCallResponse::new())
                    } else {
                        responder.respond_with_error(invalid_params(format!(
                            "tool call `{tool_call_id}` is not running or cannot be cancelled"
                        )))
                    }
                }
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            {
                let peer_for = peer_for.clone();
                async move |params: s::CancelTerminalRequest, responder: acp2::Responder<_>, cx| {
                    let (link, _) = peer_for(&cx);
                    let session_id = params.session_id.to_string();
                    if !link.sessions.lock().unwrap().contains_key(&session_id) {
                        return responder.respond_with_error(session_not_found(&session_id));
                    }
                    let terminal_id = params.terminal_id.to_string();
                    if link.cancel_call(&session_id, &terminal_id) {
                        responder.respond(s::CancelTerminalResponse::new())
                    } else {
                        responder.respond_with_error(invalid_params(format!(
                            "terminal `{terminal_id}` is not running or cannot be cancelled"
                        )))
                    }
                }
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_notification(
            {
                let server = server.clone();
                let peer_for = peer_for.clone();
                async move |params: s::CancelSessionNotification, cx| {
                    let (link, _) = peer_for(&cx);
                    let id = params.session_id.to_string();
                    if let Some(session) = server.session(&id) {
                        link.cancel_pending(&id);
                        session.trigger_cancel();
                    } else {
                        server.cancel_child(&id).await;
                    }
                    Ok(())
                }
            },
            agent_client_protocol::on_receive_notification!(),
        )
}

/// Stop queued and running work, wait for the running turn to send its
/// final updates (and `idle: cancelled`), then forget the session. Shared by
/// `session/close` and `session/delete`.
async fn close_live_session(
    server: &Arc<Server>,
    link: &Link,
    session: &Arc<Live>,
) -> Result<HashSet<MessageId>, agent_client_protocol::Error> {
    session.closed.store(true, Ordering::Release);
    link.cancel_pending(&session.acp_id);
    session.trigger_cancel();
    let done = link.with_state(&session.acp_id, |state| state.worker_done.clone());
    loop {
        let changed = done.notified();
        if !link.with_state(&session.acp_id, |state| state.prompt_worker) {
            break;
        }
        changed.await;
    }
    let _turn = session.turn_lock.lock().await;
    // The wake drain holds the session. Stop it before a resume can open the
    // same one again with a new environment.
    let drain = server.drains.lock().unwrap().remove(&session.acp_id);
    if let Some(drain) = drain {
        drain.abort();
        let _ = drain.await;
    }
    let stop_background = async {
        while session.host.stop_tasks().await? > 0 {
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        Ok::<_, HostError>(())
    };
    tokio::time::timeout(std::time::Duration::from_secs(10), stop_background)
        .await
        .map_err(|_| internal_error("background cancellation did not finish; retry session/close"))?
        .map_err(|error| internal_error(error.to_string()))?;
    link.state_snapshot(&session.acp_id).await;
    server.live.lock().unwrap().remove(&session.acp_id);
    session.host.close().await;
    // Capture only after the worker has settled: a command accepted while
    // resume began must retain its live receipt through the internal rebuild.
    let commands = link.with_state(&session.acp_id, |state| {
        std::mem::take(&mut state.command_messages)
    });
    link.forget(&session.acp_id);
    Ok(commands)
}

/// What a v2 session adds to its runtime: the link's file snapshot observer
/// and the client's system prompt, if it sent one.
fn session_extras(
    link: &Arc<Link>,
    system_prompt: Option<&s::SystemPrompt>,
    additional_directories: &[s::AbsolutePath],
) -> Result<Extras, agent_client_protocol::Error> {
    let observer: ToolObserver = {
        let link = Arc::downgrade(link);
        Arc::new(move |session_id: SessionId, tool_call: &ToolCall| {
            if let Some(link) = link.upgrade() {
                link.before_tool(&session_id.to_string(), tool_call);
            }
        })
    };
    Ok(Extras {
        tool_observer: Some(observer),
        system_prompt: system_prompt.map(client_system_prompt).transpose()?,
        additional_directories: workspace_folders(additional_directories)?,
    })
}

/// `additionalDirectories` → existing directories. A folder that is not
/// there is the client's error, reported before the session opens.
fn workspace_folders(
    directories: &[s::AbsolutePath],
) -> Result<Vec<PathBuf>, agent_client_protocol::Error> {
    directories
        .iter()
        .map(|directory| {
            let path = directory.0.clone();
            if path.is_absolute() && path.is_dir() {
                Ok(path)
            } else {
                Err(invalid_params(format!(
                    "additionalDirectories: not an existing absolute directory: {}",
                    path.display()
                )))
            }
        })
        .collect()
}

/// v2 `systemPrompt` → the runtime's. Text blocks only: the system prompt is
/// instructions, and the harness has nowhere to put an image or resource.
fn client_system_prompt(
    prompt: &s::SystemPrompt,
) -> Result<ClientSystemPrompt, agent_client_protocol::Error> {
    let mut text = Vec::new();
    for block in &prompt.content {
        match block {
            s::ContentBlock::Text(block) => text.push(block.text.as_str()),
            _ => return Err(invalid_params("systemPrompt supports text content only")),
        }
    }
    let text = text.join("\n\n");
    match &prompt.mode {
        s::SystemPromptMode::Append => Ok(ClientSystemPrompt::Append(text)),
        s::SystemPromptMode::Override => Ok(ClientSystemPrompt::Override(text)),
        other => Err(invalid_params(format!(
            "unsupported systemPrompt mode `{other:?}`"
        ))),
    }
}

fn session_info(saved: SavedSession) -> s::SessionInfo {
    let mut info = s::SessionInfo::new(saved.session_id.to_string(), saved.cwd).title(saved.title);
    if let Some(updated) = saved.updated_at {
        let updated: chrono::DateTime<chrono::Utc> = updated.into();
        info = info.updated_at(updated.to_rfc3339_opts(chrono::SecondsFormat::Secs, true));
    }
    info
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_prompts_take_text_and_both_modes() {
        let text = |t: &str| s::ContentBlock::Text(s::TextContent::new(t));
        let append = s::SystemPrompt::new(vec![text("a"), text("b")]);
        assert!(matches!(
            client_system_prompt(&append).unwrap(),
            ClientSystemPrompt::Append(text) if text == "a\n\nb"
        ));
        let replace = s::SystemPrompt::new(vec![text("only")]).mode(s::SystemPromptMode::Override);
        assert!(matches!(
            client_system_prompt(&replace).unwrap(),
            ClientSystemPrompt::Override(text) if text == "only"
        ));
    }
}
