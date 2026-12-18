//! Namespaces across a gateway restart.

use super::*;

#[tokio::test(flavor = "multi_thread")]
async fn a_new_gateway_keeps_namespace_secrets_after_admin_history_eviction() {
    use reqwest::Method;

    let (model_url, seen) = model_api().await;
    let data = tempfile::tempdir().unwrap();
    let host = Arc::new(everruns_agentd::StandardHost::new());
    let mut served = start(config(data.path(), true, Auth::open()), host.clone())
        .await
        .unwrap();
    let client = Client::new(&served, None);
    client
        .ready(Method::PUT, "/v1/namespaces/o1", json!({}))
        .await;
    client
        .ready(
            Method::PUT,
            "/v1/namespaces/o1/agents/helper",
            json!({
                "name": "helper",
                "instructions": "Answer.",
                "model": { "provider": "Acme", "model": "acme-large" }
            }),
        )
        .await;
    client
        .ready(
            Method::PUT,
            "/v1/namespaces/o1/secrets/acme-key",
            json!({
                "value": "key-of-the-namespace",
                "bind": { "model": "Acme", "provider_type": "openai", "base_url": model_url, "api": "chat_completions" }
            }),
        )
        .await;
    for _ in 0..=everruns_agentd::control::COMMANDS_KEPT {
        let (status, reply) = client
            .call(
                Method::PUT,
                "/v1/namespaces/o1",
                Some(json!({ "max_running_turns": 8 })),
            )
            .await;
        assert_eq!(status, 200, "{reply}");
    }
    // Restart the whole install: its new gateway has an empty enabled cache,
    // and its new internal fleet token must reach the recovered shard.
    served.shutdown().await;
    drop(served);
    let served = start(config(data.path(), true, Auth::open()), host)
        .await
        .unwrap();
    let client = Client::new(&served, None);
    let created = client
        .ready(
            Method::POST,
            "/v1/namespaces/o1/sessions",
            json!({ "agent_id": "helper" }),
        )
        .await;
    let session = created["id"].as_str().unwrap();
    let (status, waited) = client
        .call(
            Method::POST,
            &format!("/v1/sessions/{session}/messages?wait=true"),
            Some(json!({ "text": "ping" })),
        )
        .await;
    assert_eq!(status, 200, "{waited}");
    assert_eq!(waited["status"], "completed", "{waited}");
    assert_eq!(
        seen.lock().last().map(String::as_str),
        Some("Bearer key-of-the-namespace")
    );
}
