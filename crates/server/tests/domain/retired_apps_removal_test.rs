//! Verify retired app routes stay 404 while canonical channel routes still serve.
use axum::http::StatusCode;
use serde_json::json;

#[tokio::test]
async fn old_routes_are_absent_and_canonical_channel_still_serves() {
    let server = crate::test_harness::TestServer::in_memory().await;
    for path in [
        "/v1/platform/apps",
        "/v1/platform/apps/app_removed",
        "/v1/apps/app_removed/fcp",
        "/v1/apps/app_removed/ag-ui",
        "/v1/apps/app_removed/slack/events",
        "/v1/apps/app_removed/slack/interactivity",
        "/v1/apps/app_removed/public-chat/config",
        "/v1/apps/app_removed/a2a/appchan_removed",
        "/v1/apps/app_removed/webhooks/appchan_removed",
    ] {
        server.get(path).await.assert_status(StatusCode::NOT_FOUND);
        server
            .post(path, json!({}))
            .await
            .assert_status(StatusCode::NOT_FOUND);
    }
    let agent: serde_json::Value = server.post("/v1/platform/agents", json!({"name":"removal-channel", "system_prompt":"test", "harness_id":server.seed_worker_harness_id})).await.assert_status(StatusCode::CREATED).json();
    let fixture = server
        .seed_channel_bundle("channel", agent["id"].as_str().unwrap(), "fcp", json!({}))
        .await;
    let id = fixture["id"].as_str().unwrap();
    server.set_bundle_live(id, true).await;
    server
        .get(&format!("/v1/channels/{id}/fcp"))
        .await
        .assert_status(StatusCode::OK);
    server
        .get(&format!("/v1/channels/{id}/public-chat/config"))
        .await
        .assert_status(StatusCode::NOT_FOUND);
}
