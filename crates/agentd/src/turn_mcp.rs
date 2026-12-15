//! Operator-declared per-turn MCP discovery, independent of a platform's
//! capability catalog. The activation owns every discovered header and grant.

use std::collections::{BTreeMap, HashMap};
use std::str::FromStr;
use std::sync::{Arc, LazyLock, Weak};
use std::time::Duration;

use async_trait::async_trait;
use everruns_contracts::error::{AgentLoopError, Result};
use everruns_contracts::runtime::mcp_discovery::{
    MAX_TURN_MCP_CAPABILITIES, MAX_TURN_MCP_CONTEXT_BYTES, MAX_TURN_MCP_SERVERS, TURN_MCP_TOOL,
    TurnMcpContext, validate_discovered_servers,
};
use everruns_contracts::typed_id::{MessageId, SessionId};
use everruns_core::ScopedMcpServers;
use everruns_core::host::{HostBackends, TurnMcpServers};
use everruns_core::session::ExecutionSession;
use everruns_core::session_mcp_servers::{SESSION_MCP_SERVER_KV_PREFIX, SessionMcpServer};
use parking_lot::Mutex;
use serde_json::{Value, json};

use crate::hosting::Port;
use crate::mcp::{Acting, ControllerServer, PerTurnGrant};
use crate::providers::OrgMaterial;

const DISCOVERY_TIMEOUT: Duration = Duration::from_secs(10);

/// An operator's trusted runtime capability, `NAME=URL`. User agent
/// definitions cannot select the service or signing authority.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpServiceHook {
    name: String,
    url: String,
}

impl McpServiceHook {
    pub fn name(&self) -> &str {
        &self.name
    }
    pub fn url(&self) -> &str {
        &self.url
    }
}

impl FromStr for McpServiceHook {
    type Err = String;
    fn from_str(spec: &str) -> std::result::Result<Self, Self::Err> {
        let (name, address) = spec
            .split_once('=')
            .ok_or("runtime MCP hook must be NAME=URL")?;
        if name.is_empty()
            || name.len() > 40
            || !name
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_' || c == b'-')
        {
            return Err("invalid runtime MCP capability name".into());
        }
        let url = url::Url::parse(address).map_err(|_| "invalid runtime MCP URL")?;
        if address.len() > 2048
            || !["http", "https"].contains(&url.scheme())
            || url.host_str().is_none()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(
                "runtime MCP URL must be HTTP(S) without credentials, query, or fragment".into(),
            );
        }
        Ok(Self {
            name: name.to_owned(),
            url: address.to_owned(),
        })
    }
}

struct Turn {
    message: MessageId,
    servers: ScopedMcpServers,
    grants: BTreeMap<String, (String, PerTurnGrant)>,
}

struct Activation {
    material: Weak<dyn OrgMaterial>,
    turn: Mutex<Option<Turn>>,
}

static ACTIVE: LazyLock<Mutex<HashMap<SessionId, Weak<Activation>>>> =
    LazyLock::new(Mutex::default);

/// An exact server/address grant of the current activation and current turn.
pub(crate) fn grant(session: uuid::Uuid, server: &str, url: Option<&str>) -> Option<PerTurnGrant> {
    let session = SessionId::from_uuid(session);
    let activation = ACTIVE.lock().get(&session)?.upgrade()?;
    let turn = activation.turn.lock();
    let turn = turn.as_ref()?;
    if activation.material.upgrade()?.open_turn(session) != Some(turn.message) {
        return None;
    }
    let (address, grant) = turn.grants.get(server)?;
    (Some(address.as_str()) == url).then(|| {
        let mut grant = grant.clone();
        grant.input = Some(turn.message);
        grant
    })
}

struct Snapshot {
    message: MessageId,
    context: TurnMcpContext,
}

#[async_trait]
trait Context: Send + Sync {
    async fn snapshot(&self) -> Result<Option<Snapshot>>;
    async fn current_turn(&self) -> Result<Option<MessageId>> {
        Ok(self.snapshot().await?.map(|snapshot| snapshot.message))
    }
}

struct ShardContext {
    port: Port,
    session: SessionId,
}

#[async_trait]
impl Context for ShardContext {
    async fn current_turn(&self) -> Result<Option<MessageId>> {
        self.port
            .read(self.session, |state| state.turn_input())
            .await
    }
    async fn snapshot(&self) -> Result<Option<Snapshot>> {
        // Clone only bounded serialized records while holding the replica
        // lock, then parse them outside it on the turn's runtime.
        let raw = self
            .port
            .read(self.session, |state| {
                let Some(message) = state.turn_input() else {
                    return Ok(None);
                };
                let mut records = Vec::new();
                let mut bytes = 0usize;
                for (key, value) in state
                    .authority
                    .values
                    .range(SESSION_MCP_SERVER_KV_PREFIX.to_owned()..)
                {
                    if !key.starts_with(SESSION_MCP_SERVER_KV_PREFIX) {
                        break;
                    }
                    bytes = bytes.saturating_add(key.len()).saturating_add(value.len());
                    if records.len() == MAX_TURN_MCP_SERVERS || bytes > MAX_TURN_MCP_CONTEXT_BYTES {
                        return Err("turn MCP context exceeds its limit".to_owned());
                    }
                    records.push(value.clone());
                }
                let declared = state
                    .definition
                    .get("capabilities")
                    .and_then(Value::as_array);
                if declared.is_some_and(|entries| entries.len() > MAX_TURN_MCP_CAPABILITIES) {
                    return Err("turn MCP capability context exceeds its limit".to_owned());
                }
                let mut capabilities = Vec::new();
                for entry in declared.into_iter().flatten() {
                    let id = entry
                        .as_str()
                        .or_else(|| entry.get("ref").and_then(Value::as_str))
                        .ok_or("invalid turn MCP capability context")?;
                    if id.is_empty() || id.len() > 128 {
                        return Err("turn MCP capability context exceeds its limit".to_owned());
                    }
                    capabilities.push(id.to_owned());
                }
                Ok(Some((message, records, capabilities)))
            })
            .await?
            .map_err(AgentLoopError::store)?;
        let Some((message, records, capabilities)) = raw else {
            return Ok(None);
        };
        let mut session_servers = ScopedMcpServers::new();
        for value in records {
            let record: SessionMcpServer = serde_json::from_str(&value)
                .map_err(|_| AgentLoopError::store("invalid session MCP discovery record"))?;
            session_servers.insert(record.name, record.server);
        }
        let context = TurnMcpContext {
            capabilities,
            session_servers,
        };
        context.validate().map_err(AgentLoopError::store)?;
        Ok(Some(Snapshot { message, context }))
    }
}

struct Discovery {
    hook: McpServiceHook,
    session: SessionId,
    source: Arc<dyn Context>,
    activation: Arc<Activation>,
    // Coalesce concurrent requests in this activation without a fleet-wide
    // lock. Failures are cached only for this turn, like successful discovery.
    gate: tokio::sync::Mutex<()>,
}

impl Discovery {
    fn new(
        hook: McpServiceHook,
        session: SessionId,
        source: Arc<dyn Context>,
        material: Weak<dyn OrgMaterial>,
    ) -> Self {
        let activation = Arc::new(Activation {
            material,
            turn: Mutex::new(None),
        });
        ACTIVE.lock().insert(session, Arc::downgrade(&activation));
        Self {
            hook,
            session,
            source,
            activation,
            gate: tokio::sync::Mutex::new(()),
        }
    }

    async fn fetch(&self, snapshot: &Snapshot) -> std::result::Result<ScopedMcpServers, String> {
        // Bind to this exact recorded message, even if the open turn changes
        // while discovery is in flight. The body cannot supply identity.
        let via = ControllerServer::acting(
            Some(&self.activation.material),
            self.session,
            Acting::Message(snapshot.message),
            &self.hook.name,
            &self.hook.url,
        )
        .ok_or("turn MCP discovery has no signing material")?;
        let arguments = json!({ "context": snapshot.context });
        let text = tokio::time::timeout(DISCOVERY_TIMEOUT, via.call_tool(TURN_MCP_TOOL, arguments))
            .await
            .map_err(|_| "turn MCP discovery timed out")?
            .map_err(|_| "turn MCP discovery failed")?;
        if text.len() > MAX_TURN_MCP_CONTEXT_BYTES {
            return Err("turn MCP answer exceeds its byte limit".into());
        }
        let answer: Value = serde_json::from_str(&text).map_err(|_| "invalid turn MCP answer")?;
        if answer.get("error").is_some() {
            return Err("turn MCP discovery was refused".into());
        }
        let servers = answer.get("ok").ok_or("invalid turn MCP answer")?;
        let servers: ScopedMcpServers =
            serde_json::from_value(servers.clone()).map_err(|_| "invalid turn MCP servers")?;
        validate_discovered_servers(&servers)?;
        Ok(servers)
    }
}

impl Drop for Discovery {
    fn drop(&mut self) {
        let weak = Arc::downgrade(&self.activation);
        let mut active = ACTIVE.lock();
        if active
            .get(&self.session)
            .is_some_and(|current| current.ptr_eq(&weak))
        {
            active.remove(&self.session);
        }
    }
}

#[async_trait]
impl TurnMcpServers for Discovery {
    async fn servers(&self, session: &ExecutionSession) -> ScopedMcpServers {
        if session.id != self.session {
            return ScopedMcpServers::new();
        }
        let message = match self.source.current_turn().await {
            Ok(Some(message)) => message,
            _ => {
                *self.activation.turn.lock() = None;
                return ScopedMcpServers::new();
            }
        };
        // Revoke the old turn before waiting for another discovery call.
        if self
            .activation
            .turn
            .lock()
            .as_ref()
            .is_some_and(|turn| turn.message != message)
        {
            *self.activation.turn.lock() = None;
        }
        let _guard = self.gate.lock().await;
        let current = match self.source.current_turn().await {
            Ok(Some(message)) => message,
            _ => {
                *self.activation.turn.lock() = None;
                return ScopedMcpServers::new();
            }
        };
        if let Some(turn) = self.activation.turn.lock().as_ref()
            && turn.message == current
        {
            return turn.servers.clone();
        }
        let snapshot = match self.source.snapshot().await {
            Ok(Some(snapshot)) => snapshot,
            _ => {
                *self.activation.turn.lock() = None;
                return ScopedMcpServers::new();
            }
        };
        *self.activation.turn.lock() = None;
        let mut servers = match self.fetch(&snapshot).await {
            Ok(servers) => servers,
            Err(_) => {
                // Service responses may contain credential material; log no
                // response text. An explicit hook never falls back to legacy.
                tracing::warn!(session = %self.session, "turn MCP discovery did not produce servers");
                ScopedMcpServers::new()
            }
        };
        if self.source.current_turn().await.ok().flatten() != Some(snapshot.message) {
            return ScopedMcpServers::new();
        }
        let taken = crate::mcp::take_bindings(&mut servers);
        // Discovery returns concrete headers, or per-use grants. Never
        // silently discard unresolved secrets a service forgot to resolve.
        if !taken.headers.is_empty() || !taken.oauth.is_empty() {
            servers.clear();
        }
        let grants = taken
            .per_turn
            .into_iter()
            .filter_map(|(name, grant)| {
                Some((name.clone(), (servers.get(&name)?.url.clone(), grant)))
            })
            .collect();
        *self.activation.turn.lock() = Some(Turn {
            message: snapshot.message,
            servers: servers.clone(),
            grants,
        });
        servers
    }
}

/// Replace legacy discovery only when the operator declared this hook.
/// Its absence preserves deployments that have not rolled their controller.
pub(crate) fn attach(
    mut backends: HostBackends,
    material: Option<&Weak<dyn OrgMaterial>>,
    port: Port,
    session: SessionId,
) -> HostBackends {
    let Some(material) = material else {
        return backends;
    };
    let Some(hook) = material
        .upgrade()
        .and_then(|material| material.turn_mcp_hook())
    else {
        return backends;
    };
    backends.extensions.hooks.turn_mcp_servers = Some(Arc::new(Discovery::new(
        hook,
        session,
        Arc::new(ShardContext { port, session }),
        material.clone(),
    )));
    backends
}

#[cfg(test)]
#[path = "turn_mcp_tests.rs"]
mod tests;
