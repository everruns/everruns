//! The control plane's Engine session authority, as a worker sees it (data
//! plane v2 step 4): a leased session's Engine binding and the Engine's
//! session state on its actor row, every write fenced by the lease.
//!
//! The control plane's own adapters implement it over the same repository
//! methods the v1 worker link served.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use everruns_contracts::error::Result;
use everruns_contracts::typed_id::{AgentId, HarnessId, SessionId};
use serde_json::Value;

/// A claimed session's Engine binding. Names no platform record.
#[derive(Debug, Clone, PartialEq)]
pub struct EngineBinding {
    pub agent_key: String,
    pub revision: String,
    /// The session runtime format the binding was created with.
    pub runtime: u32,
    pub suspended_reason: Option<String>,
    /// Milliseconds since the epoch.
    pub wake_at_ms: Option<i64>,
    /// The Engine's `SessionConfiguration` JSON: the session's model and
    /// session capabilities.
    pub configuration: Value,
    /// RFC 3339.
    pub created_at: String,
    /// The platform agent and harness the session's events name. The
    /// worker's event port stamps them; the Engine never sees them.
    pub event_agent_id: Option<AgentId>,
    pub event_harness_id: Option<HarnessId>,
    /// The platform workspace the session's files live in.
    pub files_workspace_id: uuid::Uuid,
}

/// The answer to [`EngineSessions::claim`].
#[derive(Debug, Clone, PartialEq)]
pub enum EngineClaim {
    /// The lease is not the caller's any more: stop without writing.
    Lost,
    /// Run this lease on the worker's own host.
    Legacy,
    /// Run it on the Engine.
    Bound(Box<EngineBinding>),
}

/// The lease a write presents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineFence {
    pub holder: String,
    pub fence: u64,
}

/// Engine session state over the control plane.
#[async_trait]
pub trait EngineSessions: Send + Sync + 'static {
    /// Claim `session`'s binding for the lease `fence` names: between turns
    /// it moves to its key's current revision; an unbound session of an
    /// enrolled org binds here.
    async fn claim(&self, session: SessionId, fence: &EngineFence) -> Result<EngineClaim>;
    /// A published revision's `RuntimeAgent` declaration.
    async fn definition(&self, agent_key: &str, revision: &str) -> Result<Option<Value>>;
    /// One receipt.
    async fn record(&self, session: SessionId, key: &str) -> Result<Option<Value>>;
    /// Receipts whose key starts with `prefix`, in key order.
    async fn records(&self, session: SessionId, prefix: &str) -> Result<Vec<(String, Value)>>;
    /// Write a receipt (with `absent`, only a new key). `None` when the lease
    /// is lost; otherwise whether it was written.
    async fn commit(
        &self,
        session: SessionId,
        fence: &EngineFence,
        key: &str,
        value: &Value,
        absent: bool,
    ) -> Result<Option<bool>>;
    /// Suspend the session. Whether the lease was held.
    async fn suspend(&self, session: SessionId, fence: &EngineFence, reason: &str) -> Result<bool>;
    /// Set or clear the session's timer. Whether the lease was held.
    async fn schedule(
        &self,
        session: SessionId,
        fence: &EngineFence,
        wake_at_ms: Option<i64>,
    ) -> Result<bool>;
}

/// The leases the control plane routed to the Engine
/// (`LeasedActor.engine`). The lease store records them as it leases; the
/// actor loop takes each one as it starts the lease.
///
/// Decision: a side table rather than a field of the shared `LeasedActor`,
/// which the Framework's hosting contract exposes and which must not carry
/// a platform routing decision.
#[derive(Default)]
pub struct EngineRoutes(Mutex<HashSet<(SessionId, u64)>>);

impl EngineRoutes {
    pub fn new() -> Arc<Self> {
        Arc::default()
    }

    /// The lease of `session` at `fence` runs on the Engine.
    pub fn route(&self, session: SessionId, fence: u64) {
        self.0
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert((session, fence));
    }

    /// Whether the lease runs on the Engine; forgets it either way.
    pub fn take(&self, session: SessionId, fence: u64) -> bool {
        self.0
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&(session, fence))
    }
}

/// A worker's link to the Engine session authority: the authority, and the
/// table its lease store records Engine routes in.
#[derive(Clone)]
pub struct EngineLink {
    pub sessions: Arc<dyn EngineSessions>,
    pub routes: Arc<EngineRoutes>,
}
