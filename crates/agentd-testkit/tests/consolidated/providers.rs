//! An org's own model provider on the data plane (data plane v2, step 8):
//! the control plane sends it as an `llm_provider` connection whose key is
//! a sealed secret, and only the executor that runs the turn opens it.

#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

use crate::support;

use std::sync::Arc;

use axum::Router;
use axum::http::HeaderMap;
use axum::routing::post;
use everruns_agentd::dp::{ConfigChange, ConfigUpdate};
use everruns_agentd::node_control::ControlPlane;
use everruns_agentd_testkit::fake_cp::FakeCp;
use everruns_contracts::dataplane::Connection;
use everruns_contracts::dataplane_seal as seal;
use parking_lot::Mutex;
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use support::{Fleet, answers};

const ORG: &str = "org-a";

/// What the fake model API saw: (authorization, model) per call.
type Seen = Arc<Mutex<Vec<(String, String)>>>;

/// An OpenAI-compatible chat API that answers "pong".
async fn model_api() -> (String, Seen) {
    let seen: Seen = Arc::default();
    let log = seen.clone();
    let app = Router::new().route(
        "/v1/chat/completions",
        post(move |headers: HeaderMap, body: axum::Json<Value>| {
            let log = log.clone();
            async move {
                let auth = headers
                    .get("authorization")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or_default()
                    .to_owned();
                let model = body["model"].as_str().unwrap_or_default().to_owned();
                log.lock().push((auth, model));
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

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_calls_the_orgs_own_provider_with_its_sealed_key() {
    let (model_url, seen) = model_api().await;
    let cp = FakeCp::start().await.unwrap();
    cp.set_balance(ORG, 10_000_000);
    // The org's namespace, with its data key; the plane's own key seals
    // what the executor opens.
    let dp_key = seal::random_key();
    let data_key = seal::random_key();
    let mut link = ControlPlane::new(cp.url.clone());
    link.dp_key = Some(everruns_agentd::node_control::DpKey(dp_key));
    let mut fleet = Fleet::start_with_install(Some(link)).await;
    let base = fleet.base();
    cp.ensure_namespace(&base, ORG, &data_key).await.unwrap();

    // Its provider "Acme": an OpenAI-compatible API, and its key.
    let connection = everruns_agentd::providers::connection_id("Acme");
    let key = seal::seal(
        &data_key,
        "dk-1",
        ORG,
        &connection,
        1,
        b"key-of-org-a",
        seal::random_nonce(),
    )
    .unwrap();
    let settings = everruns_agentd::providers::Settings {
        provider_key: "acme".into(),
        provider_type: "openai".into(),
        base_url: Some(model_url),
        api: Some("chat_completions".into()),
        request_options: Default::default(),
    };
    let mut package = everruns_agentd_testkit::definition("echo").unwrap();
    package["name"] = json!("helper");
    package["model"] = json!({ "provider": "Acme", "model": "acme-large" });
    cp.push(
        &base,
        ORG,
        &data_key,
        &ConfigUpdate {
            epoch: 1,
            version: 1,
            base_version: 0,
            changes: vec![
                ConfigChange::Secret(key).to_value(),
                ConfigChange::Connection(Connection {
                    connection_id: connection.clone(),
                    kind: everruns_agentd::providers::KIND.into(),
                    settings: serde_json::to_value(&settings).unwrap(),
                    token_secret_id: connection.clone(),
                    refresh_owner: Default::default(),
                })
                .to_value(),
                json!({ "kind": "Agent", "agent_id": "helper", "revision": 1, "package": package }),
            ],
        },
    )
    .await
    .unwrap();
    let executor = fleet.executor(1);
    executor.set_dp_key(dp_key);

    // The control plane creates the session under its record's id; again
    // is the same session.
    let id = everruns_contracts::typed_id::SessionId::new();
    for _ in 0..2 {
        let (status, created) = cp
            .call(
                &base,
                Method::POST,
                &format!("/v1/namespaces/{ORG}/sessions"),
                &json!({ "id": id, "agent_id": "helper" }),
            )
            .await
            .unwrap();
        assert!(status.is_success(), "{created}");
        assert_eq!(created["id"], json!(id.to_string()));
    }
    let (status, _) = cp
        .call(
            &base,
            Method::POST,
            &format!("/v1/namespaces/{ORG}/sessions"),
            &json!({ "id": everruns_contracts::typed_id::SessionId::new(), "agent_id": "nobody" }),
        )
        .await
        .unwrap();
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "an agent the org does not have"
    );
    // An agent trigger's run (step 11.4): the control plane admits the
    // message itself, under its origin; a retry admits once, and another
    // org's session reads as missing.
    let session = id.to_string();
    let message = everruns_contracts::typed_id::MessageId::new();
    let run = json!({
        "id": message,
        "text": "ping",
        "origin": { "kind": "agent_trigger", "source_id": "trigger_1", "name": "Schedule" },
    });
    for _ in 0..2 {
        let (status, admitted) = cp
            .call(
                &base,
                Method::POST,
                &format!("/v1/namespaces/{ORG}/sessions/{session}/commands/messages"),
                &run,
            )
            .await
            .unwrap();
        assert_eq!(status, StatusCode::OK, "{admitted}");
    }
    let (status, _) = cp
        .call(
            &base,
            Method::POST,
            &format!("/v1/namespaces/org_other/sessions/{session}/commands/messages"),
            &run,
        )
        .await
        .unwrap();
    assert_eq!(status, StatusCode::NOT_FOUND, "another org's session");
    fleet.turns(&session, 1).await;
    let events = fleet.events(&session).await;
    assert_eq!(answers(&events), vec!["pong".to_string()], "{events:?}");
    let inputs: Vec<&serde_json::Value> = events
        .iter()
        .filter(|e| e["type"] == "input.message")
        .collect();
    assert_eq!(inputs.len(), 1, "a retried run admits once");
    let origin = &inputs[0]["data"]["message"]["metadata"]["everruns_origin"];
    assert_eq!(origin["kind"], "agent_trigger", "{origin}");
    let calls = seen.lock().clone();
    assert!(!calls.is_empty());
    for (auth, model) in calls {
        assert_eq!(auth, "Bearer key-of-org-a");
        assert_eq!(model, "acme-large");
    }
}
