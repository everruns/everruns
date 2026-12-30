//! Model providers as objects of a namespace, with a key per agent or session.

use super::*;
use reqwest::Method;

const NS: &str = "/v1/namespaces/shop";

/// The status and body of a call inside the namespace.
async fn call(client: &Client, method: Method, path: &str, body: Option<Value>) -> (u16, Value) {
    client.call(method, &format!("{NS}{path}"), body).await
}

async fn put(client: &Client, path: &str, body: Value) -> Value {
    let (status, reply) = call(client, Method::PUT, path, Some(body)).await;
    assert_eq!(status, 200, "PUT {path}: {reply}");
    reply
}

fn agent(name: &str, provider: &str) -> Value {
    json!({
        "name": name,
        "instructions": "Answer.",
        "model": { "provider": provider, "model": "acme-large" }
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn a_provider_is_pushed_apart_from_its_key_and_an_agent_or_session_brings_its_own() {
    let (model_url, seen) = model_api().await;
    let data = tempfile::tempdir().unwrap();
    let host = Arc::new(everruns_agentd::StandardHost::new());
    let served = start(config(data.path(), true, Auth::open()), host)
        .await
        .unwrap();
    let client = Client::new(&served, None);
    client.ready(Method::PUT, NS, json!({})).await;

    let provider = json!({
        "driver": "openai", "secret": "key", "base_url": model_url, "api": "chat_completions",
        "request_options": { "headers": [{ "name": "x-team", "value": "header-value" }] }
    });
    // Its secret comes first, and its driver has to exist.
    let (status, _) = call(
        &client,
        Method::PUT,
        "/providers/Acme",
        Some(provider.clone()),
    )
    .await;
    assert_eq!(status, 400);
    put(
        &client,
        "/secrets/key",
        json!({ "value": { "api_key": "key-of-the-namespace" } }),
    )
    .await;
    let mut unknown = provider.clone();
    unknown["driver"] = json!("nope");
    let (status, _) = call(&client, Method::PUT, "/providers/Acme", Some(unknown)).await;
    assert_eq!(status, 400);

    // The agent may come before its provider, with a warning.
    let pushed = put(&client, "/agents/orders", agent("orders", "Acme")).await;
    assert!(pushed["warnings"][0].as_str().unwrap().contains("acme"));
    put(&client, "/providers/Acme", provider).await;
    let pushed = put(&client, "/agents/orders", agent("orders", "Acme")).await;
    assert_eq!(pushed.get("warnings"), None, "{pushed}");

    let (_, listed) = call(&client, Method::GET, "/providers", None).await;
    assert_eq!(listed["data"][0]["secret"], "key", "{listed}");
    let shown = listed.to_string();
    assert!(shown.contains("x-team") && !shown.contains("header-value"));
    let (status, _) = call(&client, Method::DELETE, "/secrets/key", None).await;
    assert_eq!(status, 409, "a provider still uses it");

    // A custom endpoint on a local address is not asked for its models.
    let (status, models) = call(&client, Method::GET, "/providers/acme/models", None).await;
    assert_eq!((status, &models["supported"]), (200, &json!(false)));

    let ask = async |agent: &str, own_key: Option<&str>| {
        let (status, created) = call(
            &client,
            Method::POST,
            "/sessions",
            Some(json!({ "agent_id": agent })),
        )
        .await;
        assert!((200..300).contains(&status), "{created}");
        let session = format!("/v1/sessions/{}", created["id"].as_str().unwrap());
        if let Some(key) = own_key {
            for (path, body) in [
                ("secrets/own", json!({ "value": key })),
                ("providers/acme", json!({ "secret": "own" })),
            ] {
                let path = format!("{session}/{path}");
                let (status, reply) = client.call(Method::PUT, &path, Some(body)).await;
                assert_eq!(status, 200, "{reply}");
            }
        }
        let (_, waited) = client
            .call(
                Method::POST,
                &format!("{session}/messages?wait=true"),
                Some(json!({ "text": "ping" })),
            )
            .await;
        assert_eq!(waited["status"], "completed", "{waited}");
        seen.lock().last().cloned().unwrap()
    };
    // The key changes; the endpoint, which only the provider has, does not.
    assert_eq!(ask("orders", None).await, "Bearer key-of-the-namespace");
    put(&client, "/agents/returns", agent("returns", "Acme")).await;
    put(
        &client,
        "/secrets/returns-key",
        json!({ "value": "key-of-the-agent" }),
    )
    .await;
    put(
        &client,
        "/agents/returns/providers/acme",
        json!({ "secret": "returns-key" }),
    )
    .await;
    assert_eq!(ask("returns", None).await, "Bearer key-of-the-agent");
    assert_eq!(
        ask("returns", Some("key-of-the-session")).await,
        "Bearer key-of-the-session"
    );
}
