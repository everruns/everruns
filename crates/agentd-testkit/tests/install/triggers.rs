//! Schedule triggers in pushed agents (`triggers.rs`): agentd fires them on
//! its own, with no controller.

use super::*;

/// Sessions labelled with `trigger`, in the default namespace.
async fn fired(client: &Client, trigger: &str) -> Vec<Value> {
    let (status, listed) = client
        .call(
            reqwest::Method::GET,
            &format!("/v1/sessions?label=agentd.trigger={trigger}&limit=100"),
            None,
        )
        .await;
    assert_eq!(status, 200, "{listed}");
    listed["data"].as_array().cloned().unwrap_or_default()
}

/// The user messages of `session`.
async fn inputs(client: &Client, session: &str) -> Vec<Value> {
    let (status, page) = client
        .call(
            reqwest::Method::GET,
            &format!("/v1/sessions/{session}/messages?limit=100"),
            None,
        )
        .await;
    assert_eq!(status, 200, "{page}");
    page["data"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|m| m["role"] == "user")
        .collect()
}

async fn until<F, Fut>(what: &str, mut check: F)
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    while !check().await {
        assert!(std::time::Instant::now() < deadline, "timed out: {what}");
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

fn agent(triggers: Value) -> Value {
    json!({
        "name": "ticker",
        "instructions": "Answer.",
        "model": { "provider": "Acme", "model": "acme-large" },
        "triggers": triggers
    })
}

fn every_second(mode: &str, message: &str) -> Value {
    json!({
        "type": "schedule",
        "config": {
            "cron_expression": "* * * * * * *",
            "session_mode": mode,
            "message": message
        }
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pushed_schedule_trigger_fires_without_a_controller() {
    use reqwest::Method;
    let (model_url, _seen) = model_api().await;
    let data = tempfile::tempdir().unwrap();
    let served = start(
        config(data.path(), true, Auth::open()),
        Arc::new(everruns_agentd::StandardHost::new()),
    )
    .await
    .unwrap();
    let client = Client::new(&served, None);
    client
        .ready(
            Method::PUT,
            "/v1/secrets/acme-key",
            json!({
                "value": "k",
                "bind": { "model": "Acme", "provider_type": "openai", "base_url": model_url, "api": "chat_completions" }
            }),
        )
        .await;

    // A trigger agentd cannot run is refused at push.
    let (status, refused) = client
        .call(
            Method::PUT,
            "/v1/agents/ticker",
            Some(agent(
                json!({ "bad": { "type": "schedule", "config": { "message": "m" } } }),
            )),
        )
        .await;
    assert_eq!(status, 400, "{refused}");
    assert!(refused.to_string().contains("cron_expression"), "{refused}");

    client
        .ready(
            Method::PUT,
            "/v1/agents/ticker",
            agent(json!({
                "each": every_second("session_per_invocation", "each tick"),
                "shared": every_second("shared_session", "shared tick"),
                // Left to a controller.
                "review": { "type": "github", "config": { "events": ["pull_request"] } },
            })),
        )
        .await;
    // Nothing fires before the shard decodes trigger marks.
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(fired(&client, "each").await.is_empty());
    for version in 2..=everruns_agentd::protocol::MAX_PROTOCOL_VERSION {
        client
            .ready(
                Method::POST,
                "/v1/shards/0/protocol/finalize",
                json!({ "version": version }),
            )
            .await;
    }

    // Per invocation: a new session each second, labelled, with its message.
    until("two per-invocation fires", || async {
        fired(&client, "each").await.len() >= 2
    })
    .await;
    let sessions = fired(&client, "each").await;
    for session in &sessions {
        assert_eq!(session["labels"]["agentd.agent"], "ticker", "{session}");
        let id = session["id"].as_str().unwrap();
        // A fire creates the session, admits the message, then starts the turn,
        // and the newest session listed may be at any of those points.
        // `turn.started` names the origin; the public `input.message` does not.
        until("the fire's turn names its origin", || async {
            let (_, events) = client
                .call(
                    Method::GET,
                    &format!("/v1/sessions/{id}/events?limit=100"),
                    None,
                )
                .await;
            events["data"].as_array().is_some_and(|events| {
                events
                    .iter()
                    .any(|e| e["type"] == "turn.started" && e.to_string().contains("agent_trigger"))
            })
        })
        .await;
        let messages = inputs(&client, id).await;
        assert_eq!(messages.len(), 1, "{messages:?}");
        let text = messages[0].to_string();
        assert!(text.contains("each tick"), "{text}");
    }
    // Shared: one session, a message per fire.
    until("two shared fires", || async {
        let shared = fired(&client, "shared").await;
        shared.len() == 1
            && inputs(&client, shared[0]["id"].as_str().unwrap())
                .await
                .len()
                >= 2
    })
    .await;

    // Disabled by a new push: no more fires.
    let mut off = every_second("session_per_invocation", "each tick");
    off["enabled"] = json!(false);
    client
        .ready(
            Method::PUT,
            "/v1/agents/ticker",
            agent(json!({ "each": off })),
        )
        .await;
    // A pass already running may finish one more.
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let settled = fired(&client, "each").await.len();
    tokio::time::sleep(Duration::from_millis(2500)).await;
    assert_eq!(fired(&client, "each").await.len(), settled);
    assert_eq!(fired(&client, "shared").await.len(), 1);
}
