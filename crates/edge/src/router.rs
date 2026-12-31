//! The Everruns platform edge router (`everruns-edge`): one public URL for the Everruns API while
//! some orgs run on a data plane (design.md, step 8).
//!
//! Decisions:
//! - The proxy in front (Caddy locally) sends `/v1/sessions` and
//!   `/v1/workspaces` and below to the edge, and everything else straight
//!   to the control plane: only session calls (and a session's workspace,
//!   which has the session's id) can belong to a data plane.
//! - A session's record (get, update, delete, archive, pin, cost, budgets,
//!   resolved model, participants, slash commands, run requests, and the
//!   list and create calls) always goes to the control plane,
//!   which keeps the record of every session, a data plane's too. The rest
//!   of a session's calls go to the data plane when the session is there.
//! - The edge finds the caller's org token itself, so the console and the
//!   CLI need no token code: an explicit one (the `X-Everruns-Org-Token`
//!   header, the `everruns_org_token` cookie, or a bearer org token), or by
//!   exchanging the caller's own credential at the control plane's
//!   `POST /v1/platform/auth/token`. Exchanged tokens are cached by a hash of the
//!   credential and refreshed before they expire; "this org is not on a
//!   data plane" is cached for a minute. While the control plane is down a
//!   cached token keeps working until it expires.
//! - A shard never sees the caller's own credential: the edge replaces it
//!   with the org token, and agentd checks that token as it would from
//!   any client (signature, data plane, the session's org).
//! - The edge is an ordinary client of agentd's public session API, over
//!   HTTP: it knows one agentd URL, not the fleet's shards, so it works in
//!   front of any agentd install that accepts the controller's namespace
//!   tokens (`install_auth.rs`).
//! - A session the data plane does not know (made before its org moved) is
//!   the control plane's; that answer is cached for half a minute.
//! - The CLI's command transport (`POST /v1/commands/{name}`) is routed the
//!   same way for a session's running calls (`edge_commands.rs`).

use std::num::NonZeroUsize;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::Router;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use everruns_contracts::session_commands::{self, Plane};
use everruns_contracts::typed_id::SessionId;
use parking_lot::Mutex;
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::commands as edge_commands;
use agentd::org_token::OrgTokens;
use everruns_agentd as agentd;
use lru::LruCache;

/// How long "not on a data plane" is believed.
const NOT_V2_FOR: Duration = Duration::from_secs(60);
/// How long "the data plane does not know this session" is believed.
const UNKNOWN_FOR: Duration = Duration::from_secs(30);
/// Maximum exchanged tokens and unknown-session lookups kept by one edge.
const CACHE: usize = 10_000;

fn cache_capacity() -> NonZeroUsize {
    NonZeroUsize::new(CACHE).unwrap_or(NonZeroUsize::MIN)
}

pub struct Edge {
    /// agentd's public API, without a trailing slash.
    agentd: String,
    control_plane: String,
    /// The path prefix the API is served under (`/api` behind the local
    /// proxy, empty in production), kept on calls to the control plane and
    /// dropped on calls to the data plane.
    prefix: String,
    http: reqwest::Client,
    tokens: Arc<OrgTokens>,
    exchanged: Mutex<LruCache<[u8; 32], Exchanged>>,
    /// Sessions agentd did not show a caller, by session and a hash of the
    /// caller's org token: one org's probe never hides a session from another.
    unknown: Mutex<LruCache<(SessionId, [u8; 32]), Instant>>,
    /// Requests by route, for the bench.
    pub routed: agentd::prom::Counters,
}

#[derive(Clone)]
enum Exchanged {
    Token {
        token: String,
        /// Unix seconds.
        expires: i64,
        /// When to fetch a fresh one.
        refresh: i64,
    },
    NotV2 {
        until: Instant,
    },
}

/// Where a request goes.
#[derive(Debug, PartialEq, Eq)]
enum Route {
    ControlPlane,
    /// A session's data call: the data plane if the session is there.
    Session(SessionId),
}

// The public Platform API keeps its namespace through the edge. Only the
// downstream gateway uses the native session API shared with standalone agentd.
fn native_path(path: &str) -> std::borrow::Cow<'_, str> {
    match path.strip_prefix("/v1/platform/") {
        Some(rest) => format!("/v1/{rest}").into(),
        None => path.into(),
    }
}

fn route(path: &str) -> Route {
    if !path.starts_with("/v1/platform/") {
        return Route::ControlPlane;
    }
    let path = native_path(path);
    let parts: Vec<&str> = path.trim_matches('/').split('/').collect();
    match parts.as_slice() {
        // A session's Memory lives in the control plane (`memory.rs`), which
        // serves its files as it does for every session; the shard lists
        // only where it hangs.
        ["v1", "sessions", _, "fs", rest @ ..] if memory_file(rest) => Route::ControlPlane,
        // Which plane serves a session route is declared once, in the
        // contracts' session route table; the server's API and the shard's
        // gateway are both checked against it.
        ["v1", "sessions", _, "messages", _, call, ..]
            if session_commands::MESSAGE_RECORD_ROUTES.contains(call) =>
        {
            Route::ControlPlane
        }
        ["v1", "sessions", id, first, ..] if session_commands::plane(first) != Plane::Record => {
            match SessionId::parse(id) {
                Ok(id) => Route::Session(id),
                Err(_) => Route::ControlPlane,
            }
        }
        // A session's workspace has the session's id; the workspace record
        // (get, rename, archive) stays with the control plane.
        ["v1", "workspaces", id, "fs", ..] => match agentd::gateway_fs::session_of(id) {
            Ok(id) => Route::Session(id),
            Err(_) => Route::ControlPlane,
        },
        _ => Route::ControlPlane,
    }
}

/// Whether the file API path after `fs/` names a Memory file: `/memory`
/// or below, also as `/workspace/memory` and through the download and
/// preview actions.
fn memory_file(rest: &[&str]) -> bool {
    let rest = match rest {
        ["_", "download" | "preview", rest @ ..] => rest,
        rest => rest,
    };
    let rest = match rest {
        ["workspace", rest @ ..] => rest,
        rest => rest,
    };
    rest.first() == Some(&"memory")
}

impl Edge {
    /// An edge in front of the agentd at `agentd`, passing control plane
    /// calls to `control_plane` and checking org tokens with `tokens`.
    pub fn new(agentd: &str, control_plane: &str, tokens: Arc<OrgTokens>) -> Arc<Self> {
        Self::with_prefix(agentd, control_plane, tokens, "")
    }

    /// [`Edge::new`] for an API served under `prefix` (such as `/api`).
    pub fn with_prefix(
        agentd: &str,
        control_plane: &str,
        tokens: Arc<OrgTokens>,
        prefix: &str,
    ) -> Arc<Self> {
        Arc::new(Self {
            agentd: agentd.trim_end_matches('/').to_owned(),
            control_plane: control_plane.trim_end_matches('/').to_owned(),
            prefix: prefix.trim_end_matches('/').to_owned(),
            http: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .unwrap_or_default(),
            tokens,
            exchanged: Mutex::new(LruCache::new(cache_capacity())),
            unknown: Mutex::new(LruCache::new(cache_capacity())),
            routed: Default::default(),
        })
    }

    pub fn router(self: &Arc<Self>) -> Router {
        Router::new()
            .route("/health", axum::routing::get(|| async { "ok" }))
            .route("/metrics", axum::routing::get(metrics))
            .fallback(handle)
            .with_state(self.clone())
    }

    /// The caller's org token from its own credential, or None when the
    /// caller's org is not on a data plane (or the caller is not signed in:
    /// the control plane says so in its own words).
    async fn exchanged_token(&self, headers: &HeaderMap) -> Option<String> {
        let key = credential_key(headers);
        let now = chrono::Utc::now().timestamp();
        let cached = self.exchanged.lock().get(&key).cloned();
        match &cached {
            Some(Exchanged::NotV2 { until }) if Instant::now() < *until => return None,
            Some(Exchanged::Token { token, refresh, .. }) if now < *refresh => {
                return Some(token.clone());
            }
            _ => {}
        }
        match self.exchange(headers).await {
            Ok(fresh) => {
                let token = match &fresh {
                    Exchanged::Token { token, .. } => Some(token.clone()),
                    Exchanged::NotV2 { .. } => None,
                };
                self.exchanged.lock().put(key, fresh);
                token
            }
            // The control plane did not answer: a token that has not
            // expired yet still works.
            Err(()) => match cached {
                Some(Exchanged::Token { token, expires, .. }) if now < expires => Some(token),
                _ => None,
            },
        }
    }

    /// Exchange the caller's credential. `Err` when the control plane did
    /// not answer; a refusal is `Ok(NotV2)` only for "not on a data plane".
    async fn exchange(&self, headers: &HeaderMap) -> Result<Exchanged, ()> {
        let mut request = self
            .http
            .post(format!(
                "{}{}/v1/platform/auth/token",
                self.control_plane, self.prefix
            ))
            .header(header::CONTENT_TYPE, "application/json")
            .body("{}")
            .timeout(Duration::from_secs(5));
        for name in [header::AUTHORIZATION, header::COOKIE] {
            for value in headers.get_all(&name) {
                request = request.header(&name, value);
            }
        }
        if let Some(org) = headers.get("x-org-id") {
            request = request.header("x-org-id", org);
        }
        let reply = request.send().await.map_err(|_| ())?;
        match reply.status() {
            StatusCode::OK => {
                let body: serde_json::Value = reply.json().await.map_err(|_| ())?;
                let token = body["token"].as_str().ok_or(())?.to_owned();
                let expires = body["expires_at_unix"].as_i64().ok_or(())?;
                let now = chrono::Utc::now().timestamp();
                // Fetch again a minute before expiry, or halfway through a
                // short life.
                let refresh = expires - ((expires - now) / 2).min(60);
                self.routed.inc(&[("exchange", "token")]);
                Ok(Exchanged::Token {
                    token,
                    expires,
                    refresh,
                })
            }
            StatusCode::CONFLICT => {
                self.routed.inc(&[("exchange", "not_v2")]);
                Ok(Exchanged::NotV2 {
                    until: Instant::now() + NOT_V2_FOR,
                })
            }
            // Not signed in, or no such org: not cached, and the control
            // plane answers the call itself.
            status if status.is_client_error() => Ok(Exchanged::NotV2 {
                until: Instant::now(),
            }),
            _ => Err(()),
        }
    }

    /// Whether agentd holds `session` for the org `token` names.
    async fn on_data_plane(&self, session: SessionId, token: &str) -> Result<bool, Response> {
        let key = (session, Sha256::digest(token.as_bytes()).into());
        if self
            .unknown
            .lock()
            .get(&key)
            .is_some_and(|at| at.elapsed() < UNKNOWN_FOR)
        {
            return Ok(false);
        }
        let reply = self
            .http
            .get(format!("{}/v1/sessions/{session}", self.agentd))
            .bearer_auth(token)
            .timeout(Duration::from_secs(10))
            .send()
            .await
            .map_err(|error| {
                (
                    StatusCode::SERVICE_UNAVAILABLE,
                    format!("the data plane did not answer: {error}"),
                )
                    .into_response()
            })?;
        match reply.status() {
            status if status.is_success() => Ok(true),
            StatusCode::NOT_FOUND => {
                self.unknown.lock().put(key, Instant::now());
                Ok(false)
            }
            status => {
                // agentd's answer as it is, which says what the caller can do.
                let kind = reply.headers().get(header::CONTENT_TYPE).cloned();
                let mut answer = (
                    if status.is_server_error() {
                        StatusCode::SERVICE_UNAVAILABLE
                    } else {
                        status
                    },
                    reply.text().await.unwrap_or_default(),
                )
                    .into_response();
                if let Some(kind) = kind {
                    answer.headers_mut().insert(header::CONTENT_TYPE, kind);
                }
                Err(answer)
            }
        }
    }

    /// Pass `request` to the control plane as it came.
    async fn to_control_plane(&self, request: Request) -> Response {
        self.routed.inc(&[("route", "control_plane")]);
        self.proxy(&self.control_plane, request, "the control plane")
            .await
    }

    /// Pass `request` on to `base`, streaming both ways.
    async fn proxy(&self, base: &str, request: Request, who: &str) -> Response {
        let (parts, body) = request.into_parts();
        let path = parts
            .uri
            .path_and_query()
            .map_or(parts.uri.path(), |p| p.as_str());
        let mut upstream = self
            .http
            .request(parts.method.clone(), format!("{base}{path}"))
            .body(reqwest::Body::wrap_stream(body.into_data_stream()));
        for (name, value) in &parts.headers {
            if !hop_by_hop(name) && name != header::HOST {
                upstream = upstream.header(name, value);
            }
        }
        if !parts.headers.contains_key("x-forwarded-host")
            && let Some(host) = parts.headers.get(header::HOST)
        {
            upstream = upstream.header("x-forwarded-host", host);
        }
        match upstream.send().await {
            Ok(reply) => {
                let status = reply.status();
                let mut headers = HeaderMap::new();
                for (name, value) in reply.headers() {
                    if !hop_by_hop(name) {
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
                format!("{who} did not answer: {error}"),
            )
                .into_response(),
        }
    }

    /// Serve `request` from the data plane, as the org `token` names.
    // THREAT[TM-TENANT-028]: caller credentials never cross into native gateways.
    async fn to_data_plane(&self, mut request: Request, token: &str) -> Response {
        self.routed.inc(&[("route", "data_plane")]);
        let headers = request.headers_mut();
        headers.remove(header::COOKIE);
        headers.remove(agentd::org_token::HEADER);
        let Ok(value) = HeaderValue::from_str(&format!("Bearer {token}")) else {
            return (StatusCode::BAD_GATEWAY, "unusable org token").into_response();
        };
        headers.insert(header::AUTHORIZATION, value);
        if !self.prefix.is_empty() {
            let unprefixed = request
                .uri()
                .path_and_query()
                .map(|p| p.as_str())
                .and_then(|p| p.strip_prefix(self.prefix.as_str()))
                .and_then(|p| p.parse::<axum::http::Uri>().ok());
            if let Some(uri) = unprefixed {
                *request.uri_mut() = uri;
            }
        }
        let native = native_path(
            request
                .uri()
                .path_and_query()
                .map(|p| p.as_str())
                .unwrap_or("/"),
        );
        let uri = native.parse::<axum::http::Uri>();
        if let Ok(uri) = uri {
            *request.uri_mut() = uri;
        }
        self.proxy(&self.agentd, request, "the data plane").await
    }
}

async fn handle(State(edge): State<Arc<Edge>>, mut request: Request) -> Response {
    use everruns_contracts::platform_api::{LEGACY_DEPRECATION, MIGRATION_GUIDE};
    let path = request.uri().path();
    let path = path.strip_prefix(edge.prefix.as_str()).unwrap_or(path);
    let legacy = ["sessions", "commands", "workspaces"].iter().any(|root| {
        let base = format!("/v1/{root}");
        path == base
            || path
                .strip_prefix(&base)
                .is_some_and(|tail| tail.starts_with('/'))
    });
    if !legacy {
        return handle_canonical(State(edge), request).await;
    }
    let suffix = request
        .uri()
        .path_and_query()
        .map(|uri| uri.as_str())
        .unwrap_or(path);
    let suffix = suffix.strip_prefix(edge.prefix.as_str()).unwrap_or(suffix);
    let successor = format!(
        "{}/v1/platform/{}",
        edge.prefix,
        suffix.trim_start_matches("/v1/")
    );
    if let Ok(uri) = successor.parse() {
        *request.uri_mut() = uri;
    }
    let mut response = handle_canonical(State(edge), request).await;
    response
        .headers_mut()
        .insert("deprecation", HeaderValue::from_static(LEGACY_DEPRECATION));
    if let Ok(link) = HeaderValue::from_str(&format!(
        "<{successor}>; rel=\"successor-version\", <{MIGRATION_GUIDE}>; rel=\"deprecation\"; type=\"text/html\""
    )) {
        response.headers_mut().append(header::LINK, link);
    }
    response
}

async fn handle_canonical(State(edge): State<Arc<Edge>>, request: Request) -> Response {
    let path = request.uri().path();
    let path = path.strip_prefix(edge.prefix.as_str()).unwrap_or(path);
    if let Some(name) = path.strip_prefix("/v1/platform/commands/")
        && request.method() == Method::POST
        && edge_commands::is_session_command(name)
    {
        let name = name.to_owned();
        return edge.command(name, request).await;
    }
    let Route::Session(session) = route(path) else {
        return edge.to_control_plane(request).await;
    };
    let token = match edge.token_for(request.headers()).await {
        Ok(Some(token)) => token,
        Ok(None) => return edge.to_control_plane(request).await,
        Err(refused) => return refused,
    };
    match edge.on_data_plane(session, &token).await {
        Ok(true) => {}
        Ok(false) => return edge.to_control_plane(request).await,
        Err(response) => return response,
    }
    // A message that refers to uploads goes through the control plane,
    // which keeps them and copies them into the session's files first
    // (`gateway_input.rs`); every other message goes straight to the shard.
    let request = if request.method() == Method::POST && is_messages(path) {
        let (parts, body) = request.into_parts();
        let Ok(bytes) = axum::body::to_bytes(body, agentd::gateway::max_request_bytes()).await
        else {
            return (StatusCode::PAYLOAD_TOO_LARGE, "message too large").into_response();
        };
        let uploads = refers_to_uploads(&bytes);
        let request = Request::from_parts(parts, Body::from(bytes));
        if uploads {
            return edge.to_control_plane(request).await;
        }
        request
    } else {
        request
    };
    edge.to_data_plane(request, &token).await
}

/// `/v1/sessions/{id}/messages`.
fn is_messages(path: &str) -> bool {
    let path = native_path(path);
    matches!(
        path.trim_matches('/')
            .split('/')
            .collect::<Vec<_>>()
            .as_slice(),
        ["v1", "sessions", _, "messages"]
    )
}

/// Whether a message body (`{"message": {"content": [...]}}`) refers to
/// an upload (an `image_file` or `file` part).
fn refers_to_uploads(body: &[u8]) -> bool {
    let Ok(value) = serde_json::from_slice::<Value>(body) else {
        return false;
    };
    message_refers_to_uploads(&value["message"])
}

fn command_refers_to_uploads(name: &str, envelope: &Value) -> bool {
    name == "create_message" && message_refers_to_uploads(&envelope["params"]["message"])
}

fn message_refers_to_uploads(message: &Value) -> bool {
    message["content"].as_array().is_some_and(|parts| {
        parts
            .iter()
            .any(|part| matches!(part["type"].as_str(), Some("image_file" | "file")))
    })
}

impl Edge {
    /// The org token for a caller's call: the one it sent, checked, or its
    /// credential's exchanged one; None when its org is not on a data plane.
    #[allow(clippy::result_large_err)] // the Err is the caller's HTTP response
    async fn token_for(&self, headers: &HeaderMap) -> Result<Option<String>, Response> {
        match explicit(headers) {
            // An org token the caller sent is checked here: an expired or
            // forged one is refused, never swapped for another credential's.
            Some(token) => match self.tokens.verify(token).await {
                Ok(_) => Ok(Some(token.to_owned())),
                Err(error) => Err(error.into_response()),
            },
            None => Ok(self.exchanged_token(headers).await),
        }
    }

    /// `POST /v1/commands/{name}` for a session command (`edge_commands.rs`):
    /// the data plane's call in the command's envelope when the session is
    /// there, the control plane's answer otherwise.
    async fn command(&self, name: String, request: Request) -> Response {
        let (parts, body) = request.into_parts();
        let Ok(bytes) = axum::body::to_bytes(body, edge_commands::MAX_BODY).await else {
            return (StatusCode::PAYLOAD_TOO_LARGE, "command body too large").into_response();
        };
        let envelope: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        // The shard cannot read uploads until the control plane stages them.
        // The command transport nests the message under params, so the
        // direct message route's upload check does not cover this path.
        if command_refers_to_uploads(&name, &envelope) {
            return self
                .to_control_plane(Request::from_parts(parts, Body::from(bytes)))
                .await;
        }
        let key = parts
            .headers
            .get("idempotency-key")
            .and_then(|v| v.to_str().ok());
        let target = match edge_commands::translate(&name, &envelope, key) {
            None => None,
            Some(call) => match self.token_for(&parts.headers).await {
                Err(refused) => return refused,
                Ok(None) => None,
                Ok(Some(token)) => match self.on_data_plane(call.session, &token).await {
                    Ok(true) => Some((call, token)),
                    Ok(false) => None,
                    Err(response) => return response,
                },
            },
        };
        let Some((call, token)) = target else {
            return self
                .to_control_plane(Request::from_parts(parts, Body::from(bytes)))
                .await;
        };
        let mut forwarded = Request::new(Body::from(
            call.body.map(|body| body.to_string()).unwrap_or_default(),
        ));
        *forwarded.method_mut() = call.method;
        let Ok(uri) = call.path_and_query.parse() else {
            return (StatusCode::BAD_REQUEST, "unusable command params").into_response();
        };
        *forwarded.uri_mut() = uri;
        for (name, value) in &parts.headers {
            if !hop_by_hop(name)
                && name != header::HOST
                && name != header::CONTENT_LENGTH
                && name != header::CONTENT_TYPE
            {
                forwarded.headers_mut().append(name.clone(), value.clone());
            }
        }
        forwarded.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        );
        let (answer, body) = self.to_data_plane(forwarded, &token).await.into_parts();
        if !answer.status.is_success() {
            return Response::from_parts(answer, body);
        }
        let Ok(bytes) = axum::body::to_bytes(body, edge_commands::MAX_BODY).await else {
            return (
                StatusCode::BAD_GATEWAY,
                "the data plane's answer was too large",
            )
                .into_response();
        };
        let output = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        axum::Json(edge_commands::answer(&name, &envelope, output)).into_response()
    }
}

async fn metrics(State(edge): State<Arc<Edge>>) -> String {
    let mut w = agentd::prom::Writer::new(&[]);
    w.counters(
        "everruns_edge_requests_total",
        "Requests by where the edge sent them, and token exchanges by answer.",
        &edge.routed,
    );
    w.out
}

/// An org token the caller sent itself.
fn explicit(headers: &HeaderMap) -> Option<&str> {
    let token = agentd::org_token::bearer(headers)?;
    // An API key, a console session token or another issuer's JWT is not one.
    agentd::org_token::looks_like_org_token(token).then_some(token)
}

/// What identifies a caller's credential, hashed: the token exchange
/// depends on nothing else.
fn credential_key(headers: &HeaderMap) -> [u8; 32] {
    let mut hash = Sha256::new();
    for name in [header::AUTHORIZATION, header::COOKIE] {
        for value in headers.get_all(&name) {
            hash.update(value.as_bytes());
            hash.update([0]);
        }
        hash.update([1]);
    }
    if let Some(org) = headers.get("x-org-id") {
        hash.update(org.as_bytes());
    }
    hash.finalize().into()
}

fn hop_by_hop(name: &HeaderName) -> bool {
    matches!(
        name.as_str(),
        "connection"
            | "keep-alive"
            | "proxy-authenticate"
            | "proxy-authorization"
            | "te"
            | "trailer"
            | "transfer-encoding"
            | "upgrade"
            | "content-length"
    )
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU8, Ordering};

    #[tokio::test]
    async fn a_failed_lookup_is_not_cached_as_a_missing_session() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let state = Arc::new(AtomicU8::new(0));
        let reply_state = state.clone();
        let app = Router::new().route(
            "/v1/sessions/{session}",
            axum::routing::get(move |headers: HeaderMap| {
                let reply_state = reply_state.clone();
                async move {
                    // The caller's org token reaches agentd as the bearer.
                    assert_eq!(headers[header::AUTHORIZATION], "Bearer org-a");
                    match reply_state.load(Ordering::Relaxed) {
                        0 => StatusCode::SERVICE_UNAVAILABLE.into_response(),
                        1 => StatusCode::NOT_FOUND.into_response(),
                        2 => axum::Json(serde_json::json!({ "id": "s" })).into_response(),
                        _ => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
                    }
                }
            }),
        );
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let edge = Edge::new(
            &format!("http://{addr}"),
            "http://127.0.0.1:9",
            Arc::new(OrgTokens::new(None, None)),
        );

        let session = SessionId::new();
        assert_eq!(
            edge.on_data_plane(session, "org-a")
                .await
                .unwrap_err()
                .status(),
            StatusCode::SERVICE_UNAVAILABLE
        );
        assert_eq!(edge.unknown.lock().len(), 0);
        state.store(3, Ordering::Relaxed);
        assert_eq!(
            edge.on_data_plane(session, "org-a")
                .await
                .unwrap_err()
                .status(),
            StatusCode::SERVICE_UNAVAILABLE
        );
        state.store(2, Ordering::Relaxed);
        assert!(edge.on_data_plane(session, "org-a").await.unwrap());

        let missing = SessionId::new();
        state.store(1, Ordering::Relaxed);
        assert!(!edge.on_data_plane(missing, "org-a").await.unwrap());
        assert_eq!(edge.unknown.lock().len(), 1);
        state.store(2, Ordering::Relaxed);
        assert!(!edge.on_data_plane(missing, "org-a").await.unwrap());
        // Another org's "missing" is its own: it never hides the session
        // from the org that holds it.
        let key = (missing, Sha256::digest(b"org-b").into());
        edge.unknown.lock().put(key, Instant::now());
        assert!(
            !edge
                .unknown
                .lock()
                .contains(&(missing, Sha256::digest(b"org-c").into()))
        );
    }

    #[test]
    fn only_a_message_that_refers_to_uploads_goes_through_the_control_plane() {
        let id = SessionId::new();
        assert!(is_messages(&format!("/v1/platform/sessions/{id}/messages")));
        assert!(!is_messages(&format!(
            "/v1/platform/sessions/{id}/messages/x/feedback"
        )));
        let body = |parts: serde_json::Value| {
            serde_json::to_vec(&serde_json::json!({ "message": { "content": parts } })).unwrap()
        };
        assert!(refers_to_uploads(&body(serde_json::json!([
            { "type": "text", "text": "see" },
            { "type": "image_file", "image_id": "img_1" },
        ]))));
        assert!(refers_to_uploads(&body(
            serde_json::json!([{ "type": "file", "file_id": "file_1" }])
        )));
        assert!(!refers_to_uploads(&body(serde_json::json!([
            { "type": "text", "text": "hi" },
            { "type": "image", "base64": "AA==" },
        ]))));
        assert!(!refers_to_uploads(b"{\"text\": \"hi\"}"));
        assert!(!refers_to_uploads(b"not json"));
    }

    #[test]
    fn command_messages_with_uploads_need_control_plane_staging() {
        let envelope = |parts| {
            serde_json::json!({
                "params": {
                    "session_id": SessionId::new().to_string(),
                    "message": { "role": "user", "content": parts }
                }
            })
        };
        assert!(command_refers_to_uploads(
            "create_message",
            &envelope(serde_json::json!([{ "type": "image_file", "image_id": "img_1" }]))
        ));
        assert!(command_refers_to_uploads(
            "create_message",
            &envelope(serde_json::json!([{ "type": "file", "file_id": "file_1" }]))
        ));
        assert!(!command_refers_to_uploads(
            "create_message",
            &envelope(serde_json::json!([{ "type": "text", "text": "hi" }]))
        ));
        assert!(!command_refers_to_uploads(
            "list_messages",
            &envelope(serde_json::json!([{ "type": "image_file", "image_id": "img_1" }]))
        ));
    }

    #[tokio::test]
    async fn uploaded_command_reaches_control_plane_without_token_exchange() {
        let exchanges = Arc::new(AtomicU8::new(0));
        let seen = exchanges.clone();
        let app = Router::new()
            .route(
                "/v1/platform/auth/token",
                axum::routing::post(move || {
                    let seen = seen.clone();
                    async move {
                        seen.fetch_add(1, Ordering::Relaxed);
                        StatusCode::CONFLICT
                    }
                }),
            )
            .route(
                "/v1/platform/commands/create_message",
                axum::routing::post(|headers: HeaderMap, body: axum::body::Bytes| async move {
                    assert_eq!(headers["idempotency-key"], "retry-1");
                    let request: Value = serde_json::from_slice(&body).unwrap();
                    assert_eq!(
                        request["params"]["message"]["content"][0]["type"],
                        "image_file"
                    );
                    StatusCode::ACCEPTED
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let edge = Edge::new(
            "http://127.0.0.1:9",
            &format!("http://{address}"),
            Arc::new(OrgTokens::new(None, None)),
        );
        let envelope = serde_json::json!({ "params": {
            "session_id": SessionId::new().to_string(),
            "message": { "role": "user", "content": [
                { "type": "image_file", "image_id": "img_1" }
            ] }
        } });
        let request = Request::builder()
            .method(Method::POST)
            .uri("/v1/platform/commands/create_message")
            .header(header::CONTENT_TYPE, "application/json")
            .header("idempotency-key", "retry-1")
            .body(Body::from(envelope.to_string()))
            .unwrap();
        let response = edge.command("create_message".into(), request).await;
        assert_eq!(response.status(), StatusCode::ACCEPTED);
        assert_eq!(exchanges.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn records_stay_with_the_control_plane_and_data_calls_route_to_the_session() {
        let id = SessionId::new();
        assert_eq!(route("/v1/platform/sessions"), Route::ControlPlane);
        assert_eq!(
            route(&format!("/v1/platform/sessions/{id}")),
            Route::ControlPlane
        );
        assert_eq!(
            route(&format!("/v1/platform/sessions/{id}/pin")),
            Route::ControlPlane
        );
        assert_eq!(
            route(&format!("/v1/platform/sessions/{id}/archive")),
            Route::ControlPlane
        );
        assert_eq!(
            route(&format!("/v1/platform/sessions/{id}/resolved-model")),
            Route::ControlPlane
        );
        assert_eq!(
            route(&format!("/v1/platform/sessions/{id}/participants")),
            Route::ControlPlane
        );
        assert_eq!(
            route(&format!("/v1/platform/sessions/{id}/sandbox")),
            Route::ControlPlane
        );
        assert_eq!(
            route(&format!("/v1/platform/sessions/{id}/sse")),
            Route::Session(id)
        );
        assert_eq!(
            route(&format!("/v1/platform/sessions/{id}/messages")),
            Route::Session(id)
        );
        for call in ["reactions/%F0%9F%91%8D", "feedback"] {
            assert_eq!(
                route(&format!(
                    "/v1/platform/sessions/{id}/messages/message_1/{call}"
                )),
                Route::ControlPlane
            );
        }
        for call in [
            "reactions",
            "storage/keys",
            "storage/secrets/TOKEN",
            "approval-mode",
            "mcp-elicitation-consent",
            "fork",
            "run",
            "resume",
            "environment",
        ] {
            assert_eq!(
                route(&format!("/v1/platform/sessions/{id}/{call}")),
                Route::ControlPlane
            );
        }
        assert_eq!(
            route(&format!("/v1/platform/sessions/{id}/fs/a.md")),
            Route::Session(id)
        );
        assert_eq!(
            route(&format!("/v1/platform/sessions/{id}/fs")),
            Route::Session(id)
        );
        assert_eq!(
            route(&format!("/v1/platform/sessions/{id}/fs/memoryx/a.md")),
            Route::Session(id)
        );
        for memory in [
            "memory",
            "memory/user/a.md",
            "workspace/memory/agent",
            "_/download/memory/user/a.md",
            "_/preview/workspace/memory/user/a.png",
        ] {
            assert_eq!(
                route(&format!("/v1/platform/sessions/{id}/fs/{memory}")),
                Route::ControlPlane,
                "{memory}"
            );
        }
        let workspace = everruns_contracts::typed_id::WorkspaceId::from_uuid(id.uuid());
        assert_eq!(
            route(&format!(
                "/v1/platform/workspaces/{workspace}/fs/_/upload/a.png"
            )),
            Route::Session(id)
        );
        assert_eq!(
            route(&format!("/v1/platform/workspaces/{workspace}")),
            Route::ControlPlane
        );
        assert_eq!(
            route("/v1/platform/sessions/not-an-id/sse"),
            Route::ControlPlane
        );
        assert_eq!(route("/v1/platform/agents"), Route::ControlPlane);
        // Routing decisions take canonical paths. The compatibility adapter
        // normalizes legacy session URLs before this function is called.
        assert_eq!(
            route(&format!("/v1/sessions/{id}/messages")),
            Route::ControlPlane
        );
        assert_eq!(
            route(&format!("/v1/channels/channel_1/sessions/{id}/sse")),
            Route::ControlPlane
        );
    }

    #[test]
    fn a_credential_is_keyed_by_what_identifies_it() {
        let mut a = HeaderMap::new();
        a.insert(
            header::AUTHORIZATION,
            HeaderValue::from_static("Bearer one"),
        );
        let mut b = a.clone();
        assert_eq!(credential_key(&a), credential_key(&b));
        b.insert("x-org-id", HeaderValue::from_static("org_2"));
        assert_ne!(credential_key(&a), credential_key(&b));
        let mut c = HeaderMap::new();
        c.insert(header::COOKIE, HeaderValue::from_static("Bearer one"));
        assert_ne!(credential_key(&a), credential_key(&c));
    }

    #[test]
    fn an_api_key_is_not_taken_for_an_org_token() {
        let mut headers = HeaderMap::new();
        headers.insert(
            header::AUTHORIZATION,
            HeaderValue::from_static("Bearer evr_abc"),
        );
        assert_eq!(explicit(&headers), None);
    }

    #[test]
    fn only_a_jwt_signed_like_an_org_token_is_taken_for_one() {
        use base64::Engine as _;
        for (alg, kid, org_token) in [
            ("ES384", "dpk_1", true),
            // Control planes of earlier versions.
            ("EdDSA", "dpk_1", true),
            ("ES384", "another-issuer", false),
            ("HS256", "dpk_1", false),
        ] {
            let jose = base64::engine::general_purpose::URL_SAFE_NO_PAD
                .encode(serde_json::json!({ "alg": alg, "kid": kid }).to_string());
            let token = format!("{jose}.e30.c2ln");
            let mut headers = HeaderMap::new();
            headers.insert(
                header::AUTHORIZATION,
                HeaderValue::from_str(&format!("Bearer {token}")).unwrap(),
            );
            assert_eq!(explicit(&headers).is_some(), org_token, "{alg} {kid}");
        }
    }
}
