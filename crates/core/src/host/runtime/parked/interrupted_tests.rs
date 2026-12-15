//! A turn whose answer committed before its holder died: resume records its
//! end from the log and does not ask the model again.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use everruns_contracts::driver_registry::{
    ChatDriver, LlmCallConfig, LlmResponseStream, LlmStreamEvent, Message,
};
use everruns_contracts::runtime_provider::{Provider, ProviderEndpoint};

use crate::event_emitter::EventEmitter;
use crate::events::{Event, EventRequest};
use crate::host::{
    EventDurability, EventLog, EventLogError, EventPage, EventReadRequest, EventReader,
    HostBackends, InMemoryEventLog, InProcessRuntime, TurnSteering,
};

/// Answers with text and counts its calls.
struct CountingModel(Arc<AtomicUsize>);

#[async_trait]
impl ChatDriver for CountingModel {
    async fn chat_completion_stream(
        &self,
        _endpoint: &ProviderEndpoint,
        _messages: Vec<Message>,
        _config: &LlmCallConfig,
    ) -> everruns_contracts::error::Result<LlmResponseStream> {
        self.0.fetch_add(1, Ordering::SeqCst);
        let event = LlmStreamEvent::TextDelta("Done.".into());
        Ok(Box::pin(futures::stream::iter([Ok(event)])))
    }
}

/// The old holder stops before its terminal write. Simulated holder death
/// rejects that write; dropping only its waiter does not kill the writer.
struct DiesBeforeTurnEnd {
    inner: Arc<InMemoryEventLog>,
    dying: AtomicBool,
    entered: tokio::sync::Notify,
    holder_dead: tokio::sync::Notify,
}

impl DiesBeforeTurnEnd {
    async fn gate(&self, request: &EventRequest) -> Result<(), EventLogError> {
        if self.dying.load(Ordering::SeqCst) && request.event_type == "turn.completed" {
            self.entered.notify_one();
            self.holder_dead.notified().await;
            return Err(EventLogError::Backend {
                detail: "holder died before terminal append".into(),
            });
        }
        Ok(())
    }
}

#[async_trait]
impl EventReader for DiesBeforeTurnEnd {
    async fn read_page(&self, request: EventReadRequest) -> Result<EventPage, EventLogError> {
        self.inner.read_page(request).await
    }
}

#[async_trait]
impl EventLog for DiesBeforeTurnEnd {
    async fn append(&self, request: EventRequest) -> Result<Event, EventLogError> {
        self.gate(&request).await?;
        self.inner.append(request).await
    }

    async fn append_conditional(
        &self,
        request: EventRequest,
        expected_last_sequence: Option<i32>,
    ) -> Result<Event, EventLogError> {
        self.gate(&request).await?;
        self.inner
            .append_conditional(request, expected_last_sequence)
            .await
    }

    fn durability(&self) -> EventDurability {
        self.inner.durability()
    }
}

async fn event_types(runtime: &InProcessRuntime) -> Vec<String> {
    runtime
        .events()
        .await
        .expect("events")
        .iter()
        .map(|event| event.event_type.clone())
        .collect()
}

#[tokio::test]
async fn an_answered_turn_cut_off_before_its_end_completes_without_the_model() {
    let calls = Arc::new(AtomicUsize::new(0));
    let log = Arc::new(DiesBeforeTurnEnd {
        inner: Arc::new(InMemoryEventLog::new()),
        dying: AtomicBool::new(true),
        entered: tokio::sync::Notify::new(),
        holder_dead: tokio::sync::Notify::new(),
    });
    let runtime = InProcessRuntime::builder()
        .backends(HostBackends::in_memory().with_event_log(log.clone()))
        .provider_with_default_model(
            Provider::new("counting", CountingModel(calls.clone())),
            "counting-model",
        )
        .single_session(|session| {
            session
                .harness("resume", "You are concise.")
                .agent("resume-agent", "Answer.")
        })
        .build()
        .await
        .expect("runtime builds");
    let session_id = runtime.default_session_id().expect("default session");

    let cut = tokio::spawn({
        let runtime = runtime.clone();
        async move { runtime.run_text_turn(session_id, "hi").await }
    });
    tokio::time::timeout(Duration::from_secs(5), log.entered.notified())
        .await
        .expect("the old holder reached its terminal append");
    cut.abort();
    assert!(
        cut.await
            .expect_err("the waiter was cut off")
            .is_cancelled()
    );
    let before = event_types(&runtime).await;
    assert!(
        before.iter().any(|t| t == "output.message.completed"),
        "{before:?}"
    );
    assert!(!before.iter().any(|t| t == "turn.completed"), "{before:?}");
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    // End the old writer before replacing its epoch. A timeout alone leaves
    // its dispatched append owned, so recovery must not race another terminal.
    log.holder_dead.notify_one();
    let error = tokio::time::timeout(
        Duration::from_secs(5),
        runtime.host_event_emitter().wait_stored(session_id),
    )
    .await
    .expect("the dead holder's append settled")
    .expect_err("the old terminal was rejected");
    assert!(
        error
            .to_string()
            .contains("holder died before terminal append")
    );
    runtime.host_event_emitter().abandon();
    log.dying.store(false, Ordering::SeqCst);
    let turn = tokio::time::timeout(
        Duration::from_secs(5),
        runtime.resume_interrupted_turn(session_id, TurnSteering::new()),
    )
    .await
    .expect("recovery cannot wait on a dead writer")
    .expect("resume");

    assert!(turn.success, "{:?}", turn.error);
    assert_eq!(turn.response, "Done.");
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "the model is not asked again"
    );
    let after = event_types(&runtime).await;
    assert_eq!(
        after.iter().filter(|t| *t == "turn.completed").count(),
        1,
        "{after:?}"
    );
    assert!(after.iter().any(|t| t == "session.idled"), "{after:?}");
}
