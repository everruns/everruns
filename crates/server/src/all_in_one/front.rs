//! The all-in-one mode's public port: what Caddy does in Compose
//! (`infra/docker-compose`), in process.
//!
//! - The API's paths (`/api`, OAuth, MCP, well-known documents, the agent
//!   documents) and the file service go to the edge router, which serves a
//!   data plane session's calls from the shard and passes every other call to
//!   the API unchanged.
//! - `/health` and `/health/ready` go straight to the API, as Caddy sends
//!   them: the edge answers its own `/health` with a bare `ok`, while callers
//!   of the public one read the API's status and version.
//! - Everything else goes to the console, when it runs; without it, a 404
//!   that says so. The edge's own routes (`/metrics`) are never public.
//! - Every path on a chat hostname (`*.<CHAT_DOMAIN>`) goes to the chat host,
//!   when it runs: those origins never reach the console or the API directly.
//! - `/` asked for as Markdown is the API's `/llms.txt`, as in Compose.

use everruns_contracts::error_causes::WithCauses as _;
use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result};
use axum::Router;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use tower::ServiceExt as _;

/// The largest request a chat hostname takes, as the chat host's own
/// deployments set at their edge (`apps/chat-ui/README.md`).
const CHAT_BODY_LIMIT: usize = 6 * 1024 * 1024;

/// Paths the API (through the edge) serves, by prefix.
const API_PREFIXES: &[&str] = &["/api/", "/oauth/", "/.well-known/", "/api-doc/", "/v1/fsd/"];
/// The API's health checks, answered by the API itself, never the edge.
const HEALTH_PATHS: &[&str] = &["/health", "/health/ready"];
/// Paths the API serves exactly.
const API_PATHS: &[&str] = &[
    "/api",
    "/mcp",
    "/auth.md",
    "/llms.txt",
    "/robots.txt",
    "/sitemap.xml",
];

/// The wait before a stopped Node.js app starts again.
const RESTART_DELAY: Duration = Duration::from_secs(1);

/// Whether the API, not the console, answers `path`.
pub(super) fn is_api(path: &str) -> bool {
    HEALTH_PATHS.contains(&path)
        || API_PATHS.contains(&path)
        || API_PREFIXES.iter().any(|p| path.starts_with(p))
}

#[derive(Clone)]
struct Front {
    edge: Router,
    api: String,
    console: Option<String>,
    /// The chat domain and the chat host's address.
    chat: Option<(String, String)>,
    http: reqwest::Client,
}

/// The public router over the edge's, the API at `api` (its health checks)
/// the console on `console_port` and the chat host (its domain and port).
pub(super) fn router(
    edge: Router,
    api: &str,
    console_port: Option<u16>,
    chat: Option<(String, u16)>,
) -> Router {
    let front = Front {
        edge,
        api: api.trim_end_matches('/').to_owned(),
        console: console_port.map(|port| format!("http://127.0.0.1:{port}")),
        chat: chat.map(|(domain, port)| (domain, format!("http://127.0.0.1:{port}"))),
        http: reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap_or_default(),
    };
    Router::new().fallback(route).with_state(front)
}

async fn route(State(front): State<Front>, mut request: Request) -> Response {
    if let Some((domain, chat)) = &front.chat
        && host(&request).is_some_and(|host| super::chat::is_chat_host(host, domain))
    {
        return to_chat(&front.http, chat, request).await;
    }
    let path = request.uri().path().to_owned();
    if path == "/" && wants_markdown(request.headers()) {
        let uri = match request.uri().query() {
            Some(query) => format!("/llms.txt?{query}"),
            None => "/llms.txt".to_owned(),
        };
        if let Ok(uri) = uri.parse() {
            *request.uri_mut() = uri;
        }
        return to_edge(front.edge, request).await;
    }
    if HEALTH_PATHS.contains(&path.as_str()) {
        return forward(&front.http, &front.api, request).await;
    }
    if is_api(&path) {
        return to_edge(front.edge, request).await;
    }
    // Only API paths reach the edge: its own routes (`/metrics`) are not
    // public, as Caddy never sends them there in Compose.
    match &front.console {
        Some(console) => forward(&front.http, console, request).await,
        None => (
            StatusCode::NOT_FOUND,
            "The console is not running here (it needs Node.js and its files); the API is at /api.",
        )
            .into_response(),
    }
}

/// The host asked for: the Host header, or HTTP/2's authority.
fn host(request: &Request) -> Option<&str> {
    match request.headers().get(header::HOST) {
        Some(host) => host.to_str().ok(),
        None => request.uri().authority().map(|a| a.as_str()),
    }
}

async fn to_chat(http: &reqwest::Client, chat: &str, mut request: Request) -> Response {
    // The name asked for picks the chat, so the caller cannot add another.
    request.headers_mut().remove("x-forwarded-host");
    let declared = request
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok()?.parse::<usize>().ok());
    if declared.is_some_and(|length| length > CHAT_BODY_LIMIT) {
        return StatusCode::PAYLOAD_TOO_LARGE.into_response();
    }
    // A body without a declared length is cut off at the limit.
    let request =
        request.map(|body| Body::new(http_body_util::Limited::new(body, CHAT_BODY_LIMIT)));
    forward(http, chat, request).await
}

async fn to_edge(edge: Router, request: Request) -> Response {
    match edge.oneshot(request).await {
        Ok(response) => response,
        Err(never) => match never {},
    }
}

fn wants_markdown(headers: &HeaderMap) -> bool {
    headers
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|accept| accept.contains("text/markdown"))
}

/// Stream `request` to `base` and its answer back, both ways.
async fn forward(http: &reqwest::Client, base: &str, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    let path = parts
        .uri
        .path_and_query()
        .map_or(parts.uri.path(), |p| p.as_str());
    let mut upstream = http
        .request(parts.method.clone(), format!("{base}{path}"))
        .body(reqwest::Body::wrap_stream(body.into_data_stream()));
    for (name, value) in &parts.headers {
        if !hop_by_hop(name.as_str()) && name != header::HOST {
            upstream = upstream.header(name, value);
        }
    }
    if let Some(host) = parts.headers.get(header::HOST) {
        upstream = upstream
            .header("x-forwarded-host", host)
            .header(header::HOST, host);
    }
    match upstream.send().await {
        Ok(reply) => {
            let status = reply.status();
            let mut headers = HeaderMap::new();
            for (name, value) in reply.headers() {
                if !hop_by_hop(name.as_str()) {
                    headers.append(name.clone(), value.clone());
                }
            }
            let mut response = Response::new(Body::from_stream(reply.bytes_stream()));
            *response.status_mut() = status;
            *response.headers_mut() = headers;
            response
        }
        Err(error) => (
            StatusCode::BAD_GATEWAY,
            format!("{base} did not answer: {error}"),
        )
            .into_response(),
    }
}

fn hop_by_hop(name: &str) -> bool {
    matches!(
        name,
        "connection"
            | "keep-alive"
            | "proxy-authenticate"
            | "proxy-authorization"
            | "te"
            | "trailer"
            | "transfer-encoding"
            | "upgrade"
    )
}

/// A Next.js standalone server (`server.js`), run with `node` on a loopback
/// port, started again when it dies, and stopped with the process.
pub(super) struct NodeApp {
    supervisor: tokio::task::JoinHandle<()>,
}

impl NodeApp {
    /// The console. `None` when `node` is not installed: the API still serves.
    pub fn console(dir: &Path, port: u16, api: &str) -> Result<Option<Self>> {
        let api = api.to_owned();
        Self::start("console", dir, move |command| {
            command
                .env("NODE_ENV", "production")
                .env("PORT", port.to_string())
                .env("HOSTNAME", "127.0.0.1")
                .env("UI_SERVER_API_URL", &api);
        })
    }

    /// The chat host, with `env` as its whole environment.
    pub fn chat(dir: &Path, env: Vec<(String, String)>) -> Result<Option<Self>> {
        Self::start("chat pages", dir, move |command| {
            command.env_clear().envs(env.iter().cloned());
        })
    }

    fn start(
        what: &'static str,
        dir: &Path,
        configure: impl Fn(&mut tokio::process::Command) + Send + 'static,
    ) -> Result<Option<Self>> {
        let Some(node) = find_node() else {
            tracing::warn!("the {what} needs Node.js (`node` on PATH); serving without it");
            return Ok(None);
        };
        let mut command = tokio::process::Command::new(node);
        command.arg("server.js").current_dir(dir).kill_on_drop(true);
        configure(&mut command);
        let mut child = command
            .spawn()
            .with_context(|| format!("start the {what} in {}", dir.display()))?;
        tracing::info!(dir = %dir.display(), "{what} started");
        let supervisor = tokio::spawn(async move {
            loop {
                let status = child.wait().await;
                tracing::warn!(?status, "the {what} stopped; starting it again");
                loop {
                    tokio::time::sleep(RESTART_DELAY).await;
                    match command.spawn() {
                        Ok(next) => {
                            child = next;
                            break;
                        }
                        Err(error) => {
                            tracing::warn!(error = %error.with_causes(), "the {what} did not start")
                        }
                    }
                }
            }
        });
        Ok(Some(Self { supervisor }))
    }
}

impl Drop for NodeApp {
    fn drop(&mut self) {
        // Dropping the task's child kills it (`kill_on_drop`).
        self.supervisor.abort();
    }
}

fn find_node() -> Option<std::path::PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join("node"))
        .find(|candidate| candidate.is_file())
}
