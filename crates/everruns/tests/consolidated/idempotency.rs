//! Opaque submission keys reuse the authority's atomic admission receipts.
use everruns::hosting::{AgentBuild, MemoryHosting, SessionHosting};
use everruns::{Agent, Engine, IdempotencyKey, Model, SessionId};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

#[derive(Default)]
struct AdmissionGate {
    arrivals: Mutex<usize>,
    ready: Condvar,
}

impl AdmissionGate {
    fn arrive(&self) {
        let mut arrivals = self.arrivals.lock().unwrap();
        *arrivals += 1;
        self.ready.notify_all();
        let (arrivals, _) = self
            .ready
            .wait_timeout_while(arrivals, Duration::from_secs(10), |count| *count < 2)
            .unwrap();
        assert_eq!(
            *arrivals, 2,
            "both submitters must reach the admission gate"
        );
    }
}

struct RacingInput {
    text: &'static str,
    ready: Arc<AdmissionGate>,
}

impl From<RacingInput> for everruns::InputMessage {
    fn from(input: RacingInput) -> Self {
        // Conversion happens after the initial receipt lookup. Force both
        // submitters past that lookup before either can insert its input.
        input.ready.arrive();
        Self::user(input.text)
    }
}

fn engine(profile: impl SessionHosting) -> Engine {
    Engine::builder()
        .hosting(profile)
        .register(
            AgentBuild::new("keyed", "v1"),
            Agent::builder()
                .instructions("Answer briefly.")
                .model(Model::simulated("done"))
                .build()
                .unwrap(),
        )
        .build()
}

#[tokio::test]
async fn default_engine_supports_keyed_submission_without_registration() {
    let session = Engine::new().create(
        Agent::builder()
            .instructions("Answer briefly.")
            .model(Model::simulated("done"))
            .build()
            .unwrap(),
    );
    let key = IdempotencyKey::new("first").unwrap();
    let first = session.send_idempotent(&key, "hello").await.unwrap();
    assert!(first.wait().await.unwrap().success);
    assert_eq!(
        session
            .send_idempotent(&key, "hello")
            .await
            .unwrap()
            .message_id,
        first.message_id
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn concurrent_retries_admit_and_execute_once_per_session() {
    let engine = engine(MemoryHosting::default());
    let session = engine
        .create_registered(SessionId::new(), &AgentBuild::new("keyed", "v1"))
        .await
        .unwrap();
    let key = IdempotencyKey::new("opaque / case-sensitive 🔑").unwrap();
    let ready = Arc::new(AdmissionGate::default());
    let runtime = tokio::runtime::Handle::current();
    let submit = |text| {
        let session = session.clone();
        let key = key.clone();
        let ready = ready.clone();
        let runtime = runtime.clone();
        // Synchronous input conversion must not block an async worker: a
        // second submitter can be parked in that worker's non-stealable slot.
        tokio::task::spawn_blocking(move || {
            runtime.block_on(session.send_idempotent(&key, RacingInput { text, ready }))
        })
    };
    let (first, retry) = tokio::join!(submit("hello"), submit("competing content"));
    let first = first.unwrap().unwrap();
    let retry = retry.unwrap().unwrap();
    assert_eq!(first.message_id, retry.message_id);
    let first_turn = first.wait().await.unwrap();
    assert_eq!(first_turn.turn_id, retry.wait().await.unwrap().turn_id);
    // First insertion wins even if a client resends changed content.
    assert_eq!(
        session
            .send_idempotent(&key, "changed")
            .await
            .unwrap()
            .message_id,
        first.message_id
    );
    let events = session.events_after(0).await.unwrap();
    assert_eq!(
        events
            .iter()
            .filter(|e| e.event_type() == "input.message")
            .count(),
        1
    );
    assert_eq!(
        events
            .iter()
            .filter(|e| e.event_type() == "turn.started")
            .count(),
        1
    );
    assert!(
        events
            .iter()
            .all(|event| !event.canonical_json().to_string().contains(key.as_str()))
    );
    let other = engine
        .create_registered(SessionId::new(), &AgentBuild::new("keyed", "v1"))
        .await
        .unwrap();
    assert_ne!(
        other
            .send_idempotent(&key, "hello")
            .await
            .unwrap()
            .message_id,
        first.message_id
    );
}

#[cfg(feature = "local")]
#[tokio::test]
async fn sqlite_reopen_retains_submission_identity_and_outcome() {
    use everruns::hosting::SqliteHosting;
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("authority.sqlite");
    let id = SessionId::new();
    let key = IdempotencyKey::new("retry-after-restart").unwrap();
    let (message, turn) = {
        let engine = engine(SqliteHosting::open(&path).unwrap());
        let session = engine
            .create_registered(id, &AgentBuild::new("keyed", "v1"))
            .await
            .unwrap();
        let sent = session.send_idempotent(&key, "hello").await.unwrap();
        let turn = sent.wait().await.unwrap().turn_id;
        (sent.message_id, turn)
    };
    let engine = engine(SqliteHosting::open(&path).unwrap());
    let session = engine.resume(id).await.unwrap();
    let retry = session.send_idempotent(&key, "hello").await.unwrap();
    assert_eq!(retry.message_id, message);
    assert_eq!(retry.wait().await.unwrap().turn_id, turn);
    assert_eq!(
        session
            .events_after(0)
            .await
            .unwrap()
            .iter()
            .filter(|e| e.event_type() == "input.message")
            .count(),
        1
    );
}
