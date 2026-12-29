//! A turn survives losing its executor at every point of its log.
//!
//! The executor dies around one stored write, a replacement resumes the turn
//! from the log, and the outcome must be the one an undisturbed turn has.
//! The test tries every write rather than a chosen few: the individual crash
//! tests next to this one each came from a bug someone had already met.
//!
//! Decisions:
//! - A write is an event append or a receipt commit. The log here appends a
//!   batch one event at a time, which `EventLog::append_batch` allows, so a
//!   batch can also be cut in the middle.
//! - Each write is tried twice. `Lost`: the work before it happened and the
//!   write did not. `Unacknowledged`: it is stored and nothing after it
//!   happened.
//! - A second message arrives after every write too, so it lands both inside
//!   the turn (steering) and behind it (the next turn).
use super::*;
use everruns::hosting::spi::error::Result;
use everruns::hosting::{SessionActivation, SessionEpoch};
use everruns::{ChatDriver, LlmCallConfig, LlmResponseStream, LlmStreamEvent, ProviderEndpoint};
use everruns_contracts::driver_registry::{Message, MessageRole};
use everruns_contracts::runtime::message::RuntimeMessage;
use everruns_core::events::{Event, EventRequest};
use everruns_core::host::session_actor::store::{ActorFence, SessionActorStore};
use everruns_core::host::{
    EventDurability, EventLog, EventLogError, EventPage, EventReadRequest, EventReader,
    HostBackends,
};
use serde_json::{Value, json};
use std::sync::Mutex;
use std::time::Duration;
use tokio::sync::Notify;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Reply {
    /// The executor died before the write was stored.
    Lost,
    /// The write was stored and the executor died before it learned so.
    Unacknowledged,
}

/// One schedule: where the executor dies and where the second message arrives,
/// both as positions in the sequence of stored writes.
#[derive(Clone, Copy, Debug)]
struct Schedule {
    stop: Option<(usize, Reply)>,
    second_message_after: Option<usize>,
}

/// The process under test: it counts writes and dies at the scheduled one.
struct Process {
    schedule: Schedule,
    profile: MemoryHosting,
    session: SessionId,
    writes: AtomicUsize,
    dead: Notify,
    /// The epoch whose executor died; none of its later writes may land.
    dead_fence: Mutex<Option<u64>>,
    second_message: Mutex<Option<MessageId>>,
}

impl Process {
    async fn die(&self, fence: u64) -> ! {
        *self.dead_fence.lock().unwrap() = Some(fence);
        self.dead.notify_one();
        std::future::pending().await
    }

    async fn write<T>(&self, fence: u64, store: impl Future<Output = T>) -> T {
        if *self.dead_fence.lock().unwrap() == Some(fence) {
            std::future::pending::<()>().await;
        }
        let write = self.writes.fetch_add(1, Ordering::SeqCst) + 1;
        let reply = self
            .schedule
            .stop
            .filter(|(stop, _)| *stop == write)
            .map(|(_, reply)| reply);
        if reply == Some(Reply::Lost) {
            self.die(fence).await;
        }
        let stored = store.await;
        if self.schedule.second_message_after == Some(write) {
            let input = RuntimeMessage::user("and the second");
            *self.second_message.lock().unwrap() = Some(input.id);
            self.profile
                .admit(self.session, input, false)
                .await
                .unwrap();
        }
        if reply == Some(Reply::Unacknowledged) {
            self.die(fence).await;
        }
        stored
    }
}

/// The epoch's log and receipts, written through the process under test.
struct Watched {
    process: Arc<Process>,
    epoch: Arc<dyn SessionEpoch>,
    log: Arc<dyn EventLog>,
    fence: u64,
}

struct WatchedLog(Arc<Watched>);

#[async_trait::async_trait]
impl EventReader for WatchedLog {
    async fn read_page(
        &self,
        request: EventReadRequest,
    ) -> std::result::Result<EventPage, EventLogError> {
        self.0.log.read_page(request).await
    }
    async fn last_sequence(
        &self,
        session: SessionId,
    ) -> std::result::Result<Option<i32>, EventLogError> {
        self.0.log.last_sequence(session).await
    }
}

#[async_trait::async_trait]
impl EventLog for WatchedLog {
    async fn append(&self, request: EventRequest) -> std::result::Result<Event, EventLogError> {
        let Watched {
            process,
            log,
            fence,
            ..
        } = &*self.0;
        process.write(*fence, log.append(request)).await
    }
    async fn append_conditional(
        &self,
        request: EventRequest,
        expected: Option<i32>,
    ) -> std::result::Result<Event, EventLogError> {
        let Watched {
            process,
            log,
            fence,
            ..
        } = &*self.0;
        process
            .write(*fence, log.append_conditional(request, expected))
            .await
    }
    fn durability(&self) -> EventDurability {
        self.0.log.durability()
    }
}

struct WatchedEpoch(Arc<Watched>);

#[async_trait::async_trait]
impl SessionEpoch for WatchedEpoch {
    fn renew_poke(&self) -> Option<Arc<Notify>> {
        self.0.epoch.renew_poke()
    }
    fn pushes_admissions(&self) -> bool {
        self.0.epoch.pushes_admissions()
    }
    fn claimed_wake_at(&self) -> Option<Option<i64>> {
        self.0.epoch.claimed_wake_at()
    }
    async fn schedule(&self, wake_at: Option<i64>) -> Result<()> {
        self.0.epoch.schedule(wake_at).await
    }
    fn backends(&self) -> HostBackends {
        let mut backends = self.0.epoch.backends();
        backends.event_log = Arc::new(WatchedLog(self.0.clone()));
        backends
    }
    fn actor_store(&self) -> Arc<dyn SessionActorStore> {
        self.0.epoch.actor_store()
    }
    fn observe_fence(&self, fence: &ActorFence) {
        self.0.epoch.observe_fence(fence);
    }
    async fn record(&self, key: &str) -> Result<Option<Value>> {
        self.0.epoch.record(key).await
    }
    async fn records(&self, prefix: &str) -> Result<Vec<(String, Value)>> {
        self.0.epoch.records(prefix).await
    }
    async fn commit(&self, key: &str, value: Value, absent: bool) -> Result<bool> {
        self.0
            .process
            .write(self.0.fence, self.0.epoch.commit(key, value, absent))
            .await
    }
    async fn commit_with_lease(&self, key: &str, value: Value) -> Result<()> {
        self.0.epoch.commit_with_lease(key, value).await
    }
    async fn suspend(&self, reason: &str) -> Result<()> {
        self.0.epoch.suspend(reason).await
    }
}

/// `External`, with every claimed epoch writing through the process.
struct Host(External<MemoryHosting>, Arc<Process>);

#[async_trait::async_trait]
impl SessionHosting for Host {
    fn definitions(&self) -> Option<&dyn everruns::hosting::AgentDefinitions> {
        self.0.definitions()
    }
    async fn command(
        &self,
        session: SessionId,
        command: everruns::hosting::spi::session_commands::SessionCommand,
    ) -> Result<Value> {
        self.0.command(session, command).await
    }
    async fn query_snapshot(
        &self,
        id: SessionId,
    ) -> Result<everruns::hosting::SessionQuerySnapshot> {
        self.0.query_snapshot(id).await
    }
    async fn status(&self, id: SessionId) -> Result<everruns::hosting::HostingStatus> {
        self.0.status(id).await
    }
    async fn receipt(
        &self,
        id: SessionId,
        message: MessageId,
    ) -> Result<Option<everruns::hosting::AdmissionReceipt>> {
        self.0.receipt(id, message).await
    }
    fn reader(&self, id: SessionId) -> HostBackends {
        self.0.reader(id)
    }
    async fn record(&self, id: SessionId, key: &str) -> Result<Option<Value>> {
        self.0.record(id, key).await
    }
    async fn claim(
        &self,
        id: SessionId,
        holder: &str,
        ttl: Duration,
    ) -> Result<Option<SessionActivation>> {
        Ok(self.0.claim(id, holder, ttl).await?.map(|mut activation| {
            activation.epoch = Arc::new(WatchedEpoch(Arc::new(Watched {
                process: self.1.clone(),
                log: activation.epoch.backends().event_log,
                fence: activation.actor.fence,
                epoch: activation.epoch,
            })));
            activation
        }))
    }
}

/// Calls both tools until the context holds a result, then answers. Its reply
/// depends only on the context, so a repeated call decides the same.
struct ToolsThenAnswer;

#[async_trait::async_trait]
impl ChatDriver for ToolsThenAnswer {
    async fn chat_completion_stream(
        &self,
        _: &ProviderEndpoint,
        messages: Vec<Message>,
        _: &LlmCallConfig,
    ) -> Result<LlmResponseStream> {
        let reply = if messages.iter().any(|m| m.role == MessageRole::Tool) {
            LlmStreamEvent::TextDelta("Done.".into())
        } else {
            LlmStreamEvent::ToolCalls(
                ["charge", "look_up"]
                    .map(|name| everruns::ToolCall {
                        id: name.into(),
                        name: name.into(),
                        arguments: json!({}),
                    })
                    .into(),
            )
        };
        Ok(Box::pin(futures::stream::iter([
            Ok(reply),
            Ok(LlmStreamEvent::Done(Box::default())),
        ])))
    }
}

fn counted_tool(name: &str, runs: &Arc<AtomicUsize>) -> everruns::FunctionTool {
    let runs = runs.clone();
    everruns::FunctionTool::new(
        name,
        "Count one run.",
        json!({"type": "object"}),
        move |_: Value| {
            runs.fetch_add(1, Ordering::SeqCst);
            async { Ok::<_, String>(json!({"ok": true})) }
        },
    )
}

/// One session on one authority, driven by executors that die on schedule.
struct Case {
    process: Arc<Process>,
    agent: Agent,
    message: MessageId,
    charges: Arc<AtomicUsize>,
    lookups: Arc<AtomicUsize>,
}

impl Case {
    /// Admit the first message; nothing runs yet.
    async fn new(schedule: Schedule) -> Self {
        let (charges, lookups) = (Arc::default(), Arc::default());
        let agent = Agent::builder()
            .instructions("Use the tools.")
            .provider(everruns::Provider::new("scripted", ToolsThenAnswer))
            .model("scripted")
            // Neither read-only nor idempotent: it may run at most once.
            .tool(counted_tool("charge", &charges))
            .tool(counted_tool("look_up", &lookups).idempotent())
            .build()
            .unwrap();
        let case = Self {
            process: Arc::new(Process {
                schedule,
                profile: MemoryHosting::default(),
                session: SessionId::new(),
                writes: AtomicUsize::new(0),
                dead: Notify::new(),
                dead_fence: Mutex::default(),
                second_message: Mutex::default(),
            }),
            agent,
            message: MessageId::new(),
            charges,
            lookups,
        };
        let session = case
            .engine()
            .create_registered(case.process.session, &build())
            .await
            .unwrap();
        session
            .send_with_id(case.message, "charge once")
            .await
            .unwrap();
        case
    }

    /// A new executor process over the same authority.
    fn engine(&self) -> Engine {
        let profile = External(self.process.profile.clone());
        engine(Host(profile, self.process.clone()), self.agent.clone())
    }

    async fn status(&self) -> everruns::hosting::HostingStatus {
        self.process
            .profile
            .status(self.process.session)
            .await
            .unwrap()
    }

    /// Run one activation, which runs one turn, and return whether its
    /// executor died. Time then moves past the lease it left behind.
    async fn activate(&self) -> bool {
        let (engine, id) = (self.engine(), self.process.session);
        let mut executor = tokio::spawn(async move { engine.activate(id).await });
        tokio::select! {
            () = self.process.dead.notified() => {}
            done = &mut executor => {
                done.unwrap().unwrap();
                return false;
            }
        }
        executor.abort();
        let _ = executor.await;
        tokio::time::advance(Duration::from_secs(11)).await;
        true
    }

    /// How the turn `message` joined ended.
    async fn outcome(&self, message: MessageId) -> everruns::Turn {
        let session = self.engine().resume(self.process.session).await.unwrap();
        let admission = session.admission(message).await.unwrap().unwrap();
        tokio::time::timeout(Duration::from_secs(60), admission.wait())
            .await
            .expect("the sender of every message gets an outcome")
            .unwrap()
    }

    async fn log(&self) -> Vec<Value> {
        let session = self.engine().resume(self.process.session).await.unwrap();
        let events = session.events_after(0).await.unwrap();
        events
            .iter()
            .map(|event| event.canonical_json().clone())
            .collect()
    }
}

/// Run one schedule to the end, check the outcome and return the number of
/// writes it took.
async fn run(schedule: Schedule) -> usize {
    let case = Case::new(schedule).await;
    let mut died = false;
    let mut charge_started_at_death = false;
    // At most two turns and one takeover, so the last round finds nothing.
    for _ in 0..4 {
        if !case.status().await.runnable {
            break;
        }
        if case.activate().await {
            died = true;
            charge_started_at_death = case
                .log()
                .await
                .iter()
                .any(|event| kind(event) == "tool.started" && tool(event) == "charge");
        }
    }
    assert_eq!(died, schedule.stop.is_some(), "{schedule:?}");
    let status = case.status().await;
    let log = case.log().await;
    let shown: Vec<_> = log.iter().map(kind).collect();
    let context = format!("{schedule:?}: {shown:#?}");
    assert!(!status.runnable && !status.suspended, "settled: {context}");
    assert_eq!(status.open_turn, None, "no turn left open: {context}");

    let messages: Vec<_> = [
        Some(case.message),
        *case.process.second_message.lock().unwrap(),
    ]
    .into_iter()
    .flatten()
    .collect();
    for message in &messages {
        let turn = case.outcome(*message).await;
        assert!(turn.success, "{turn:?}: {context}");
        assert_eq!(turn.response, "Done.", "{context}");
        // The answer came from a model call that could see the message.
        let sent = position(&log, |event| {
            kind(event) == "input.message"
                && event["data"]["message"]["id"] == json!(message.to_string())
        });
        let asked = log[sent..]
            .iter()
            .position(|event| {
                kind(event) == "reason.started"
                    // The replacement repeats a cut-off call on the log as it is.
                    || kind(event) == "reason.recovered" && event["data"]["mode"] == "restart"
            })
            .unwrap_or_else(|| panic!("no model call after {message}: {context}"));
        assert!(
            log[sent + asked..]
                .iter()
                .any(|event| kind(event) == "output.message.completed"),
            "no answer after {message}: {context}"
        );
    }

    // Each turn starts, ends and goes idle once, in that order.
    let mut turns: Vec<&Value> = Vec::new();
    for event in &log {
        let turn = &event["context"]["turn_id"];
        if !turn.is_null() && !turns.contains(&turn) {
            turns.push(turn);
        }
    }
    for turn in &turns {
        let lifecycle: Vec<_> = log
            .iter()
            .filter(|event| event["context"]["turn_id"] == **turn)
            .map(kind)
            .filter(|kind| {
                matches!(
                    *kind,
                    "turn.started"
                        | "turn.completed"
                        | "turn.failed"
                        | "turn.cancelled"
                        | "turn.sealed"
                        | "session.idled"
                )
            })
            .collect();
        assert_eq!(
            lifecycle,
            ["turn.started", "turn.completed", "session.idled"],
            "{context}"
        );
    }

    // Every call has one result, and the charge is never made twice.
    for name in ["charge", "look_up"] {
        let results = log
            .iter()
            .filter(|event| kind(event) == "tool.completed" && tool(event) == name)
            .count();
        assert_eq!(results, 1, "one result for {name}: {context}");
    }
    let charged = case.charges.load(Ordering::SeqCst);
    let reported = &log[position(&log, |event| {
        kind(event) == "tool.completed" && tool(event) == "charge"
    })]["data"];
    assert!(charged <= 1, "charged {charged} times: {context}");
    if reported["success"] == json!(true) {
        assert_eq!(charged, 1, "reported a charge it never made: {context}");
    } else {
        // Its outcome is unknown only when the executor died after it could
        // have started.
        assert!(charge_started_at_death, "{reported}: {context}");
    }
    assert!(case.lookups.load(Ordering::SeqCst) >= 1, "{context}");
    case.process.writes.load(Ordering::SeqCst)
}

fn kind(event: &Value) -> &str {
    event["type"].as_str().unwrap()
}

fn tool(event: &Value) -> &str {
    event["data"]["tool_name"]
        .as_str()
        .or_else(|| event["data"]["tool_call"]["name"].as_str())
        .unwrap()
}

fn position(log: &[Value], matches: impl Fn(&Value) -> bool) -> usize {
    log.iter().position(matches).expect("the event is stored")
}

/// Run every schedule, each on its own paused clock, spread over the cores.
fn run_all(schedules: &[Schedule]) -> Vec<usize> {
    let threads = std::thread::available_parallelism().map_or(1, usize::from);
    let share = schedules.len().div_ceil(threads);
    std::thread::scope(|scope| {
        let shares: Vec<_> = schedules
            .chunks(share)
            .map(|schedules| scope.spawn(|| schedules.iter().map(|s| run_paused(*s)).collect()))
            .collect();
        shares
            .into_iter()
            .flat_map(|share: std::thread::ScopedJoinHandle<'_, Vec<_>>| {
                share
                    .join()
                    .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
            })
            .collect()
    })
}

fn run_paused(schedule: Schedule) -> usize {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .start_paused(true)
        .build()
        .unwrap()
        .block_on(run(schedule))
}

#[test]
fn a_turn_survives_losing_its_executor_at_every_write() {
    let undisturbed = run_paused(Schedule {
        stop: None,
        second_message_after: None,
    });
    let living: Vec<_> = std::iter::once(None)
        .chain((1..=undisturbed).map(Some))
        .map(|second_message_after| Schedule {
            stop: None,
            second_message_after,
        })
        .collect();
    let writes = run_all(&living);
    let dying: Vec<_> = living
        .iter()
        .zip(writes)
        .flat_map(|(living, writes)| {
            // A message sent after the executor died reaches the replacement
            // the way any first message does, so only earlier ones are tried.
            let first = living.second_message_after.unwrap_or(1);
            (first..=writes).flat_map(|write| {
                [Reply::Lost, Reply::Unacknowledged].map(|reply| Schedule {
                    stop: Some((write, reply)),
                    ..*living
                })
            })
        })
        .collect();
    run_all(&dying);
}

/// A message behind a cancelled turn runs as the next turn (EVE-1344), also
/// when it arrived before the cancelled turn started and the executor died.
#[tokio::test(start_paused = true)]
async fn a_takeover_that_cancels_a_turn_keeps_the_message_behind_it() {
    // The executor dies once `turn.started` is stored.
    let mut stop = 0;
    let case = loop {
        stop += 1;
        let case = Case::new(Schedule {
            stop: Some((stop, Reply::Unacknowledged)),
            second_message_after: Some(1),
        })
        .await;
        assert!(case.activate().await);
        if case.log().await.iter().any(|e| kind(e) == "turn.started") {
            break case;
        }
    };
    let session = case.engine().resume(case.process.session).await.unwrap();
    let first = session.admission(case.message).await.unwrap().unwrap();
    first.cancel(uuid::Uuid::new_v4()).await.unwrap();
    while case.status().await.runnable {
        assert!(!case.activate().await);
    }
    assert_eq!(
        case.outcome(case.message).await.stop_reason,
        everruns::TurnStopReason::Cancelled
    );
    let second = case.process.second_message.lock().unwrap().unwrap();
    assert!(case.outcome(second).await.success);
}
