//! agentd as a backend you push to (`agentd serve`, `install.rs`): one
//! process, agents and a model key pushed over the public API, sessions
//! created by agent id with labels, and the stream read back with a
//! cursor. The model is a stand-in for an OpenAI-compatible API, so the
//! test proves the pushed key is what a turn sends.

#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::http::HeaderMap;
use axum::routing::post;
use everruns_agentd::install_auth::Auth;
use everruns_agentd::serve::{ServeConfig, Served, start};
use parking_lot::Mutex;
use serde_json::{Value, json};

/// What the stand-in model API saw: the authorization header per call.
type Seen = Arc<Mutex<Vec<String>>>;

/// An OpenAI-compatible chat API that answers "pong".
async fn model_api() -> (String, Seen) {
    let seen: Seen = Arc::default();
    let log = seen.clone();
    let app = Router::new().route(
        "/v1/chat/completions",
        post(move |headers: HeaderMap| {
            let log = log.clone();
            async move {
                let auth = headers
                    .get("authorization")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or_default()
                    .to_owned();
                log.lock().push(auth);
                let sse = [
                    r#"data: {"id":"1","object":"chat.completion.chunk","choices":[{"index":0,"delta":{"content":"pong"},"finish_reason":null}]}"#,
                    "",
                    r#"data: {"id":"1","object":"chat.completion.chunk","choices":[{"index":0,"delta":{},"finish_reason":"stop"}],"usage":{"prompt_tokens":3,"completion_tokens":1,"total_tokens":4}}"#,
                    "",
                    "data: [DONE]",
                    "",
                    "",
                ]
                .join("\n");
                (
                    [
                        ("content-type", "text/event-stream"),
                        ("connection", "close"),
                    ],
                    sse,
                )
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await });
    (url, seen)
}

const MEMORY_BUDGET_MB: u64 = 256;

fn memory_context() -> Value {
    let (measured, detected_limit) = everruns_agentd::memwatch::reading(0);
    let (cgroup_working, cgroup_limit) = everruns_agentd::memwatch::working();
    let test_threads = std::env::args().find_map(|argument| {
        argument
            .strip_prefix("--test-threads=")
            .and_then(|value| value.parse::<usize>().ok())
    });
    json!({
        "fixture_budget_bytes": MEMORY_BUDGET_MB << 20,
        "configured_limit_bytes": 0,
        "measured_bytes": measured,
        "detected_limit_bytes": detected_limit,
        "effective_pressure_limit_bytes": everruns_agentd::pressure::limit_bytes(0, MEMORY_BUDGET_MB << 20),
        "cgroup_working_bytes": cgroup_working,
        "cgroup_limit_bytes": cgroup_limit,
        "own_cgroup": std::fs::read_to_string("/proc/self/cgroup").ok(),
        "process_rss": std::fs::read_to_string("/proc/self/status").ok()
            .and_then(|status| status.lines().find(|line| line.starts_with("VmRSS:")).map(str::to_owned)),
        "explicit_harness_threads": test_threads,
        "environment_test_threads": std::env::var("RUST_TEST_THREADS").ok()
            .and_then(|value| value.parse::<usize>().ok()),
        "available_parallelism": std::thread::available_parallelism().ok().map(|count| count.get()),
    })
}

fn config(data: &std::path::Path, dev: bool, auth: Auth) -> ServeConfig {
    ServeConfig {
        data: data.to_owned(),
        listen: "127.0.0.1:0".parse().unwrap(),
        store: None,
        group_label: Some("org".into()),
        dev,
        env_secrets: false,
        allow_secret_resolver: false,
        auth,
        slots: 8,
        memory_budget_mb: MEMORY_BUDGET_MB,
        services: Default::default(),
        tls: None,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn shutdown_releases_and_reselects_an_occupied_internal_listener() {
    let data = tempfile::tempdir().unwrap();
    let host = Arc::new(everruns_agentd::StandardHost::new());
    let mut first = start(config(data.path(), true, Auth::open()), host.clone())
        .await
        .unwrap();
    let internal = std::fs::read_to_string(data.path().join("internal.addr")).unwrap();
    first.shutdown().await;
    drop(first);
    let mut bound = None;
    for _ in 0..50 {
        if let Ok(listener) = tokio::net::TcpListener::bind(internal.trim()).await {
            bound = Some(listener);
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let bound = bound.expect("the old internal listener releases its port");
    let mut second = tokio::time::timeout(
        Duration::from_secs(30),
        start(config(data.path(), true, Auth::open()), host),
    )
    .await
    .expect("the install restarted after another process took its old port")
    .unwrap();
    let replacement = std::fs::read_to_string(data.path().join("internal.addr")).unwrap();
    assert_ne!(replacement, internal);
    second.shutdown().await;
    drop(bound);
}

struct Client {
    base: String,
    key: Option<String>,
    http: reqwest::Client,
}

impl Client {
    fn new(served: &Served, key: Option<&str>) -> Self {
        Self {
            base: format!("http://{}", served.addr),
            key: key.map(str::to_owned),
            http: reqwest::Client::new(),
        }
    }

    async fn call(&self, method: reqwest::Method, path: &str, body: Option<Value>) -> (u16, Value) {
        let mut request = self.http.request(method, format!("{}{path}", self.base));
        if let Some(key) = &self.key {
            request = request.bearer_auth(key);
        }
        if let Some(body) = body {
            request = request.json(&body);
        }
        let response = request
            .timeout(Duration::from_secs(60))
            .send()
            .await
            .unwrap();
        let status = response.status().as_u16();
        let text = response.text().await.unwrap();
        (
            status,
            serde_json::from_str(&text).unwrap_or(Value::String(text)),
        )
    }

    /// Retry while the install is still electing its shard.
    async fn ready(&self, method: reqwest::Method, path: &str, body: Value) -> Value {
        let mut last = None;
        let mut first_pressure = None;
        for _ in 0..120 {
            let (status, reply) = self.call(method.clone(), path, Some(body.clone())).await;
            if (200..300).contains(&status) {
                return reply;
            }
            if status == 429 && first_pressure.is_none() {
                first_pressure = Some(memory_context());
            }
            last = Some((status, reply));
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        panic!(
            "{method} {path} never succeeded: {last:?}; first pressure: {first_pressure:?}; final memory: {}",
            memory_context()
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn standalone_session_values_round_trip_through_the_gateway() {
    use reqwest::Method;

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
            "/v1/agents/plain",
            json!({ "name": "plain", "instructions": "Answer.", "model": { "provider": "p", "model": "m" } }),
        )
        .await;
    let created = client
        .ready(
            Method::POST,
            "/v1/sessions",
            json!({ "agent_id": "plain", "labels": { "org": "o1" } }),
        )
        .await;
    let session = created["id"].as_str().unwrap();
    let path = format!("/v1/sessions/{session}/storage/values/turn%3Fkey");

    // The loopback shard listener shares the Gateway but has no install
    // caller. It cannot bypass the public listener's auth layer.
    let internal = std::fs::read_to_string(data.path().join("internal.addr")).unwrap();
    let internal_client = Client {
        base: format!("http://{}", internal.trim()),
        key: None,
        http: reqwest::Client::new(),
    };
    assert_eq!(
        internal_client
            .call(Method::GET, &format!("/v1/sessions/{session}"), None)
            .await
            .0,
        401
    );
    assert_eq!(internal_client.call(Method::GET, &path, None).await.0, 401);
    assert_eq!(
        internal_client
            .call(Method::PUT, &path, Some(json!({ "value": "bypass" })))
            .await
            .0,
        401
    );
    assert_eq!(
        internal_client.call(Method::DELETE, &path, None).await.0,
        401
    );

    assert_eq!(
        client
            .call(Method::PUT, &path, Some(json!({ "value": "kept" })))
            .await,
        (200, json!(true))
    );
    assert_eq!(
        client.call(Method::GET, &path, None).await,
        (200, json!({ "value": "kept" }))
    );
    assert_eq!(client.call(Method::DELETE, &path, None).await.0, 204);
    assert_eq!(client.call(Method::GET, &path, None).await.0, 404);
    assert_eq!(client.call(Method::DELETE, &path, None).await.0, 404);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pushed_agent_runs_with_a_pushed_key_and_the_stream_reports_it() {
    let (model_url, seen) = model_api().await;
    let data = tempfile::tempdir().unwrap();
    let served = start(
        config(data.path(), true, Auth::open()),
        Arc::new(everruns_agentd::StandardHost::new()),
    )
    .await
    .unwrap();
    let client = Client::new(&served, None);
    use reqwest::Method;

    // The model key, bound to the provider the agent names.
    client
        .ready(
            Method::PUT,
            "/v1/secrets/acme-key",
            json!({
                "value": "key-of-the-install",
                "bind": { "model": "Acme", "provider_type": "openai", "base_url": model_url, "api": "chat_completions" }
            }),
        )
        .await;
    let agent = json!({
        "name": "helper",
        "instructions": "Answer.",
        "model": { "provider": "Acme", "model": "acme-large" }
    });
    let pushed = client
        .ready(Method::PUT, "/v1/agents/helper", agent.clone())
        .await;
    assert_eq!(pushed["revision"], 1, "{pushed}");
    // The same definition again changes nothing.
    let again = client.ready(Method::PUT, "/v1/agents/helper", agent).await;
    assert_eq!(
        (again["revision"].clone(), again["changed"].clone()),
        (json!(1), json!(false))
    );
    let (_, listed) = client.call(Method::GET, "/v1/agents", None).await;
    assert_eq!(listed["data"][0]["id"], "helper", "{listed}");
    // A malformed one is refused at push.
    let (status, _) = client
        .call(Method::PUT, "/v1/agents/broken", Some(json!({ "name": 3 })))
        .await;
    assert_eq!(status, 400);

    // A session of group o1 by agent id; the group label is required.
    let (status, _) = client
        .call(
            Method::POST,
            "/v1/sessions",
            Some(json!({ "agent_id": "helper" })),
        )
        .await;
    assert_eq!(status, 400, "no group label");
    let created = client
        .ready(
            Method::POST,
            "/v1/sessions",
            json!({ "agent_id": "helper", "labels": { "org": "o1", "team": "support" } }),
        )
        .await;
    let session = created["id"].as_str().unwrap().to_owned();
    let (status, refused) = client
        .call(
            Method::POST,
            &format!("/v1/sessions/{session}/tasks/task/push-configs"),
            Some(json!({ "url": "https://example.com/webhook" })),
        )
        .await;
    assert_eq!(status, 501, "{refused}");
    let (status, waited) = client
        .call(
            Method::POST,
            &format!("/v1/sessions/{session}/messages?wait=true"),
            Some(json!({ "text": "ping" })),
        )
        .await;
    assert_eq!(status, 200, "{waited}");
    assert_eq!(waited["status"], "completed", "{waited}");
    assert!(waited.to_string().contains("pong"), "{waited}");
    assert!(
        seen.lock()
            .iter()
            .all(|auth| auth == "Bearer key-of-the-install"),
        "{:?}",
        seen.lock()
    );

    // Listed by label, across shards; agentd names the pushed agent.
    let (_, mine) = client
        .call(Method::GET, "/v1/sessions?label=org=o1", None)
        .await;
    assert_eq!(mine["data"].as_array().unwrap().len(), 1, "{mine}");
    assert_eq!(mine["data"][0]["labels"]["team"], "support", "{mine}");
    assert_eq!(
        mine["data"][0]["labels"]["agentd.agent"], "helper",
        "{mine}"
    );
    let (_, other) = client
        .call(Method::GET, "/v1/sessions?label=org=o2", None)
        .await;
    assert!(other["data"].as_array().unwrap().is_empty(), "{other}");

    // The stream: the turn's usage and its session summary, with labels.
    let mut cursor = String::new();
    let mut kinds = Vec::new();
    let mut positions = std::collections::HashSet::new();
    let position = |r: &Value| {
        (
            r["shard"].to_string(),
            r["incarnation"].as_u64(),
            r["index"].as_u64(),
            r["ordinal"].as_u64(),
        )
    };
    for _ in 0..20 {
        let (status, page) = client
            .call(
                Method::GET,
                &format!("/v1/stream?label=org=o1&wait=5&after={cursor}"),
                None,
            )
            .await;
        assert_eq!(status, 200, "{page}");
        for record in page["data"].as_array().unwrap() {
            assert_eq!(record["labels"]["org"], "o1", "{record}");
            assert_eq!(record["group"], "o1", "{record}");
            kinds.push(record["type"].as_str().unwrap().to_owned());
            // A pointer to tapped events comes with the events it names.
            if record["type"] == "Events" {
                let events = record["events"]
                    .as_array()
                    .expect("events read from the session");
                assert!(!events.is_empty(), "{record}");
                kinds.extend(events.iter().map(|_| "Event".to_owned()));
            }
            assert!(positions.insert(position(record)), "read twice: {record}");
        }
        cursor = page["cursor"].as_str().unwrap().to_owned();
        // The archive arrives in batches: read until every kind is in.
        if ["Usage", "Session", "Event"]
            .iter()
            .all(|want| kinds.iter().any(|k| k == want))
        {
            break;
        }
    }
    assert!(kinds.iter().any(|k| k == "Usage"), "{kinds:?}");
    assert!(kinds.iter().any(|k| k == "Session"), "{kinds:?}");
    assert!(
        kinds.iter().any(|k| k == "Event"),
        "every session event: {kinds:?}"
    );
    // Read on from the cursor: whatever arrived since, nothing repeated.
    let (_, after) = client
        .call(
            Method::GET,
            &format!("/v1/stream?label=org=o1&after={cursor}"),
            None,
        )
        .await;
    for record in after["data"].as_array().unwrap() {
        assert!(!positions.contains(&position(record)), "repeated: {record}");
    }
    // A filter by the session event's own type.
    let (_, turns) = client
        .call(Method::GET, "/v1/stream?type=turn.completed", None)
        .await;
    let turns = turns["data"].as_array().unwrap();
    // A pointer comes with only the events of the asked type.
    let types: Vec<&Value> = turns
        .iter()
        .flat_map(|r| match r["events"].as_array() {
            Some(events) => events.iter().map(|e| &e["type"]).collect::<Vec<_>>(),
            None => vec![&r["event"]["type"]],
        })
        .collect();
    assert!(
        !types.is_empty() && types.iter().all(|t| *t == "turn.completed"),
        "{turns:?}"
    );

    let (status, _) = client
        .call(
            Method::POST,
            "/v1/sessions",
            Some(json!({ "agent_id": "helper", "labels": { "org": "o1", "agentd.agent": "x" } })),
        )
        .await;
    assert_eq!(status, 400, "agentd. labels are agentd's");

    // Narrower keys: the agent's beats the install's, the session's beats
    // both. Provider material is cached for a short while (`providers.rs`
    // KEEP), per group, so each check runs in a group of its own.
    let bind = json!({ "model": "Acme", "provider_type": "openai", "base_url": model_url, "api": "chat_completions" });
    let scoped = client
        .ready(
            Method::PUT,
            "/v1/agents/helper/secrets/acme-key",
            json!({ "value": "key-of-the-agent", "bind": bind }),
        )
        .await;
    assert_eq!(scoped["scope"], "agent.helper", "{scoped}");
    let start = |group: &'static str| {
        let client = &client;
        async move {
            let created = client
                .ready(
                    Method::POST,
                    "/v1/sessions",
                    json!({ "agent_id": "helper", "labels": { "org": group } }),
                )
                .await;
            created["id"].as_str().unwrap().to_owned()
        }
    };
    let turn = |session: String| {
        let client = &client;
        async move {
            let (status, waited) = client
                .call(
                    Method::POST,
                    &format!("/v1/sessions/{session}/messages?wait=true"),
                    Some(json!({ "text": "ping" })),
                )
                .await;
            assert_eq!(
                (status, waited["status"].clone()),
                (200, json!("completed")),
                "{waited}"
            );
        }
    };
    turn(start("o3").await).await;
    assert_eq!(seen.lock().last().unwrap(), "Bearer key-of-the-agent");
    let own = start("o4").await;
    client
        .ready(
            Method::PUT,
            &format!("/v1/sessions/{own}/secrets/acme-key"),
            json!({ "value": "key-of-the-session", "bind": bind }),
        )
        .await;
    turn(own.clone()).await;
    assert_eq!(seen.lock().last().unwrap(), "Bearer key-of-the-session");
    // Deleting the narrower keys falls back to the install's.
    for path in [
        format!("/v1/sessions/{own}/secrets/acme-key"),
        "/v1/agents/helper/secrets/acme-key".to_owned(),
    ] {
        let (status, _) = client.call(Method::DELETE, &path, None).await;
        assert_eq!(status, 204, "{path}");
    }
    turn(start("o5").await).await;
    assert_eq!(seen.lock().last().unwrap(), "Bearer key-of-the-install");

    // The group: a spend limit of zero ends the next turn exhausted.
    let (status, group) = client
        .call(
            Method::PUT,
            "/v1/groups/o2",
            Some(json!({ "spend_usd": 0.0 })),
        )
        .await;
    assert_eq!(status, 200, "{group}");
    assert_eq!(group["spend_usd"], 0.0, "{group}");
    let broke = client
        .ready(
            Method::POST,
            "/v1/sessions",
            json!({ "agent_id": "helper", "labels": { "org": "o2" } }),
        )
        .await;
    let broke = broke["id"].as_str().unwrap().to_owned();
    let calls = seen.lock().len();
    let (_, waited) = client
        .call(
            Method::POST,
            &format!("/v1/sessions/{broke}/messages?wait=true"),
            Some(json!({ "text": "ping" })),
        )
        .await;
    assert_ne!(waited["status"], "completed", "{waited}");
    assert_eq!(seen.lock().len(), calls, "no model call without money");
    let (_, o1) = client.call(Method::GET, "/v1/groups/o1", None).await;
    assert_eq!(o1["spend_usd"], Value::Null, "{o1}");
    drop(served);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_install_takes_only_its_keys_and_refuses_to_start_without_any() {
    let data = tempfile::tempdir().unwrap();
    let refused = start(
        config(data.path(), false, Auth::default()),
        Arc::new(everruns_agentd::StandardHost::new()),
    )
    .await;
    assert!(refused.is_err(), "no credential, no install");
    let mut wide = config(data.path(), true, Auth::open());
    wide.listen = "0.0.0.0:0".parse().unwrap();
    assert!(
        start(wide, Arc::new(everruns_agentd::StandardHost::new()))
            .await
            .is_err(),
        "--dev only on loopback"
    );

    let auth = Auth::default()
        .with_keys("app:0123456789abcdef0123456789")
        .unwrap();
    let served = start(
        config(data.path(), false, auth),
        Arc::new(everruns_agentd::StandardHost::new()),
    )
    .await
    .unwrap();
    use reqwest::Method;
    let anonymous = Client::new(&served, None);
    let (status, _) = anonymous.call(Method::GET, "/v1/agents", None).await;
    assert_eq!(status, 401);
    let (status, _) = anonymous.call(Method::GET, "/metrics", None).await;
    assert_eq!(status, 401, "metrics require install auth");
    let (status, _) = anonymous.call(Method::GET, "/health", None).await;
    assert_eq!(status, 200, "health stays open");
    let wrong = Client::new(&served, Some("not-the-key-at-all-not-at-all"));
    let (status, _) = wrong.call(Method::GET, "/v1/agents", None).await;
    assert_eq!(status, 401);
    let app = Client::new(&served, Some("0123456789abcdef0123456789"));
    let (status, metrics) = app.call(Method::GET, "/metrics", None).await;
    assert_eq!(status, 200, "{metrics}");
    assert!(
        metrics.as_str().unwrap().contains("agentd_shard_"),
        "{metrics}"
    );
    let agent =
        json!({ "name": "a", "instructions": "x", "model": { "provider": "p", "model": "m" } });
    let pushed = app.ready(Method::PUT, "/v1/agents/a", agent).await;
    assert_eq!(pushed["revision"], 1, "{pushed}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_gateway_keeps_group_secrets_after_admin_history_eviction() {
    use reqwest::Method;

    let (model_url, seen) = model_api().await;
    let data = tempfile::tempdir().unwrap();
    let host = Arc::new(everruns_agentd::StandardHost::new());
    let mut served = start(config(data.path(), true, Auth::open()), host.clone())
        .await
        .unwrap();
    let client = Client::new(&served, None);
    client
        .ready(
            Method::PUT,
            "/v1/agents/helper",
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
            "/v1/groups/o1/secrets/acme-key",
            json!({
                "value": "key-of-the-group",
                "bind": { "model": "Acme", "provider_type": "openai", "base_url": model_url, "api": "chat_completions" }
            }),
        )
        .await;
    for _ in 0..=everruns_agentd::control::COMMANDS_KEPT {
        let (status, reply) = client
            .call(Method::PUT, "/v1/groups/o1", Some(json!({ "limit": 8 })))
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
            "/v1/sessions",
            json!({ "agent_id": "helper", "labels": { "org": "o1" } }),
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
        Some("Bearer key-of-the-group")
    );
}

/// An OpenAI-compatible chat API that asks for the client-side tool
/// `lookup` until the conversation carries its result, then answers
/// "done". It reports usage, so turns cost something.
async fn tool_model_api() -> String {
    let app = Router::new().route(
        "/v1/chat/completions",
        post(|body: axum::Json<Value>| async move {
            let answered = body["messages"]
                .as_array()
                .is_some_and(|m| m.iter().any(|m| m["role"] == "tool"));
            let delta = if answered {
                json!({ "content": "done" })
            } else {
                json!({ "tool_calls": [{ "index": 0, "id": "call_1", "type": "function",
                    "function": { "name": "lookup", "arguments": "{\"id\":\"A-1\"}" } }] })
            };
            let finish = if answered { "stop" } else { "tool_calls" };
            let chunks = [
                json!({ "id": "1", "object": "chat.completion.chunk",
                    "choices": [{ "index": 0, "delta": delta, "finish_reason": null }] }),
                json!({ "id": "1", "object": "chat.completion.chunk",
                    "choices": [{ "index": 0, "delta": {}, "finish_reason": finish }],
                    "usage": { "prompt_tokens": 100000, "completion_tokens": 10000, "total_tokens": 110000 } }),
            ];
            let sse: String = chunks
                .iter()
                .map(|c| format!("data: {c}\n\n"))
                .chain(["data: [DONE]\n\n".to_owned()])
                .collect();
            (
                [
                    ("content-type", "text/event-stream"),
                    ("connection", "close"),
                ],
                sse,
            )
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await });
    url
}

/// Read `/v1/stream` (filtered by `query`) until a session event of type
/// `want` comes, or `within` passes. Returns the event.
async fn stream_event(client: &Client, query: &str, want: &str, within: Duration) -> Option<Value> {
    let deadline = tokio::time::Instant::now() + within;
    let mut cursor = String::new();
    while tokio::time::Instant::now() < deadline {
        let (status, page) = client
            .call(
                reqwest::Method::GET,
                &format!("/v1/stream?{query}&wait=1&after={cursor}"),
                None,
            )
            .await;
        assert_eq!(status, 200, "{page}");
        for record in page["data"].as_array().unwrap() {
            for event in record["events"].as_array().into_iter().flatten() {
                if event["type"] == want {
                    return Some(event.clone());
                }
            }
        }
        cursor = page["cursor"].as_str().unwrap_or_default().to_owned();
    }
    None
}

#[tokio::test(flavor = "multi_thread")]
async fn the_install_groups_stream_and_meter_turns_after_a_push() {
    use reqwest::Method;

    // No group label: every session is the install's group, the same group
    // the pushes below configure.
    let model_url = tool_model_api().await;
    let data = tempfile::tempdir().unwrap();
    let mut cfg = config(data.path(), true, Auth::open());
    cfg.group_label = None;
    let served = start(cfg, Arc::new(everruns_agentd::StandardHost::new()))
        .await
        .unwrap();
    let client = Client::new(&served, None);
    client
        .ready(
            Method::PUT,
            "/v1/secrets/key",
            json!({ "value": "k", "bind": { "model": "Acme", "provider_type": "openai",
                "base_url": model_url, "api": "chat_completions" } }),
        )
        .await;
    client
        .ready(
            Method::PUT,
            "/v1/agents/orders",
            json!({ "name": "orders", "instructions": "Look orders up.",
                "model": { "provider": "Acme", "model": "gpt-6-luna" },
                "tools": [{ "type": "client_side", "name": "lookup", "description": "Look an order up.",
                    "parameters": { "type": "object", "properties": { "id": { "type": "string" } } } }] }),
        )
        .await;
    let created = client
        .ready(
            Method::POST,
            "/v1/sessions",
            json!({ "agent_id": "orders", "labels": { "app": "shop" } }),
        )
        .await;
    let session = created["id"].as_str().unwrap().to_owned();
    client
        .ready(
            Method::POST,
            &format!("/v1/sessions/{session}/messages"),
            json!({ "text": "Where is A-1?" }),
        )
        .await;

    // The waiting turn's tool call reaches the stream while it waits.
    let requested = stream_event(
        &client,
        "label=app=shop&type=tool.call_requested",
        "tool.call_requested",
        Duration::from_secs(10),
    )
    .await
    .expect("tool.call_requested on the stream while the turn waits");
    let call = requested["data"]["tool_calls"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    client
        .ready(
            Method::POST,
            &format!("/v1/sessions/{session}/tool-results"),
            json!({ "tool_results": [{ "tool_call_id": call, "result": { "status": "shipped" } }] }),
        )
        .await;
    stream_event(
        &client,
        "label=app=shop&type=turn.completed",
        "turn.completed",
        Duration::from_secs(20),
    )
    .await
    .expect("turn.completed on the stream");

    // The group's spend shows what the turn's calls cost, not only a
    // reservation, soon after the turn: two calls, each 100000 input and
    // 10000 output tokens.
    let mut group = Value::Null;
    let mut cost = 0;
    for _ in 0..40 {
        let (_, usage) = client
            .call(Method::GET, "/v1/stream?type=Usage", None)
            .await;
        let records = usage["data"].as_array().unwrap();
        cost = records
            .iter()
            .map(|r| r["cost_micros"].as_i64().unwrap_or(0))
            .sum::<i64>();
        group = client.call(Method::GET, "/v1/groups/install", None).await.1;
        let spent = group["spent_usd"].as_f64().unwrap_or(0.0);
        if records.len() == 2 && cost > 0 && (spent - cost as f64 / 1e6).abs() < 1e-6 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    let spent = group["spent_usd"].as_f64().unwrap_or(0.0);
    assert!(cost > 0, "the turn's calls cost something");
    assert!(
        (spent - cost as f64 / 1e6).abs() < 1e-6,
        "spent_usd is what the turn's calls cost ({cost} micros): {group}"
    );
    // What was spent is no longer reserved: the open grant holds only its
    // unspent rest (`ControlPlane::want_micros`, $1).
    let reserved = group["reserved_usd"].as_f64().unwrap_or(0.0);
    assert!(
        (reserved + spent - 1.0).abs() < 1e-6,
        "only the grant's unspent rest stays reserved: {group}"
    );
    drop(served);
}

#[tokio::test(flavor = "multi_thread")]
async fn public_session_detail_and_wait_have_a_versioned_contract() {
    use reqwest::Method;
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
            "/v1/agents/plain",
            json!({
                "name": "plain", "instructions": "Answer.",
                "model": {"provider": "p", "model": "m"}
            }),
        )
        .await;
    let created = client
        .ready(
            Method::POST,
            "/v1/sessions",
            json!({
                "agent_id": "plain", "labels": {"org": "o1"}
            }),
        )
        .await;
    let session = created["id"].as_str().unwrap();
    for suffix in ["", "/wait?turns=0&timeout_ms=1000"] {
        let (status, view) = client
            .call(
                Method::GET,
                &format!("/v1/sessions/{session}{suffix}"),
                None,
            )
            .await;
        assert_eq!(status, 200, "{view}");
        assert_eq!(view["api_version"], "v1");
        assert_eq!(view["id"], session);
        let typed: everruns_agentd::session_dto::SessionResponse =
            serde_json::from_value(view.clone()).unwrap();
        assert_eq!(serde_json::to_value(typed).unwrap(), view);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn controller_handoff_and_local_recovery_survive_restart_without_public_takeover() {
    use reqwest::Method;
    let data = tempfile::tempdir().unwrap();
    let auth = Auth::default().with_keys("old:0123456789abcdef0123456789,new:9876543210abcdef9876543210,other:abcdef0123456789abcdef0123").unwrap();
    let host = Arc::new(everruns_agentd::StandardHost::new());
    let mut served = start(config(data.path(), false, auth.clone()), host.clone())
        .await
        .unwrap();
    let old = Client::new(&served, Some("0123456789abcdef0123456789"));
    let new = Client::new(&served, Some("9876543210abcdef9876543210"));
    let other = Client::new(&served, Some("abcdef0123456789abcdef0123"));
    let anonymous = Client::new(&served, None);
    let definition =
        json!({ "name":"a", "instructions":"x", "model":{"provider":"p", "model":"m"} });
    old.ready(Method::PUT, "/v1/agents/a", definition.clone())
        .await;
    let before = old
        .ready(
            Method::PUT,
            "/v1/groups/install",
            json!({ "limit":7,"spend_usd":3.0 }),
        )
        .await;
    let (status, reply) = anonymous
        .call(
            Method::PUT,
            "/v1/controller",
            Some(json!({"controller":"other","expected_revision":0})),
        )
        .await;
    assert_eq!(status, 401, "{reply}");
    // The new operation cannot enter a log before all replicas decode it.
    let (status, reply) = old
        .call(
            Method::PUT,
            "/v1/controller",
            Some(json!({"controller":"new","expected_revision":0})),
        )
        .await;
    assert_eq!(status, 409, "{reply}");
    assert!(reply.as_str().unwrap().contains("protocol 4"), "{reply}");
    for version in 2..=4 {
        old.ready(
            Method::POST,
            "/v1/shards/0/protocol/finalize",
            json!({"version":version}),
        )
        .await;
    }
    let (status, reply) = other
        .call(
            Method::PUT,
            "/v1/controller",
            Some(json!({"controller":"other","expected_revision":0})),
        )
        .await;
    assert_eq!(status, 403, "{reply}");
    let (status, reply) = old
        .call(
            Method::PUT,
            "/v1/controller",
            Some(json!({"controller":"new","expected_revision":0})),
        )
        .await;
    assert_eq!(status, 200, "{reply}");
    assert_eq!(reply["controller"], "new");
    let (status, _) = old
        .call(Method::PUT, "/v1/agents/a", Some(definition.clone()))
        .await;
    assert_eq!(status, 403);
    let (status, _) = new
        .call(Method::PUT, "/v1/agents/a", Some(definition.clone()))
        .await;
    assert_eq!(status, 200);
    // Public credentials cannot invoke a reset, even when authenticated.
    let (status, _) = other.call(Method::DELETE, "/v1/controller", None).await;
    assert_eq!(status, 405);
    let token_before = std::fs::read(data.path().join("fleet.token")).unwrap();
    served.shutdown().await;
    drop(served);
    let mut served = start(config(data.path(), false, auth), host).await.unwrap();
    assert_eq!(
        std::fs::read(data.path().join("fleet.token")).unwrap(),
        token_before
    );
    let new = Client::new(&served, Some("9876543210abcdef9876543210"));
    let (status, reply) = new.call(Method::GET, "/v1/controller", None).await;
    assert_eq!(status, 200, "{reply}");
    assert_eq!(reply["controller"], "new");
    let (_, after) = new.call(Method::GET, "/v1/groups/install", None).await;
    assert_eq!(after, before, "handoff and restart preserve limits/spend");
    let reset = |expected: &str| {
        let mut command = tokio::process::Command::new(env!("CARGO_BIN_EXE_agentd-testnode"));
        command
            .args(["controller", "reset", "--data"])
            .arg(data.path())
            .args(["--expected", expected, "--expected-revision", "1"]);
        command
    };
    let shown = tokio::process::Command::new(env!("CARGO_BIN_EXE_agentd-testnode"))
        .args(["controller", "show", "--data"])
        .arg(data.path())
        .output()
        .await
        .unwrap();
    assert!(
        shown.status.success(),
        "{}",
        String::from_utf8_lossy(&shown.stderr)
    );
    let shown: Value = serde_json::from_slice(&shown.stdout).unwrap();
    assert_eq!(shown["controller"], "new");
    assert_eq!(shown["revision"], 1);
    let stale = reset("old").output().await.unwrap();
    assert!(
        !stale.status.success(),
        "stale controller expectation cannot reset new owner"
    );
    let recovered = reset("new").output().await.unwrap();
    assert!(
        recovered.status.success(),
        "{}",
        String::from_utf8_lossy(&recovered.stderr)
    );
    let output: Value = serde_json::from_slice(&recovered.stdout).unwrap();
    assert!(output["controller"].is_null());
    assert!(output["next_push_claims"].as_bool().unwrap());
    let old = Client::new(&served, Some("0123456789abcdef0123456789"));
    let (status, reply) = old
        .call(Method::PUT, "/v1/agents/a", Some(definition))
        .await;
    assert_eq!(
        status, 200,
        "next valid push claims recovered install: {reply}"
    );
    let (status, reply) = old.call(Method::GET, "/v1/controller", None).await;
    assert_eq!(status, 200, "{reply}");
    assert_eq!(reply["controller"], "old");
    assert!(
        !reset("new").output().await.unwrap().status.success(),
        "a delayed recovery cannot revoke a new claim"
    );
    served.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn deleted_sessions_stay_missing_while_private_feed_history_survives_restart() {
    use reqwest::Method;
    let data = tempfile::tempdir().unwrap();
    let host = Arc::new(everruns_agentd::StandardHost::new());
    let mut served = start(config(data.path(), true, Auth::open()), host.clone())
        .await
        .unwrap();
    let public = Client::new(&served, None);
    public
        .ready(
            Method::PUT,
            "/v1/agents/retained",
            json!({ "name":"retained","instructions":"x","model":{"provider":"p","model":"m"} }),
        )
        .await;
    let created = public
        .ready(
            Method::POST,
            "/v1/sessions",
            json!({ "agent_id":"retained","labels":{"org":"o1"} }),
        )
        .await;
    let session = created["id"].as_str().unwrap().to_owned();
    public
        .ready(
            Method::PUT,
            &format!("/v1/sessions/{session}/secrets/scoped-key"),
            json!({"value":"session-private-key","bind":{"model":"p","provider_type":"openai"}}),
        )
        .await;
    let other = public
        .ready(
            Method::POST,
            "/v1/sessions",
            json!({"agent_id":"retained","labels":{"org":"o1"}}),
        )
        .await;
    let other = other["id"].as_str().unwrap().to_owned();
    public
        .ready(
            Method::PUT,
            &format!("/v1/sessions/{other}/secrets/scoped-key"),
            json!({"value":"other-private-key","bind":{"model":"p","provider_type":"openai"}}),
        )
        .await;
    let fleet = std::fs::read_to_string(data.path().join("fleet.token")).unwrap();
    let private = Client::new(&served, Some(&fleet));
    let message = everruns_core::RuntimeMessage::user("retained-feed-payload");
    private
        .ready(
            Method::POST,
            &format!("/dp/v1/orgs/o1/sessions/{session}/seed"),
            json!({ "command":uuid::Uuid::new_v4(),"messages":[message] }),
        )
        .await;
    let (status, _) = public
        .call(Method::DELETE, &format!("/v1/sessions/{session}"), None)
        .await;
    assert_eq!(
        status, 409,
        "cannot emit new deletion commands before all voters decode them"
    );
    for version in 2..=4 {
        public
            .ready(
                Method::POST,
                "/v1/shards/0/protocol/finalize",
                json!({ "version":version }),
            )
            .await;
    }
    let patch_id = everruns_contracts::typed_id::EventId::new();
    let update = json!({ "id":patch_id, "expected_revision":0, "title":"renamed", "goal":"objective", "tags":["important"], "metadata":{"custom":true}, "instructions":"be concise", "model":{"provider":"p","model":"m2"} });
    let (status, patched) = public
        .call(
            Method::PATCH,
            &format!("/v1/sessions/{session}"),
            Some(update.clone()),
        )
        .await;
    assert_eq!(status, 200, "{patched}");
    assert_eq!(patched["title"], "renamed");
    assert_eq!(patched["record_revision"], 1);
    assert_eq!(patched["configuration"]["instructions"], "be concise");
    let (status, replayed) = public
        .call(
            Method::PATCH,
            &format!("/v1/sessions/{session}"),
            Some(update),
        )
        .await;
    assert_eq!(status, 200, "{replayed}");
    assert_eq!(replayed["record_revision"], 1);
    let (status, _) = public
        .call(
            Method::PATCH,
            &format!("/v1/sessions/{session}"),
            Some(json!({"title":"stale","expected_revision":0})),
        )
        .await;
    assert_eq!(status, 409);
    let (status, _) = public
        .call(
            Method::PATCH,
            &format!("/v1/sessions/{session}"),
            Some(json!({"labels":{"org":"another"}})),
        )
        .await;
    assert!(status == 400 || status == 422);
    let (status, reply) = public
        .call(Method::DELETE, &format!("/v1/sessions/{session}"), None)
        .await;
    assert_eq!(status, 204, "{reply}");
    let internal = std::fs::read_to_string(data.path().join("internal.addr")).unwrap();
    let internal = Client {
        base: format!("http://{}", internal.trim()),
        key: Some(fleet.clone()),
        http: reqwest::Client::new(),
    };
    let (status, pushed_config) = internal
        .call(Method::GET, "/shard/orgs/o1/full", None)
        .await;
    assert_eq!(status, 200, "{pushed_config}");
    let removed_scope = format!("@session.{session}");
    let other_scope = format!("@session.{other}");
    for field in ["secrets", "connections"] {
        let names = pushed_config[field].as_object().unwrap();
        assert!(
            !names.keys().any(|id| id.ends_with(&removed_scope)),
            "{field}: deletedscope remains"
        );
        assert!(
            names.keys().any(|id| id.ends_with(&other_scope)),
            "{field}: unrelatedscope lost"
        );
    }

    for suffix in ["", "/messages", "/events", "/storage/values/missing"] {
        let (status, reply) = public
            .call(
                Method::GET,
                &format!("/v1/sessions/{session}{suffix}"),
                None,
            )
            .await;
        assert_eq!(status, 404, "{suffix}: {reply}");
    }
    let (status, reply) = public
        .call(
            Method::POST,
            "/v1/sessions",
            Some(json!({"id":session,"agent_id":"retained","labels":{"org":"o1"}})),
        )
        .await;
    assert_eq!(status, 409, "deleted id must never be reused: {reply}");
    let path = format!(
        "/dp/v1/orgs/o1/sessions/{session}/feed-events?from=1&to=100&types=input.message&paged=1"
    );
    let (status, _) = public.call(Method::GET, &path, None).await;
    assert_eq!(
        status, 401,
        "install Caller does not authorize private feed custody"
    );
    let (status, retained) = private.call(Method::GET, &path, None).await;
    assert_eq!(status, 200, "{retained}");
    assert_eq!(retained["events"].as_array().unwrap().len(), 1);
    assert!(retained.to_string().contains("retained-feed-payload"));
    let wrong = format!("/dp/v1/orgs/o2/sessions/{session}/feed-events?from=1&to=100&paged=1");
    let (status, _) = private.call(Method::GET, &wrong, None).await;
    assert_eq!(
        status, 404,
        "private token still needs exact history owner org"
    );
    let (status, _) = public
        .call(Method::DELETE, &format!("/v1/sessions/{session}"), None)
        .await;
    assert_eq!(status, 204, "repeated delete finishes existing reservation");
    served.shutdown().await;
    drop(served);
    let mut served = start(config(data.path(), true, Auth::open()), host)
        .await
        .unwrap();
    let public = Client::new(&served, None);
    let private = Client::new(&served, Some(&fleet));
    let (status, _) = public
        .call(Method::GET, &format!("/v1/sessions/{session}"), None)
        .await;
    assert_eq!(status, 404);
    let (status, after) = private.call(Method::GET, &path, None).await;
    assert_eq!(status, 200, "{after}");
    assert_eq!(after, retained);
    served.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn standalone_fork_copies_a_closed_complete_image_and_session_credentials() {
    use everruns_contracts::typed_id::{MessageId, SessionId};
    use reqwest::Method;
    let (model_url, seen) = model_api().await;
    let data = tempfile::tempdir().unwrap();
    let key = "0123456789abcdef01234567";
    let auth = Auth::default()
        .with_keys(&format!("controller:{key}"))
        .unwrap();
    let host = Arc::new(everruns_agentd::StandardHost::new());
    let mut served = start(config(data.path(), false, auth.clone()), host.clone())
        .await
        .unwrap();
    let client = Client::new(&served, Some(key));
    client.ready(Method::PUT,"/v1/agents/forkable",json!({"name":"forkable","instructions":"Answer.","model":{"provider":"Acme","model":"acme-large"}})).await;
    let parent = client
        .ready(
            Method::POST,
            "/v1/sessions",
            json!({"agent_id":"forkable","labels":{"org":"fork-group","team":"support"}}),
        )
        .await["id"]
        .as_str()
        .unwrap()
        .to_owned();
    client.ready(Method::PUT,&format!("/v1/sessions/{parent}/secrets/key"),json!({"value":"key-of-the-parent-session","bind":{"model":"Acme","provider_type":"openai","base_url":model_url,"api":"chat_completions"}})).await;
    client
        .ready(
            Method::PUT,
            &format!("/v1/sessions/{parent}/storage/values/key"),
            json!({"value":"parent-value"}),
        )
        .await;
    client
        .ready(
            Method::POST,
            &format!("/v1/sessions/{parent}/fs/note.txt"),
            json!({"content":"parent-file"}),
        )
        .await;
    let message = MessageId::new();
    let (status, turn) = client
        .call(
            Method::POST,
            &format!("/v1/sessions/{parent}/messages?wait=true"),
            Some(json!({"text":"selected question","id":message})),
        )
        .await;
    assert_eq!(status, 200, "{turn}");
    assert_eq!(turn["status"], "completed");
    let (status, later) = client
        .call(
            Method::POST,
            &format!("/v1/sessions/{parent}/messages?wait=true"),
            Some(json!({"text":"later question must stay behind"})),
        )
        .await;
    assert_eq!(status, 200, "{later}");
    assert_eq!(later["status"], "completed");
    let child = SessionId::new();
    let path = format!("/v1/sessions/{parent}/fork");
    let body = json!({"id":child,"up_to_message_id":message});
    assert_eq!(
        Client::new(&served, None)
            .call(Method::POST, &path, Some(body.clone()))
            .await
            .0,
        401
    );
    let (status, refused) = client.call(Method::POST, &path, Some(body.clone())).await;
    assert_eq!(
        status, 409,
        "old protocol never emits fork state: {refused}"
    );
    assert!(
        refused.as_str().unwrap().contains("protocol 4"),
        "{refused}"
    );
    assert_eq!(
        client
            .call(Method::GET, &format!("/v1/sessions/{child}"), None)
            .await
            .0,
        404,
        "protocol refusal must not reserve or import the child"
    );
    for version in 2..=4 {
        client
            .ready(
                Method::POST,
                "/v1/shards/0/protocol/finalize",
                json!({"version":version}),
            )
            .await;
    }
    let missing = SessionId::new();
    let refused = client
        .call(
            Method::POST,
            &path,
            Some(json!({"id":missing,"up_to_message_id":MessageId::new()})),
        )
        .await;
    assert_eq!(refused.0, 404, "{refused:?}");
    assert_eq!(
        client
            .call(Method::GET, &format!("/v1/sessions/{missing}"), None)
            .await
            .0,
        404,
        "invalid cut must not create a child"
    );
    let created = client.ready(Method::POST, &path, body.clone()).await;
    assert_eq!(created["id"], child.to_string());
    assert_eq!(created["api_version"], "v1");
    assert_eq!(created["tenant"], "fork-group");
    assert_eq!(created["forked_from_session_id"], parent);
    assert_eq!(
        client
            .call(
                Method::GET,
                &format!("/v1/sessions/{child}/storage/values/key"),
                None
            )
            .await,
        (200, json!({"value":"parent-value"}))
    );
    let (_, file) = client
        .call(
            Method::GET,
            &format!("/v1/sessions/{child}/fs/note.txt"),
            None,
        )
        .await;
    assert!(file.to_string().contains("parent-file"), "{file}");
    let (_, messages) = client
        .call(Method::GET, &format!("/v1/sessions/{child}/messages"), None)
        .await;
    assert_eq!(messages["data"].as_array().unwrap().len(), 2, "{messages}");
    assert!(!messages.to_string().contains("later question"));
    client
        .ready(
            Method::PUT,
            &format!("/v1/sessions/{child}/storage/values/key"),
            json!({"value":"child-value"}),
        )
        .await;
    client
        .ready(
            Method::PUT,
            &format!("/v1/sessions/{child}/fs/note.txt"),
            json!({"content":"child-file"}),
        )
        .await;
    assert_eq!(
        client
            .call(
                Method::GET,
                &format!("/v1/sessions/{parent}/storage/values/key"),
                None
            )
            .await,
        (200, json!({"value":"parent-value"}))
    );
    let (_, file) = client
        .call(
            Method::GET,
            &format!("/v1/sessions/{parent}/fs/note.txt"),
            None,
        )
        .await;
    assert!(file.to_string().contains("parent-file"), "{file}");
    // There is no group/install model key: the fork must use a freshly sealed
    // child-scoped copy of the parent's binding to complete this turn.
    let (status, turn) = client
        .call(
            Method::POST,
            &format!("/v1/sessions/{child}/messages?wait=true"),
            Some(json!({"text":"child's own next question"})),
        )
        .await;
    assert_eq!(status, 200, "{turn}");
    assert_eq!(turn["status"], "completed");
    assert!(
        seen.lock()
            .iter()
            .all(|header| header == "Bearer key-of-the-parent-session")
    );
    let replay = client.ready(Method::POST, &path, body.clone()).await;
    assert_eq!(replay["id"], child.to_string());
    assert_eq!(
        client
            .call(
                Method::POST,
                &format!("/v1/sessions/{child}/fork"),
                Some(body.clone())
            )
            .await
            .0,
        400,
        "child id cannot overwrite its parent"
    );
    let (_, messages) = client
        .call(Method::GET, &format!("/v1/sessions/{child}/messages"), None)
        .await;
    assert_eq!(
        messages["data"].as_array().unwrap().len(),
        4,
        "retry must preserve child's new history: {messages}"
    );
    let internal = std::fs::read_to_string(data.path().join("internal.addr")).unwrap();
    let internal_client = Client {
        base: format!("http://{}", internal.trim()),
        key: Some(key.into()),
        http: reqwest::Client::new(),
    };
    assert_eq!(
        internal_client
            .call(Method::POST, &path, Some(body.clone()))
            .await
            .0,
        401,
        "API key cannot bypass the public Caller layer through a node listener"
    );
    served.shutdown().await;
    drop(served);
    let mut served = start(config(data.path(), false, auth), host).await.unwrap();
    let client = Client::new(&served, Some(key));
    let replay = client.ready(Method::POST, &path, body).await;
    assert_eq!(replay["id"], child.to_string());
    let (_, messages) = client
        .call(Method::GET, &format!("/v1/sessions/{child}/messages"), None)
        .await;
    assert_eq!(
        messages["data"].as_array().unwrap().len(),
        4,
        "fork completion receipt survives restart"
    );
    served.shutdown().await;
}

#[path = "install/transport_recovery.rs"]
mod transport_recovery;

#[path = "install/capabilities.rs"]
mod capabilities;

#[path = "install/lifecycle.rs"]
mod lifecycle;
