//! Coherent session hosting below [`Engine`](crate::Engine).
//!
//! A hosting plugin owns admission, canonical state, execution epochs and the
//! wakeup obligation together. It never implements agent planning. Frontend
//! access is read-only; only a claimed epoch supplies runtime write ports.

/// Reusable host qualification scenarios; never enabled by application defaults.
#[cfg(all(feature = "hosting-conformance", not(target_arch = "wasm32")))]
pub mod conformance;
mod request_metadata;
pub mod services;
pub mod spi;

mod admission;
mod configuration;
mod definitions;
mod runtime_agent;
pub use definitions::{
    AgentDefinition, AgentDefinitions, AgentHydrator, Hydrated, MAX_DEFINITION_BYTES,
    PackageHydrator,
};
pub(crate) use definitions::{DEFAULT_HYDRATED_CAPACITY, DefinitionStore, HydratedCache};
pub use runtime_agent::{RUNTIME_AGENT_FORMAT, RUNTIME_AGENT_FORMATS, RuntimeAgent};
pub mod cutover;
mod epoch_cache;
pub use everruns_contracts::runtime::input_context::InputContext;
mod live_deltas;
pub use live_deltas::{LiveAttempt, LiveDelta, LiveDeltaSink};
mod settled_store;
#[cfg(any(not(target_arch = "wasm32"), feature = "turn-loop"))]
mod turn_loop_store;
#[cfg(not(target_arch = "wasm32"))]
pub use configuration::DirectoryEnvironmentFactory;
#[doc(hidden)]
pub use cutover::LegacySessionImage;
pub use cutover::{
    BranchCheckpoint, ConversationLineage, CutoverBoundary, CutoverOptions, CutoverReport,
    ImportedWorkspaceFactory,
};
pub use everruns_contracts::execution_api::ToolApprovalDecision;
pub use everruns_core::session_commands::{ApprovalCommit, SessionConfiguration};
pub(crate) mod execution;
mod memory;
#[cfg(not(target_arch = "wasm32"))]
mod native_async;
mod retry;
pub use crate::checkpoints::{ConversationCheckpoint, MAX_CONVERSATION_CHECKPOINTS};
pub use everruns_core::session_commands::history::{
    HistoryBranch, HistoryLineage, HistorySelection, SequenceRange,
};

fn unsupported_checkpoints() -> spi::error::AgentLoopError {
    spi::error::AgentLoopError::config(
        "this session authority does not support conversation checkpoints",
    )
}
pub use everruns_core::session_commands::{
    QuestionAnswersRequest, validate_question_answers, validate_tool_resolutions,
};
pub(crate) mod query;
pub use admission::{Admission, AdmissionState, TurnAssignment, TurnRevision};
pub use memory::{AuthorityCounts, MemoryHosting};
pub use query::SessionQuerySnapshot;
#[cfg(feature = "local")]
mod sqlite;
#[cfg(feature = "local")]
pub use sqlite::SqliteHosting;
#[cfg(feature = "local")]
pub(crate) use sqlite::task_is_running_elsewhere;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use spi::{
    HostBackends, RuntimeMessage,
    actor::{ActorFence, LeasedActor, SessionActorStore},
    error::Result,
    events::ToolCompletedData,
    ids::{MessageId, SessionId, TurnId},
};
use std::{sync::Arc, time::Duration};

/// Trusted host factory for a retained, session-scoped Environment. It may
/// reconnect to durable workspace/compute services; it must be idempotent for
/// the session identity and must not perform agent lifecycle effects.
#[async_trait]
pub trait EnvironmentFactory: Send + Sync + 'static {
    /// Reopen the same workspace and permissions for this session.
    async fn open(&self, session: SessionId) -> Result<crate::Environment>;

    /// Reopen for a hosted activation under its exact claim fence. Factories
    /// without fenced writes use the ordinary session environment.
    async fn open_for_epoch(&self, session: SessionId, _fence: u64) -> Result<crate::Environment> {
        self.open(session).await
    }
}
#[async_trait]
impl<F, Fut> EnvironmentFactory for F
where
    F: Fn(SessionId) -> Fut + Send + Sync + 'static,
    Fut: std::future::Future<Output = Result<crate::Environment>> + Send,
{
    async fn open(&self, session: SessionId) -> Result<crate::Environment> {
        self(session).await
    }
}

/// Immutable, secret-free reference to trusted executable behavior.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct AgentBuild {
    /// Application registration key.
    pub agent: String,
    /// Retained Agent behavior/configuration version, independent of deployment
    /// revisions and compatible Engine library upgrades.
    pub build_id: String,
}

/// Persisted Framework runtime format understood by this Engine. This is not
/// a crate version or deployment digest; bump only for incompatible state changes.
pub const SESSION_RUNTIME_VERSION: u32 = 1;

/// Whether this Engine can reconstruct a session's exact retained behavior.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum SessionCompatibility {
    /// The runtime format and all immutable registrations are available.
    Available,
    /// Restore this Agent registration; never substitute the latest build.
    MissingBuild {
        /// Exact Agent behavior required by the session.
        required: AgentBuild,
    },
    /// Route to a compatible Engine or perform a separately checked migration.
    UnsupportedRuntimeVersion {
        /// Persisted format requested by the session.
        required: u32,
        /// Format this Engine understands.
        supported: u32,
    },
    /// Restore the registered Harness or Environment definition.
    ConfigurationUnavailable,
}

impl SessionCompatibility {
    /// Whether activation can safely reconstruct the retained registration.
    pub fn is_available(&self) -> bool {
        matches!(self, Self::Available)
    }

    pub(crate) fn suspension_reason(&self) -> &'static str {
        match self {
            Self::Available => "compatible",
            Self::MissingBuild { .. } => "retained_build_unavailable",
            Self::UnsupportedRuntimeVersion { .. } => "unsupported_runtime_version",
            Self::ConfigurationUnavailable => "retained_configuration_unavailable",
        }
    }
}

impl AgentBuild {
    /// Name trusted behavior without serializing its closures or secrets.
    pub fn new(agent: impl Into<String>, build_id: impl Into<String>) -> Self {
        Self {
            agent: agent.into(),
            build_id: build_id.into(),
        }
    }

    /// The build a team member of this agent runs as: the lead's key, a
    /// separator and the member's id, at the lead's revision.
    ///
    /// Decision: this type is the only place that knows a member's key. A
    /// member has no registration or definition of its own, so the Engine
    /// and the authorities resolve it through [`Self::lead`]: it runs its
    /// lead's code and follows its lead's revision.
    #[cfg(any(feature = "local", test))]
    pub(crate) fn member(&self, member: everruns_contracts::typed_id::AgentId) -> Self {
        Self::new(
            format!("{}{MEMBER_SEPARATOR}{}", self.agent, member.uuid().simple()),
            self.build_id.clone(),
        )
    }

    /// The lead's build and the member's id when this is a member's build
    /// ([`Self::member`]).
    pub(crate) fn lead(&self) -> Option<(Self, everruns_contracts::typed_id::AgentId)> {
        let (lead, member) = self.agent.rsplit_once(MEMBER_SEPARATOR)?;
        let member = uuid::Uuid::try_parse(member).ok()?;
        Some((Self::new(lead, self.build_id.clone()), member.into()))
    }

    /// The agent whose definitions this build follows: its lead's key for
    /// a member, its own otherwise.
    pub(crate) fn defined_agent(&self) -> &str {
        match self.agent.rsplit_once(MEMBER_SEPARATOR) {
            Some((lead, member)) if uuid::Uuid::try_parse(member).is_ok() => lead,
            _ => &self.agent,
        }
    }
}

/// Joins a lead's build key and a member's id. Build keys allow only
/// `[A-Za-z0-9_.:-]`, so the id, not the name, follows.
const MEMBER_SEPARATOR: &str = ":agent:";

/// Execution-critical protocol capabilities this Engine understands, beyond
/// its runtime format ([`SessionBinding::framework`]). Additive protocol
/// changes need no format bump: new optional fields are ignored and new
/// informational event types are skipped. A new event type that changes
/// execution (an approval, a cancel, an operation state) is instead named
/// here, and the authority lists it in [`SessionEpoch::requires`] once a
/// session's journal uses it, so an Engine that does not know it never
/// guesses. None exist yet.
pub const PROTOCOL_CAPABILITIES: &[&str] = &[];

/// Authoritative session binding. All optional configuration is immutable.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SessionBinding {
    /// Persisted Framework runtime format, independent of Agent and deployment
    /// versions. Existing version-one bindings remain readable unchanged.
    pub framework: u32,
    #[serde(flatten)]
    /// Registered executable behavior.
    pub behavior: AgentBuild,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// Portable immutable Harness definition.
    pub harness: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// Retained Environment factory key, when explicitly selected.
    pub environment: Option<String>,
    /// Optional creation metadata retained for rebuilding host catalogs.
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub metadata: Value,
}

/// Admission is distinct from consumption and turn assignment.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AdmissionReceipt {
    /// Caller-retained command identity.
    pub message_id: MessageId,
    /// Canonical input sequence.
    pub sequence: i32,
}

/// A claimed epoch, allocated exclusively by the authority.
pub struct SessionActivation {
    /// Binding read in the claim transaction.
    pub binding: SessionBinding,
    /// Claimed actor and inbox cursors.
    pub actor: LeasedActor,
    /// Capability for exactly this ownership epoch.
    pub epoch: Arc<dyn SessionEpoch>,
}

/// Authority status; suspension is observable without another execution attempt.
#[derive(Clone, Debug)]
pub struct HostingStatus {
    /// An execution epoch is currently leased according to the authority clock.
    pub executing: bool,
    /// Authority clock used for interpreting persisted deadlines.
    pub now_ms: i64,
    /// Next independent activation deadline, even while parked.
    pub wake_at: Option<i64>,
    /// Authority-allocated creation timestamp, stable across retries.
    pub created_at: String,
    /// Authoritative immutable binding.
    pub binding: SessionBinding,
    /// Work remains owed by the authority.
    pub runnable: bool,
    /// Host intervention is required before execution resumes.
    pub suspended: bool,
    /// Durable diagnostic code when host intervention is required.
    pub suspension_reason: Option<String>,
    /// Logical turn still open in the journal, including a parked turn.
    pub open_turn: Option<TurnId>,
    /// Client calls whose durable resolutions remain outstanding.
    pub waiting: Vec<crate::ToolCall>,
}

/// Whether a host needs compute now, at a retained deadline, or only after a
/// new external event. This is derived state, not another scheduling authority.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WakeState {
    /// Execution is running or runnable now.
    Active,
    /// No active compute is needed until this authority-clock deadline.
    At(i64),
    /// No scheduled compute; external input or intervention is required.
    Dormant,
}

impl HostingStatus {
    /// Derive the compute requirement without claiming or activating execution.
    pub fn wake(&self) -> WakeState {
        if self.suspended {
            WakeState::Dormant
        } else if self.executing
            || self.runnable
            || self.wake_at.is_some_and(|at| at <= self.now_ms)
        {
            WakeState::Active
        } else if let Some(at) = self.wake_at {
            WakeState::At(at)
        } else {
            WakeState::Dormant
        }
    }

    /// Stable execution API phase, derived from authoritative obligations.
    pub fn phase(&self) -> &'static str {
        if self.suspended {
            "suspended"
        } else if !self.waiting.is_empty() {
            "waitingfortoolresults"
        } else if self.executing
            || self.runnable
            || (self.open_turn.is_some() && self.wake_at.is_some())
        {
            "active"
        } else {
            "idle"
        }
    }
}

/// One coherent authority and its activation policy.
#[async_trait]
pub trait SessionHosting: Send + Sync + 'static {
    /// Whether this profile admits `Session::redirect_with_id`. An execution-
    /// only worker with no redirect-producing ingress can opt out of probing.
    fn supports_tool_batch_redirect(&self) -> bool {
        true
    }

    /// Execute a semantic command in the authority transaction using the shared
    /// Rust reducer. Remote hosts transport the command, never unchecked effects.
    async fn command(
        &self,
        session: SessionId,
        command: spi::session_commands::SessionCommand,
    ) -> Result<Value>;

    /// Resolve mixed approvals and client answers on one retained turn in one
    /// transaction. This is the command boundary for protocol resume batches.
    async fn resolve_waits(
        &self,
        session: SessionId,
        command: uuid::Uuid,
        target: TurnId,
        approvals: Vec<ApprovalCommit>,
        results: Vec<ToolCompletedData>,
    ) -> Result<()> {
        self.command(
            session,
            spi::session_commands::SessionCommand::ResolveWaits {
                id: command.to_string(),
                turn: target,
                approvals,
                results,
            },
        )
        .await
        .map(|_| ())
    }
    /// Resolve an Execution API approval batch atomically and retain its response.
    async fn submit_approvals(
        &self,
        session: SessionId,
        command: uuid::Uuid,
        turn: TurnId,
        decisions: Vec<crate::execution_api::ToolApprovalAnswer>,
    ) -> Result<crate::execution_api::SubmitToolApprovalsResponse> {
        self.submit_approvals_as(session, command, turn, decisions, None)
            .await
    }
    /// [`submit_approvals`](Self::submit_approvals) by a person the host
    /// verified (`authorizer`, a user id), recorded on each allow so a gate
    /// that depends on who answers can check them.
    async fn submit_approvals_as(
        &self,
        session: SessionId,
        command: uuid::Uuid,
        turn: TurnId,
        decisions: Vec<crate::execution_api::ToolApprovalAnswer>,
        authorizer: Option<uuid::Uuid>,
    ) -> Result<crate::execution_api::SubmitToolApprovalsResponse> {
        let request = crate::execution_api::SubmitToolApprovalsRequest {
            decisions,
            partial: false,
        };
        self.answer_approvals(session, command, turn, request, authorizer)
            .await
    }
    /// [`submit_approvals_as`](Self::submit_approvals_as) with the whole
    /// request, which can answer some requests and leave the rest open.
    async fn answer_approvals(
        &self,
        session: SessionId,
        command: uuid::Uuid,
        turn: TurnId,
        request: crate::execution_api::SubmitToolApprovalsRequest,
        authorizer: Option<uuid::Uuid>,
    ) -> Result<crate::execution_api::SubmitToolApprovalsResponse> {
        serde_json::from_value(
            self.command(
                session,
                spi::session_commands::SessionCommand::SubmitApprovals {
                    id: command.to_string(),
                    turn,
                    decisions: request.decisions,
                    authorizer,
                    partial: request.partial,
                },
            )
            .await?,
        )
        .map_err(|e| spi::error::AgentLoopError::store(e.to_string()))
    }
    /// Apply an idempotent patch to client configuration under the authority lock.
    async fn configure(
        &self,
        session: SessionId,
        command: uuid::Uuid,
        patch: SessionConfiguration,
    ) -> Result<()> {
        self.command(
            session,
            spi::session_commands::SessionCommand::Configure {
                id: command.to_string(),
                patch,
            },
        )
        .await
        .map(|_| ())
    }
    /// Atomically import prior conversation only while canonical conversation is empty.
    async fn seed_history(
        &self,
        session: SessionId,
        command: uuid::Uuid,
        messages: Vec<RuntimeMessage>,
    ) -> Result<bool> {
        serde_json::from_value(
            self.command(
                session,
                spi::session_commands::SessionCommand::Seed {
                    id: command.to_string(),
                    messages,
                },
            )
            .await?,
        )
        .map_err(|e| spi::error::AgentLoopError::store(e.to_string()))
    }
    /// The authority's conversation branch catalog (EVE-1305). Context and
    /// history reads follow its active branch; raw exports keep every event.
    /// Authorities without branch support refuse.
    async fn history_lineage(&self, _session: SessionId) -> Result<HistoryLineage> {
        Err(spi::error::AgentLoopError::config(
            "this session authority does not support conversation branch selection",
        ))
    }
    /// Activate a conversation branch while the session is quiescent, checked
    /// against `expected_revision` and retained at `command` for retries.
    /// With `ranges`, create (or confirm) `branch` over those journal
    /// sequences; without, reselect a retained branch. Compatible compaction
    /// state follows the branch in the same transaction.
    async fn select_history_branch(
        &self,
        session: SessionId,
        command: uuid::Uuid,
        expected_revision: u64,
        branch: &str,
        ranges: Option<Vec<SequenceRange>>,
    ) -> Result<HistorySelection> {
        serde_json::from_value(
            self.command(
                session,
                spi::session_commands::SessionCommand::SelectBranch {
                    id: command.to_string(),
                    expected_revision,
                    branch: branch.to_owned(),
                    ranges,
                    discard: false,
                },
            )
            .await?,
        )
        .map_err(|e| spi::error::AgentLoopError::store(e.to_string()))
    }
    /// Journal events whose sequence lies in `ranges` and after `after`, in
    /// sequence order, at most `limit` (EVE-1339). Unlike reader pages this
    /// is not limited to the active branch: conversation checkpoints use it
    /// to preview retained branches. Authorities without branch support
    /// refuse.
    async fn history_events(
        &self,
        _session: SessionId,
        _ranges: Vec<SequenceRange>,
        _after: i32,
        _limit: usize,
    ) -> Result<Vec<spi::events::Event>> {
        Err(spi::error::AgentLoopError::config(
            "this session authority does not support conversation branch selection",
        ))
    }
    /// Retained conversation checkpoints (EVE-1339), oldest first. Reached
    /// through [`Engine::checkpoints`](crate::Engine::checkpoints).
    async fn conversation_checkpoints(
        &self,
        _session: SessionId,
    ) -> Result<Vec<ConversationCheckpoint>> {
        Err(unsupported_checkpoints())
    }
    /// Take and retain a conversation checkpoint at the end of the last
    /// finished turn of the active branch, in one authority transaction:
    /// the branch, its events and the input assignments are read from the
    /// same snapshot the checkpoint is committed in. Build it with
    /// [`crate::checkpoints::CheckpointBuilder`]. Checkpoints no retained
    /// branch reaches ([`crate::checkpoints::reachable`]) are pruned in the
    /// same transaction; refuses when [`MAX_CONVERSATION_CHECKPOINTS`]
    /// reachable ones remain. Callers never prune outside this transaction.
    async fn create_conversation_checkpoint(
        &self,
        _session: SessionId,
        _label: Option<String>,
    ) -> Result<ConversationCheckpoint> {
        Err(unsupported_checkpoints())
    }
    /// Reopen a durable checkpoint selection plan before resolving current
    /// lineage. Defaults refuse so existing checkpoint authorities need no
    /// changes for the implicit-ID API.
    async fn checkpoint_command(
        &self,
        _session: SessionId,
        _command: uuid::Uuid,
    ) -> Result<Option<crate::checkpoints::CheckpointCommand>> {
        Err(unsupported_checkpoints())
    }
    /// Retain the first plan for this session and command identity atomically.
    /// Return an existing plan unchanged when another caller won the race;
    /// never overwrite it. The handle checks its operation before submission.
    /// Persist before submitting the enclosed `SelectBranch`, with its exact id.
    async fn retain_checkpoint_command(
        &self,
        _session: SessionId,
        _command: uuid::Uuid,
        _plan: crate::checkpoints::CheckpointCommand,
    ) -> Result<crate::checkpoints::CheckpointCommand> {
        Err(unsupported_checkpoints())
    }
    /// Journal sequences of `turn` after `after`, ascending, at most `limit`,
    /// on any branch. Restores use it to take a checkpoint's last turn whole,
    /// paging until an empty result, so a page may be shorter than `limit`.
    async fn turn_sequences(
        &self,
        _session: SessionId,
        _turn: TurnId,
        _after: i32,
        _limit: usize,
    ) -> Result<Vec<i32>> {
        Err(unsupported_checkpoints())
    }
    /// Forget one conversation checkpoint; `false` when it did not exist.
    /// The journal and branches are unaffected.
    async fn delete_conversation_checkpoint(
        &self,
        _session: SessionId,
        _checkpoint: uuid::Uuid,
    ) -> Result<bool> {
        Err(unsupported_checkpoints())
    }
    /// Capture a read boundary and execution settings in one authority transaction.
    async fn query_snapshot(&self, session: SessionId) -> Result<SessionQuerySnapshot>;
    /// Resolve an opaque event identity without assuming UUID time order.
    /// Persistent plugins should index this lookup. The default pages a
    /// pinned snapshot with bounded memory for small/volatile authorities.
    async fn event_sequence(&self, session: SessionId, event_id: &str) -> Result<Option<i32>> {
        use spi::{EventReadLimit, EventReadRequest};
        let log = self.reader(session).event_log;
        let mut cursor = None;
        loop {
            let mut query = EventReadRequest::new(
                session,
                EventReadLimit::new(256)
                    .map_err(|error| spi::error::AgentLoopError::store(error.to_string()))?,
            );
            if let Some(cursor) = cursor.take() {
                query = query.with_cursor(cursor);
            }
            let page = log
                .read_page(query)
                .await
                .map_err(|error| spi::error::AgentLoopError::store(error.to_string()))?;
            if let Some(event) = page
                .events
                .iter()
                .find(|event| event.id.to_string() == event_id)
            {
                return Ok(event.sequence);
            }
            match page.next_cursor {
                Some(next) => cursor = Some(next),
                None => return Ok(None),
            }
        }
    }
    /// Commit a canonical approval decision, correlated answer and wakeup.
    async fn approve_many(
        &self,
        session: SessionId,
        command: uuid::Uuid,
        approvals: Vec<ApprovalCommit>,
    ) -> Result<()> {
        self.command(
            session,
            spi::session_commands::SessionCommand::Approve {
                id: command.to_string(),
                approvals,
            },
        )
        .await
        .map(|_| ())
    }
    /// Same id and binding succeeds; conflicting reuse fails atomically.
    async fn create(&self, session: SessionId, binding: &SessionBinding) -> Result<()> {
        self.command(
            session,
            spi::session_commands::SessionCommand::Create {
                binding: serde_json::to_value(binding)
                    .map_err(|e| spi::error::AgentLoopError::config(e.to_string()))?,
            },
        )
        .await
        .map(|_| ())
    }
    /// Read binding and scheduling state.
    async fn status(&self, session: SessionId) -> Result<HostingStatus>;
    /// Commits the input, deduplicated receipt and wakeup obligation together.
    async fn admit(
        &self,
        session: SessionId,
        message: RuntimeMessage,
        cancelled: bool,
    ) -> Result<AdmissionReceipt> {
        self.admit_as(session, message, cancelled, None).await
    }
    /// [`admit`](Self::admit) with who the input acts for, kept with the
    /// input (data plane v2 "Execution context"). Only the trusted host that
    /// verified the author passes one.
    async fn admit_as(
        &self,
        session: SessionId,
        message: RuntimeMessage,
        cancelled: bool,
        context: Option<InputContext>,
    ) -> Result<AdmissionReceipt> {
        serde_json::from_value(
            self.command(
                session,
                spi::session_commands::SessionCommand::Admit {
                    message: Box::new(message),
                    cancelled,
                    context,
                },
            )
            .await?,
        )
        .map_err(|e| spi::error::AgentLoopError::store(e.to_string()))
    }
    /// Reopen an accepted command without submitting its payload again.
    async fn receipt(
        &self,
        session: SessionId,
        message: MessageId,
    ) -> Result<Option<AdmissionReceipt>>;
    /// A read-only bundle. Canonical mutations must be refused by these ports.
    fn reader(&self, session: SessionId) -> HostBackends;
    /// Framework receipts share the authority's consistency domain.
    async fn record(&self, session: SessionId, key: &str) -> Result<Option<Value>>;
    /// Commit matching pending tool results and preserve the wakeup obligation.
    async fn resolve(
        &self,
        session: SessionId,
        command: uuid::Uuid,
        target: TurnId,
        results: Vec<ToolCompletedData>,
    ) -> Result<()> {
        self.command(
            session,
            spi::session_commands::SessionCommand::Resolve {
                id: command.to_string(),
                turn: target,
                results,
            },
        )
        .await
        .map(|_| ())
    }
    /// Target a retained admission, never whichever turn happens to run later.
    async fn cancel(
        &self,
        session: SessionId,
        command: uuid::Uuid,
        input: MessageId,
    ) -> Result<()> {
        self.command(
            session,
            spi::session_commands::SessionCommand::Cancel {
                id: command.to_string(),
                input,
            },
        )
        .await
        .map(|_| ())
    }
    /// Acquire a known session using the authority clock and monotonically increasing epoch.
    async fn claim(
        &self,
        session: SessionId,
        holder: &str,
        ttl: Duration,
    ) -> Result<Option<SessionActivation>>;
    /// Whether this host's event store is down as a whole (an object store
    /// outage), judged from its own calls rather than one session's error.
    /// Engine then hands back a claim whose setup could not read the store
    /// instead of letting it count toward the poison guard (`Engine::activate`).
    fn event_store_down(&self) -> bool {
        false
    }
    /// Local profiles may also use Engine's process scheduler for latency.
    /// Durable profiles must arrange independent startup/expiry/retry wakeups;
    /// this optimization never supplies their persistence guarantee.
    fn process_scheduler(&self) -> bool {
        false
    }
    /// Optional process-local hint, signalled after this session's receipts or
    /// control state change in this process. It carries no authority: an
    /// [`Admission`] waiter re-reads receipts on every signal and still polls,
    /// so writes from other processes or remote hosts are seen without it.
    /// Without the hint every waiter pays up to one poll interval per turn.
    fn changes(&self, _session: SessionId) -> Option<Arc<tokio::sync::Notify>> {
        None
    }
    /// The agent definitions this authority keeps beside its sessions, or
    /// `None` for a profile that only hosts code-registered builds.
    ///
    /// Decision: required, with no default. A profile that wraps another
    /// must say what it does with definitions; a default that answers
    /// "none" made a wrapper that forgot to forward look like an authority
    /// with no definitions, and its sessions lost their agents.
    fn definitions(&self) -> Option<&dyn AgentDefinitions>;
    /// Attach profile-owned host services (task registry, child sessions,
    /// wakes) to an activation's runtime after reconciling lost executions.
    /// Profiles without such services keep the defaults.
    #[doc(hidden)]
    async fn prepare_activation(
        &self,
        _engine: &crate::Engine,
        _session: SessionId,
        _environment: &crate::Environment,
        backends: HostBackends,
    ) -> Result<HostBackends> {
        Ok(backends)
    }
    /// Attach services to a hosted activation using its exact claim fence.
    /// The default preserves profiles that do not need fenced services.
    #[doc(hidden)]
    async fn prepare_activation_for_epoch(
        &self,
        engine: &crate::Engine,
        session: SessionId,
        _fence: u64,
        environment: &crate::Environment,
        backends: HostBackends,
    ) -> Result<HostBackends> {
        self.prepare_activation(engine, session, environment, backends)
            .await
    }
    /// Commit a quiescent legacy session, its source boundary and ownership
    /// decision in one transaction (EVE-1298). Returns `true` when an
    /// identical cutover was already committed. Only the built-in SQLite
    /// authority supports it; reached through
    /// [`Engine::cut_over_legacy_session`](crate::Engine::cut_over_legacy_session).
    #[doc(hidden)]
    async fn import_legacy(&self, _session: SessionId, _image: LegacySessionImage) -> Result<bool> {
        Err(spi::error::AgentLoopError::config(
            "this hosting profile does not accept legacy session cutover",
        ))
    }
}

/// Per-session [`SessionHosting::changes`] hints for hosts whose sessions have
/// no in-process object to hold one. Entries are weak, so a session nobody
/// waits on costs nothing; a signal with no waiter is dropped, which is safe
/// because waiters read receipts after subscribing.
#[derive(Clone, Default)]
#[cfg_attr(not(feature = "local"), allow(dead_code))]
pub(crate) struct ChangeHints(
    Arc<
        std::sync::Mutex<
            std::collections::HashMap<SessionId, std::sync::Weak<tokio::sync::Notify>>,
        >,
    >,
);

#[cfg_attr(not(feature = "local"), allow(dead_code))]
impl ChangeHints {
    pub(crate) fn subscribe(&self, session: SessionId) -> Arc<tokio::sync::Notify> {
        let mut hints = self.0.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(hint) = hints.get(&session).and_then(std::sync::Weak::upgrade) {
            return hint;
        }
        hints.retain(|_, hint| hint.strong_count() > 0);
        let hint = Arc::new(tokio::sync::Notify::new());
        hints.insert(session, Arc::downgrade(&hint));
        hint
    }

    pub(crate) fn notify(&self, session: SessionId) {
        let hint = self
            .0
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(&session)
            .and_then(std::sync::Weak::upgrade);
        if let Some(hint) = hint {
            hint.notify_waiters();
        }
    }
}

/// Write capability scoped to one unexpired authority epoch.
#[async_trait]
pub trait SessionEpoch: Send + Sync + 'static {
    /// Optional local hint for prompt control observation. Remote ownership
    /// still observes commands on renewal; hints carry no authority.
    fn renew_poke(&self) -> Option<Arc<tokio::sync::Notify>> {
        None
    }
    /// Optional drain flag for this epoch's driver: once set, the running
    /// turn stops at its next step boundary and the lease is handed back
    /// (`SessionActorStore::hand_off_actor`) with the session still runnable,
    /// so another process resumes it at once. Hosts that move sessions
    /// between authorities set it before moving one with an open turn.
    fn hand_off(&self) -> Option<Arc<std::sync::atomic::AtomicBool>> {
        None
    }
    /// Where this epoch's live deltas go (token deltas, never stored), for a
    /// host whose watchers are in another process; see [`LiveDelta`] for the
    /// fencing each carries. `None` (the default) keeps them in-process.
    fn live_deltas(&self) -> Option<Arc<dyn LiveDeltaSink>> {
        None
    }
    /// Execution-critical protocol capabilities this session's journal uses
    /// (data plane v2 "Supported rolling upgrades"): event types that change
    /// execution, added after the session's runtime format. An Engine that
    /// lacks one hands the epoch back without running anything, so another
    /// executor can take it; see [`PROTOCOL_CAPABILITIES`].
    fn requires(&self) -> Vec<String> {
        Vec::new()
    }
    /// Whether [`Self::renew_poke`] also fires on every input admission
    /// while the epoch holds, so the driver need not renew to learn its
    /// inbox (`SessionActorDriver::with_pushed_inbox`).
    fn pushes_admissions(&self) -> bool {
        false
    }
    /// The wake time the authority held when this epoch was claimed, when
    /// the claim returned it, so the epoch can skip storing the same one.
    fn claimed_wake_at(&self) -> Option<Option<i64>> {
        None
    }
    /// Retain a timer obligation under the current epoch. Its activation is
    /// independent of frontend traffic; only Rust interprets expired waits.
    async fn schedule(&self, wake_at: Option<i64>) -> Result<()>;
    /// Coherent write ports, all fenced at mutation time.
    fn backends(&self) -> HostBackends;
    /// Driver renewal, release and bounded journal access.
    fn actor_store(&self) -> Arc<dyn SessionActorStore>;
    /// Connect refused writes to the driver's ownership-loss signal.
    fn observe_fence(&self, fence: &ActorFence);
    /// Read one lifecycle, assignment or outcome receipt.
    async fn record(&self, key: &str) -> Result<Option<Value>>;
    /// Bounded receipt scan used to recover per-turn lifecycle failures.
    async fn records(&self, prefix: &str) -> Result<Vec<(String, Value)>>;
    /// With `absent`, atomically insert only if the key does not exist.
    /// Returns false on an existing key. Every mutation checks the epoch.
    async fn commit(&self, key: &str, value: Value, absent: bool) -> Result<bool>;
    /// Insert a receipt, if absent, with the epoch's next lease write (a
    /// renew or the release) instead of a write of its own, where the
    /// authority can; it then commits only if that lease write does. For a
    /// receipt the next holder recomputes, or one no step waits on before
    /// the next lease write. The default commits it now.
    async fn commit_with_lease(&self, key: &str, value: Value) -> Result<()> {
        self.commit(key, value, true).await.map(|_| ())
    }
    /// Persist a visible suspension instead of retrying incompatible behavior.
    async fn suspend(&self, reason: &str) -> Result<()>;
}
