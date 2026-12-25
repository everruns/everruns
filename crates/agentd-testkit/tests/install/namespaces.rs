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

/// What a controller that keeps its own keys and copies needs: a namespace
/// created with its key (and refused another), properties changed one at a
/// time, a connection's token as a secret, and the stream read per shard
/// with events left as pointers.
#[tokio::test(flavor = "multi_thread")]
async fn a_controller_brings_its_key_and_reads_the_stream_per_shard() {
    use base64::Engine as _;
    use reqwest::Method;

    let data = tempfile::tempdir().unwrap();
    let host = Arc::new(everruns_agentd::StandardHost::new());
    let mut served = start(config(data.path(), true, Auth::open()), host)
        .await
        .unwrap();
    let client = Client::new(&served, None);
    let b64 = |bytes: [u8; 32]| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes);

    let created = client
        .ready(
            Method::PUT,
            "/v1/namespaces/org_1",
            json!({ "key": b64([7; 32]), "max_running_turns": 4 }),
        )
        .await;
    assert_eq!(created["max_running_turns"], 4, "{created}");
    // The same key again is fine; another key for it is refused.
    let (status, reply) = client
        .call(
            Method::PUT,
            "/v1/namespaces/org_1",
            Some(json!({ "key": b64([7; 32]) })),
        )
        .await;
    assert_eq!(status, 200, "{reply}");
    let (status, reply) = client
        .call(
            Method::PUT,
            "/v1/namespaces/org_1",
            Some(json!({ "key": b64([8; 32]) })),
        )
        .await;
    assert_eq!(status, 409, "{reply}");
    let (status, reply) = client
        .call(
            Method::PUT,
            "/v1/namespaces/org_1",
            Some(json!({ "key": "not-a-key" })),
        )
        .await;
    assert_eq!(status, 400, "{reply}");

    // A property left out keeps its value.
    let (status, closed) = client
        .call(
            Method::PUT,
            "/v1/namespaces/org_1",
            Some(json!({ "open": false })),
        )
        .await;
    assert_eq!(status, 200, "{closed}");
    assert_eq!(closed["open"], false, "{closed}");
    assert_eq!(closed["max_running_turns"], 4, "{closed}");
    let (status, taps) = client
        .call(
            Method::PUT,
            "/v1/namespaces/org_1",
            Some(json!({ "stream_events": ["turn.completed"] })),
        )
        .await;
    assert_eq!(status, 200, "{taps}");
    assert_eq!(taps["open"], false, "{taps}");

    // A connection rides on its token secret; a secret is a model key or a
    // connection's token, not both.
    let (status, reply) = client
        .call(
            Method::PUT,
            "/v1/namespaces/org_1/secrets/mcp:github",
            Some(json!({
                "value": "gho_token",
                "connection": {
                    "id": "mcp:github", "kind": "mcp_oauth",
                    "settings": {}, "refresh": "controller",
                },
            })),
        )
        .await;
    assert!((200..300).contains(&status), "{status} {reply}");
    let (status, reply) = client
        .call(
            Method::PUT,
            "/v1/namespaces/org_1/secrets/both",
            Some(json!({
                "value": "x",
                "bind": { "model": "Acme" },
                "connection": { "id": "c", "kind": "k", "settings": {}, "refresh": "agentd" },
            })),
        )
        .await;
    assert_eq!(status, 400, "{reply}");

    // The shards to lease, and one shard's stream with event pointers.
    let (status, shards) = client.call(Method::GET, "/v1/stream/shards", None).await;
    assert_eq!(status, 200, "{shards}");
    let shard = shards["shards"][0].as_u64().expect("a shard");
    let (status, page) = client
        .call(
            Method::GET,
            &format!("/v1/stream?shard={shard}&events=pointers&limit=10"),
            None,
        )
        .await;
    assert_eq!(status, 200, "{page}");
    assert!(page["cursor"].is_string(), "{page}");
    let (status, refused) = client
        .call(Method::GET, "/v1/stream?events=sometimes", None)
        .await;
    assert_eq!(status, 400, "{refused}");
    served.shutdown().await;
}

/// A controller restored from a backup asks what the namespace holds beyond
/// what it knows: the agent and secret it lost come back, what it knows does
/// not.
#[tokio::test(flavor = "multi_thread")]
async fn a_restored_controller_lists_what_the_namespace_holds_beyond_it() {
    use reqwest::Method;

    let data = tempfile::tempdir().unwrap();
    let host = Arc::new(everruns_agentd::StandardHost::new());
    let served = start(config(data.path(), true, Auth::open()), host)
        .await
        .unwrap();
    let client = Client::new(&served, None);
    client
        .ready(Method::PUT, "/v1/namespaces/o2", json!({}))
        .await;
    for agent in ["kept", "lost"] {
        client
            .ready(
                Method::PUT,
                &format!("/v1/namespaces/o2/agents/{agent}"),
                json!({
                    "name": agent,
                    "instructions": "Answer.",
                    "model": { "provider": "Acme", "model": "acme-large" }
                }),
            )
            .await;
    }
    client
        .ready(
            Method::PUT,
            "/v1/namespaces/o2/secrets/lost-key",
            json!({ "value": "v" }),
        )
        .await;
    let (status, nothing_known) = client
        .call(
            Method::POST,
            "/v1/namespaces/o2/config/unknown",
            Some(json!({ "agents": [], "secrets": [], "connections": [] })),
        )
        .await;
    assert_eq!(status, 200, "{nothing_known}");
    let revision = nothing_known["agents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry[0] == "kept")
        .map(|entry| entry[1].as_u64().unwrap())
        .expect("kept agent listed");
    let (status, diff) = client
        .call(
            Method::POST,
            "/v1/namespaces/o2/config/unknown",
            Some(json!({ "agents": [["kept", revision]], "secrets": [], "connections": [] })),
        )
        .await;
    assert_eq!(status, 200, "{diff}");
    let agents: Vec<&str> = diff["agents"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry[0].as_str().unwrap())
        .collect();
    assert_eq!(agents, ["lost"], "{diff}");
    assert!(
        diff["secrets"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry[0] == "lost-key"),
        "{diff}"
    );
}
