//! Threads: one session hands followed work to child sessions.
//!
//! Stability: alpha.
//!
//! An agent starts other agents one of two ways, never both:
//!
//! - **Spawn agents** ([`SpawnAgents`](crate::SpawnAgents),
//!   [`AgentBuilder::spawns`](crate::AgentBuilder::spawns)): a one-off call.
//!   A brief goes in, a result comes back, and the child is done.
//! - **Threads** ([`Threads`], [`AgentBuilder::threads_with`](crate::AgentBuilder::threads_with)):
//!   followed work. The agent starts a **thread** (a child session working
//!   one piece of work), sends it follow-ups, and closes it when the work is
//!   accepted. A thread reports through tools of its own: progress, a finish
//!   with a summary, a question for its parent, a hand back. Every report
//!   wakes the parent with an automatic update, so the person keeps talking
//!   to one session while the work happens elsewhere.
//!
//! Add [`Coordinator`] next to [`Threads`] to make the agent behave as a
//! coordinator: it routes work to threads instead of doing it itself.
//!
//! Threads need the `local` feature and an agent built with
//! [`AgentBuilder::local`](crate::AgentBuilder::local): threads and their
//! assignments live in the local profile's SQLite store. Threads run in the
//! parent's [`Engine`].
//!
//! # Example
//!
//! ```no_run
//! # async fn example() -> Result<(), Box<dyn std::error::Error>> {
//! use everruns::threads::{self, Coordinator, Threads};
//! use everruns::{Agent, Engine, LocalConfig, Model};
//!
//! let agent = Agent::builder()
//!     .instructions("Hand each piece of work to a thread.")
//!     .model(Model::simulated("On it."))
//!     .capability(Threads::new().max_open(3))
//!     .capability(Coordinator)
//!     .local(LocalConfig::new("./.everruns"))
//!     .build()?;
//! let session = Engine::new().create(agent);
//! session.run("Plan the launch: copy, pricing page, and a demo video.").await?;
//! for thread in threads::list(&session).await? {
//!     println!("{:?}  {}", thread.status, thread.title);
//! }
//! # Ok(())
//! # }
//! ```

// Decision: the Framework runs threads through the engine that owns the
// parent (`EngineSessionRunner`), so a thread is an ordinary engine session
// the application can resume and read like any other.
// Decision: a thread runs this agent (`self`) or one of the agents added with
// `AgentBuilder::threads_with`. A local profile has no agent catalog to look
// any other agent up in, so the runner refuses any other agent id.
// Decision: the wake path covers `assignment` tasks only. Other task kinds
// keep their existing between-turn delivery; widening the waker would change
// how every local background task reaches its session.
// Decision: thread turns the runner starts are settled right after they end.
// A turn the application starts on a thread directly is not settled: the
// person talks to the parent, and it routes (user decision, 2026-10-08).

use std::collections::HashSet;
use std::sync::{Arc, Mutex, Weak};
pub(crate) mod lifecycle;
pub(crate) mod work;
use work::{Delivery, ThreadWork};

use async_trait::async_trait;
use everruns_capabilities::capabilities::threads::{
    THREAD_RESOLVED_DETAIL, ThreadTurn, settle_thread_assignment, settle_thread_turn,
};
use everruns_capabilities::{PlatformCreateSessionRequest, PlatformMessage};
use everruns_contracts::error::{AgentLoopError, Result};
use everruns_contracts::typed_id::{AgentId, HarnessId, SessionId};
use everruns_contracts::{error_causes::WithCauses as _, turn::TurnStopReason};
use everruns_core::conversation;
use everruns_core::host::{
    EventHistory, EventHistoryReadLimit, EventHistoryReadRequest, EventReadLimit, EventReadRequest,
    MAX_EVENT_HISTORY_PAGE_SIZE, RuntimeSessionStore, SessionBuilder,
};
use everruns_core::session::ExecutionSession;
use everruns_core::session_task::{
    SessionTask, SessionTaskFilter, SessionTaskRegistry, SessionTaskState, TASK_KIND_ASSIGNMENT,
};
use everruns_core::{
    InputMessage, ObservingTaskRegistry, RuntimeMessageRole, TaskTransition,
    TaskTransitionObserver, wake_text_for,
};

use crate::engine::{Engine, WeakEngine};
use crate::local::LocalSessionRunner;
use crate::{CapabilityRef, CapabilitySpec, IntoCapability, Session};

/// Input supplied to trusted host code provisioning a child session workspace.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct ThreadWorkspaceRequest {
    /// Stable identity allocated before provisioning; use it for a durable root.
    pub session_id: SessionId,
    /// The session handing off work.
    pub parent_session_id: SessionId,
    /// The model-supplied title, for display only; never use it as a path.
    pub title: String,
}

/// Provisions an exclusive workspace for each new local child session.
///
/// The host may create a Git worktree or another backend-owned root. The head's
/// filesystem supplies both file tools and host-shell containment. Provisioning
/// is called only on creation: resume reopens the persisted binding through
/// [`Self::backend`], and must never silently provision a replacement.
/// The backend must reject invalid or unavailable bindings on reopen, never
/// create replacement storage. Bindings must be durable and credential-free.
/// Roots must be disjoint from the parent and siblings; additional writable
/// roots remain host policy.
#[async_trait]
pub trait ThreadWorkspaceProvider: Send + Sync {
    /// Backend registered for reopening these heads after process restart.
    /// Return the same instance used by the created heads (clone its `Arc`).
    fn backend(&self) -> Arc<dyn crate::WorkspaceBackend>;

    /// Provision a new, exclusive head for this session.
    async fn create(
        &self,
        request: ThreadWorkspaceRequest,
    ) -> std::result::Result<crate::WorkspaceHead, crate::WorkspaceError>;
}
pub(crate) const DELIVERY_TURN: &str = "everruns.thread_delivery_turn";
pub(crate) const RECOVERY_NOTE: &str = "Automatic thread recovery: the local host restarted during this assignment. Tracked host-shell commands owned by this thread were stopped and cancellation was requested for its still-running background work. Check what survived, then continue the same assignment or call finish. External effects may have completed; inspect their state before repeating them.";

/// Capability id of [`Threads`].
pub const CAPABILITY_ID: &str = everruns_contracts::capability::delegation::THREADS_CAPABILITY_ID;
/// Capability id of [`Coordinator`].
pub const COORDINATOR_CAPABILITY_ID: &str =
    everruns_contracts::capability::delegation::COORDINATOR_CAPABILITY_ID;

/// Lets an agent start threads, message them, and close them.
///
/// Defaults: threads run this agent, at most 8 are open at once, 100 in
/// total. Add other agents threads may run with
/// [`AgentBuilder::threads_with`](crate::AgentBuilder::threads_with).
#[derive(Clone, Debug)]
pub struct Threads {
    run_self: bool,
    max_open: Option<u64>,
    max_total: Option<u64>,
}

impl Default for Threads {
    fn default() -> Self {
        Self {
            run_self: true,
            max_open: None,
            max_total: None,
        }
    }
}

impl Threads {
    /// Threads with the default limits, running this agent.
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether a thread may run this agent itself (default `true`). Turn it
    /// off when threads should only run the agents added with
    /// [`AgentBuilder::threads_with`](crate::AgentBuilder::threads_with).
    pub fn run_self(mut self, enabled: bool) -> Self {
        self.run_self = enabled;
        self
    }

    /// Most threads open at the same time.
    pub fn max_open(mut self, limit: u64) -> Self {
        self.max_open = Some(limit);
        self
    }

    /// Most threads this agent may ever start.
    pub fn max_total(mut self, limit: u64) -> Self {
        self.max_total = Some(limit);
        self
    }
}

impl IntoCapability for Threads {
    fn into_capability(self) -> CapabilitySpec {
        let mut config = serde_json::Map::new();
        config.insert("self".into(), self.run_self.into());
        if let Some(limit) = self.max_open {
            config.insert("max_open".into(), limit.into());
        }
        if let Some(limit) = self.max_total {
            config.insert("max_total".into(), limit.into());
        }
        CapabilityRef::new(CAPABILITY_ID)
            .config(serde_json::Value::Object(config))
            .into()
    }
}

/// Makes an agent behave as a coordinator: it hands work to threads, follows
/// them, and reports back, instead of doing the work itself. Behaviour only
/// (a prompt); needs [`Threads`].
#[derive(Clone, Copy, Debug, Default)]
pub struct Coordinator;

impl IntoCapability for Coordinator {
    fn into_capability(self) -> CapabilitySpec {
        CapabilityRef::new(COORDINATOR_CAPABILITY_ID).into()
    }
}

/// Where a thread stands, from its latest assignment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ThreadStatus {
    /// The thread asked a question, or its work failed.
    NeedsYou,
    /// The thread is working.
    Working,
    /// The thread finished; its parent has not closed it yet.
    ReadyForReview,
    /// The work was cancelled and the thread was left open.
    Open,
    /// The parent closed the thread.
    Closed,
}

/// One thread a session started.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Thread {
    /// The thread's session id; [`Engine::resume`] opens it.
    pub id: SessionId,
    /// Title of the latest assignment.
    pub title: String,
    /// Where the thread stands.
    pub status: ThreadStatus,
    /// The thread's completion summary, once it finished.
    pub summary: Option<String>,
    /// The question the thread is waiting on, if any.
    pub question: Option<String>,
    /// Checklist steps as `(title, status)`, e.g. `("Draft copy", "done")`.
    pub checklist: Vec<(String, String)>,
    /// Units of work this thread has carried.
    pub assignments: usize,
}

/// The threads a session started, oldest first.
pub async fn list(session: &Session) -> std::result::Result<Vec<Thread>, AgentLoopError> {
    let execution = session.inner().execution.clone();
    let backends = execution
        .backends()
        .await
        .map_err(crate::agent::BackendInitError::into_agent_loop)?;
    let Some(registry) = backends.host.session_task_registry.clone() else {
        return Ok(Vec::new());
    };
    let tasks = registry
        .list(
            execution.session_id(),
            Some(&SessionTaskFilter {
                kind: Some(TASK_KIND_ASSIGNMENT.to_string()),
                state: None,
            }),
        )
        .await?;
    let mut threads: Vec<(SessionTask, usize)> = Vec::new();
    for task in tasks {
        let Some(thread) = task.links.child_session_id else {
            continue;
        };
        match threads
            .iter_mut()
            .find(|(latest, _)| latest.links.child_session_id == Some(thread))
        {
            Some((latest, count)) => {
                *count += 1;
                if task.created_at > latest.created_at {
                    *latest = task;
                }
            }
            None => threads.push((task, 1)),
        }
    }
    Ok(threads
        .into_iter()
        .map(|(task, assignments)| Thread {
            id: task.links.child_session_id.expect("filtered above"),
            title: task.display_name.clone(),
            status: thread_status(&task),
            summary: task.summary.clone(),
            question: task.input_request.as_ref().map(|r| r.prompt.clone()),
            checklist: task
                .progress
                .as_ref()
                .map(|progress| {
                    progress
                        .steps
                        .iter()
                        .map(|step| {
                            let status = serde_json::to_value(step.status)
                                .ok()
                                .and_then(|value| value.as_str().map(str::to_string))
                                .unwrap_or_default();
                            (step.title.clone(), status)
                        })
                        .collect()
                })
                .unwrap_or_default(),
            assignments,
        })
        .collect())
}

fn thread_status(task: &SessionTask) -> ThreadStatus {
    if task.state_detail.as_deref() == Some(THREAD_RESOLVED_DETAIL) {
        return ThreadStatus::Closed;
    }
    match task.state {
        SessionTaskState::AwaitingInput | SessionTaskState::Failed => ThreadStatus::NeedsYou,
        SessionTaskState::Queued | SessionTaskState::Running => ThreadStatus::Working,
        SessionTaskState::Succeeded => ThreadStatus::ReadyForReview,
        _ => ThreadStatus::Open,
    }
}

// Engine wiring.

/// Engines sharing one local backend bundle. Threads and wakes reach a session
/// through whichever engine holds it.
#[derive(Default)]
pub(crate) struct EngineHub {
    engines: Mutex<Vec<WeakEngine>>,
    runner: Mutex<Option<Weak<EngineSessionRunner>>>,
    recovering: Mutex<HashSet<SessionId>>,
}

impl EngineHub {
    pub(crate) fn register(&self, engine: &Engine) {
        let mut engines = self.engines.lock().unwrap_or_else(|p| p.into_inner());
        engines.retain(|weak| weak.upgrade().is_some());
        if !engines.iter().any(|weak| weak.is(engine)) {
            engines.push(engine.downgrade());
        }
    }

    pub(crate) fn bind_runner(&self, runner: &Arc<EngineSessionRunner>) {
        *self.runner.lock().unwrap_or_else(|p| p.into_inner()) = Some(Arc::downgrade(runner));
    }

    pub(crate) fn recover(&self, engine: &Engine) {
        let runner = self
            .runner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
            .and_then(Weak::upgrade);
        let Some(runner) = runner else {
            return;
        };
        for parent in engine.local_session_ids() {
            if !self
                .recovering
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .insert(parent)
            {
                continue;
            }
            let runner = runner.clone();
            tokio::spawn(async move {
                loop {
                    if runner.hub.owner(parent).is_none() {
                        break;
                    }
                    if let Err(error) = runner.recover_parent(parent).await {
                        tracing::warn!(%parent,error = %error.with_causes(),"thread recovery failed");
                    }
                    everruns_contracts::rt::sleep(std::time::Duration::from_secs(2)).await;
                }
                runner
                    .hub
                    .recovering
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .remove(&parent);
            });
        }
    }

    fn owner(&self, session_id: SessionId) -> Option<Engine> {
        let engines = self.engines.lock().unwrap_or_else(|p| p.into_inner());
        engines
            .iter()
            .filter_map(WeakEngine::upgrade)
            .find(|engine| engine.agent(session_id).is_some())
    }
}

/// Wrap the profile's task registry so assignment updates wake parents.
pub(crate) fn observed_registry(
    inner: Arc<dyn SessionTaskRegistry>,
    hub: Arc<EngineHub>,
) -> Arc<dyn SessionTaskRegistry> {
    Arc::new(ObservingTaskRegistry::new(inner).with_observer(Arc::new(CoordinatorWaker { hub })))
}

/// Starts (or steers) a parent turn with an automatic update when one of
/// its assignments changes, the Framework form of the server's task waker.
struct CoordinatorWaker {
    hub: Arc<EngineHub>,
}

#[async_trait]
impl TaskTransitionObserver for CoordinatorWaker {
    async fn on_transition(
        &self,
        task: &SessionTask,
        transition: TaskTransition,
    ) -> anyhow::Result<()> {
        if task.kind == TASK_KIND_ASSIGNMENT
            && task.state_detail.as_deref() == Some(THREAD_RESOLVED_DETAIL)
        {
            let runner = self
                .hub
                .runner
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .as_ref()
                .and_then(Weak::upgrade);
            if let (Some(runner), Some(thread)) = (runner, task.links.child_session_id)
                && runner.work.owned(thread, task.session_id)?
                && runner
                    .sessions
                    .get_session(thread)
                    .await?
                    .is_some_and(|record| record.parent_session_id == Some(task.session_id))
            {
                runner.cancel_thread(thread).await?;
            }
        }
        // Resolution is the parent's own act; it needs no update about it.
        if task.kind != TASK_KIND_ASSIGNMENT
            || task.state_detail.as_deref() == Some(THREAD_RESOLVED_DETAIL)
        {
            return Ok(());
        }
        let Some(text) = wake_text_for(task, transition) else {
            return Ok(());
        };
        let Some(engine) = self.hub.owner(task.session_id) else {
            return Ok(());
        };
        let coordinator = task.session_id;
        let causes = everruns_core::causal::task_causal_context(task);
        tokio::spawn(async move {
            let session = match engine.resume(coordinator).await {
                Ok(session) => session,
                Err(error) => {
                    tracing::warn!(%coordinator, error = %error.with_causes(), "threads: wake failed");
                    return;
                }
            };
            let mut input = InputMessage::user(text);
            input.metadata = Some(everruns_core::message::task_wake_message_metadata());
            causes.write_metadata(&mut input.metadata);
            // Hold the session until the turn ends, so dropping the last
            // application handle does not cut the automatic turn short.
            match session.send(input).await {
                Ok(sent) => {
                    let _ = sent.wait().await;
                }
                Err(e) => tracing::warn!(%coordinator, error = %e.with_causes(), "wake failed"),
            }
        });
        Ok(())
    }
}

// A live handle preserves its runtime and extensions, but a new resume must
// still validate an opted-in isolated workspace. This does not revoke handles
// or turns the host already opened before a backend archives a head.
pub(crate) async fn validate_resumed_workspace(
    engine: &Engine,
    session: &Session,
) -> std::result::Result<(), crate::ResumeError> {
    let Some(agent) = engine.agent(session.session_id()) else {
        return Ok(());
    };
    if agent.thread_workspaces.is_none() {
        return Ok(());
    }
    let Some(head) = session.workspace_head() else {
        return Ok(());
    };
    if head.access() != crate::WorkspaceHeadAccess::Isolated {
        return Ok(());
    }
    let backends = engine
        .backends_for(&agent)
        .await
        .map_err(|error| error.resume_error())?;
    let reopened = agent
        .reopen_session_environment(backends.binding_store.as_ref(), session.session_id())
        .await?
        .ok_or(crate::ResumeError::WorkspaceBindingCorrupt)?;
    if reopened.workspace_head().binding() != head.binding() {
        return Err(crate::ResumeError::WorkspaceMismatch);
    }
    Ok(())
}

#[derive(Clone)]
struct ActiveThreadTurn {
    session: Session,
    handle: crate::TurnHandle,
    assignment: String,
}

/// Runs threads as sessions of the engine that owns their parent.
#[derive(Clone)]
pub(crate) struct EngineSessionRunner {
    hub: Arc<EngineHub>,
    sessions: Arc<dyn RuntimeSessionStore>,
    registry: Arc<dyn SessionTaskRegistry>,
    /// Legacy deliveries (schedules, wakes) never reach a cut-over session.
    cutover: Arc<dyn crate::engine::LegacyCutoverStore>,
    work: Arc<ThreadWork>,
    active: Arc<Mutex<std::collections::HashMap<SessionId, ActiveThreadTurn>>>,
}

impl EngineSessionRunner {
    pub(crate) fn new(
        hub: Arc<EngineHub>,
        sessions: Arc<dyn RuntimeSessionStore>,
        registry: Arc<dyn SessionTaskRegistry>,
        cutover: Arc<dyn crate::engine::LegacyCutoverStore>,
        db: crate::local::SqliteDb,
    ) -> Result<Self> {
        Ok(Self {
            hub,
            sessions,
            registry,
            cutover,
            work: Arc::new(ThreadWork::new(db)?),
            active: Arc::default(),
        })
    }

    async fn recover_parent(&self, parent: SessionId) -> Result<()> {
        if self.cutover.load_cutover(parent).await?.is_some() {
            return Ok(());
        }
        let tasks = self
            .registry
            .list(
                parent,
                Some(&SessionTaskFilter {
                    kind: Some(TASK_KIND_ASSIGNMENT.into()),
                    state: None,
                }),
            )
            .await?;
        let mut latest = std::collections::HashMap::new();
        for task in tasks {
            let Some(thread) = task.links.child_session_id else {
                continue;
            };
            let previous: Option<&SessionTask> = latest.get(&thread);
            if previous.is_none_or(|p| p.created_at < task.created_at) {
                latest.insert(thread, task);
            }
        }
        for (thread, task) in latest {
            if !self.work.owned(thread, parent)? {
                continue;
            }
            let Some(record) = self.sessions.get_session(thread).await? else {
                continue;
            };
            if record.parent_session_id != Some(parent) {
                continue;
            }
            if task.state_detail.as_deref() == Some(THREAD_RESOLVED_DETAIL) {
                self.cancel_thread(thread).await?;
                continue;
            }
            if task.state.is_terminal() {
                self.cleanup_terminal_assignment(parent, thread, &task.id)
                    .await?;
                continue;
            }
            if task.state == SessionTaskState::AwaitingInput && !self.work.pending_task(&task.id)? {
                let mut undelivered = false;
                for message in self
                    .registry
                    .list_messages(parent, &task.id, None, None)
                    .await?
                {
                    if message.direction
                        == everruns_core::session_task::TaskMessageDirection::Inbound
                        && !self.work.has_input(&message.id)?
                    {
                        undelivered = true;
                        break;
                    }
                }
                if !undelivered {
                    continue;
                }
            }
            if !self.work.has_task(&task.id)?
                && (!self.work.owner_lost(thread)? || self.work.live_lease(thread)?)
            {
                continue;
            }
            let engine = self.owner(parent)?;
            let Some(lead) = engine.agent(parent) else {
                continue;
            };
            let child = match record.agent_id {
                Some(id) if task.spec.get("worker").and_then(|v| v.as_str()) != Some("self") => {
                    let Some(member) = lead.member_on_host(id) else {
                        continue;
                    };
                    member
                }
                _ => lead,
            };
            // Register trusted behavior; the delivery first claims its work,
            // cleans interrupted commands, then resume validates the old head.
            engine.attach_child(thread, child);
            let causes = everruns_core::causal::task_causal_context(&task);
            let brief = everruns_capabilities::capabilities::threads::frame_brief(
                &task.display_name,
                task.spec
                    .get("brief")
                    .and_then(|v| v.as_str())
                    .unwrap_or(""),
            );
            self.enqueue(
                thread,
                &task.id,
                &format!("brief:{}", task.id),
                &brief,
                &causes,
            )
            .await?;
            let messages = self
                .registry
                .list_messages(parent, &task.id, None, None)
                .await?;
            for message in messages {
                if message.direction != everruns_core::session_task::TaskMessageDirection::Inbound {
                    continue;
                }
                let text = everruns_core::session_task::task_message_text(&message.content);
                self.enqueue(
                    thread,
                    &task.id,
                    &message.id,
                    &everruns_capabilities::capabilities::threads::frame_relay(&text),
                    &causes,
                )
                .await?;
            }
            self.spawn_delivery(thread);
        }
        Ok(())
    }

    async fn cleanup_interrupted_commands_locked(
        &self,
        parent: SessionId,
        thread: SessionId,
    ) -> Result<()> {
        let lost = self.work.recovering_ids(thread)?;
        if lost.is_empty() {
            return Ok(());
        }
        let engine = self.owner(parent)?;
        let agent = engine
            .agent(parent)
            .ok_or_else(|| AgentLoopError::session_not_found(parent))?;
        let backends = engine
            .backends_for(&agent)
            .await
            .map_err(crate::agent::BackendInitError::into_agent_loop)?;
        for id in lost {
            let message = everruns_contracts::typed_id::MessageId::from_uuid(uuid::Uuid::new_v5(
                &uuid::Uuid::NAMESPACE_OID,
                id.as_bytes(),
            ));
            let (_, started, terminal) =
                delivery_state(backends.host.event_log.clone(), thread, message).await?;
            if started && terminal.is_none() {
                self.stop_commands(thread).await?;
                break;
            }
        }
        Ok(())
    }

    async fn enqueue(
        &self,
        thread: SessionId,
        task: &str,
        id: &str,
        content: &str,
        causes: &crate::CausalContext,
    ) -> Result<()> {
        let parent = self
            .sessions
            .get_session(thread)
            .await?
            .and_then(|r| r.parent_session_id)
            .ok_or_else(|| AgentLoopError::tool("thread has no owned parent"))?;
        self.owner(parent)?;
        if !self.work.owned(thread, parent)? {
            return Err(AgentLoopError::tool("thread is not owned by this host"));
        }
        let assignment = self
            .registry
            .get(parent, task)
            .await?
            .ok_or_else(|| AgentLoopError::tool("unknown assignment"))?;
        if assignment.links.child_session_id != Some(thread) {
            return Err(AgentLoopError::tool("assignment belongs to another thread"));
        }
        self.work.enqueue(&Delivery {
            id: id.into(),
            task: task.into(),
            parent,
            thread,
            content: content.into(),
            causes: causes.clone(),
            interrupted: false,
        })
    }

    fn spawn_delivery(&self, thread: SessionId) {
        let runner = self.clone();
        tokio::spawn(async move {
            if let Err(error) = runner.drain(thread).await {
                tracing::warn!(%thread,error = %error.with_causes(),"thread input remains pending");
            }
        });
    }

    async fn stop_turn(&self, thread: SessionId, closed: bool) -> Result<()> {
        #[cfg(feature = "host-shell")]
        if closed {
            everruns_core::host::capabilities::shell::close_session_commands(thread)
                .map_err(|e| AgentLoopError::tool(e.to_string()))?;
        }
        #[cfg(not(feature = "host-shell"))]
        let _ = closed;
        let active = self
            .active
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(&thread)
            .cloned();
        if let Some(active) = active {
            let _ = active.handle.cancel().await;
        }
        self.stop_commands(thread).await
    }

    async fn stop_commands(&self, thread: SessionId) -> Result<()> {
        #[cfg(feature = "host-shell")]
        everruns_core::host::capabilities::shell::stop_session_commands(thread)
            .map_err(|e| AgentLoopError::tool(e.to_string()))?;
        // Cancellation precedes orphan reconciliation, which otherwise could
        // terminalize the record before cancellation intent is recorded.
        let registry = crate::local::LocalSessionTaskRegistry::new(self.work.db.clone())?;
        for task in registry.list(thread, None).await? {
            if task.kind == everruns_core::session_task::TASK_KIND_BACKGROUND_TOOL
                && !task.state.is_terminal()
            {
                registry.request_cancel(thread, &task.id).await?;
            }
        }
        Ok(())
    }

    async fn drain(&self, thread: SessionId) -> Result<()> {
        loop {
            let active = self
                .active
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .contains_key(&thread);
            let delivery = if active {
                self.work.claim_steering(thread)?
            } else {
                self.work.claim(thread)?
            };
            let Some(delivery) = delivery else {
                break;
            };
            let result = self.deliver(&delivery).await;
            if result.is_err() {
                self.work.release(&delivery.id)?;
                return result;
            }
            self.work.finish(&delivery.id)?;
        }
        Ok(())
    }

    async fn flush_queued_inputs(
        &self,
        d: &Delivery,
        session: &Session,
        log: Arc<dyn everruns_core::host::EventLog>,
    ) -> Result<()> {
        while let Some(next) = self.work.claim_steering(d.thread)? {
            if next.task != d.task {
                self.work.release(&next.id)?;
                break;
            }
            let id = everruns_contracts::typed_id::MessageId::from_uuid(uuid::Uuid::new_v5(
                &uuid::Uuid::NAMESPACE_OID,
                next.id.as_bytes(),
            ));
            if !delivery_state(log.clone(), d.thread, id).await?.0 {
                let mut input = everruns_core::host::AcceptedTurnInput::with_id(
                    id,
                    InputMessage::user(&next.content).with_causal_context(&next.causes),
                )
                .into_message();
                input
                    .metadata
                    .get_or_insert_with(Default::default)
                    .insert("everruns.thread_queued_relay".into(), true.into());
                if let Err(error) = session.record_thread_input(input).await {
                    self.work.release(&next.id)?;
                    return Err(AgentLoopError::tool(error.to_string()));
                }
            }
            // Receipt means the input is in canonical history, before the
            // resumed model can finish without seeing its queued corrections.
            self.work.finish(&next.id)?;
        }
        Ok(())
    }

    async fn deliver(&self, d: &Delivery) -> Result<()> {
        let task = self.registry.get(d.parent, &d.task).await?;
        let Some(task) = task else {
            return Ok(());
        };
        if task.state.is_terminal() || task.state_detail.as_deref() == Some(THREAD_RESOLVED_DETAIL)
        {
            self.cleanup_finished_delivery(d).await?;
            return Ok(());
        }
        if self.cutover.load_cutover(d.thread).await?.is_some() {
            return Ok(());
        }
        if d.interrupted {
            let _guard = self.work.lifecycle(d.thread).await?;
            let Some(latest) =
                lifecycle::latest_assignment(self.registry.as_ref(), d.parent, d.thread).await?
            else {
                return Ok(());
            };
            if latest.id != d.task {
                return Ok(());
            }
            self.cleanup_interrupted_commands_locked(d.parent, d.thread)
                .await?;
            self.work.commands_cleaned(d.thread)?;
            if latest.state.is_terminal() {
                for id in self.work.pending_assignment_ids(d.thread, &d.task)? {
                    self.work.finish(&id)?;
                }
                return Ok(());
            }
        }
        let engine = self.owner(d.thread)?;
        let session = engine
            .resume(d.thread)
            .await
            .map_err(|e| AgentLoopError::tool(e.to_string()))?;
        let agent = engine
            .agent(d.thread)
            .ok_or_else(|| AgentLoopError::session_not_found(d.thread))?;
        let backends = engine
            .backends_for(&agent)
            .await
            .map_err(crate::agent::BackendInitError::into_agent_loop)?;
        let log = backends.host.event_log.clone();
        let message_id = everruns_contracts::typed_id::MessageId::from_uuid(uuid::Uuid::new_v5(
            &uuid::Uuid::NAMESPACE_OID,
            d.id.as_bytes(),
        ));
        let (stored, turn, terminal) = delivery_state(log.clone(), d.thread, message_id).await?;
        if let Some(terminal) = terminal {
            settle_thread_assignment(
                self.registry.as_ref(),
                d.parent,
                d.thread,
                &d.task,
                terminal,
            )
            .await?;
            return Ok(());
        }
        let active = self
            .active
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(&d.thread)
            .filter(|active| active.assignment == d.task)
            .cloned();
        if active.is_none() && turn {
            if session
                .interrupted_turn()
                .await
                .map_err(|e| AgentLoopError::tool(e.to_string()))?
                .is_none()
            {
                return Err(AgentLoopError::store(
                    "thread turn is still running or changed during recovery",
                ));
            }
            let note_id = everruns_contracts::typed_id::MessageId::from_uuid(uuid::Uuid::new_v5(
                &uuid::Uuid::NAMESPACE_OID,
                format!("recovery:{}", d.id).as_bytes(),
            ));
            if !delivery_state(log.clone(), d.thread, note_id).await?.0 {
                let note = InputMessage::user(RECOVERY_NOTE);
                let mut message = everruns_core::host::AcceptedTurnInput::new(note).into_message();
                message.id = note_id;
                session
                    .record_thread_input(message)
                    .await
                    .map_err(|e| AgentLoopError::tool(e.to_string()))?;
            }
        }
        settle_thread_assignment(
            self.registry.as_ref(),
            d.parent,
            d.thread,
            &d.task,
            ThreadTurn::Started,
        )
        .await?;
        let input = InputMessage::user(&d.content).with_causal_context(&d.causes);
        let handle = if let Some(active) = active {
            if stored {
                active.handle
            } else {
                active
                    .session
                    .send_thread_relay(message_id, input)
                    .await
                    .map_err(|e| AgentLoopError::tool(e.to_string()))?
                    .turn()
            }
        } else {
            if !stored {
                session
                    .record_thread_input(
                        everruns_core::host::AcceptedTurnInput::with_id(message_id, input.clone())
                            .into_message(),
                    )
                    .await
                    .map_err(|e| AgentLoopError::tool(e.to_string()))?;
            }
            self.flush_queued_inputs(d, &session, log.clone()).await?;
            if turn {
                session
                    .resume_interrupted_turn()
                    .await
                    .map_err(|e| AgentLoopError::tool(e.to_string()))?
                    .ok_or_else(|| AgentLoopError::store("thread turn changed before recovery"))?
            } else {
                session
                    .send_stored_thread_input(message_id, input)
                    .await
                    .map_err(|e| AgentLoopError::tool(e.to_string()))?
                    .turn()
            }
        };
        self.active
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(
                d.thread,
                ActiveThreadTurn {
                    session: session.clone(),
                    handle: handle.clone(),
                    assignment: d.task.clone(),
                },
            );
        self.spawn_delivery(d.thread);
        match self.registry.get(d.parent, &d.task).await? {
            Some(task) if task.state_detail.as_deref() == Some(THREAD_RESOLVED_DETAIL) => {
                self.cancel_thread(d.thread).await?
            }
            Some(task)
                if task.state == SessionTaskState::Canceled
                    || task.state == SessionTaskState::Failed =>
            {
                self.stop_turn(d.thread, false).await?
            }
            None => self.stop_turn(d.thread, false).await?,
            _ => {}
        }
        let result = handle.wait().await;
        {
            let mut active = self.active.lock().unwrap_or_else(|p| p.into_inner());
            if active
                .get(&d.thread)
                .is_some_and(|current| current.handle.id() == handle.id())
            {
                active.remove(&d.thread);
            }
        }
        let turn = match &result {
            Ok(turn) if turn.success => ThreadTurn::Completed,
            Ok(turn) if turn.stop_reason == TurnStopReason::Cancelled => ThreadTurn::Cancelled,
            _ => ThreadTurn::Failed,
        };
        if self
            .registry
            .get(d.parent, &d.task)
            .await?
            .is_some_and(|task| !task.state.is_terminal())
        {
            settle_thread_assignment(self.registry.as_ref(), d.parent, d.thread, &d.task, turn)
                .await?;
        }
        // The assignment now durably reports the outcome, including failure.
        Ok(())
    }

    fn owner(&self, session_id: SessionId) -> Result<Engine> {
        self.hub
            .owner(session_id)
            .ok_or_else(|| AgentLoopError::session_not_found(session_id))
    }

    async fn settle(&self, coordinator: Option<SessionId>, thread: SessionId, turn: ThreadTurn) {
        let Some(coordinator) = coordinator else {
            return;
        };
        if let Err(error) =
            settle_thread_turn(self.registry.as_ref(), coordinator, thread, turn).await
        {
            tracing::debug!(%thread, error = %error.with_causes(), "threads: thread turn settle failed");
        }
    }

    /// Run one input as a turn of `session_id`, settling its parent's
    /// thread record around it.
    async fn run_input(&self, session_id: SessionId, input: InputMessage) -> Result<()> {
        // A cut-over session belongs to its authority, which delivers its
        // schedules and wakes itself (EVE-1298).
        if self.cutover.load_cutover(session_id).await?.is_some() {
            return Err(AgentLoopError::tool(
                "the session moved to a coherent session authority; the legacy lane does not deliver to it",
            ));
        }
        let engine = self.owner(session_id)?;
        if let Some(parent) = self
            .sessions
            .get_session(session_id)
            .await?
            .and_then(|r| r.parent_session_id)
        {
            let tasks = self
                .registry
                .list(
                    parent,
                    Some(&SessionTaskFilter {
                        kind: Some(TASK_KIND_ASSIGNMENT.into()),
                        state: None,
                    }),
                )
                .await?;
            if tasks
                .into_iter()
                .filter(|t| t.links.child_session_id == Some(session_id))
                .max_by_key(|t| t.created_at)
                .is_some_and(|t| t.state_detail.as_deref() == Some(THREAD_RESOLVED_DETAIL))
            {
                return Ok(());
            }
        }

        let session = engine
            .resume(session_id)
            .await
            .map_err(|error| AgentLoopError::tool(error.to_string()))?;
        let coordinator = self
            .sessions
            .get_session(session_id)
            .await?
            .and_then(|record| record.parent_session_id);
        self.settle(coordinator, session_id, ThreadTurn::Started)
            .await;
        let result = session.run(input).await;
        let turn = match &result {
            Ok(turn) if turn.success => ThreadTurn::Completed,
            Ok(turn) if turn.stop_reason == TurnStopReason::Cancelled => ThreadTurn::Cancelled,
            _ => ThreadTurn::Failed,
        };
        self.settle(coordinator, session_id, turn).await;
        match result {
            Ok(turn) if turn.success => Ok(()),
            Ok(turn) => Err(AgentLoopError::tool(format!(
                "thread turn failed: {}",
                turn.error.unwrap_or_default()
            ))),
            Err(error) => Err(AgentLoopError::tool(error.to_string())),
        }
    }
}

#[async_trait]
impl LocalSessionRunner for EngineSessionRunner {
    async fn create_session(
        &self,
        harness_id: HarnessId,
        agent_id: Option<AgentId>,
        title: Option<&str>,
        locale: Option<&str>,
        parent_session_id: Option<SessionId>,
    ) -> Result<ExecutionSession> {
        let parent = parent_session_id.ok_or_else(|| {
            AgentLoopError::tool("a Framework engine only creates child sessions of its own")
        })?;
        let engine = self.owner(parent)?;
        let agent = engine
            .agent(parent)
            .ok_or_else(|| AgentLoopError::session_not_found(parent))?;
        let parent_record = self.sessions.get_session(parent).await?;
        // A member of the parent's agent runs as itself; any other agent id
        // is refused, since a local profile has no catalog to look it up in.
        let agent = match agent_id {
            Some(agent_id) if parent_record.as_ref().and_then(|s| s.agent_id) != Some(agent_id) => {
                agent.member_on_host(agent_id).ok_or_else(|| {
                    AgentLoopError::tool(
                        "a Framework engine runs threads with the parent's own agent or an agent added with threads_with only",
                    )
                })?
            }
            _ => agent,
        };
        let mut session = SessionBuilder::new(harness_id)
            .id(SessionId::new())
            .title(title.unwrap_or("Thread"))
            .build();
        session.agent_id = agent_id;
        session.locale = locale.map(str::to_string);
        session.parent_session_id = Some(parent);
        if let Some(provider) = &agent.thread_workspaces {
            let head = provider
                .create(ThreadWorkspaceRequest {
                    session_id: session.id,
                    parent_session_id: parent,
                    title: session.title.clone().unwrap_or_else(|| "Thread".into()),
                })
                .await
                .map_err(|error| AgentLoopError::tool(error.to_string()))?;
            // THREAT[TM-FS-017]: bind before publishing/running the child. Reuse
            // the exclusive-head claim and fail closed on provider mismatches.
            if head.binding().provider_id != provider.backend().id()
                || head.binding().access != crate::WorkspaceHeadAccess::Isolated
            {
                return Err(AgentLoopError::tool(
                    "thread workspace provider must return its own exclusive head",
                ));
            }
            let environment = crate::Environment::builder()
                .workspace(head)
                .build()
                .map_err(|error| AgentLoopError::tool(error.to_string()))?;
            let backends = engine
                .backends_for(&agent)
                .await
                .map_err(crate::agent::BackendInitError::into_agent_loop)?;
            agent
                .bind_session_environment(backends.binding_store.as_ref(), session.id, &environment)
                .await
                .map_err(|error| AgentLoopError::tool(error.to_string()))?;
        }
        // Preserve the child metadata before the runtime builds its session.
        self.sessions.add_session(session.clone()).await?;
        self.work.register_thread(session.id, parent)?;
        engine.attach_child(session.id, agent);
        Ok(session)
    }

    async fn create_session_with_options(
        &self,
        request: PlatformCreateSessionRequest,
    ) -> Result<ExecutionSession> {
        let goal = request.goal.clone();
        let mut session = self
            .create_session(
                request.harness_id,
                request.agent_id,
                request.title.as_deref(),
                request.locale.as_deref(),
                request.parent_session_id,
            )
            .await?;
        if goal.is_some() {
            session.goal = goal;
            self.sessions.add_session(session.clone()).await?;
        }
        Ok(session)
    }

    async fn set_session_archived(
        &self,
        thread: SessionId,
        archived: bool,
        _reason: &str,
    ) -> Result<()> {
        let parent = self
            .sessions
            .get_session(thread)
            .await?
            .and_then(|record| record.parent_session_id)
            .ok_or_else(|| AgentLoopError::tool("thread has no parent"))?;
        if !self.work.owned(thread, parent)? {
            return Err(AgentLoopError::tool("thread is not owned by this host"));
        }
        self.owner(thread)?;
        self.set_thread_archived(parent, thread, archived).await
    }

    async fn queue_thread_message(
        &self,
        thread: SessionId,
        task: &str,
        id: &str,
        content: &str,
        causes: &crate::CausalContext,
    ) -> Result<bool> {
        self.enqueue(thread, task, id, content, causes).await?;
        self.spawn_delivery(thread);
        Ok(true)
    }

    async fn send_message(&self, session_id: SessionId, content: &str) -> Result<()> {
        self.send_message_with_causal_context(session_id, content, &crate::CausalContext::default())
            .await
    }

    async fn send_message_with_causal_context(
        &self,
        session_id: SessionId,
        content: &str,
        causes: &crate::CausalContext,
    ) -> Result<()> {
        self.run_input(
            session_id,
            InputMessage::user(content).with_causal_context(causes),
        )
        .await
    }

    /// No durable admissions here: the occurrence runs as an ordinary turn,
    /// under the schedule origin the engine recognizes scheduled turns by.
    async fn deliver_occurrence(
        &self,
        session_id: SessionId,
        content: &str,
        _occurrence: everruns_contracts::typed_id::MessageId,
        origin: &everruns_contracts::message_origin::MessageOrigin,
        check: Option<&everruns_contracts::runtime::wake_check::WakeCheck>,
    ) -> Result<()> {
        let mut input = InputMessage::user(content);
        origin.write(&mut input.metadata);
        input
            .metadata
            .get_or_insert_default()
            .extend(check.and_then(everruns_contracts::runtime::wake_check::WakeCheck::metadata));
        self.run_input(session_id, input).await
    }

    async fn list_sessions(
        &self,
        _limit: Option<usize>,
        _agent_id: Option<AgentId>,
    ) -> Result<Vec<ExecutionSession>> {
        Ok(Vec::new())
    }

    async fn get_session(&self, session_id: SessionId) -> Result<Option<ExecutionSession>> {
        self.sessions.get_session(session_id).await
    }

    async fn get_messages(
        &self,
        session_id: SessionId,
        limit: Option<usize>,
    ) -> Result<Vec<PlatformMessage>> {
        let engine = self.owner(session_id)?;
        let agent = engine
            .agent(session_id)
            .ok_or_else(|| AgentLoopError::session_not_found(session_id))?;
        let backends = engine
            .backends_for(&agent)
            .await
            .map_err(crate::agent::BackendInitError::into_agent_loop)?;
        platform_messages(backends.host.event_log.clone(), session_id, limit).await
    }

    async fn get_session_status(&self, session_id: SessionId) -> Result<Option<String>> {
        // `send_message` runs the turn to completion, so a known thread is idle
        // whenever anything polls it.
        Ok(self
            .sessions
            .get_session(session_id)
            .await?
            .map(|_| "idle".to_string()))
    }

    async fn latest_terminal_turn_status(&self, session_id: SessionId) -> Result<Option<String>> {
        let engine = self.owner(session_id)?;
        let agent = engine
            .agent(session_id)
            .ok_or_else(|| AgentLoopError::session_not_found(session_id))?;
        let backends = engine
            .backends_for(&agent)
            .await
            .map_err(crate::agent::BackendInitError::into_agent_loop)?;
        latest_terminal_turn_status(backends.host.event_log.clone(), session_id).await
    }
}

/// Outcome of the session's latest turn, read from its canonical journal:
/// `completed`, `failed`, `cancelled` or `sealed`, matching what hosted
/// platform stores report for a settled child. `None` when no turn has
/// finished, or when a later input or start has no terminal outcome yet, so a
/// session never reads as a success it did not have.
pub(crate) async fn latest_terminal_turn_status(
    event_log: Arc<dyn everruns_core::host::EventLog>,
    session_id: SessionId,
) -> Result<Option<String>> {
    let limit =
        EventReadLimit::new(256).map_err(|error| AgentLoopError::store(error.to_string()))?;
    let mut request = EventReadRequest::new(session_id, limit);
    let mut status = None;
    loop {
        let page = event_log
            .read_page(request)
            .await
            .map_err(|error| AgentLoopError::store(error.to_string()))?;
        for event in &page.events {
            let outcome = match event.event_type.as_str() {
                // The actor records cancellation as a terminal event followed
                // by an input message belonging to that same turn.
                everruns_core::events::INPUT_MESSAGE
                    if event.context.turn_id.is_some()
                        && status.is_some_and(|(turn, _)| turn == event.context.turn_id) =>
                {
                    continue;
                }
                everruns_core::events::INPUT_MESSAGE | everruns_core::TURN_STARTED => {
                    status = None;
                    continue;
                }
                everruns_core::TURN_COMPLETED => "completed",
                everruns_core::TURN_FAILED => "failed",
                everruns_core::TURN_CANCELLED => "cancelled",
                everruns_core::TURN_SEALED => "sealed",
                _ => continue,
            };
            status = Some((event.context.turn_id, outcome));
        }
        let Some(cursor) = page.next_cursor else {
            return Ok(status.map(|(_, outcome)| outcome.to_owned()));
        };
        request = EventReadRequest::from_cursor(cursor, limit);
    }
}

/// A session's conversation as the platform store contract reads it.
pub(crate) async fn platform_messages(
    event_log: Arc<dyn everruns_core::host::EventLog>,
    session_id: SessionId,
    limit: Option<usize>,
) -> Result<Vec<PlatformMessage>> {
    let history = EventHistory::new(event_log);
    let page_size = EventHistoryReadLimit::new(MAX_EVENT_HISTORY_PAGE_SIZE)
        .map_err(|error| AgentLoopError::store(error.to_string()))?;
    let mut request = EventHistoryReadRequest::new(session_id, page_size);
    let mut raw = Vec::new();
    loop {
        let page = history
            .read_page(request)
            .await
            .map_err(|error| AgentLoopError::store(error.to_string()))?;
        raw.extend(page.messages);
        let Some(cursor) = page.next_cursor else {
            break;
        };
        request = EventHistoryReadRequest::new(session_id, page_size).with_cursor(cursor);
    }
    // The conversation as the platform store contract reads it: what
    // people said and what the agent said (its text or its sent messages),
    // never its commentary.
    let lines = conversation::transcript_lines(&raw);
    let mut messages: Vec<PlatformMessage> = raw
        .into_iter()
        .zip(lines)
        .filter_map(|(message, content)| {
            let role = match &message.role {
                RuntimeMessageRole::Agent => "agent",
                RuntimeMessageRole::User => "user",
                _ => return None,
            };
            Some(PlatformMessage {
                role: role.to_string(),
                content: content?,
                created_at: message.created_at,
            })
        })
        .collect();
    // Most recent first, as the platform store contract reads them.
    messages.reverse();
    if let Some(limit) = limit {
        messages.truncate(limit);
    }
    Ok(messages)
}

#[cfg(test)]
mod workspace_tests;
pub(crate) async fn delivery_state(
    log: Arc<dyn everruns_core::host::EventLog>,
    session: SessionId,
    message: everruns_contracts::typed_id::MessageId,
) -> Result<(bool, bool, Option<ThreadTurn>)> {
    let limit = EventReadLimit::new(256).map_err(|e| AgentLoopError::store(e.to_string()))?;
    let mut request = EventReadRequest::new(session, limit);
    let mut stored = false;
    let mut turn = None;
    let mut terminal = None;
    loop {
        let page = log
            .read_page(request)
            .await
            .map_err(|e| AgentLoopError::store(e.to_string()))?;
        for event in page.events {
            match &event.data {
                everruns_core::events::EventData::InputMessage(data)
                    if data.message.id == message =>
                {
                    stored = true;
                    if let Some(id) = data
                        .message
                        .metadata
                        .as_ref()
                        .and_then(|m| m.get(DELIVERY_TURN))
                        .and_then(|id| id.as_str())
                        .and_then(|id| id.parse().ok())
                    {
                        turn = Some(id);
                    }
                }
                everruns_core::events::EventData::TurnStarted(data)
                    if data.input_message_id == message =>
                {
                    turn = Some(data.turn_id)
                }
                _ => {}
            }
            if turn.is_some() && event.context.turn_id == turn {
                terminal = match event.event_type.as_str() {
                    everruns_core::TURN_COMPLETED => Some(ThreadTurn::Completed),
                    everruns_core::TURN_CANCELLED => Some(ThreadTurn::Cancelled),
                    everruns_core::TURN_FAILED | everruns_core::TURN_SEALED => {
                        Some(ThreadTurn::Failed)
                    }
                    _ => terminal,
                };
            }
        }
        let Some(cursor) = page.next_cursor else {
            return Ok((stored, turn.is_some(), terminal));
        };
        request = EventReadRequest::from_cursor(cursor, limit);
    }
}

#[cfg(test)]
pub(crate) mod tests;
