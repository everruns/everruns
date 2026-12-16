//! Backend-neutral driver for one leased session, shared by native workers and object hosts.
//! Fleet polling stays with the scheduler; this driver runs a known leased session.

mod inbox;
mod lease;
mod renewals;
pub use renewals::BatchedRenewals;
pub mod store;
#[cfg(test)]
mod tests;
mod turn;

use crate::host::{DEFAULT_SESSION_LEASE_TTL, RuntimeHostAdapter, TurnDrive, WaitsOnPerson};
use async_trait::async_trait;
use everruns_contracts::typed_id::{AgentId, MessageId, SessionId, TurnId};
use std::sync::Arc;
use std::time::Duration;
use store::SessionActorStore;
use tokio::sync::{Notify, watch};
pub use turn::NO_PROGRESS_SEAL_REASON;

/// The turn a host is built for.
#[derive(Debug, Clone, Copy)]
pub struct HostTurn {
    pub org_id: i64,
    pub session_id: SessionId,
    pub agent_id: Option<AgentId>,
    /// `None` while the lease is still reading which turn it runs.
    pub input_message_id: Option<MessageId>,
}

/// How a running turn learns it must stop.
#[derive(Clone)]
pub struct TurnSignals {
    /// The turn must stop: the lease was lost or a cancel was requested.
    pub stop: watch::Receiver<bool>,
    /// A person asked to cancel the turn.
    pub cancel: watch::Receiver<bool>,
    /// The lease every event of the turn is appended under.
    pub fence: Option<store::ActorFence>,
}

/// A phase of a turn, as the host's setup reads see it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Reason,
    Act,
}

/// The hosts a session actor's turns run on.
/// Result of an application's pre-turn gate. Rejection is already retained
/// by the host before the shared driver advances the rejected input cursor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputPreparation {
    /// Planning may begin under the current epoch.
    Ready,
    /// The command has a durable rejection receipt; no model/tool may use it.
    Rejected,
}

#[async_trait]
pub trait ActorHosts: Send + Sync + 'static {
    type Host: RuntimeHostAdapter + Clone + Send + Sync + 'static;

    /// Check explicitly redirected tools against committed ingress. Hosts
    /// with no explicit redirect admission should not pay for these reads.
    fn supports_tool_batch_redirect(&self) -> bool {
        false
    }

    /// A host for `turn`, stopping its tools on `signals`.
    fn host(&self, turn: HostTurn, signals: &TurnSignals) -> Self::Host;

    /// Recover host-owned finalization before admitting another logical turn,
    /// and finish it under the live epoch before release. A terminal runtime
    /// event alone need not be the application's finalized outcome.
    async fn checkpoint(
        &self,
        _host: &Self::Host,
        _tail: &[crate::events::Event],
    ) -> everruns_contracts::error::Result<()> {
        Ok(())
    }

    /// Retain a logical turn identity before start hooks or `turn.started`.
    async fn fresh_turn_id(
        &self,
        _input: MessageId,
        proposed: TurnId,
    ) -> everruns_contracts::error::Result<TurnId> {
        Ok(proposed)
    }

    /// Await application gates under the same execution epoch as the turn.
    async fn before_turn(
        &self,
        _host: &Self::Host,
        _drive: &TurnDrive,
        _input: Option<&crate::RuntimeMessage>,
    ) -> everruns_contracts::error::Result<InputPreparation> {
        Ok(InputPreparation::Ready)
    }

    /// Record assignment before a reason can consume admitted steering.
    async fn inputs_consumed(
        &self,
        _drive: &TurnDrive,
        _inputs: &[MessageId],
    ) -> everruns_contracts::error::Result<()> {
        Ok(())
    }

    /// A phase of `drive`'s turn begins on `host`.
    fn begin_phase(&self, _host: &Self::Host, _drive: &TurnDrive, _phase: Phase) {}

    /// Wait until the events `host` queued are stored; an error when one of
    /// those stores gave up (the log has a gap; see the host write-behind queue).
    async fn flush(&self, _host: &Self::Host) -> everruns_contracts::error::Result<()> {
        Ok(())
    }

    /// Drop the events `host` queued and has not stored (the lease is lost).
    fn abandon(&self, _host: &Self::Host) {}

    /// `drive`'s turn ended on this worker (its lease is not released yet).
    async fn turn_ended(&self, _drive: &TurnDrive) {}

    /// Calls that wait on a person before they run, so resume reruns them.
    fn waits_on_person(&self) -> Option<WaitsOnPerson> {
        None
    }
}

/// Default bound on the phases of a lease that write nothing (setup before a
/// turn is driven, the flush and checkpoint after it). Generous: setup is a
/// handful of control-plane reads and the application's start gates.
pub const DEFAULT_ACTOR_STALL_TIMEOUT: Duration = Duration::from_secs(5 * 60);

/// Default number of times one lease runs its turn again after a retryable
/// (control-plane) failure before it lets the lease expire; see `turn.rs`.
pub const DEFAULT_ACTOR_CONTROL_PLANE_RETRIES: u32 = 5;
/// How long one lease keeps running its turn again while the session's event
/// store is unreachable (`AgentLoopError::is_backend_unavailable`), past
/// `control_plane_retries`; see `turn.rs`.
pub const BACKEND_OUTAGE_LIMIT: Duration = Duration::from_secs(30 * 60);
/// Default wait before the first such retry; it doubles with each one, so the
/// default retries span about 30 s, past a pool or failover blip.
pub const DEFAULT_ACTOR_CONTROL_PLANE_BACKOFF: Duration = Duration::from_secs(1);

/// Configuration of a single-session execution driver.
#[derive(Debug, Clone)]
pub struct SessionActorConfig {
    pub holder: String,
    pub lease_ttl: Duration,
    pub poison_attempts: u32,
    pub journal_page: u32,
    /// How long a lease may sit in a phase that writes nothing before it
    /// stops renewing and lets the lease expire (the stall watchdog).
    pub stall_timeout: Duration,
    /// Times one lease runs its turn again after a retryable failure (a store
    /// or transport error) before it lets the lease expire.
    pub control_plane_retries: u32,
    /// Wait before the first such retry; doubles with each one.
    pub control_plane_backoff: Duration,
}

impl SessionActorConfig {
    pub fn new(holder: impl Into<String>) -> Self {
        Self {
            holder: holder.into(),
            lease_ttl: DEFAULT_SESSION_LEASE_TTL,
            poison_attempts: 3,
            journal_page: 256,
            stall_timeout: DEFAULT_ACTOR_STALL_TIMEOUT,
            control_plane_retries: DEFAULT_ACTOR_CONTROL_PLANE_RETRIES,
            control_plane_backoff: DEFAULT_ACTOR_CONTROL_PLANE_BACKOFF,
        }
    }
}

/// Executes a leased session with the shared turn loop and log-based recovery.
pub struct SessionActorDriver<H: ActorHosts> {
    hosts: Arc<H>,
    store: Arc<dyn SessionActorStore>,
    config: SessionActorConfig,
    renew_poke: Arc<Notify>,
    /// The clock the renewers' periodic renewals line up on, so the holder's
    /// running turns share a batch ([`BatchedRenewals`]).
    renew_epoch: everruns_contracts::rt::Instant,
    /// Set when the holder drains: running turns stop at their next step
    /// boundary and hand the lease back (see `turn.rs`).
    hand_off: Arc<std::sync::atomic::AtomicBool>,
    /// See [`SessionActorDriver::with_pushed_inbox`].
    pushed_inbox: bool,
    detacher: Option<Arc<dyn crate::engine::tool_detach::ToolDetacher>>,
}

impl<H: ActorHosts> SessionActorDriver<H> {
    pub fn new(
        hosts: Arc<H>,
        store: Arc<dyn SessionActorStore>,
        config: SessionActorConfig,
    ) -> Self {
        Self {
            hosts,
            store,
            config,
            renew_poke: Arc::new(Notify::new()),
            renew_epoch: everruns_contracts::rt::Instant::now(),
            hand_off: Default::default(),
            pushed_inbox: false,
            detacher: None,
        }
    }

    /// Allow this leased activation to take over long-running server calls.
    pub fn with_tool_detacher(
        mut self,
        detacher: Option<Arc<dyn crate::engine::tool_detach::ToolDetacher>>,
    ) -> Self {
        self.detacher = detacher;
        self
    }

    /// The store pokes the renew poke ([`Self::with_renew_poke`]) on every
    /// input admission as well as on cancellation. A turn then learns new
    /// input from the renewer instead of renewing at each inbox check, which
    /// saves an authority write per check. A poke that comes too late only
    /// moves the input to the next turn.
    pub fn with_pushed_inbox(mut self) -> Self {
        self.pushed_inbox = true;
        self
    }

    /// Share the holder's drain flag. Once it is set, every running turn
    /// finishes the step it is in, stores it, and hands its lease back so
    /// another holder resumes the turn from the log at once; a turn leased
    /// after that hands off after its first step.
    pub fn with_hand_off(mut self, hand_off: Arc<std::sync::atomic::AtomicBool>) -> Self {
        self.hand_off = hand_off;
        self
    }

    /// Wake the renewer on a cancellation notification.
    pub fn with_renew_poke(mut self, poke: Arc<Notify>) -> Self {
        self.renew_poke = poke;
        self
    }

    /// Line the periodic renewals up on the holder's clock rather than this
    /// driver's start. A holder that runs one driver per lease passes one
    /// epoch to all of them (and one [`BatchedRenewals`] store), so its
    /// running turns renew in the same batch.
    pub fn with_renew_epoch(mut self, epoch: everruns_contracts::rt::Instant) -> Self {
        self.renew_epoch = epoch;
        self
    }
}
