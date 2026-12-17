//! Original-call continuations driven at the normal turn's reason boundaries.
//! Jobs use Act; the private fenced journal stores only protocol delivery state.
use super::native_async::SharedNativeAsyncJournal;
use super::{RuntimeHostAdapter, TurnInbox};
use crate::{
    AssembledTurnContext, RuntimeMessage, RuntimeMessageRole,
    engine::{
        ActInput, ReasonInput, ReasonResult,
        native_async::{NativeAsyncJournal, OwnedJob},
    },
    events::{EventContext, EventRequest, OutputMessageCompletedData, ToolCompletedData},
};
use async_trait::async_trait;
use everruns_contracts::{
    error::{AgentLoopError, Result},
    native_async::{ASYNC_RESULT_STATUS, NativeAsyncCheckpoint, ToolResultStatus},
    tool_types::{ToolCall, ToolDefinition, ToolPolicy, ToolResult},
    typed_id::MessageId,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::sync::Mutex;

mod compaction;

const TURN_MARKER: &str = "everruns.async_tools_turn";
const WAIT_DESCRIPTION: &str = "Wait for a running asynchronous tool result.";
const MAX_PENDING: usize = 64;
const JOB_TIMEOUT: Duration = Duration::from_secs(1800);

type Steering = Option<Arc<dyn crate::engine::tool_steering::ToolBatchSteering>>;
/// One coordinator per drive. A plain turn never allocates a timer or opens a journal.
#[derive(Default)]
pub(super) struct Jobs {
    turn: tokio::sync::OnceCell<Arc<AsyncTurn>>,
    opened: tokio::sync::Notify,
}

impl Jobs {
    pub(super) fn current(&self) -> Option<&AsyncTurn> {
        self.turn.get().map(Arc::as_ref)
    }

    /// Renewal must progress while a provider or a tool is stalled.
    pub(super) async fn maintain<T>(
        &self,
        work: std::pin::Pin<Box<impl Future<Output = Result<T>>>>,
    ) -> Result<T> {
        let renew = async {
            self.opened.notified().await;
            loop {
                tokio::time::sleep(Duration::from_secs(10)).await;
                if let Some(turn) = self.current()
                    && let Err(error) = turn.heartbeat().await
                {
                    return error;
                }
            }
        };
        tokio::select! { result = work => result, error = renew => Err(error) }
    }
}

pub(super) struct Step<'a> {
    pub jobs: &'a Jobs,
    pub count: u32,
    pub steering: Steering,
}

struct ResponseSink {
    turn: Arc<AsyncTurn>,
    count: u32,
}

#[derive(Clone, Serialize, Deserialize)]
struct Call {
    call: ToolCall,
    asynchronous: bool,
    started: bool,
    replay_safe: bool,
    terminal: bool,
}

#[derive(Default, Serialize, Deserialize)]
struct Protocol {
    version: u32,
    owner_turn: Option<everruns_contracts::typed_id::TurnId>,
    sources: HashMap<MessageId, String>,
    route: String,
    definitions: Vec<ToolDefinition>,
    transcript: Vec<RuntimeMessage>,
    inputs: HashSet<MessageId>,
    calls: BTreeMap<String, Call>,
    last_result: Option<Value>,
    counted_at: u32,
    staged_message: Option<RuntimeMessage>,
    hold: bool,
    waits: Vec<ToolCall>,
    #[serde(default)]
    compaction_ready: bool,
    #[serde(default)]
    compacted_through: Option<i64>,
}

pub(crate) struct AsyncTurn {
    anchor: everruns_contracts::typed_id::TurnId,
    journal: SharedNativeAsyncJournal,
    state: Mutex<(NativeAsyncCheckpoint, Protocol)>,
    jobs: Mutex<HashMap<String, OwnedJob<ToolResult>>>,
    pub(super) scheduler: Arc<crate::engine::ToolScheduler>,
    closing: Arc<AtomicBool>,
    pending: AtomicBool,
    progress: Arc<std::sync::Mutex<HashMap<String, String>>>,
    last_progress: Mutex<tokio::time::Instant>,
}

impl Drop for AsyncTurn {
    fn drop(&mut self) {
        self.closing.store(true, Ordering::SeqCst);
        self.jobs.get_mut().clear();
    }
}

fn fault(error: impl std::fmt::Display) -> AgentLoopError {
    AgentLoopError::store(format!("async tool journal: {error}"))
}

impl AsyncTurn {
    pub(crate) async fn heartbeat(&self) -> Result<()> {
        self.journal.heartbeat().await
    }

    async fn save(&self, state: &mut (NativeAsyncCheckpoint, Protocol)) -> Result<()> {
        state.0.tool_results_pending = state.1.calls.values().any(|call| !call.terminal)
            || state.1.staged_message.is_some()
            || state
                .1
                .last_result
                .as_ref()
                .is_some_and(|result| result["has_tool_calls"] == true)
            || !state.1.waits.is_empty()
            || state.1.transcript.last().is_some_and(|m| {
                matches!(
                    m.role,
                    RuntimeMessageRole::ToolResult | RuntimeMessageRole::User
                )
            });
        state.0.tool_results = Some(serde_json::to_value(&state.1).map_err(fault)?);
        if serde_json::to_vec(&state.0).map_err(fault)?.len()
            > crate::native_async_store::MAX_NATIVE_ASYNC_CHECKPOINT_BYTES
        {
            return Err(AgentLoopError::config(
                "async transcript exceeds the journal limit; start a fresh session",
            ));
        }
        self.journal.save(&state.0).await
    }

    async fn open<A: RuntimeHostAdapter>(
        adapter: &A,
        input: &ReasonInput,
        assembled: &AssembledTurnContext,
    ) -> Result<Arc<Self>> {
        let store = adapter.recovery().native_async_store.ok_or_else(|| {
            AgentLoopError::config("async tool results require a fenced session journal")
        })?;
        // Checkpoint assembly can hide every old marker. Discover lineage from
        // canonical history so a compacted session keeps its fenced journal.
        let canonical = adapter
            .message_store()
            .load(input.context.session_id)
            .await?;
        let prior_anchor = canonical
            .iter()
            .rev()
            .filter_map(|message| message.metadata.as_ref().and_then(|m| m.get(TURN_MARKER)))
            .find_map(|value| serde_json::from_value(value.clone()).ok());
        let anchor = prior_anchor.unwrap_or(input.context.turn_id);
        let journal = SharedNativeAsyncJournal::acquire(
            store,
            input.org_id,
            input.context.session_id,
            anchor,
        )
        .await?;
        let cleanup = journal.clone();
        let opened = async {
        let mut envelope = journal.load().await?;
        let quiescent = envelope.can_complete();
        if prior_anchor.is_some() && envelope.tool_results.is_none() {
            return Err(AgentLoopError::config(
                "Async history has no matching journal; forks must start with fresh context",
            ));
        }
        let route = format!("{}:{}", assembled.model.provider, assembled.model.model);
        let mut protocol: Protocol = match envelope.tool_results.take() {
            Some(value) => serde_json::from_value(value).map_err(fault)?,
            None => Protocol {
                version: 1,
                owner_turn: Some(input.context.turn_id),
                route: route.clone(),
                definitions: assembled.turn_agent.tools.clone(),
                transcript: canonical.iter().map(|message| {
                    assembled.messages.iter().find(|m| m.id == message.id)
                        .unwrap_or(message).clone()
                }).collect(),
                inputs: canonical.iter().map(|m| m.id).collect(),
                compaction_ready: true,
                ..Default::default()
            },
        };
        let inherited = protocol.owner_turn != Some(input.context.turn_id);
        if protocol.version != 1 {
            return Err(AgentLoopError::store(
                "unsupported async checkpoint version",
            ));
        }
        if protocol.route != route {
            return Err(AgentLoopError::config(
                "async history requires the original provider and model",
            ));
        }
        // A staged response precedes its canonical event. Recover that boundary,
        // never issue another model request because its acknowledgement was lost.
        if let Some(message) = &protocol.staged_message {
            if adapter
                .message_store()
                .get(input.context.session_id, message.id)
                .await?
                .is_none()
            {
                let receipt: ReasonResult = serde_json::from_value(
                    protocol.last_result.clone().ok_or_else(|| {
                        AgentLoopError::config("staged async response is missing its receipt")
                    })?,
                ).map_err(fault)?;
                if receipt.output_message_id != Some(message.id) {
                    return Err(AgentLoopError::config("staged async response identity changed"));
                }
                let mut output = OutputMessageCompletedData::new(message.clone());
                output.usage = receipt.usage;
                adapter
                    .event_emitter()
                    .emit(EventRequest::new(
                        input.context.session_id,
                        EventContext::from_execution_context(&input.context),
                        output,
                    ))
                    .await?;
                adapter
                    .event_emitter()
                    .wait_stored(input.context.session_id)
                    .await?;
            }
            protocol.staged_message = None;
        }
        let visible: HashSet<_> = adapter
            .message_store()
            .load(input.context.session_id)
            .await?
            .iter()
            .map(|message| message.id)
            .collect();
        if protocol
            .transcript
            .iter()
            .filter(|message| {
                matches!(
                    message.role,
                    RuntimeMessageRole::Agent | RuntimeMessageRole::User
                ) && !is_continuity(message)
            })
            .any(|message| !visible.contains(&message.id))
        {
            return Err(AgentLoopError::config(
                "Async transcript no longer matches selected history; start a fresh context after history changes",
            ));
        }
        if inherited {
            let calls: Vec<_> = protocol
                .transcript
                .iter()
                .flat_map(|message| message.tool_calls())
                .map(|call| ToolCall {
                    id: call.id.clone(),
                    name: call.name.clone(),
                    arguments: call.arguments.clone(),
                })
                .collect();
            for call in calls {
                let terminal = protocol.transcript.iter().any(|message| {
                    message.tool_call_id() == Some(call.id.as_str())
                        && message
                            .metadata
                            .as_ref()
                            .and_then(|m| m.get(ASYNC_RESULT_STATUS))
                            != Some(&json!(ToolResultStatus::Running))
                });
                protocol.calls.entry(call.id.clone()).or_insert(Call {
                    call,
                    asynchronous: false,
                    replay_safe: false,
                    started: true,
                    terminal,
                });
            }
        }
        // Act may have committed a terminal result just before its owner died.
        for message in &assembled.messages {
            if let Some(id) = message.tool_call_id()
                && let Some(call) = protocol.calls.get_mut(id).filter(|c| !c.terminal) {
                    call.terminal = true;
                    let mut result = message.clone();
                    mark_result_status(&mut result);
                    protocol.transcript.push(result);
                }
        }
        if inherited {
            // Failed preparation has not opened a main stream either.
            protocol.compaction_ready |= quiescent;
            // A fresh logical turn never adopts unfinished effects from an
            // ended/cancelled turn, even if its last response was staged.
            for call in protocol.calls.values_mut().filter(|call| !call.terminal) {
                call.terminal = true;
                let mut result = RuntimeMessage::tool_result(&call.call.id, None, Some("This call belongs to an ended turn. Its outcome is unknown; do not retry automatically.".into()));
                mark_result_status(&mut result);
                protocol.transcript.push(result);
            }
            protocol.last_result = None;
            protocol.waits.clear();
            protocol.hold = false;
        }
        if serde_json::to_value(&protocol.definitions).map_err(fault)?
            != serde_json::to_value(&assembled.turn_agent.tools).map_err(fault)?
        {
            return Err(AgentLoopError::config(
                "async history requires stable tool definitions; start a fresh session to change them",
            ));
        }
        protocol.owner_turn = Some(input.context.turn_id);
        let pending = protocol.calls.values().any(|c| !c.terminal);
        let this = Arc::new(Self {
            anchor,
            journal,
            state: Mutex::new((envelope, protocol)),
            jobs: Mutex::new(HashMap::new()),
            scheduler: Default::default(),
            closing: Arc::new(AtomicBool::new(false)),
            pending: AtomicBool::new(pending),
            progress: Default::default(),
            last_progress: Mutex::new(tokio::time::Instant::now() - Duration::from_secs(1)),
        });
        this.save(&mut *this.state.lock().await).await?;
        Ok(this)
        }.await;
        if opened.is_err() {
            // Configuration/storage failure before dispatch owns no jobs.
            let _ = cleanup.release().await;
        }
        opened
    }

    async fn settle<A: RuntimeHostAdapter>(
        &self,
        adapter: &A,
        input: &ReasonInput,
        id: &str,
        result: Result<ToolResult>,
    ) -> Result<()> {
        let mut state = self.state.lock().await;
        let Some(call) = state.1.calls.get_mut(id).filter(|c| !c.terminal) else {
            return Ok(());
        };
        // Canonical events must commit before a checkpoint can claim delivery.
        // A lost Act acknowledgement cannot replace its first terminal result.
        adapter
            .event_emitter()
            .wait_stored(input.context.session_id)
            .await?;
        let recorded = adapter
            .message_store()
            .load(input.context.session_id)
            .await?
            .into_iter()
            .find(|message| message.tool_call_id() == Some(id));
        let mut message = match recorded {
            Some(message) => message,
            None => {
                let result = match result {
                    Ok(result) => result,
                    Err(error) => ToolResult {
                        tool_call_id: id.into(),
                        error: Some(execution_failure_text(&error)),
                        ..Default::default()
                    },
                };
                adapter
                    .event_emitter()
                    .emit(EventRequest::new(
                        input.context.session_id,
                        EventContext::from_execution_context(&input.context),
                        ToolCompletedData::from_tool_result(&call.call, &result, "error", None),
                    ))
                    .await?;
                adapter
                    .event_emitter()
                    .wait_stored(input.context.session_id)
                    .await?;
                if result.error.is_some() {
                    RuntimeMessage::tool_result(id, None, result.error)
                } else {
                    RuntimeMessage::tool_result_with_images(
                        id,
                        result.result,
                        result.images.unwrap_or_default(),
                    )
                }
            }
        };
        call.terminal = true;
        mark_result_status(&mut message);
        state.1.transcript.push(message);
        self.pending.store(
            state.1.calls.values().any(|c| !c.terminal),
            Ordering::SeqCst,
        );
        self.save(&mut state).await
    }

    async fn collect<A: RuntimeHostAdapter>(
        &self,
        adapter: &A,
        input: &ReasonInput,
        all_sync: bool,
    ) -> Result<bool> {
        let sync: BTreeSet<String> = if all_sync {
            self.state
                .lock()
                .await
                .1
                .calls
                .iter()
                .filter(|(_, c)| !c.asynchronous && !c.terminal)
                .map(|(id, _)| id.clone())
                .collect()
        } else {
            BTreeSet::new()
        };
        let mut jobs = self.jobs.lock().await;
        let ready: Vec<_> = jobs
            .iter()
            .filter(|(id, job)| job.is_finished() || sync.contains(*id))
            .map(|(id, _)| id.clone())
            .collect();
        let mut changed = false;
        for id in ready {
            let Some(job) = jobs.remove(&id) else {
                continue;
            };
            let (_, joined) = job.await;
            let result = joined
                .map_err(|_| {
                    AgentLoopError::tool("Tool stopped before finishing; its outcome is unknown")
                })
                .and_then(|r| r);
            self.settle(adapter, input, &id, result).await?;
            changed = true;
        }
        drop(jobs);
        let mut last_progress = self.last_progress.lock().await;
        if last_progress.elapsed() >= Duration::from_secs(1) {
            let mut state = self.state.lock().await;
            let assistant = state
                .1
                .transcript
                .iter()
                .rposition(|m| m.role == RuntimeMessageRole::Agent)
                .unwrap_or(0);
            {
                let mut progress = self.progress.lock().unwrap_or_else(|p| p.into_inner());
                let ready: Vec<_> = progress
                    .keys()
                    .filter(|id| {
                        state.1.calls.get(*id).is_some_and(|c| !c.terminal)
                            && state
                                .1
                                .transcript
                                .iter()
                                .rposition(|m| m.tool_call_id() == Some(id.as_str()))
                                .is_some_and(|index| index < assistant)
                    })
                    .cloned()
                    .collect();
                for id in ready {
                    let text = progress.remove(&id).unwrap_or_default();
                    let mut message = RuntimeMessage::tool_result(
                        &id,
                        Some(json!({"call_id":id,"progress":text,"still_running":true})),
                        None,
                    );
                    message.metadata = Some(HashMap::from([(
                        ASYNC_RESULT_STATUS.into(),
                        json!(ToolResultStatus::Running),
                    )]));
                    state.1.transcript.push(message);
                    changed = true;
                }
                progress.retain(|id, _| state.1.calls.get(id).is_some_and(|c| !c.terminal));
            }
            if changed {
                *last_progress = tokio::time::Instant::now();
                self.save(&mut state).await?;
            }
        }
        Ok(changed)
    }

    async fn launch<A: RuntimeHostAdapter>(
        &self,
        adapter: &A,
        input: &ReasonInput,
        assembled: &AssembledTurnContext,
        call: ToolCall,
        asynchronous: bool,
        steering: Steering,
    ) -> Result<()> {
        let definition = assembled
            .turn_agent
            .tools
            .iter()
            .find(|d| d.name() == call.name)
            .ok_or_else(|| AgentLoopError::config("tool is outside the authorized tool set"))?;
        let class = definition.concurrency_class();
        let serial = assembled.turn_agent.parallel_tool_calls == Some(false);
        let mut act = ActInput {
            org_id: Some(input.org_id),
            context: input.context.clone().next_exec(),
            harness_id: input.harness_id,
            agent_id: input.agent_id,
            tool_calls: vec![call.clone()],
            tool_definitions: assembled.turn_agent.tools.clone(),
            locale: assembled.resolved_locale.clone(),
            blueprint_id: assembled.snapshot.blueprint_id.clone(),
            network_access: assembled.turn_agent.network_access.clone(),
            parallel_tool_calls: assembled.turn_agent.parallel_tool_calls,
        };
        {
            let mut state = self.state.lock().await;
            if let Some(existing) = state.1.calls.get(&call.id) {
                if existing.call.name != call.name || existing.call.arguments != call.arguments {
                    return Err(AgentLoopError::config(
                        "async tool call ID reused with different input",
                    ));
                }
                if existing.terminal || self.jobs.lock().await.contains_key(&call.id) {
                    return Ok(());
                }
            }
            if !state.1.calls.contains_key(&call.id)
                && state.1.calls.values().filter(|c| !c.terminal).count() >= MAX_PENDING
            {
                return Err(AgentLoopError::config("too many pending async calls"));
            }
            state.1.calls.insert(
                call.id.clone(),
                Call {
                    call: call.clone(),
                    asynchronous,
                    replay_safe: replay_arguments_safe(&call)
                        && matches!(
                            definition.hints().effective_side_effect_class(),
                            everruns_contracts::tool_types::SideEffectClass::Pure
                                | everruns_contracts::tool_types::SideEffectClass::Idempotent
                        ),
                    started: true,
                    terminal: false,
                },
            );
            act.context.tool_calls_message_id = state
                .1
                .transcript
                .iter()
                .rev()
                .find(|m| m.tool_calls().iter().any(|stored| stored.id == call.id))
                .map(|m| m.id);
            self.pending.store(true, Ordering::SeqCst);
            self.save(&mut state).await?;
        }
        let admission = self.scheduler.reserve(class, serial);
        let emitter = Arc::new(ProgressEmitter {
            inner: adapter.event_emitter(),
            progress: self.progress.clone(),
            call_id: call.id.clone(),
        });
        let adapter = adapter.clone();
        let closing = self.closing.clone();
        let job = OwnedJob::spawn(call.id.clone(), async move {
            let execute = async move {
                let _permit = admission.await;
                if closing.load(Ordering::SeqCst) {
                    return Err(AgentLoopError::Cancelled);
                }
                let result = super::runtime_host::dispatch_act(
                    &adapter,
                    act,
                    steering,
                    super::runtime_host::ActDispatch {
                        emitter: Some(emitter),
                        ..Default::default()
                    },
                )
                .await?;
                if result.blocked || result.waiting_for_tool_results {
                    return Err(AgentLoopError::tool(
                        "Tool requires user action; asynchronous execution cannot resolve it",
                    ));
                }
                result
                    .results
                    .into_iter()
                    .next()
                    .map(|r| r.result)
                    .ok_or_else(|| AgentLoopError::tool("Tool returned no result"))
            };
            tokio::time::timeout(JOB_TIMEOUT, execute)
                .await
                .map_err(|_| {
                    AgentLoopError::tool(
                        "Tool exceeded its time limit; its external outcome may be unknown",
                    )
                })?
        });
        self.jobs.lock().await.insert(call.id, job);
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    async fn accept<A: RuntimeHostAdapter>(
        &self,
        adapter: &A,
        input: &ReasonInput,
        assembled: &AssembledTurnContext,
        result: &mut ReasonResult,
        selected: &BTreeMap<String, Option<Value>>,
        step: &Step<'_>,
        already_counted: bool,
    ) -> Result<()> {
        if !result.success {
            return Ok(());
        }
        let response_count = step.count.saturating_add(u32::from(!already_counted)) as usize;
        let calls = std::mem::take(&mut result.tool_calls);
        let only_wait = !calls.is_empty() && calls.iter().all(|c| c.name == "wait");
        // A canonical result may have committed before a crash saved this
        // protocol checkpoint. Import it before considering any execution.
        let canonical = adapter
            .message_store()
            .load(input.context.session_id)
            .await?;
        {
            let mut state = self.state.lock().await;
            for call in &calls {
                if let Some(message) = canonical
                    .iter()
                    .find(|m| m.tool_call_id() == Some(call.id.as_str()))
                    && !state.1.calls.get(&call.id).is_some_and(|c| c.terminal)
                {
                    state.1.calls.insert(
                        call.id.clone(),
                        Call {
                            call: call.clone(),
                            asynchronous: selected.contains_key(&call.name),
                            replay_safe: false,
                            started: true,
                            terminal: true,
                        },
                    );
                    state.1.transcript.push(message.clone());
                }
            }
            self.save(&mut state).await?;
        }
        let mut ids = HashSet::new();
        if calls.iter().any(|call| !ids.insert(&call.id)) {
            return Err(AgentLoopError::config(
                "duplicate call ID in async response",
            ));
        }
        for (index, call) in calls.iter().filter(|c| c.name != "wait").enumerate() {
            let existing = self.state.lock().await.1.calls.get(&call.id).cloned();
            if let Some(existing) = existing {
                if existing.call != *call {
                    return Err(AgentLoopError::config(
                        "async call ID reused with different input",
                    ));
                }
                if !existing.terminal {
                    self.launch(
                        adapter,
                        input,
                        assembled,
                        call.clone(),
                        selected.contains_key(&call.name),
                        step.steering.clone(),
                    )
                    .await?;
                }
                continue;
            }
            let full = self
                .state
                .lock()
                .await
                .1
                .calls
                .values()
                .filter(|c| !c.terminal)
                .count()
                >= MAX_PENDING;
            let unavailable = !assembled
                .turn_agent
                .tools
                .iter()
                .any(|tool| tool.name() == call.name);
            let budget_exhausted = response_count >= result.max_iterations;
            if index >= crate::engine::configured_max_tool_calls_per_act()
                || full
                || unavailable
                || budget_exhausted
            {
                {
                    let mut state = self.state.lock().await;
                    if state.1.calls.contains_key(&call.id) {
                        return Err(AgentLoopError::config("async call ID reused"));
                    }
                    state.1.calls.insert(
                        call.id.clone(),
                        Call {
                            call: call.clone(),
                            asynchronous: false,
                            replay_safe: false,
                            started: false,
                            terminal: false,
                        },
                    );
                    self.save(&mut state).await?;
                }
                self.settle(
                    adapter,
                    input,
                    &call.id,
                    Err(AgentLoopError::tool(if budget_exhausted {
                        "Not executed: no asynchronous response budget remains"
                    } else if unavailable {
                        "Not executed: this tool is outside the session's authorized tool set"
                    } else {
                        "Not executed: asynchronous tool admission limit reached"
                    })),
                )
                .await?;
            } else {
                self.launch(
                    adapter,
                    input,
                    assembled,
                    call.clone(),
                    selected.contains_key(&call.name),
                    step.steering.clone(),
                )
                .await?;
            }
        }
        let newly_ready = self.collect(adapter, input, true).await?;
        {
            let mut state = self.state.lock().await;
            for call in &calls {
                if call.name == "wait" {
                    continue;
                }
                if state.1.calls.get(&call.id).is_some_and(|c| !c.terminal) {
                    let mut message = RuntimeMessage::tool_result(
                        &call.id,
                        Some(
                            json!({"call_id":call.id,"message":"The tool call is still running."}),
                        ),
                        None,
                    );
                    message.metadata = Some(HashMap::from([(
                        ASYNC_RESULT_STATUS.into(),
                        json!(ToolResultStatus::Running),
                    )]));
                    state.1.transcript.push(message);
                }
            }
            state.1.hold = only_wait || calls.is_empty();
            state.1.waits = calls.iter().filter(|c| c.name == "wait").cloned().collect();
            state.1.last_result = None;
            self.save(&mut state).await?;
        }
        result.native_counts = Some(crate::engine::NativeExecutionCounts {
            llm_calls: u32::from(!already_counted),
            tool_calls: if already_counted {
                0
            } else {
                calls.len() as u32
            },
        });
        if already_counted {
            result.usage = None;
            result.time_to_first_token_ms = None;
        }
        result.has_tool_calls = false;
        result.async_tools_pending =
            !calls.is_empty() || newly_ready || self.pending.load(Ordering::SeqCst);
        if result.async_tools_pending && response_count >= result.max_iterations {
            result.success = false;
            result.error =
                Some("Async response budget exhausted before all results were delivered".into());
        }
        Ok(())
    }

    pub(crate) async fn boundary<A: RuntimeHostAdapter>(
        &self,
        adapter: &A,
        inbox: &dyn TurnInbox,
        input: &ReasonInput,
    ) -> Result<std::ops::ControlFlow<()>> {
        let mut limit = Duration::from_secs(600);
        {
            let state = self.state.lock().await;
            if !state.1.hold {
                limit = Duration::ZERO;
            }
            for call in &state.1.waits {
                if let Some(value) = call.arguments.get("timeout_seconds") {
                    limit = limit.min(Duration::from_secs(value.as_u64().unwrap_or(0)));
                }
            }
        }
        let start = tokio::time::Instant::now();
        let mut changed = self.collect(adapter, input, false).await?;
        while !changed && self.pending.load(Ordering::SeqCst) && start.elapsed() < limit {
            if inbox.should_hand_off() {
                return Ok(std::ops::ControlFlow::Break(()));
            }
            if inbox.pending_input(input.context.session_id).await? {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
            changed = self.collect(adapter, input, false).await?;
        }
        let waits = { std::mem::take(&mut self.state.lock().await.1.waits) };
        for call in waits {
            let text = if changed {
                "A result arrived.".to_owned()
            } else if self.pending.load(Ordering::SeqCst) {
                format!(
                    "No news. The wait ended after {} seconds. If a user message follows, answer it before waiting again.",
                    start.elapsed().as_secs()
                )
            } else {
                "No call is running.".into()
            };
            adapter
                .event_emitter()
                .emit(EventRequest::new(
                    input.context.session_id,
                    EventContext::from_execution_context(&input.context),
                    ToolCompletedData::success(
                        call.id.clone(),
                        "wait".into(),
                        vec![crate::ContentPart::text(text.clone())],
                        None,
                    ),
                ))
                .await?;
            let mut state = self.state.lock().await;
            state.1.transcript.push(RuntimeMessage::tool_result(
                call.id,
                Some(json!(text)),
                None,
            ));
            self.save(&mut state).await?;
        }
        Ok(std::ops::ControlFlow::Continue(()))
    }

    async fn stop_jobs(&self) -> impl Iterator<Item = OwnedJob<ToolResult>> + use<> {
        self.closing.store(true, Ordering::SeqCst);
        let jobs = std::mem::take(&mut *self.jobs.lock().await);
        for job in jobs.values() {
            job.abort();
        }
        jobs.into_values()
    }

    /// Handoff abandons owned futures while retaining their replay decisions.
    pub(crate) async fn suspend(&self) -> Result<()> {
        for job in self.stop_jobs().await {
            let _ = job.await;
        }
        self.journal.release().await
    }

    pub(crate) async fn finish<A: RuntimeHostAdapter>(
        &self,
        adapter: &A,
        input: &ReasonInput,
    ) -> Result<()> {
        for job in self.stop_jobs().await {
            let (id, joined) = job.await;
            let result = joined.unwrap_or_else(|_| {
                Err(AgentLoopError::tool(
                    "This tool call was stopped before it finished. Its outcome is unknown.",
                ))
            });
            self.settle(adapter, input, &id, result).await?;
        }
        self.journal.release().await
    }
}

#[async_trait]
impl crate::engine::async_results::AsyncToolResponseSink for ResponseSink {
    fn has_pending(&self) -> bool {
        self.turn.pending.load(Ordering::SeqCst)
    }
    fn journal_turn(&self) -> everruns_contracts::typed_id::TurnId {
        self.turn.anchor
    }
    async fn compaction_ready(&self) -> bool {
        self.turn.state.lock().await.1.compaction_ready
    }
    async fn begin_response(
        &self,
        replacement: Option<(i64, Vec<RuntimeMessage>)>,
    ) -> Result<Vec<RuntimeMessage>> {
        self.turn.begin_response(replacement).await
    }
    async fn stage(&self, message: &RuntimeMessage, result: &ReasonResult) -> Result<()> {
        let mut state = self.turn.state.lock().await;
        validate_new_calls(&state.1.transcript, message)?;
        if message
            .tool_calls()
            .iter()
            .any(|call| state.1.calls.contains_key(&call.id))
        {
            return Err(AgentLoopError::config("provider reused a tool call ID"));
        }
        state
            .1
            .sources
            .insert(message.id, source_fingerprint(message)?);
        state.1.transcript.push(message.clone());
        state.1.last_result = Some(serde_json::to_value(result).map_err(fault)?);
        state.1.counted_at = self.count.saturating_add(1);
        state.1.staged_message = Some(message.clone());
        self.turn.save(&mut state).await
    }
    async fn committed(&self, _message_id: MessageId) -> Result<()> {
        let mut state = self.turn.state.lock().await;
        state.1.staged_message = None;
        self.turn.save(&mut state).await
    }
}

pub(super) async fn reason<A: RuntimeHostAdapter>(
    step: Option<Step<'_>>,
    adapter: &A,
    input: ReasonInput,
    mut assembled: AssembledTurnContext,
    atom: crate::engine::ReasonAtom,
) -> Result<ReasonResult> {
    // THREAT[TM-TOOL-040]: select only registered functions; ordinary Act retains authorization.
    let mut selected = BTreeMap::new();
    let registry = adapter.capability_registry();
    for config in &assembled.resolved_capability_configs {
        if let Some(capability) = registry.get(config.id())
            && let Some(tools) = capability.native_async_tools(config.config_value())
        {
            selected.extend(tools);
        }
    }
    let history = assembled.messages.iter().any(|m| {
        m.metadata
            .as_ref()
            .is_some_and(|m| m.contains_key(TURN_MARKER))
    });
    let history = if !history && assembled.message_floor.is_some() {
        adapter
            .message_store()
            .load(input.context.session_id)
            .await?
            .iter()
            .any(|message| {
                message
                    .metadata
                    .as_ref()
                    .is_some_and(|m| m.contains_key(TURN_MARKER))
            })
    } else {
        history
    };
    if selected.is_empty() {
        if history {
            return Err(AgentLoopError::config(
                "native_async_tools must remain enabled while async history is retained",
            ));
        }
        return atom.execute_with_assembled_context(input, assembled).await;
    }
    let Some(driver) =
        assembled
            .model
            .driver
            .native_async_driver(&assembled.model.model, selected.clone(), None)
    else {
        if history {
            return Err(AgentLoopError::config(
                "model cannot receive retained async history",
            ));
        }
        return atom.execute_with_assembled_context(input, assembled).await;
    };
    if cfg!(target_arch = "wasm32") {
        return Err(AgentLoopError::config(
            "Messages async tool execution is currently qualified for native hosts only",
        ));
    }
    if selected.values().any(Option::is_some) {
        return Err(AgentLoopError::config(
            "async tool results require direct functions",
        ));
    }
    if assembled.compaction_policy.as_ref().is_some_and(|policy| {
        !matches!(
            policy.settings().strategy,
            crate::compaction_policy::CompactionStrategy::Auto
                | crate::compaction_policy::CompactionStrategy::Summarization
        )
    }) || assembled.model.provider_managed_reduction_option.is_some()
    {
        return Err(AgentLoopError::config(
            "async tools support only local summarization between completed turns",
        ));
    }
    // Host-injected approval gates may be absent from the local registry;
    // the configured snapshot still carries their authorization boundary.
    if assembled
        .snapshot
        .capabilities
        .iter()
        .any(|c| c.id() == "tool_approval")
    {
        return Err(AgentLoopError::config(
            "async tool results cannot currently be combined with approval workflows",
        ));
    }
    for definition in &assembled.turn_agent.tools {
        if definition.policy() != &ToolPolicy::Auto || definition.name() == "wait" {
            return Err(AgentLoopError::config(
                "async tool results cannot currently be combined with approval/client tools or a custom wait",
            ));
        }
    }
    for config in &assembled.resolved_capability_configs {
        if config.id() == "tool_approval"
            || registry.get(config.id()).is_some_and(|capability| {
                (capability.model_input_transform().is_some() && config.id() != "compaction")
                    || !capability.stream_guardrails().is_empty()
                    || !capability
                        .output_guardrails_with_config(config.config_value())
                        .is_empty()
                    || capability
                        .finalized_tool_calls_hook(config.config_value())
                        .is_some()
            })
        {
            return Err(AgentLoopError::config(
                "async tool results cannot currently be combined with approval workflows, history reducers or finalized-output hooks",
            ));
        }
    }
    let step =
        step.ok_or_else(|| AgentLoopError::config("async results require the shared turn loop"))?;
    let turn = step
        .jobs
        .turn
        .get_or_try_init(|| async {
            let turn = AsyncTurn::open(adapter, &input, &assembled).await?;
            step.jobs.opened.notify_one();
            Ok::<_, AgentLoopError>(turn)
        })
        .await?;
    let summary_driver = assembled.model.driver.clone();
    assembled.model.driver = driver;
    assembled.turn_agent.tools.push(wait_definition());
    let recovering: Vec<_> = {
        let state = turn.state.lock().await;
        state
            .1
            .transcript
            .iter()
            .flat_map(|message| message.tool_calls())
            .filter_map(|call| state.1.calls.get(&call.id).filter(|call| !call.terminal))
            .cloned()
            .collect()
    };
    let redirected = assembled.messages.iter().any(|message| {
        message.role == RuntimeMessageRole::User
            && crate::engine::tool_steering::targets(
                message.metadata.as_ref(),
                input.context.turn_id,
            )
    });
    for call in recovering {
        if turn.jobs.lock().await.contains_key(&call.call.id) {
            continue;
        }
        let allowed = assembled
            .turn_agent
            .tools
            .iter()
            .find(|d| d.name() == call.call.name)
            .is_some_and(|d| {
                matches!(
                    d.hints().effective_side_effect_class(),
                    everruns_contracts::tool_types::SideEffectClass::Pure
                        | everruns_contracts::tool_types::SideEffectClass::Idempotent
                )
            });
        if call.replay_safe && allowed && !redirected {
            turn.launch(
                adapter,
                &input,
                &assembled,
                call.call,
                call.asynchronous,
                step.steering.clone(),
            )
            .await?;
        } else {
            turn.settle(adapter, &input, &call.call.id, Err(AgentLoopError::tool("Interrupted tool call; execution outcome is unknown; do not retry automatically"))).await?;
        }
    }
    // On a fresh activation a held wait is answered immediately. Subsequent
    // waits are held by the outer loop, which owns the input wake boundary.
    let recovered_waits = { std::mem::take(&mut turn.state.lock().await.1.waits) };
    for call in recovered_waits {
        let text = "No news. The wait ended after 0 seconds.";
        adapter
            .event_emitter()
            .emit(EventRequest::new(
                input.context.session_id,
                EventContext::from_execution_context(&input.context),
                ToolCompletedData::success(
                    call.id.clone(),
                    "wait".into(),
                    vec![crate::ContentPart::text(text)],
                    None,
                ),
            ))
            .await?;
        turn.state
            .lock()
            .await
            .1
            .transcript
            .push(RuntimeMessage::tool_result(
                call.id,
                Some(json!(text)),
                None,
            ));
    }
    let canonical = adapter
        .message_store()
        .load(input.context.session_id)
        .await?;
    let cached = {
        let mut state = turn.state.lock().await;
        validate_sources(&mut state.1, &canonical)?;
        let definitions = assembled
            .turn_agent
            .tools
            .iter()
            .filter(|d| d.name() != "wait")
            .cloned()
            .collect::<Vec<_>>();
        if serde_json::to_value(&state.1.definitions).map_err(fault)?
            != serde_json::to_value(definitions).map_err(fault)?
        {
            return Err(AgentLoopError::config(
                "async history requires stable tool definitions",
            ));
        }
        for message in &assembled.messages {
            if message.role == RuntimeMessageRole::User && state.1.inputs.insert(message.id) {
                state.1.transcript.push(message.clone());
            }
        }
        assembled.messages = state.1.transcript.clone();
        turn.save(&mut state).await?;
        state.1.last_result.clone()
    };
    let already_counted = cached.is_some() && step.count >= turn.state.lock().await.1.counted_at;
    let mut result = match cached {
        Some(value) => serde_json::from_value(value).map_err(fault)?,
        None => {
            atom.with_async_result_sink(
                Arc::new(ResponseSink {
                    turn: turn.clone(),
                    count: step.count,
                }),
                summary_driver,
            )
            .execute_with_assembled_context(input.clone(), assembled.clone())
            .await?
        }
    };
    turn.accept(
        adapter,
        &input,
        &assembled,
        &mut result,
        &selected,
        &step,
        already_counted,
    )
    .await?;
    Ok(result)
}

fn is_continuity(message: &RuntimeMessage) -> bool {
    message
        .metadata
        .as_ref()
        .and_then(|m| m.get(crate::message::PORTABLE_CONTINUITY_METADATA_KEY))
        == Some(&json!(true))
}

fn mark_result_status(message: &mut RuntimeMessage) {
    let failed = message
        .tool_result_content()
        .is_some_and(|result| result.error.is_some());
    if failed {
        // Claude requires text-only failures; canonical partial media remains in the session.
        message
            .content
            .retain(|part| matches!(part, crate::ContentPart::ToolResult(_)));
    }
    let status = if failed {
        ToolResultStatus::Failed
    } else {
        ToolResultStatus::Completed
    };
    message.metadata = Some(HashMap::from([(ASYNC_RESULT_STATUS.into(), json!(status))]));
}

fn validate_new_calls(transcript: &[RuntimeMessage], message: &RuntimeMessage) -> Result<()> {
    if message.tool_calls().len() > crate::engine::configured_max_tool_calls_per_act() {
        return Err(AgentLoopError::config(
            "Async response exceeds the tool-call budget; no calls from this response were executed",
        ));
    }
    let mut ids: HashSet<_> = transcript
        .iter()
        .flat_map(|message| message.tool_calls())
        .map(|call| call.id.clone())
        .collect();
    if message
        .tool_calls()
        .iter()
        .any(|call| !ids.insert(call.id.clone()))
    {
        return Err(AgentLoopError::config("provider reused a tool call ID"));
    }
    Ok(())
}

// Actionable tool refusals and uncertain outcomes belong to the model; faults do not.
fn execution_failure_text(error: &AgentLoopError) -> String {
    match error {
        AgentLoopError::ToolExecution(message) => message.clone(),
        _ => error.user_facing_message(),
    }
}

fn source_fingerprint(message: &RuntimeMessage) -> Result<String> {
    let mut value = json!({"role":message.role,"content":message.content,"actor":message.external_actor,"origin":message.origin()});
    value.sort_all_objects();
    Ok(Sha256::digest(serde_json::to_vec(&value).map_err(fault)?)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

fn validate_sources(protocol: &mut Protocol, canonical: &[RuntimeMessage]) -> Result<()> {
    let visible = canonical
        .iter()
        .map(|message| (message.id, message))
        .collect::<HashMap<_, _>>();
    for (id, fingerprint) in &protocol.sources {
        let message = visible.get(id).ok_or_else(|| {
            AgentLoopError::config("async history was removed; use a fresh context")
        })?;
        if &source_fingerprint(message)? != fingerprint {
            return Err(AgentLoopError::config(
                "async history was edited; use a fresh context",
            ));
        }
    }
    for message in canonical.iter().filter(|m| {
        m.role == RuntimeMessageRole::User
            || (m.role == RuntimeMessageRole::Agent
                && protocol.transcript.iter().any(|stored| stored.id == m.id))
    }) {
        protocol
            .sources
            .insert(message.id, source_fingerprint(message)?);
    }
    Ok(())
}

fn replay_arguments_safe(call: &ToolCall) -> bool {
    if call.name != "web_fetch" {
        return true;
    }
    let saves = call
        .arguments
        .get("save_to_file")
        .is_some_and(|value| !value.is_null() && value != false);
    let writes = call
        .arguments
        .get("method")
        .and_then(Value::as_str)
        .is_some_and(|method| {
            !method.eq_ignore_ascii_case("GET") && !method.eq_ignore_ascii_case("HEAD")
        });
    !saves && !writes
}

fn wait_definition() -> ToolDefinition {
    use everruns_contracts::tool_types::{BuiltinTool, DeferrablePolicy, ToolHints};
    ToolDefinition::Builtin(BuiltinTool {
        name: "wait".into(),
        display_name: Some("Waiting for tools".into()),
        description: WAIT_DESCRIPTION.into(),
        parameters: json!({"type":"object","properties":{"timeout_seconds":{"type":"integer","minimum":0,"maximum":600}}}),
        policy: ToolPolicy::Auto,
        category: None,
        deferrable: DeferrablePolicy::Never,
        hints: ToolHints::default().with_readonly(true),
        full_parameters: None,
    })
}

struct ProgressEmitter {
    inner: Arc<dyn crate::event_emitter::EventEmitter>,
    progress: Arc<std::sync::Mutex<HashMap<String, String>>>,
    call_id: String,
}
#[async_trait]
impl crate::event_emitter::EventEmitter for ProgressEmitter {
    fn turn_causal_context(&self, context: &EventContext) -> crate::causal::CausalContext {
        self.inner.turn_causal_context(context)
    }
    fn restore_turn_context(&self, context: &EventContext, metadata: Option<&Value>) {
        self.inner.restore_turn_context(context, metadata);
    }
    async fn emit(&self, request: EventRequest) -> Result<crate::events::Event> {
        if let crate::events::EventData::ToolProgress(data) = &request.data
            && data.tool_call_id == self.call_id
        {
            let text: String = data.message.chars().take(8192).collect();
            self.progress
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .insert(self.call_id.clone(), text);
        }
        self.inner.emit(request).await
    }
    async fn wait_stored(&self, session: everruns_contracts::typed_id::SessionId) -> Result<()> {
        self.inner.wait_stored(session).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn failed_result_keeps_error_text_and_omits_partial_media_from_the_protocol() {
        let mut message =
            RuntimeMessage::tool_result("original", None, Some("Capture failed".into()));
        message.content.push(crate::ContentPart::image_url(
            "https://example.test/partial.png",
        ));
        mark_result_status(&mut message);
        assert_eq!(message.content.len(), 1);
        assert_eq!(
            message.tool_result_content().unwrap().error.as_deref(),
            Some("Capture failed")
        );
        assert_eq!(
            message.metadata.unwrap()[ASYNC_RESULT_STATUS],
            json!("failed")
        );
    }

    #[test]
    fn response_admission_refuses_reused_ids_and_excessive_calls_before_dispatch() {
        let call = |id: &str| ToolCall {
            id: id.into(),
            name: "lookup".into(),
            arguments: json!({}),
        };
        let first = RuntimeMessage::assistant_with_tools("", vec![call("original")]);
        assert!(validate_new_calls(&[], &first).is_ok());
        assert!(validate_new_calls(std::slice::from_ref(&first), &first).is_err());
        assert!(
            validate_new_calls(
                &[],
                &RuntimeMessage::assistant_with_tools("", vec![call("same"), call("same")])
            )
            .is_err()
        );
        let calls = (0..=crate::engine::configured_max_tool_calls_per_act())
            .map(|index| call(&format!("call{index}")))
            .collect();
        assert!(validate_new_calls(&[], &RuntimeMessage::assistant_with_tools("", calls)).is_err());
    }

    #[test]
    fn tool_errors_remain_actionable_and_internal_faults_stay_private() {
        assert_eq!(
            execution_failure_text(&AgentLoopError::tool("Outcome unknown; do not retry")),
            "Outcome unknown; do not retry"
        );
        assert!(
            !execution_failure_text(&AgentLoopError::store("private credential fixture"))
                .contains("credential")
        );
    }

    #[test]
    fn retained_async_sources_refuse_edits_and_history_removal() {
        let message = RuntimeMessage::user("Original instruction");
        let mut protocol = Protocol::default();
        assert!(validate_sources(&mut protocol, std::slice::from_ref(&message)).is_ok());
        assert!(validate_sources(&mut protocol, std::slice::from_ref(&message)).is_ok());
        let edited = RuntimeMessage::user("Replacement instruction").with_id(message.id);
        assert!(validate_sources(&mut protocol, &[edited]).is_err());
        assert!(validate_sources(&mut protocol, &[]).is_err());
    }

    #[test]
    fn read_only_fetch_hint_cannot_make_write_arguments_replay_safe() {
        let call = |arguments| ToolCall {
            id: "lookup".into(),
            name: "web_fetch".into(),
            arguments,
        };
        assert!(replay_arguments_safe(&call(json!({"method":"GET"}))));
        assert!(!replay_arguments_safe(&call(json!({"method":"POST"}))));
        assert!(!replay_arguments_safe(&call(
            json!({"save_to_file":"/report"})
        )));
    }
}
