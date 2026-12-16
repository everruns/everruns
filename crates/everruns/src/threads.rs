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

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use everruns_capabilities::capabilities::threads::{
    THREAD_RESOLVED_DETAIL, ThreadTurn, settle_thread_turn,
};
use everruns_capabilities::{PlatformCreateSessionRequest, PlatformMessage};
use everruns_contracts::error::{AgentLoopError, Result};
use everruns_contracts::turn::TurnStopReason;
use everruns_contracts::typed_id::{AgentId, HarnessId, SessionId};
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
}

impl EngineHub {
    pub(crate) fn register(&self, engine: &Engine) {
        let mut engines = self.engines.lock().unwrap_or_else(|p| p.into_inner());
        engines.retain(|weak| weak.upgrade().is_some());
        if !engines.iter().any(|weak| weak.is(engine)) {
            engines.push(engine.downgrade());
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
                    tracing::warn!(%coordinator, %error, "threads: wake failed");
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
                Err(error) => tracing::warn!(%coordinator, %error, "threads: wake failed"),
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

/// Runs threads as sessions of the engine that owns their parent.
pub(crate) struct EngineSessionRunner {
    hub: Arc<EngineHub>,
    sessions: Arc<dyn RuntimeSessionStore>,
    registry: Arc<dyn SessionTaskRegistry>,
    /// Legacy deliveries (schedules, wakes) never reach a cut-over session.
    cutover: Arc<dyn crate::engine::LegacyCutoverStore>,
}

impl EngineSessionRunner {
    pub(crate) fn new(
        hub: Arc<EngineHub>,
        sessions: Arc<dyn RuntimeSessionStore>,
        registry: Arc<dyn SessionTaskRegistry>,
        cutover: Arc<dyn crate::engine::LegacyCutoverStore>,
    ) -> Self {
        Self {
            hub,
            sessions,
            registry,
            cutover,
        }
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
            tracing::debug!(%thread, %error, "threads: thread turn settle failed");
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
    ) -> Result<()> {
        let mut input = InputMessage::user(content);
        origin.write(&mut input.metadata);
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
