//! The HTTP client of every command that talks to a running server.
//!
//! Decision: commands print the server's own reason. The server says what is
//! wrong; the client adds only
//! what the server cannot know, such as that nothing is listening there or
//! that no key was given. The server answers plain text, which is shown as it
//! is; a problem document's `detail` and `hint` are read when there is one.

use std::time::Duration;

use anyhow::Result;
use clap::Args;
use reqwest::{Method, RequestBuilder, StatusCode};
use serde_json::Value;

use super::output::Failure;

#[derive(Args, Clone, Debug)]
pub struct Connection {
    /// Server address
    #[arg(
        long,
        global = true,
        env = "AGENTD_URL",
        default_value = "http://127.0.0.1:7700",
        help_heading = "Server"
    )]
    pub(super) url: String,
    /// API key's secret. Not needed for `serve --dev`
    #[arg(
        long,
        global = true,
        env = "AGENTD_API_KEY",
        hide_env_values = true,
        help_heading = "Server"
    )]
    pub(super) api_key: Option<String>,
}

pub struct Client {
    http: reqwest::Client,
    url: String,
    api_key: Option<String>,
}

impl Client {
    pub fn new(options: &Connection) -> Result<Self> {
        let url = options.url.trim_end_matches('/').to_owned();
        if !url.starts_with("http://") && !url.starts_with("https://") {
            return Err(
                Failure::new("invalid_url", format!("{url:?} is not a server address"))
                    .hint("--url (or AGENTD_URL) must start with http:// or https://")
                    .into(),
            );
        }
        Ok(Self {
            // The read timeout also ends a stream that went silent: the
            // server sends a keep-alive every 10 seconds.
            http: reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(10))
                .read_timeout(Duration::from_secs(120))
                .build()?,
            url,
            // An empty variable (Compose's `${X:-}`) means unset.
            api_key: options.api_key.clone().filter(|key| !key.is_empty()),
        })
    }

    /// Send a request and return the answer, or the server's reason.
    pub async fn open(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
    ) -> Result<reqwest::Response> {
        let mut request: RequestBuilder = self.http.request(method, format!("{}{path}", self.url));
        if let Some(key) = &self.api_key {
            request = request.bearer_auth(key);
        }
        if let Some(body) = body {
            request = request.json(body);
        }
        let response = request.send().await.map_err(|e| self.unreachable(&e))?;
        if response.status().is_success() {
            return Ok(response);
        }
        let status = response.status();
        let text = everruns_contracts::http_body::error_text(response).await;
        Err(self.refused(status, &text).into())
    }

    /// [`Self::open`], read as JSON. An empty answer reads as null.
    pub async fn call(&self, method: Method, path: &str, body: Option<&Value>) -> Result<Value> {
        let response = self.open(method, path, body).await?;
        let bytes = response.bytes().await.map_err(|e| self.unreachable(&e))?;
        if bytes.is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_slice(&bytes).map_err(|_| {
            Failure::new(
                "unexpected_answer",
                format!("{} did not answer with JSON", self.url),
            )
            .hint("Check that --url (or AGENTD_URL) is an agentd server")
            .into()
        })
    }

    pub async fn get(&self, path: &str) -> Result<Value> {
        self.call(Method::GET, path, None).await
    }

    fn unreachable(&self, error: &reqwest::Error) -> Failure {
        if error.is_timeout() {
            return Failure::new(
                "timeout",
                format!("agentd at {} did not answer in time", self.url),
            )
            .hint("Check the server with `agentd inspect shards`");
        }
        let local = ["127.0.0.1", "localhost", "[::1]"]
            .iter()
            .any(|host| self.url.contains(host));
        let hint = if local {
            "Start it with `agentd serve --dev`, or set --url (AGENTD_URL) to a running server"
        } else {
            "Check --url (AGENTD_URL) and that the server is running"
        };
        // The cause (refused, DNS, TLS) is at the bottom of the chain.
        let mut cause: &dyn std::error::Error = error;
        while let Some(next) = cause.source() {
            cause = next;
        }
        Failure::new(
            "unreachable",
            format!("cannot reach agentd at {}: {cause}", self.url),
        )
        .hint(hint)
    }

    /// The server's reason, out of its problem document.
    fn refused(&self, status: StatusCode, text: &str) -> Failure {
        let body: Value = serde_json::from_str(text).unwrap_or_default();
        let field = |name: &str| body[name].as_str().map(str::to_owned);
        let message = field("detail")
            .or_else(|| field("message"))
            .or_else(|| field("error"))
            .or_else(|| (!text.trim().is_empty()).then(|| text.trim().to_owned()))
            .unwrap_or_else(|| format!("agentd answered HTTP {status}"));
        let hint = field("hint").or_else(|| {
            body["allowed_actions"]
                .as_array()?
                .iter()
                .find_map(|action| action["hint"].as_str())
                .map(str::to_owned)
        });
        let hint = hint.or_else(|| {
            (status == StatusCode::UNAUTHORIZED).then(|| match self.api_key {
                Some(_) => "Check --api-key (AGENTD_API_KEY). Send only the secret, without its `id:` prefix".into(),
                None => "Set AGENTD_API_KEY to the secret of one of the server's API keys".into(),
            })
        });
        Failure {
            code: field("code").unwrap_or_else(|| "refused".into()),
            message,
            hint,
            status: Some(status.as_u16()),
        }
    }
}

/// `value` as one path segment.
pub fn segment(value: &str) -> Result<String> {
    // A client resolves dot segments before sending, encoded ones too, so
    // such a name would address another resource.
    if matches!(value, "" | "." | "..") {
        return Err(Failure::new("invalid_name", format!("{value:?} is not a name")).into());
    }
    let mut out = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    Ok(out)
}

/// A session id as typed, checked before it becomes part of a path.
pub fn session_id(value: &str) -> Result<String> {
    match everruns::SessionId::parse(value) {
        Ok(id) => Ok(id.to_string()),
        Err(_) => Err(
            Failure::new("invalid_session", format!("{value:?} is not a session ID"))
                .hint("They look like session_01a2b9...")
                .into(),
        ),
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    pub fn connect(url: &str, api_key: Option<&str>) -> Client {
        Client::new(&Connection {
            url: url.into(),
            api_key: api_key.map(str::to_owned),
        })
        .unwrap()
    }

    #[test]
    fn a_refusal_shows_the_servers_reason_in_every_shape_it_comes_in() {
        let client = connect("http://127.0.0.1:7700", None);
        let failure = client.refused(
            StatusCode::BAD_REQUEST,
            r#"{"code":"invalid_agent","detail":"agent: unknown field `modle`","hint":"fix"}"#,
        );
        assert_eq!(failure.code, "invalid_agent");
        assert_eq!(failure.message, "agent: unknown field `modle`");
        assert_eq!(failure.hint.as_deref(), Some("fix"));
        // A server from before the problem documents.
        let failure = client.refused(StatusCode::BAD_REQUEST, "agent: bad model");
        assert_eq!(failure.message, "agent: bad model");
        let failure = client.refused(StatusCode::BAD_GATEWAY, "");
        assert!(failure.message.contains("502"));
        let failure = client.refused(StatusCode::UNAUTHORIZED, "send an API key");
        assert!(failure.hint.unwrap().contains("AGENTD_API_KEY"));
    }

    #[tokio::test]
    async fn nothing_listening_says_how_to_start_the_server() {
        // Bound and dropped, so the port is free.
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let client = connect(&format!("http://127.0.0.1:{port}"), None);
        let failure = Failure::of(&client.get("/v1/agents").await.unwrap_err());
        assert_eq!(failure.code, "unreachable");
        assert!(failure.hint.unwrap().contains("agentd serve --dev"));
    }

    #[test]
    fn path_segments_cannot_leave_their_place() {
        assert_eq!(segment("llm:my key").unwrap(), "llm%3Amy%20key");
        assert_eq!(segment("a/../b").unwrap(), "a%2F..%2Fb");
        assert!(segment("..").is_err() && segment("").is_err());
        assert!(session_id("../agents").is_err());
    }
}
