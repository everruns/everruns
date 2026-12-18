//! API integration tests: harnesses are read-only presets addressed by name.

use crate::test_harness;
use axum::http::StatusCode;
use everruns_server::domains::agents::record::Agent;
use everruns_server::domains::harnesses::record::Harness;
use everruns_server::domains::sessions::record::Session;
use serde_json::{Value, json};
use test_harness::TestServer;

#[tokio::test]
async fn test_create_session_unknown_harness_name_is_rejected() {
    let server = TestServer::new().await;

    let body: Value = server
        .post(
            "/v1/platform/sessions",
            json!({ "harness": "research", "title": "Should fail" }),
        )
        .await
        .assert_status(StatusCode::BAD_REQUEST)
        .json();
    assert!(
        body.to_string()
            .contains("base, conversation, worker, coding"),
        "{body}"
    );
}

#[tokio::test]
async fn test_list_and_get_harness_presets_by_name() {
    let server = TestServer::new().await;

    let list: Value = server
        .get("/v1/platform/harnesses")
        .await
        .assert_status(StatusCode::OK)
        .json();
    let names: Vec<&str> = list["data"]
        .as_array()
        .expect("list envelope")
        .iter()
        .filter_map(|h| h["name"].as_str())
        .collect();
    assert_eq!(names, ["base", "conversation", "worker", "coding"]);

    let worker: Harness = server
        .get("/v1/platform/harnesses/worker")
        .await
        .assert_status(StatusCode::OK)
        .json();
    assert_eq!(worker.name, "worker");
    assert!(worker.is_built_in);
}

#[tokio::test]
async fn test_harness_crud_routes_are_gone() {
    let server = TestServer::new().await;

    let create = server
        .post(
            "/v1/platform/harnesses",
            json!({ "name": "custom", "system_prompt": "x" }),
        )
        .await;
    assert!(
        matches!(
            create.status(),
            StatusCode::METHOD_NOT_ALLOWED | StatusCode::NOT_FOUND
        ),
        "{}",
        create.status()
    );
}

#[tokio::test]
async fn test_agent_and_session_take_a_harness_name() {
    let server = TestServer::new().await;

    let agent: Value = server
        .post(
            "/v1/platform/agents",
            json!({"name": "named-harness-agent", "system_prompt": "Test", "harness": "conversation"}),
        )
        .await
        .assert_status(StatusCode::CREATED)
        .json();
    // Create answers with the agent record; reads carry the resolved harness.
    let read: Value = server
        .get(&format!(
            "/v1/platform/agents/{}",
            agent["id"].as_str().unwrap()
        ))
        .await
        .assert_status(StatusCode::OK)
        .json();
    assert_eq!(read["effective_harness"]["name"], "conversation");

    let session: Value = server
        .post(
            "/v1/platform/sessions",
            json!({ "agent_id": agent["id"], "harness": "worker" }),
        )
        .await
        .assert_status(StatusCode::CREATED)
        .json();
    assert_eq!(session["harness_id"], server.seed_worker_harness_id);
}

#[tokio::test]
async fn test_agent_without_a_harness_runs_on_base() {
    let server = TestServer::new().await;

    let agent: Agent = server
        .post(
            "/v1/platform/agents",
            json!({"name": "plain-agent", "system_prompt": "Test"}),
        )
        .await
        .assert_status(StatusCode::CREATED)
        .json();
    assert_eq!(agent.harness_id.to_string(), server.seed_base_harness_id);
}

// ============================================
// Capabilities Tests
// ============================================

#[tokio::test]
async fn test_session_features_worker_harness() {
    let server = TestServer::new().await;

    let agent: Agent = server
        .post(
            "/v1/platform/agents",
            json!({"name": "generic-features-agent", "display_name": "Generic Features Agent", "system_prompt": "Test"}),
        )
        .await
        .assert_status(StatusCode::CREATED)
        .json();

    // Worker has session_file_system and bashkit_shell, both a file system.
    let session: Session = server
        .post(
            "/v1/platform/sessions",
            json!({
                "harness": "worker",
                "agent_id": agent.public_id,
            }),
        )
        .await
        .assert_status(StatusCode::CREATED)
        .json();

    assert!(
        session.features.contains(&"file_system".to_string()),
        "Worker should include file_system feature, got: {:?}",
        session.features,
    );
    // file_system should only appear once despite session_file_system + bashkit_shell
    let fs_count = session
        .features
        .iter()
        .filter(|f| *f == "file_system")
        .count();
    assert_eq!(fs_count, 1, "file_system should appear exactly once");
}
