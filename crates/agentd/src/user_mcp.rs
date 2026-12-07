//! The turn's person's own MCP servers (`user_mcp`) on the data plane
//! (data plane v2 parity, Phase B: Console Chat).
//!
//! The person's server list is theirs across every chat and agent of the
//! org, so it stays in the control plane (`data_plane/user_mcp.rs`). A
//! session reaches it two ways, both acting as the turn's person, whom the
//! session's shard names, never the executor:
//!
//! - The manage tools' store (`UserMcpStoreExt`): each call goes over,
//!   bound to the turn the session has open.
//! - The turn's servers: asked once per turn, and they join the turn
//!   through the runtime's `TurnMcpServers` hook, under the agent's own.
//!
//! Both go to the control plane's `person_mcp` server (its
//! `person_mcp_store` and `person_mcp_servers` tools) with a session token
//! whose `act` names the person and the open turn's input message, when
//! the session's create brought that server's URL. Without it (a
//! standalone shard) a turn has neither.
//!
//! The same call brings the session's own MCP records (chat-only servers
//! and ARD MCP targets, kept in the session's storage on this shard), which
//! join every agent's turns, not only `user_mcp` ones, as v1 folds them
//! into the session's `mcpServers`.
//!
//! Decisions:
//! - Only a turn whose input has a recorded sender asks for the person's
//!   servers: a channel message, a schedule run or a subagent's task has no
//!   person. A turn asks at all only when it wants the person's servers or
//!   the session has a record (a local read), so a session with neither
//!   makes no call.
//! - The records are read by the control plane from this shard, never sent
//!   with the call: an executor names no server.
//! - The servers join the turn's resolution only, never the session
//!   record: a person's key travels as a literal header, and a record
//!   written back (a session override) must not keep it.
//! - A server that signs in as the person has its grant taken out as an
//!   agent's own per-turn grant is (`mcp::take_bindings`) and kept here by
//!   session; `mcp::AgentMcpAuth` asks its token per use. Only for a
//!   request to that server's name and address, so an agent's own server of
//!   the same name never gets the person's token.
//! - A lookup that fails leaves the turn without the person's servers, as
//!   on v1 (they add to a turn and never break it), and is not asked again
//!   in that turn.
//! - A turn's grants live only as long as its activation. The global
//!   directory holds weak references, so another session starting cannot
//!   erase an active turn's credentials.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, LazyLock, Weak};

use async_trait::async_trait;
use everruns_capabilities::capabilities::{
    USER_MCP_CAPABILITY_ID, UserMcpCallInvoker, install_user_mcp_store, user_mcp_use_enabled,
};
use everruns_contracts::typed_id::{MessageId, SessionId};
use everruns_core::ScopedMcpServers;
use everruns_core::host::{HostBackends, TurnMcpServers};
use everruns_core::mcp::{
    UserMcpStoreCall, UserMcpStoreError, UserMcpStoreReply, UserMcpStoreResult,
};
use everruns_core::session::ExecutionSession;
use everruns_core::session_mcp_servers::SESSION_MCP_SERVER_KV_PREFIX;
use parking_lot::Mutex;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::hosting::Port;
use crate::mcp::{ControllerServer, PerTurnGrant};
use everruns_contracts::runtime::capabilities::injected::{
    PERSON_MCP_SERVERS_TOOL, PERSON_MCP_STORE_TOOL,
};

/// The control plane handler's `{"ok"}`/`{"error"}` answer from the
/// `person_mcp` server's `tool` (the token names the session and the turn).
async fn answer(server: &ControllerServer, tool: &str, arguments: Value) -> Result<Value, String> {
    let text = server.call_tool(tool, arguments).await?;
    serde_json::from_str(&text).map_err(|error| error.to_string())
}

/// The control plane's server for the person's MCP servers.
pub(crate) use everruns_contracts::runtime::capabilities::injected::PERSON_MCP as SERVER;

/// One session's latest turn: its servers, and the grants of those that
/// sign in as the person (server name to its address and grant).
struct Turn {
    message: MessageId,
    servers: ScopedMcpServers,
    grants: BTreeMap<String, (String, PerTurnGrant)>,
}

type TurnState = Mutex<Option<Turn>>;

/// Lookup only: the activation owns its turn and its credential material.
static ACTIVE_TURNS: LazyLock<Mutex<HashMap<SessionId, Weak<TurnState>>>> =
    LazyLock::new(Mutex::default);

fn register(session: SessionId, turn: &Arc<TurnState>) {
    let mut active = ACTIVE_TURNS.lock();
    active.insert(session, Arc::downgrade(turn));
}

fn unregister(session: SessionId, turn: &Arc<TurnState>) {
    let weak = Arc::downgrade(turn);
    let mut active = ACTIVE_TURNS.lock();
    if active
        .get(&session)
        .is_some_and(|current| current.ptr_eq(&weak))
    {
        active.remove(&session);
    }
}

/// Whether an agent with `capabilities` has `user_mcp`, and if so whether
/// its turns use the person's servers (`use`, default on).
pub fn user_mcp(capabilities: &[everruns_contracts::CapabilityRef]) -> Option<bool> {
    capabilities
        .iter()
        .find(|c| c.id() == USER_MCP_CAPABILITY_ID)
        .map(|c| user_mcp_use_enabled(c.config_value()))
}

/// The person's grant for `server` at `url` in `session`'s latest turn.
pub(crate) fn grant(session: Uuid, server: &str, url: Option<&str>) -> Option<PerTurnGrant> {
    let turn = ACTIVE_TURNS
        .lock()
        .get(&SessionId::from_uuid(session))?
        .upgrade()?;
    let turn = turn.lock();
    let (address, grant) = turn.as_ref()?.grants.get(server)?;
    (Some(address.as_str()) == url).then(|| grant.clone())
}

/// Give `session`'s activation the `user_mcp` store and its turns the
/// person's servers, when its agent (`definition`) has `user_mcp` and the
/// session's create brought the control plane's `person_mcp` server
/// (`server`).
pub(crate) fn attach(
    mut backends: HostBackends,
    server: Option<ControllerServer>,
    port: Port,
    session: SessionId,
    definition: &Value,
) -> HostBackends {
    let Some(via) = server else {
        // A replacement activation with no controller server must not see
        // the previous activation's grant through the session lookup.
        ACTIVE_TURNS.lock().remove(&session);
        return backends;
    };
    let uses = crate::host::package(definition)
        .ok()
        .and_then(|package| user_mcp(&package.manifest().capabilities));
    let turn = Arc::new(Mutex::new(None));
    register(session, &turn);
    backends.extensions.hooks.turn_mcp_servers = Some(Arc::new(PersonServers {
        via: via.clone(),
        port,
        session,
        person: uses == Some(true),
        turn,
    }));
    let Some(_) = uses else {
        return backends;
    };
    let invoker: Arc<dyn UserMcpCallInvoker> = Arc::new(ShardUserMcpStore { via });
    let inner = backends.tool_context_extensions_factory.take();
    backends.tool_context_extensions_factory = Some(Arc::new(move |org, session| {
        let mut extensions = inner
            .as_ref()
            .map(|factory| factory(org, session))
            .unwrap_or_default();
        install_user_mcp_store(&mut extensions, invoker.clone(), None);
        extensions
    }));
    backends
}

/// The `user_mcp` store of one session, in the control plane.
struct ShardUserMcpStore {
    via: ControllerServer,
}

#[async_trait]
impl UserMcpCallInvoker for ShardUserMcpStore {
    async fn invoke(
        &self,
        // The token names the session and the open turn's person.
        _input_message: Option<Uuid>,
        call: UserMcpStoreCall,
    ) -> UserMcpStoreResult<UserMcpStoreReply> {
        let internal =
            |error: &dyn std::fmt::Display| UserMcpStoreError::Internal(error.to_string());
        let call = serde_json::to_value(&call).map_err(|e| internal(&e))?;
        let answer = answer(&self.via, PERSON_MCP_STORE_TOOL, json!({ "call": call }))
            .await
            .map_err(UserMcpStoreError::Internal)?;
        if let Some(error) = answer.get("error") {
            return Err(serde_json::from_value(error.clone()).map_err(|e| internal(&e))?);
        }
        serde_json::from_value(answer["ok"].clone()).map_err(|e| internal(&e))
    }
}

/// The servers a turn of `session` adds: its person's (when its agent has
/// `user_mcp` with `use` on) and the session's own MCP records.
struct PersonServers {
    via: ControllerServer,
    port: Port,
    session: SessionId,
    person: bool,
    turn: Arc<TurnState>,
}

impl Drop for PersonServers {
    fn drop(&mut self) {
        unregister(self.session, &self.turn);
    }
}

/// What a turn asks the control plane for.
struct Ask {
    message: MessageId,
    /// The person's servers: their message is recorded.
    person: bool,
    /// The session has MCP records.
    records: bool,
}

impl PersonServers {
    /// The open turn, and what it asks for.
    async fn open_turn(&self) -> Option<Ask> {
        let person = self.person;
        self.port
            .read(self.session, move |s| {
                let message = s.turn_input()?;
                Some(Ask {
                    message,
                    person: person && s.platform.senders.of(message).is_some(),
                    records: s
                        .authority
                        .values
                        .keys()
                        .any(|key| key.starts_with(SESSION_MCP_SERVER_KV_PREFIX)),
                })
            })
            .await
            .ok()
            .flatten()
    }

    async fn ask(&self, ask: &Ask) -> ScopedMcpServers {
        let arguments = json!({ "person": ask.person, "session_servers": ask.records });
        let answer = match answer(&self.via, PERSON_MCP_SERVERS_TOOL, arguments).await {
            Ok(answer) => answer,
            Err(message) => {
                tracing::warn!(session = %self.session, %message, "no person's MCP servers for the turn");
                return ScopedMcpServers::new();
            }
        };
        if let Some(error) = answer.get("error") {
            tracing::warn!(session = %self.session, %error, "no person's MCP servers for the turn");
            return ScopedMcpServers::new();
        }
        serde_json::from_value(answer["ok"].clone()).unwrap_or_else(|error| {
            tracing::warn!(session = %self.session, %error, "the person's MCP servers did not parse");
            ScopedMcpServers::new()
        })
    }
}

#[async_trait]
impl TurnMcpServers for PersonServers {
    async fn servers(&self, session: &ExecutionSession) -> ScopedMcpServers {
        if session.id != self.session {
            return ScopedMcpServers::new();
        }
        let Some(ask) = self.open_turn().await else {
            return ScopedMcpServers::new();
        };
        if !ask.person && !ask.records {
            *self.turn.lock() = None;
            return ScopedMcpServers::new();
        }
        let message = ask.message;
        if let Some(turn) = self.turn.lock().as_ref()
            && turn.message == message
        {
            return turn.servers.clone();
        }
        // A new turn must not borrow the previous turn's grant while its
        // own server discovery is in flight.
        *self.turn.lock() = None;
        let mut servers = self.ask(&ask).await;
        let taken = crate::mcp::take_bindings(&mut servers);
        let grants = taken
            .per_turn
            .into_iter()
            .filter_map(|(name, grant)| {
                let url = servers.get(&name)?.url.clone();
                Some((name, (url, grant)))
            })
            .collect();
        *self.turn.lock() = Some(Turn {
            message,
            servers: servers.clone(),
            grants,
        });
        servers
    }
}

#[cfg(test)]
#[path = "user_mcp_tests.rs"]
mod tests;
