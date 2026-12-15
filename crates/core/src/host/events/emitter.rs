//! The canonical event router: commit to the log, then notify the sink.
use std::collections::HashMap;
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Weak};

use async_trait::async_trait;
use everruns_contracts::error::{AgentLoopError, Result as CoreResult};
use everruns_contracts::typed_id::{EventId, SessionId};
use futures::FutureExt;
use tokio::sync::Mutex;

use super::{EventDeliveryStats, EventLog, EventLogError, EventSink, EventSinkError};
use crate::event_emitter::EventEmitter;
use crate::events::{Event, EventData, EventRequest};

/// Canonical event router shared by in-process, worker, and facade hosts.
///
/// Durable requests commit to the log before notification. Ephemeral requests
/// use the protocol's [`EventRequest::is_ephemeral`] classification, receive
/// `sequence = None`, and are sink-only. Per-session serialization preserves
/// append acceptance order through the post-commit sink call.
///
/// With [`HostEventEmitter::enable_committed_batches`], events nothing waits
/// on yet (lifecycle records, and a turn's final answer; see `CommitClass::Held`) are held and committed together with the next event that
/// is not, in one [`EventLog::append_batch`]. A held event is returned provisionally, without
/// a sequence, and reaches the sink only once committed, so no listener ever
/// sees an event the log does not hold. A crash loses only held events, which
/// the turn re-emits when it runs again.
///
/// Progress markers (`CommitClass::Behind`) commit behind the work
/// instead: [`EventLog::append_batch_behind`] runs in a
/// background task, chained after the session's previous one, and the
/// emitter returns the event provisionally. Every later commit, flush and
/// live delta of the session waits for that chain first, so order holds and
/// a listener still sees only committed events; a failed commit fails the
/// next one that waits.
///
/// Every dispatched append is owned by the emitter until its result is
/// observed. Dropping an `emit` or `wait_stored` future never detaches its
/// completion from a later cancellation or lease-release barrier.
#[derive(Clone)]
pub struct HostEventEmitter {
    log: Arc<dyn EventLog>,
    sink: Arc<dyn EventSink>,
    session_locks: Arc<Mutex<HashMap<SessionId, Weak<Mutex<()>>>>>,
    full: Arc<AtomicU64>,
    closed: Arc<AtomicU64>,
    batching: Arc<std::sync::atomic::AtomicBool>,
    held: Arc<std::sync::Mutex<HashMap<SessionId, Vec<EventRequest>>>>,
    behind: Arc<std::sync::Mutex<HashMap<SessionId, Behind>>>,
}

/// A commit belongs to the emitter, even when its caller stops waiting.
/// Shared results let a cancelled waiter leave the completion tracked, and
/// keep a failed append authoritative until the epoch is abandoned.
#[derive(Clone)]
struct Behind {
    result: futures::future::Shared<
        futures::future::BoxFuture<'static, Result<Arc<Vec<Event>>, EventLogError>>,
    >,
    finished: Arc<std::sync::atomic::AtomicBool>,
}

/// When an event must be in the log, relative to the `emit` that accepted
/// it (see [`HostEventEmitter`]).
///
/// Decision: one typed table decides every event's class, keyed by the
/// protocol's event type constants. An event type the table does not name
/// is a [`CommitClass::Barrier`], the strongest class, so a new event is
/// stored before `emit` returns until someone argues it need not be.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CommitClass {
    /// A live delta: never stored, sink only.
    Live,
    /// Stored before `emit` returns, with everything held before it.
    Barrier,
    /// Held and stored together with the next barrier.
    ///
    /// Only events that no reader of the same epoch looks for before that
    /// barrier, that no live view shows as progress, and that a rerun of
    /// the turn re-emits:
    /// - lifecycle records: `session.activated`, `reason.completed`,
    ///   `capability.usage`, `llm.generation`;
    /// - the answer that ends a turn (`output.message.completed` without
    ///   tool calls): it rides on the `turn.completed` that follows. A tail
    ///   read, a steered input and the lease release commit it first. An
    ///   answer that calls tools stays a barrier, so no tool runs on a
    ///   decision the log may still lose.
    ///   An answer the turn reasons on from (a truncation retry or an
    ///   explicit agent's send reminder, `engine::answer_continues_turn`)
    ///   is a barrier too: the next step reads it back.
    ///
    /// `turn.started`, inputs, tool events and terminal events stay
    /// barriers. A terminal event is never held: an epoch that ends without
    /// releasing (its lease expired, a step budget ran out) loses what it
    /// holds, and a turn whose `turn.completed` keeps getting lost never
    /// completes.
    Held,
    /// Stored behind the work, in order, without the emitter waiting.
    ///
    /// Only events the executor never reads back before its next commit,
    /// and needs no sequence for:
    /// - ahead of a model call that overlaps their commit: `reason.started`
    ///   ("thinking"), `output.message.started` ("answering") and
    ///   `context.compacted` (the step installs the compacted context in
    ///   memory; a later step or turn reads the event only after a commit
    ///   that waits for it);
    /// - `session.idled`, after the committed terminal event: it overlaps
    ///   the turn's finalization, the release waits for it, and a holder
    ///   that dies first leaves an idle the next one owes and emits
    ///   (`unidled_turn`).
    Behind,
}

impl CommitClass {
    pub(crate) fn of(request: &EventRequest) -> Self {
        use crate::events::{
            CAPABILITY_USAGE, CONTEXT_COMPACTED, LLM_GENERATION, OUTPUT_MESSAGE_STARTED,
            REASON_COMPLETED, REASON_STARTED, SESSION_ACTIVATED, SESSION_IDLED,
        };
        if request.is_ephemeral() {
            return Self::Live;
        }
        if request.is_session_completion_usage() {
            return Self::Barrier;
        }
        if let EventData::OutputMessageCompleted(data) = &request.data {
            // An answer the turn reasons on from (truncation retry, send
            // reminder) is read back by the next step, so it cannot wait.
            return if data.message.has_tool_calls()
                || crate::engine::answer_continues_turn(&data.message)
            {
                Self::Barrier
            } else {
                Self::Held
            };
        }
        match request.event_type.as_str() {
            REASON_STARTED | OUTPUT_MESSAGE_STARTED | CONTEXT_COMPACTED | SESSION_IDLED => {
                Self::Behind
            }
            SESSION_ACTIVATED | REASON_COMPLETED | CAPABILITY_USAGE | LLM_GENERATION => Self::Held,
            _ => Self::Barrier,
        }
    }
}

impl HostEventEmitter {
    /// Route requests through a coherent log and optional live sink.
    pub fn new(log: Arc<dyn EventLog>, sink: Arc<dyn EventSink>) -> Self {
        Self {
            log,
            sink,
            session_locks: Arc::new(Mutex::new(HashMap::new())),
            full: Arc::new(AtomicU64::new(0)),
            closed: Arc::new(AtomicU64::new(0)),
            batching: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            held: Arc::new(std::sync::Mutex::new(HashMap::new())),
            behind: Arc::new(std::sync::Mutex::new(HashMap::new())),
        }
    }

    /// Commit deferrable lifecycle events together with the next barrier
    /// event. Shared by every clone of this emitter. Call [`Self::flush`]
    /// when the work that emits through it ends.
    pub fn enable_committed_batches(&self) {
        self.batching.store(true, Ordering::Release);
    }

    /// Drop every held event uncommitted (the epoch's lease is lost). A
    /// commit already running behind finishes or fails on its own.
    pub fn abandon(&self) {
        self.held_map().clear();
        self.behind_map().clear();
    }

    /// Commit every held event, after the commits running behind.
    pub async fn flush(&self) -> CoreResult<()> {
        let mut sessions: Vec<SessionId> = self.held_map().keys().copied().collect();
        sessions.extend(self.behind_map().keys().copied());
        sessions.sort_unstable_by_key(|id| id.to_string());
        sessions.dedup();
        for session_id in sessions {
            let lock = self.session_lock(session_id).await;
            let _guard = lock.lock().await;
            self.commit(session_id, None).await?;
        }
        Ok(())
    }

    fn held_map(&self) -> std::sync::MutexGuard<'_, HashMap<SessionId, Vec<EventRequest>>> {
        self.held
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    fn behind_map(&self) -> std::sync::MutexGuard<'_, HashMap<SessionId, Behind>> {
        self.behind
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    /// Wait for the session's dispatched commits. Callers hold the session
    /// lock; held events remain uncommitted.
    async fn settle(&self, session_id: SessionId) -> CoreResult<Vec<Event>> {
        let Some(behind) = self.behind_map().get(&session_id).cloned() else {
            return Ok(Vec::new());
        };
        // Never remove ownership before awaiting: the caller may be dropped
        // while the backend is still committing a terminal event.
        let events = behind
            .result
            .await
            .map_err(|error| AgentLoopError::store(error.to_string()))?;
        self.behind_map().remove(&session_id);
        // Removing the retained completion releases its Arc. The serialized
        // foreground path moves the payload out without copying its events.
        Ok(Arc::try_unwrap(events).unwrap_or_else(|events| (*events).clone()))
    }

    /// Own an append before its first await. Per-session serialization leaves
    /// at most one foreground append waiting on the session's existing chain.
    fn track(
        &self,
        session_id: SessionId,
        commit: impl Future<Output = Result<Arc<Vec<Event>>, EventLogError>> + Send + 'static,
    ) {
        let finished = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let done = finished.clone();
        let task = everruns_contracts::rt::spawn(async move {
            let result = commit.await;
            done.store(true, Ordering::Release);
            result
        });
        let result = async move {
            task.await.map_err(|_| EventLogError::Backend {
                detail: "event commit stopped before it finished".to_owned(),
            })?
        }
        .boxed()
        .shared();
        self.behind_map()
            .insert(session_id, Behind { result, finished });
    }

    /// Commit the held events and `barrier` behind the work, then notify
    /// them and `then` (a live delta) in order. Callers hold the session lock.
    fn commit_behind(
        &self,
        session_id: SessionId,
        barrier: Option<EventRequest>,
        then: Option<Event>,
    ) {
        let mut requests = self.held_map().remove(&session_id).unwrap_or_default();
        requests.extend(barrier);
        let previous = self.behind_map().remove(&session_id);
        let emitter = self.clone();
        self.track(session_id, async move {
            if let Some(previous) = previous {
                previous.result.await?;
            }
            let events = if requests.is_empty() {
                Vec::new()
            } else {
                emitter.log.append_batch_behind(requests).await?
            };
            for event in events {
                emitter.notify(event);
            }
            if let Some(event) = then {
                emitter.notify(event);
            }
            // Background callers need only the outcome. Do not retain the
            // committed payload or clone it for notification.
            Ok(Arc::new(Vec::new()))
        });
    }

    /// Whether a commit of the session is still running behind.
    fn running_behind(&self, session_id: SessionId) -> bool {
        self.behind_map()
            .get(&session_id)
            .is_some_and(|behind| !behind.finished.load(Ordering::Acquire))
    }

    /// Commit the session's held events, then `barrier` when given, and
    /// notify the sink in order. Returns the committed events. Callers hold
    /// the session lock.
    async fn commit(
        &self,
        session_id: SessionId,
        barrier: Option<EventRequest>,
    ) -> CoreResult<Vec<Event>> {
        self.settle(session_id).await?;
        let mut requests = self.held_map().remove(&session_id).unwrap_or_default();
        requests.extend(barrier);
        if requests.is_empty() {
            return Ok(Vec::new());
        }
        let emitter = self.clone();
        self.track(session_id, async move {
            let events = if requests.len() == 1 {
                let mut events = Vec::with_capacity(1);
                for request in requests {
                    events.push(emitter.log.append(request).await?);
                }
                events
            } else {
                emitter.log.append_batch(requests).await?
            };
            for event in &events {
                emitter.notify(event.clone());
            }
            Ok(Arc::new(events))
        });
        self.settle(session_id).await
    }

    /// Canonical log used by this router.
    pub fn event_log(&self) -> Arc<dyn EventLog> {
        self.log.clone()
    }

    /// Current observational failure counters.
    pub fn delivery_stats(&self) -> EventDeliveryStats {
        EventDeliveryStats {
            full: self.full.load(Ordering::Relaxed),
            closed: self.closed.load(Ordering::Relaxed),
        }
    }

    async fn session_lock(&self, session_id: SessionId) -> Arc<Mutex<()>> {
        let mut locks = self.session_locks.lock().await;
        locks.retain(|_, lock| lock.strong_count() > 0);
        if let Some(lock) = locks.get(&session_id).and_then(Weak::upgrade) {
            return lock;
        }
        let lock = Arc::new(Mutex::new(()));
        locks.insert(session_id, Arc::downgrade(&lock));
        lock
    }

    fn notify(&self, event: Event) {
        match self.sink.try_send(event) {
            Ok(()) => {}
            Err(EventSinkError::Full { dropped }) => {
                self.full.fetch_add(dropped, Ordering::Relaxed);
                tracing::debug!("live event sink full; canonical append remains committed");
            }
            Err(EventSinkError::Closed) => {
                self.closed.fetch_add(1, Ordering::Relaxed);
                tracing::debug!("live event sink closed; canonical append remains committed");
            }
        }
    }
}

#[async_trait]
impl EventEmitter for HostEventEmitter {
    fn turn_causal_context(
        &self,
        context: &crate::events::EventContext,
    ) -> crate::causal::CausalContext {
        self.sink.turn_causal_context(context)
    }
    fn restore_turn_context(
        &self,
        context: &crate::events::EventContext,
        metadata: Option<&serde_json::Value>,
    ) {
        self.sink.restore_turn_context(context, metadata)
    }
    async fn emit(&self, mut request: EventRequest) -> CoreResult<Event> {
        let session_id = request.session_id;
        let lock = self.session_lock(session_id).await;
        let _guard = lock.lock().await;
        if let Ok(Some(carrier)) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.sink.prepare_causal_context(&request)
        })) {
            crate::causal::attach_turn_trace(&mut request, &carrier);
        }
        if !self.batching.load(Ordering::Acquire) {
            if request.is_ephemeral() {
                let event = ephemeral_event(request);
                self.notify(event.clone());
                return Ok(event);
            }
            return self
                .commit(session_id, Some(request))
                .await?
                .pop()
                .ok_or_else(|| AgentLoopError::store("event log returned no committed event"));
        }
        if request.is_ephemeral() {
            // A live delta must not overtake the events it follows: behind
            // their commit when one runs, else at once.
            let event = ephemeral_event(request);
            let has_held = self
                .held_map()
                .get(&session_id)
                .is_some_and(|held| !held.is_empty());
            if has_held || self.running_behind(session_id) {
                self.commit_behind(session_id, None, Some(event.clone()));
            } else {
                self.notify(event.clone());
            }
            return Ok(event);
        }
        match CommitClass::of(&request) {
            CommitClass::Behind => {
                let provisional = ephemeral_event(request.clone());
                self.commit_behind(session_id, Some(request), None);
                Ok(provisional)
            }
            CommitClass::Held => {
                let provisional = ephemeral_event(request.clone());
                self.held_map().entry(session_id).or_default().push(request);
                Ok(provisional)
            }
            CommitClass::Barrier | CommitClass::Live => self
                .commit(session_id, Some(request))
                .await?
                .pop()
                .ok_or_else(|| AgentLoopError::store("event log returned no committed event")),
        }
    }
    async fn wait_stored(&self, session_id: SessionId) -> CoreResult<()> {
        let lock = self.session_lock(session_id).await;
        let _guard = lock.lock().await;
        self.settle(session_id).await.map(|_| ())
    }
}

fn ephemeral_event(request: EventRequest) -> Event {
    Event {
        id: EventId::new(),
        event_type: request.event_type,
        ts: request.ts,
        session_id: request.session_id,
        context: request.context,
        data: request.data,
        metadata: request.metadata,
        tags: request.tags,
        sequence: None,
    }
}

#[cfg(test)]
mod commit_class_tests {
    use super::*;
    use crate::events::{EventContext, LlmGenerationData, VALID_EVENT_TYPES};
    use everruns_contracts::typed_id::{MessageId, TurnId};

    /// The whole table. Every other event type of the protocol, and any
    /// type added later, is a barrier.
    #[test]
    fn only_the_listed_event_types_are_deferred() {
        let deferred = [
            ("reason.started", CommitClass::Behind),
            ("output.message.started", CommitClass::Behind),
            ("context.compacted", CommitClass::Behind),
            ("session.idled", CommitClass::Behind),
            ("session.activated", CommitClass::Held),
            ("reason.completed", CommitClass::Held),
            ("capability.usage", CommitClass::Held),
            ("llm.generation", CommitClass::Held),
            ("output.message.delta", CommitClass::Live),
            ("reason.thinking.delta", CommitClass::Live),
            ("tool.output.delta", CommitClass::Live),
            ("voice.input_transcript.delta", CommitClass::Live),
            ("voice.output_transcript.delta", CommitClass::Live),
        ];
        for (event_type, class) in deferred {
            assert!(
                class == CommitClass::Live || VALID_EVENT_TYPES.contains(&event_type),
                "{event_type}"
            );
        }
        let named = deferred.iter().map(|(event_type, _)| event_type);
        for event_type in VALID_EVENT_TYPES
            .iter()
            .chain(named)
            .chain(&["a.new.event"])
        {
            let request = EventRequest {
                event_type: (*event_type).to_owned(),
                ts: chrono::Utc::now(),
                session_id: SessionId::new(),
                context: EventContext::empty(),
                data: EventData::unsupported((*event_type).to_owned(), serde_json::Value::Null),
                metadata: None,
                tags: None,
            };
            let expected = deferred
                .iter()
                .find(|(deferred, _)| deferred == event_type)
                .map_or(CommitClass::Barrier, |(_, class)| *class);
            assert_eq!(CommitClass::of(&request), expected, "{event_type}");
        }
    }

    #[test]
    fn completion_usage_is_a_barrier_with_and_without_turn_ownership() {
        for context in [
            EventContext::empty(),
            EventContext::turn(TurnId::new(), MessageId::new()),
        ] {
            let request = EventRequest::new(
                SessionId::new(),
                context,
                LlmGenerationData::success(
                    vec![],
                    vec![],
                    None,
                    vec![],
                    "model".into(),
                    None,
                    None,
                    None,
                    None,
                ),
            )
            .with_metadata(
                serde_json::json!({"completion_operation_id":uuid::Uuid::now_v7().to_string()}),
            );
            assert_eq!(CommitClass::of(&request), CommitClass::Barrier);
        }
    }
}
