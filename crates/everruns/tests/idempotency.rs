//! Opaque submission keys reuse the authority's atomic admission receipts.
use everruns::hosting::{AgentBuild, MemoryHosting, SessionHosting};
use everruns::{Agent, Engine, IdempotencyKey, Model, SessionId};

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

#[tokio::test]
async fn concurrent_retries_admit_and_execute_once_per_session() {
    let engine = engine(MemoryHosting::default());
    let session = engine
        .create_registered(SessionId::new(), &AgentBuild::new("keyed", "v1"))
        .await
        .unwrap();
    let key = IdempotencyKey::new("opaque / case-sensitive 🔑").unwrap();
    let (first, retry) = tokio::join!(
        session.send_idempotent(&key, "hello"),
        session.send_idempotent(&key, "competing content"),
    );
    let first = first.unwrap();
    let retry = retry.unwrap();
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
