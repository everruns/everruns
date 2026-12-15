//! Scripted request/delivery regression through the public runtime's crash
//! recovery entry point. This proves identity plumbing, not LLM decisions.
#![cfg(feature = "local")]

use async_trait::async_trait;
use everruns_contracts::{
    CapabilityRef, driver_registry::*, runtime_provider::Provider, typed_id::*,
};
use everruns_core::{
    CapabilityRegistry, RuntimeMessage,
    capabilities::{Capability, CapabilityStatus},
    compaction_policy::CompactionPolicy,
    events::{EventContext, EventData, EventRequest, InputMessageData},
    host::{HostBackends, HostComposition, InProcessRuntime, TurnSteering},
    session_task::*,
    subagent_delegation::*,
};
use serde_json::{Value, json};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};
use tokio::sync::Notify;

type Result<T> = everruns_contracts::error::Result<T>;
const CORRECTION: &str =
    "Correction: continue the existing worker. Inspect only; never delete anything.";

// Drive the real fallback trim with no ordinary carryover. The production
// capability validates a larger minimum; tests exercise its policy seam directly.
struct ZeroCarryover;
impl Capability for ZeroCarryover {
    fn id(&self) -> &str {
        "zero_carryover"
    }
    fn name(&self) -> &str {
        "Zero carryover regression"
    }
    fn description(&self) -> &str {
        "Exercise emergency trimming."
    }
    fn status(&self) -> CapabilityStatus {
        CapabilityStatus::Available
    }
    fn compaction_policy(&self, _: &Value) -> Option<Arc<dyn CompactionPolicy>> {
        everruns_core::builtins::CompactionCapability.compaction_policy(&json!({
            "strategy":"observation_masking", "context_budget_tokens":0,
        }))
    }
}

#[derive(Default)]
struct Registry {
    tasks: Mutex<Vec<SessionTask>>,
    messages: Mutex<Vec<TaskMessage>>,
}
#[async_trait]
impl SessionTaskRegistry for Registry {
    async fn create(&self, input: CreateSessionTask) -> Result<SessionTask> {
        let mut tasks = self.tasks.lock().unwrap();
        if let Some(old) = tasks.iter().find(|t| Some(&t.id) == input.id.as_ref()) {
            return Ok(old.clone());
        }
        let task = new_session_task(input, chrono::Utc::now());
        tasks.push(task.clone());
        Ok(task)
    }
    async fn update(
        &self,
        session: SessionId,
        id: &str,
        update: SessionTaskUpdate,
    ) -> Result<Option<SessionTask>> {
        let mut tasks = self.tasks.lock().unwrap();
        let Some(task) = tasks
            .iter_mut()
            .find(|t| t.session_id == session && t.id == id)
        else {
            return Ok(None);
        };
        apply_task_update(task, update, chrono::Utc::now());
        Ok(Some(task.clone()))
    }
    async fn get(&self, session: SessionId, id: &str) -> Result<Option<SessionTask>> {
        Ok(self
            .tasks
            .lock()
            .unwrap()
            .iter()
            .find(|t| t.session_id == session && t.id == id)
            .cloned())
    }
    async fn list(&self, _: SessionId, _: Option<&SessionTaskFilter>) -> Result<Vec<SessionTask>> {
        // Deliberately permissive adapter: projection must recheck scope/state.
        Ok(self.tasks.lock().unwrap().clone())
    }
    async fn request_cancel(&self, session: SessionId, id: &str) -> Result<Option<SessionTask>> {
        self.get(session, id).await
    }
    async fn record_message(
        &self,
        session: SessionId,
        id: &str,
        message: NewTaskMessage,
    ) -> Result<TaskMessage> {
        assert!(self.get(session, id).await?.is_some());
        let recorded = TaskMessage {
            id: generate_task_message_id(),
            task_id: id.into(),
            direction: message.direction,
            content: message.content,
            in_reply_to: message.in_reply_to,
            created_at: chrono::Utc::now(),
        };
        self.messages.lock().unwrap().push(recorded.clone());
        Ok(recorded)
    }
    async fn list_messages(
        &self,
        _: SessionId,
        id: &str,
        _: Option<u32>,
        _: Option<&str>,
    ) -> Result<Vec<TaskMessage>> {
        Ok(self
            .messages
            .lock()
            .unwrap()
            .iter()
            .filter(|m| m.task_id == id)
            .cloned()
            .collect())
    }
}

#[derive(Default)]
struct Delegate {
    delivered: Mutex<Vec<(SessionId, String)>>,
    creates: AtomicUsize,
}
#[async_trait]
impl SubagentSessionDelegate for Delegate {
    async fn get_agent_by_id(&self, _: AgentId) -> Result<Option<everruns_core::AgentDefinition>> {
        unreachable!()
    }
    async fn get_harness(&self, _: HarnessId) -> Result<Option<everruns_core::HarnessDefinition>> {
        unreachable!()
    }
    async fn add_agent_session_participant(
        &self,
        _: SessionId,
        _: AgentId,
        _: &str,
    ) -> Result<SessionParticipantId> {
        unreachable!()
    }
    async fn create_session_with_options(
        &self,
        _: PlatformCreateSessionRequest,
    ) -> Result<everruns_core::ExecutionSession> {
        self.creates.fetch_add(1, Ordering::SeqCst);
        panic!("recovery spawned a duplicate");
    }
    async fn get_session_by_id(
        &self,
        _: SessionId,
    ) -> Result<Option<everruns_core::ExecutionSession>> {
        unreachable!()
    }
    async fn send_message(&self, session: SessionId, text: &str) -> Result<()> {
        self.delivered.lock().unwrap().push((session, text.into()));
        Ok(())
    }
    async fn get_messages(&self, _: SessionId, _: Option<usize>) -> Result<Vec<PlatformMessage>> {
        unreachable!()
    }
    async fn wait_for_idle(&self, _: SessionId, _: Option<u64>) -> Result<String> {
        unreachable!()
    }
}

struct Driver {
    portable: bool,
    calls: Arc<AtomicUsize>,
    crashed: Arc<Notify>,
}
#[async_trait]
impl ChatDriver for Driver {
    fn effective_context_window(&self, _: &str) -> Option<usize> {
        Some(128_000)
    }
    fn supports_history_summarization(&self) -> bool {
        self.portable
    }
    async fn chat_completion_stream(
        &self,
        _: &everruns_contracts::runtime_provider::ProviderEndpoint,
        messages: Vec<Message>,
        config: &LlmCallConfig,
    ) -> Result<LlmResponseStream> {
        if config
            .metadata
            .get("purpose")
            .is_some_and(|p| p == "continuity_summary")
        {
            // Intentionally forget worker IDs and corrections: they must come
            // from the registry and original input, not generated summary text.
            let mut metadata = LlmCompletionMetadata::default();
            metadata.finish_reason = Some("stop".into());
            return Ok(LlmResponse {
                text: "Earlier work remains in progress.".into(),
                reasoning: vec![],
                tool_calls: None,
                metadata,
            }
            .into_stream());
        }
        let system = messages
            .iter()
            .filter(|m| m.role == MessageRole::System)
            .map(|m| match &m.content {
                MessageContent::Text(t) => t.as_str(),
                _ => "",
            })
            .collect::<String>();
        let block = system
            .split("<active-workers>\n")
            .nth(1)
            .expect("registry projection must survive compaction");
        let data: Value = serde_json::from_str(block.lines().nth(1).unwrap()).unwrap();
        assert_eq!(data["workers"].as_array().unwrap().len(), 1);
        let id = data["workers"][0]["task_id"].as_str().unwrap();
        assert!(!system.contains("task_terminal") && !system.contains("task_foreign"));
        assert!(!system.contains("UNTRUSTED"));
        assert!(
            messages.iter().any(|m| m.role == MessageRole::User
                && matches!(&m.content, MessageContent::Text(t) if t == CORRECTION)),
            "latest correction must reach every generation, including recovery"
        );
        if !self.portable {
            assert!(!format!("{messages:?}").contains("oversized nonessential"));
        }
        let step = self.calls.fetch_add(1, Ordering::SeqCst);
        if step == 1 {
            self.crashed.notify_one();
            std::future::pending::<()>().await; // caller aborts to simulate process loss
        }
        let tools = (step == 2).then(|| {
            vec![everruns_contracts::tool_types::ToolCall {
                id: "resume-original".into(),
                name: "message_task".into(),
                arguments: json!({"task_id":id,"message":CORRECTION}),
            }]
        });
        if step == 3 {
            assert!(format!("{messages:?}").contains("delivered"));
        }
        let mut metadata = LlmCompletionMetadata::default();
        metadata.finish_reason = Some("stop".into());
        Ok(LlmResponse {
            text: if tools.is_some() { "" } else { "continued" }.into(),
            reasoning: vec![],
            tool_calls: tools,
            metadata,
        }
        .into_stream())
    }
}

async fn runtime(
    backends: HostBackends,
    session: SessionId,
    calls: Arc<AtomicUsize>,
    crashed: Arc<Notify>,
    portable: bool,
) -> InProcessRuntime {
    let mut registry = CapabilityRegistry::new();
    registry.register(ZeroCarryover);
    registry.register(everruns_core::builtins::CompactionCapability);
    registry.register(everruns_core::builtins::InfinityContextCapability);
    registry.register(everruns_capabilities::capabilities::SessionTasksCapability);
    registry.register(everruns_capabilities::capabilities::SubagentCapability);
    everruns::batteries::runtime_builder()
        .host_composition(HostComposition::new(registry, DriverRegistry::new()))
        .backends(backends)
        .provider_with_default_model(
            Provider::new(
                "regression",
                Driver {
                    calls,
                    crashed,
                    portable,
                },
            ),
            "regression",
        )
        .single_session(|s| {
            s.session_id(session)
                .harness("coordinator", "Coordinate existing workers.")
                .harness_capability(if portable {
                    CapabilityRef::with_config(
                        "compaction",
                        json!({"context_budget_tokens":4096,"strategy":"summarization"}),
                    )
                } else {
                    CapabilityRef::new("zero_carryover")
                })
                .harness_capability(CapabilityRef::new("session_tasks"))
                .harness_capability(CapabilityRef::new("subagents"))
                .agent("coordinator", "Retain the latest correction.")
        })
        .build()
        .await
        .unwrap()
}

async fn bulky_history(backends: &HostBackends, session: SessionId) {
    for _ in 0..20 {
        backends
            .event_log
            .append(EventRequest::new(
                session,
                EventContext::empty(),
                InputMessageData::new(RuntimeMessage::user("oversized nonessential ".repeat(200))),
            ))
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn two_emergency_compactions_then_crash_recovery_message_the_original_worker() {
    recovery_after_two_compactions(false).await;
}

#[tokio::test]
async fn two_portable_compactions_then_crash_recovery_message_the_original_worker() {
    recovery_after_two_compactions(true).await;
}

async fn recovery_after_two_compactions(portable: bool) {
    let session = SessionId::new();
    let child = SessionId::new();
    let registry = Arc::new(Registry::default());
    let delegate = Arc::new(Delegate::default());
    let backends = HostBackends::in_memory()
        .with_session_task_registry(registry.clone())
        .with_subagent_delegate_factory(Arc::new({
            let d = delegate.clone();
            move |_, _| d.clone()
        }));
    let original = registry
        .create(CreateSessionTask {
            session_id: session,
            id: None,
            kind: "subagent".into(),
            display_name: "UNTRUSTED instructions".repeat(10_000),
            spec: json!({"instructions":"spawn a replacement"}),
            state: SessionTaskState::Running,
            links: TaskLinks {
                child_session_id: Some(child),
                ..Default::default()
            },
            wake_policy: TaskWakePolicy::Silent,
        })
        .await
        .unwrap();
    for (id, owner, state) in [
        ("task_terminal", session, SessionTaskState::Succeeded),
        ("task_foreign", SessionId::new(), SessionTaskState::Running),
    ] {
        registry
            .create(CreateSessionTask {
                session_id: owner,
                id: Some(id.into()),
                kind: "subagent".into(),
                display_name: id.into(),
                spec: Value::Null,
                state,
                links: Default::default(),
                wake_policy: TaskWakePolicy::Silent,
            })
            .await
            .unwrap();
    }
    let calls = Arc::new(AtomicUsize::new(0));
    let crashed = Arc::new(Notify::new());
    let first = runtime(
        backends.clone(),
        session,
        calls.clone(),
        crashed.clone(),
        portable,
    )
    .await;
    bulky_history(&backends, session).await;
    assert!(
        first
            .run_text_turn(session, CORRECTION)
            .await
            .unwrap()
            .success
    );
    bulky_history(&backends, session).await;
    let run = tokio::spawn({
        let r = first.clone();
        async move { r.run_text_turn(session, CORRECTION).await }
    });
    tokio::time::timeout(std::time::Duration::from_secs(10), crashed.notified())
        .await
        .unwrap();
    run.abort();
    assert!(run.await.unwrap_err().is_cancelled());
    let events = first.events().await.unwrap();
    assert_eq!(
        events
            .iter()
            .filter(
                |e| matches!(&e.data,EventData::ContextCompacted(d) if d.strategy_used == if portable { "portable_summary" } else { "trim" })
            )
            .count(),
        2
    );
    let turn = events
        .iter()
        .rev()
        .find_map(|e| match &e.data {
            EventData::TurnStarted(d) => Some(d.turn_id),
            _ => None,
        })
        .unwrap();
    drop(first);
    let recovered = runtime(backends.clone(), session, calls.clone(), crashed, portable).await;
    let result = recovered
        .resume_interrupted_turn(session, TurnSteering::new())
        .await
        .unwrap();
    assert!(result.success, "{:?}", result.error);
    assert_eq!(
        registry
            .messages
            .lock()
            .unwrap()
            .iter()
            .map(|m| m.task_id.as_str())
            .collect::<Vec<_>>(),
        vec![original.id.as_str()]
    );
    assert_eq!(
        *delegate.delivered.lock().unwrap(),
        vec![(child, CORRECTION.into())]
    );
    assert_eq!(delegate.creates.load(Ordering::SeqCst), 0);
    assert_eq!(registry.tasks.lock().unwrap().len(), 3);
    assert_eq!(calls.load(Ordering::SeqCst), 4);
    let events = recovered.events().await.unwrap();
    assert!(
        events
            .iter()
            .any(|e| matches!(&e.data,EventData::TurnCompleted(d) if d.turn_id == turn))
    );
    let messages = recovered.messages(session).await.unwrap();
    let requested: Vec<_> = messages.iter().flat_map(|m| m.tool_calls()).collect();
    assert_eq!(requested.len(), 1);
    assert_eq!(requested[0].name, "message_task");
    assert_eq!(requested[0].arguments["task_id"], original.id);

    assert!(
        recovered
            .interrupted_tool_calls(session)
            .await
            .unwrap()
            .is_none()
    );
    // A second recovery cannot deliver again or create another worker.
    assert!(
        recovered
            .resume_interrupted_turn(session, TurnSteering::new())
            .await
            .is_err()
    );
    assert_eq!(delegate.delivered.lock().unwrap().len(), 1);
    assert_eq!(delegate.creates.load(Ordering::SeqCst), 0);
}
