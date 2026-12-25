//! Thin terminal clients for a standalone install's existing session API.

use std::collections::BTreeMap;
use std::io::{self, Write};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use clap::Args;
use reqwest::{Client, Method};
use serde_json::{Value, json};

#[derive(Args)]
pub struct ClientOptions {
    /// The standalone install's base URL.
    #[arg(long, env = "AGENTD_URL", default_value = "http://127.0.0.1:7700")]
    url: String,
    /// An install API key; omitted for `serve --dev`.
    #[arg(long, env = "AGENTD_API_KEY")]
    api_key: Option<String>,
    /// Session label, `name=value` (repeatable; include the group label when configured).
    #[arg(long = "label")]
    labels: Vec<String>,
}

fn labels(values: &[String]) -> Result<BTreeMap<String, String>> {
    let mut labels = BTreeMap::new();
    for value in values {
        let (name, label) = value
            .split_once('=')
            .ok_or_else(|| anyhow::anyhow!("label {value:?} must be name=value"))?;
        if name.is_empty() || label.is_empty() {
            bail!("label {value:?} must have a name and value");
        }
        if labels.insert(name.to_owned(), label.to_owned()).is_some() {
            bail!("label {name:?} was given twice");
        }
    }
    Ok(labels)
}

struct InstallClient {
    http: Client,
    url: String,
    api_key: Option<String>,
}

impl InstallClient {
    fn new(options: &ClientOptions) -> Result<Self> {
        let url = options.url.trim_end_matches('/').to_owned();
        anyhow::ensure!(
            url.starts_with("http://") || url.starts_with("https://"),
            "--url must start with http:// or https://"
        );
        Ok(Self {
            http: Client::builder()
                .timeout(Duration::from_secs(610))
                .build()?,
            url,
            api_key: options.api_key.clone(),
        })
    }

    async fn post(&self, path: &str, body: Value) -> Result<Value> {
        let mut request = self
            .http
            .request(Method::POST, format!("{}{path}", self.url));
        if let Some(key) = &self.api_key {
            request = request.bearer_auth(key);
        }
        let response = request.json(&body).send().await?;
        let status = response.status();
        if !status.is_success() {
            let reason = everruns_contracts::http_body::error_text(response).await;
            bail!("agentd answered HTTP {status}: {reason}");
        }
        response
            .json()
            .await
            .context("agentd returned invalid JSON")
    }

    async fn create(&self, agent: &str, options: &ClientOptions) -> Result<String> {
        let created = self
            .post(
                "/v1/sessions",
                json!({ "agent_id": agent, "labels": labels(&options.labels)? }),
            )
            .await?;
        created["id"]
            .as_str()
            .map(str::to_owned)
            .context("agentd did not return a session id")
    }

    async fn say(&self, session: &str, prompt: &str) -> Result<String> {
        let reply = self
            .post(
                &format!("/v1/sessions/{session}/messages?wait=true"),
                json!({ "text": prompt }),
            )
            .await?;
        match reply["status"].as_str() {
            Some("completed") => Ok(answer_text(&reply)),
            Some("failed") => bail!(
                "turn failed: {}",
                reply["error"].as_str().unwrap_or("unknown error")
            ),
            Some("timeout") => bail!(
                "turn is still running in session {session}; inspect it with agentd inspect session {session}"
            ),
            other => bail!("agentd returned unexpected turn status: {other:?}"),
        }
    }
}

fn answer_text(reply: &Value) -> String {
    let mut parts = Vec::new();
    if let Some(messages) = reply["messages"].as_array() {
        for message in messages {
            if message["role"] != "agent" {
                continue;
            }
            if let Some(content) = message["content"].as_array() {
                for part in content {
                    if part["type"] == "text"
                        && let Some(text) = part["text"].as_str()
                    {
                        parts.push(text);
                    }
                }
            }
        }
    }
    parts.join("\n")
}

pub async fn run(agent: &str, prompt: &str, options: ClientOptions) -> Result<()> {
    let prompt = if prompt == "-" {
        let mut text = String::new();
        io::Read::read_to_string(&mut io::stdin(), &mut text)?;
        text
    } else {
        prompt.to_owned()
    };
    anyhow::ensure!(!prompt.trim().is_empty(), "prompt is empty");
    let client = InstallClient::new(&options)?;
    let session = client.create(agent, &options).await?;
    let answer = client.say(&session, &prompt).await?;
    println!("{answer}");
    Ok(())
}

pub async fn chat(agent: &str, options: ClientOptions) -> Result<()> {
    let client = InstallClient::new(&options)?;
    let session = client.create(agent, &options).await?;
    eprintln!("Session {session}. Ctrl-D to leave.");
    let stdin = io::stdin();
    loop {
        print!("> ");
        io::stdout().flush()?;
        let mut prompt = String::new();
        if stdin.read_line(&mut prompt)? == 0 {
            println!();
            break;
        }
        if prompt.trim().is_empty() {
            continue;
        }
        let answer = client.say(&session, &prompt).await?;
        println!("{answer}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_are_parsed_without_silent_overrides() {
        assert_eq!(labels(&["org=one".into()]).unwrap()["org"], "one");
        assert!(labels(&["org".into()]).is_err());
        assert!(labels(&["org=one".into(), "org=two".into()]).is_err());
    }

    #[test]
    fn answer_prints_only_agent_text() {
        let reply = json!({ "messages": [
            { "role": "user", "content": [{ "type": "text", "text": "question" }] },
            { "role": "agent", "content": [{ "type": "text", "text": "answer" }] }
        ] });
        assert_eq!(answer_text(&reply), "answer");
    }

    #[tokio::test]
    async fn one_shot_client_sends_auth_labels_and_waits_for_output() -> Result<()> {
        use axum::http::{HeaderMap, header};
        use axum::routing::post;
        use axum::{Json, Router};

        let auth = |headers: &HeaderMap| {
            assert_eq!(
                headers
                    .get(header::AUTHORIZATION)
                    .and_then(|v| v.to_str().ok()),
                Some("Bearer test-key")
            );
        };
        let app = Router::new()
            .route(
                "/v1/sessions",
                post(
                    move |headers: HeaderMap, Json(body): Json<Value>| async move {
                        auth(&headers);
                        assert_eq!(body["agent_id"], "helper");
                        assert_eq!(body["labels"]["org"], "one");
                        Json(json!({ "id": "session_123" }))
                    },
                ),
            )
            .route(
                "/v1/sessions/session_123/messages",
                post(
                    move |headers: HeaderMap, Json(body): Json<Value>| async move {
                        auth(&headers);
                        assert_eq!(body["text"], "hello");
                        Json(json!({ "status": "completed", "messages": [
                        { "role": "agent", "content": [{ "type": "text", "text": "world" }] }
                    ] }))
                    },
                ),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        let server = tokio::spawn(async move { axum::serve(listener, app).await });
        let options = ClientOptions {
            url: format!("http://{addr}"),
            api_key: Some("test-key".into()),
            labels: vec!["org=one".into()],
        };
        let client = InstallClient::new(&options)?;
        let session = client.create("helper", &options).await?;
        assert_eq!(session, "session_123");
        assert_eq!(client.say(&session, "hello").await?, "world");
        server.abort();
        Ok(())
    }
}
