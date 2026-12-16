//! Framework consumers export their durable event history through facade values.
use everruns::atif::{AtifOptions, build_trajectory};
use everruns::{Agent, Engine, Model};

#[tokio::test]
async fn framework_exports_real_session_history_without_runtime_types() {
    let agent = Agent::builder()
        .instructions("Reply briefly.")
        .model(Model::simulated("Synthetic ATIF answer."))
        .build()
        .unwrap();
    let session = Engine::new().create(agent);
    session
        .run("Synthetic prompt sk-abcdef0123456789ABCDEF")
        .await
        .unwrap();
    let events = session.events_after(0).await.unwrap();
    assert!(!events.is_empty());
    let id = session.id();
    let exported = build_trajectory(
        Some(&id),
        &events,
        Default::default(),
        AtifOptions::default(),
    )
    .unwrap();
    assert_eq!(exported.document["schema_version"], "ATIF-v1.7");
    assert_eq!(exported.document["session_id"], id);
    let steps = exported.document["steps"].as_array().unwrap();
    assert_eq!(steps[0]["source"], "user");
    assert_eq!(steps.last().unwrap()["message"], "Synthetic ATIF answer.");
    assert!(
        !exported.document["extra"]["turns"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert!(
        !exported
            .document
            .to_string()
            .contains("sk-abcdef0123456789ABCDEF")
    );
    let redacted = build_trajectory(
        Some(&id),
        &events,
        Default::default(),
        AtifOptions {
            redact_content: true,
        },
    )
    .unwrap();
    assert_eq!(redacted.document["steps"][0]["message"], "[REDACTED]");
    assert_eq!(
        redacted.document["steps"]
            .as_array()
            .unwrap()
            .last()
            .unwrap()["message"],
        "[REDACTED]"
    );
}
