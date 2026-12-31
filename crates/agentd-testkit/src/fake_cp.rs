//! A fake install serving `/install/v1` (feed, allowances) to the shards
//! and driving them through the namespace API (data plane v2 step
//! 6, design.md "Levels", level 2): a ledger that grants spend allowances
//! from each org's balance and takes settlements, a feed store, and knobs
//! that break it the ways the failure suite needs (down, lost replies,
//! short grants).
//!
//! It keeps the protocol's rules the way the real control plane must:
//! - an allowance request is answered once, by `request_id`: a retry gets
//!   the same grant, so a lost reply never grants twice;
//! - money leaves the balance when granted and returns only through a
//!   closed settlement, never by time;
//! - feed records are stored once by `(source, incarnation, index,
//!   ordinal)`, usage once by `attempt_id`, and a session summary never
//!   replaces a newer one.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::post;
use axum::{Json, Router};
use everruns_agentd::dp::{
    AllowanceGrant, AllowanceRequest, ConfigUpdate, FeedAck, FeedBatch, Record,
};
use parking_lot::Mutex;

#[derive(Debug, Clone, Default)]
pub struct IssuedGrant {
    pub org: String,
    pub granted: i64,
    pub used: i64,
    pub reserved: i64,
    pub closed: bool,
}

#[derive(Debug, Clone, Default)]
pub struct SessionSummary {
    pub version: u64,
    pub status: String,
    pub turns: u64,
}

#[derive(Default)]
struct Ledger {
    mutable_records: Vec<Record>,
    /// Money each org has not been granted yet.
    balances: HashMap<String, i64>,
    grants: BTreeMap<String, IssuedGrant>,
    answers: HashMap<String, AllowanceGrant>,
    seen: HashSet<(String, u64, u64, u32)>,
    usage: HashMap<String, (String, i64)>,
    usage_repeats: usize,
    sessions: HashMap<String, SessionSummary>,
    config_applied: Vec<(String, u64)>,
    org_events: Vec<(String, String)>,
    /// Tapped session events: `(org, session, event)`.
    events: Vec<(String, String, serde_json::Value)>,
    /// Tapped event pointers (`Record::Events`): org, session, range, types.
    event_ranges: Vec<(String, String, i32, i32, Vec<String>)>,
    /// Task transitions for webhooks: `(org, session, transition, task,
    /// target urls)`.
    task_transitions: Vec<TaskTransitionSeen>,
    /// Secrets the data plane refreshed: (org, secret id, revision).
    refreshed: Vec<(String, String, u64)>,
    /// Subagents the shards started (`Record::Subagent`): (org, session,
    /// origin).
    subagents: Vec<(
        String,
        String,
        everruns_contracts::dataplane::SubagentOrigin,
    )>,
    /// The answer per v1 command its injected servers run
    /// (`fake_cp_injected.rs`).
    lookup_answers: HashMap<String, Answer>,
    /// Calls of its injected servers: `(org, command, params)`.
    lookups: Vec<(String, String, serde_json::Value)>,
    requests: usize,
    /// Feed records that arrived again under an id already stored.
    duplicates: usize,
    /// Per stored feed record: arrival time minus the record's own time,
    /// in ms (the protocol's feed lag).
    feed_lags: Vec<i64>,
}

struct Knobs {
    mutable_enabled: AtomicBool,
    mutable_gateway: Mutex<Option<String>>,
    mutable_key: Mutex<Option<everruns_contracts::dataplane_seal::Key>>,
    mutable_callback_token: Mutex<Option<String>>,
    down: AtomicBool,
    /// Requests to answer as lost, per channel: processed, then a 503.
    /// Decision: one count per channel, so a test that loses replies
    /// knows both the allowance and the feed path saw it, whichever the
    /// shard happened to call first.
    lose_allowance_replies: AtomicUsize,
    lose_feed_replies: AtomicUsize,
    grant_ttl_ms: Mutex<i64>,
    /// How long an allowance answer takes, as a slow control plane's
    /// (prod's took 2 s on a rate-limit timeout, 2026-12-03).
    allowance_delay_ms: Mutex<u64>,
    per_call_micros: Mutex<Option<i64>>,
    /// How long exchanged org tokens live.
    token_ttl_secs: Mutex<i64>,
    /// Org tokens exchanged, and calls the stand-in `/v1` API answered.
    exchanges: AtomicUsize,
    api_calls: AtomicUsize,
    /// The link's token: required on calls in, sent on calls out.
    link_token: Mutex<Option<String>>,
}

/// What one of its injected servers' calls answers: a value, or a refusal
/// with its `proto::command_error::Kind`.
#[derive(Debug, Clone, PartialEq)]
pub enum Answer {
    Value(serde_json::Value),
    Error { kind: i32, message: String },
}

#[path = "fake_cp_injected.rs"]
mod injected;

/// A running fake control plane.
#[derive(Clone)]
pub struct FakeCp {
    pub url: String,
    ledger: Arc<Mutex<Ledger>>,
    knobs: Arc<Knobs>,
    /// Verifies the session tokens of the data plane it trusts.
    verifier: Arc<Mutex<Option<Arc<everruns_core::mcp::session_token::SessionTokenVerifier>>>>,
    /// Signs org tokens; its key is served as the JWKS.
    pub signer: Arc<crate::signer::Signer>,
}

impl FakeCp {
    /// Serve on a free local port.
    pub async fn start() -> anyhow::Result<Self> {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let cp = Self {
            url: format!("http://{}", listener.local_addr()?),
            ledger: Default::default(),
            verifier: Default::default(),
            knobs: Arc::new(Knobs {
                mutable_enabled: AtomicBool::new(false),
                mutable_gateway: Mutex::new(None),
                mutable_key: Mutex::new(None),
                mutable_callback_token: Mutex::new(None),
                down: AtomicBool::new(false),
                lose_allowance_replies: AtomicUsize::new(0),
                lose_feed_replies: AtomicUsize::new(0),
                grant_ttl_ms: Mutex::new(60_000),
                allowance_delay_ms: Mutex::new(0),
                per_call_micros: Mutex::new(Some(100)),
                link_token: Mutex::new(None),
                token_ttl_secs: Mutex::new(600),
                exchanges: AtomicUsize::new(0),
                api_calls: AtomicUsize::new(0),
            }),
            signer: Arc::new(crate::signer::Signer::new("dpk_cp-key-1")?),
        };
        let app = Router::new()
            .route(everruns_agentd::dp::ALLOWANCES_ROUTE, post(allowance))
            .route("/v1/injected/{name}/mcp", post(injected::serve))
            .route(everruns_agentd::dp::FEED_PATH, post(feed))
            .route(
                everruns_agentd::dp::MUTABLE_RECONCILE_PATH,
                post(mutable_reconcile),
            )
            .route(
                everruns_agentd::dp::FEED_MUTABLE_PATH,
                post(mutable_feed).get(mutable_ready),
            )
            .route("/.well-known/jwks.json", axum::routing::get(jwks))
            .route("/v1/platform/auth/token", post(exchange))
            .fallback(api)
            .with_state(cp.clone());
        tokio::spawn(async move { axum::serve(listener, app).await });
        Ok(cp)
    }

    /// Test setup registers the trusted fleet; request bodies contain no URL.
    pub fn set_mutable_key(&self, key: everruns_contracts::dataplane_seal::Key) {
        *self.knobs.mutable_key.lock() = Some(key);
    }
    pub fn set_mutable_callback_token(&self, token: String) {
        *self.knobs.mutable_callback_token.lock() = Some(token);
    }
    pub fn set_mutable_gateway(&self, url: String) {
        *self.knobs.mutable_gateway.lock() = Some(url);
    }
    pub fn set_mutable_enabled(&self, enabled: bool) {
        self.knobs.mutable_enabled.store(enabled, Ordering::SeqCst);
    }
    pub fn mutable_records(&self) -> serde_json::Result<Vec<serde_json::Value>> {
        self.ledger
            .lock()
            .mutable_records
            .iter()
            .map(serde_json::to_value)
            .collect()
    }

    /// Exchanged org tokens live `secs` from now on.
    pub fn set_token_ttl_secs(&self, secs: i64) {
        *self.knobs.token_ttl_secs.lock() = secs;
    }

    /// Org tokens exchanged so far.
    pub fn exchanges(&self) -> usize {
        self.knobs.exchanges.load(Ordering::SeqCst)
    }

    /// Calls the stand-in `/v1` API answered.
    pub fn api_calls(&self) -> usize {
        self.knobs.api_calls.load(Ordering::SeqCst)
    }

    /// Require and send `token` on the link from now on.
    pub fn set_link_token(&self, token: &str) {
        *self.knobs.link_token.lock() = Some(token.to_owned());
    }

    /// Where the shards find the keys of org tokens.
    pub fn jwks_url(&self) -> String {
        format!("{}/.well-known/jwks.json", self.url)
    }

    /// A token for `org` on data plane `dp-local`, valid ten minutes.
    pub fn org_token(&self, org: &str, scope: &str) -> anyhow::Result<String> {
        self.signer.token(org, "dp-local", scope, 600)
    }

    /// Feed records that arrived again (a replay shows here).
    /// Every feed record it stored, by `(source, incarnation, index,
    /// ordinal)`.
    pub fn feed_ids(&self) -> std::collections::BTreeSet<(String, u64, u64, u32)> {
        self.ledger.lock().seen.iter().cloned().collect()
    }

    pub fn duplicates(&self) -> usize {
        self.ledger.lock().duplicates
    }

    /// `method` `path` on a data plane gateway or node with the link's
    /// token, as the control plane calls it; the reply's status and body.
    pub async fn call(
        &self,
        base: &str,
        method: reqwest::Method,
        path: &str,
        body: &serde_json::Value,
    ) -> anyhow::Result<(StatusCode, serde_json::Value)> {
        let http = reqwest::Client::builder().no_proxy().build()?;
        let mut request = http
            .request(method, format!("{base}{path}"))
            .json(body)
            .timeout(std::time::Duration::from_secs(30));
        if let Some(token) = self.knobs.link_token.lock().clone() {
            request = request.bearer_auth(token);
        }
        let reply = request.send().await?;
        let status = StatusCode::from_u16(reply.status().as_u16())?;
        let text = reply.text().await?;
        Ok((
            status,
            serde_json::from_str(&text).unwrap_or(serde_json::Value::String(text)),
        ))
    }

    fn admit(&self, headers: &axum::http::HeaderMap) -> Result<(), (StatusCode, String)> {
        let Some(token) = self.knobs.link_token.lock().clone() else {
            return Ok(());
        };
        let sent = everruns_agentd::org_token::bearer(headers);
        if sent == Some(token.as_str()) {
            Ok(())
        } else {
            Err((StatusCode::UNAUTHORIZED, "no link token".into()))
        }
    }

    /// Answer the v1 command `command` of its injected servers with
    /// `answer` from now on (a command with none is not found, as the
    /// control plane answers an unknown session).
    pub fn set_lookup(&self, command: &str, answer: Answer) {
        self.ledger
            .lock()
            .lookup_answers
            .insert(command.to_owned(), answer);
    }

    /// Calls of its injected servers so far: `(org, command, params)`, the
    /// session, person and turn from each call's token.
    pub fn lookups(&self) -> Vec<(String, String, serde_json::Value)> {
        self.ledger.lock().lookups.clone()
    }

    pub fn set_balance(&self, org: &str, micros: i64) {
        self.ledger.lock().balances.insert(org.to_owned(), micros);
    }

    pub fn balance(&self, org: &str) -> i64 {
        self.ledger.lock().balances.get(org).copied().unwrap_or(0)
    }

    /// Answer nothing (503) while `down`.
    pub fn set_down(&self, down: bool) {
        self.knobs.down.store(down, Ordering::SeqCst);
    }

    /// Process the next `n` allowance requests and the next `n` feed
    /// batches but lose their replies.
    pub fn lose_replies(&self, n: usize) {
        self.knobs.lose_allowance_replies.store(n, Ordering::SeqCst);
        self.knobs.lose_feed_replies.store(n, Ordering::SeqCst);
    }

    /// How long new grants may be spent.
    pub fn set_grant_ttl_ms(&self, ms: i64) {
        *self.knobs.grant_ttl_ms.lock() = ms;
    }

    /// Answer every allowance request after `ms`.
    pub fn set_allowance_delay_ms(&self, ms: u64) {
        *self.knobs.allowance_delay_ms.lock() = ms;
    }

    pub fn grants(&self) -> BTreeMap<String, IssuedGrant> {
        self.ledger.lock().grants.clone()
    }

    /// Allowance requests that reached the ledger (retries included).
    pub fn requests(&self) -> usize {
        self.ledger.lock().requests
    }

    /// Usage records stored, by attempt: `(org, cost)`.
    pub fn usage(&self) -> HashMap<String, (String, i64)> {
        self.ledger.lock().usage.clone()
    }

    /// Usage records that arrived again under another feed id (a replay
    /// across incarnations would show here).
    pub fn usage_repeats(&self) -> usize {
        self.ledger.lock().usage_repeats
    }

    pub fn sessions(&self) -> HashMap<String, SessionSummary> {
        self.ledger.lock().sessions.clone()
    }

    /// The feed lag at `percentile` (0-100) over every stored record: from
    /// the record's own time to its arrival here. `None` before any record.
    pub fn feed_lag(&self, percentile: usize) -> Option<std::time::Duration> {
        let mut lags = self.ledger.lock().feed_lags.clone();
        if lags.is_empty() {
            return None;
        }
        lags.sort_unstable();
        let at = (lags.len() * percentile.min(100)).div_ceil(100).max(1) - 1;
        Some(std::time::Duration::from_millis(lags[at].max(0) as u64))
    }

    pub fn org_events(&self) -> Vec<(String, String)> {
        self.ledger.lock().org_events.clone()
    }

    /// The task transitions the shards put on the feed for webhooks, in
    /// feed order.
    pub fn task_transitions(&self) -> Vec<TaskTransitionSeen> {
        self.ledger.lock().task_transitions.clone()
    }

    /// The subagents the shards put on the feed: (org, session, origin).
    pub fn subagents(
        &self,
    ) -> Vec<(
        String,
        String,
        everruns_contracts::dataplane::SubagentOrigin,
    )> {
        self.ledger.lock().subagents.clone()
    }

    /// The session events the shards tapped onto the feed, in feed order.
    pub fn tapped_events(&self) -> Vec<(String, String, serde_json::Value)> {
        self.ledger.lock().events.clone()
    }

    /// The tapped event pointers the shards put on the feed, in feed order:
    /// (org, session, from, to, types). A test reads the events they name
    /// from the session, as the control plane does.
    pub fn tapped_ranges(&self) -> Vec<(String, String, i32, i32, Vec<String>)> {
        self.ledger.lock().event_ranges.clone()
    }

    pub fn refreshed(&self) -> Vec<(String, String, u64)> {
        self.ledger.lock().refreshed.clone()
    }

    pub fn config_applied(&self) -> Vec<(String, u64)> {
        self.ledger.lock().config_applied.clone()
    }

    /// Money granted and not returned: what the org could have spent.
    pub fn outstanding(&self, org: &str) -> i64 {
        self.ledger
            .lock()
            .grants
            .values()
            .filter(|g| g.org == org && !g.closed)
            .map(|g| g.granted)
            .sum()
    }

    fn lost(counter: &AtomicUsize) -> bool {
        counter
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
            .is_ok()
    }

    /// `PUT /v1/namespaces/{org}` on a data plane: create the namespace
    /// with `data_key` as its key, as the control plane creates one for an
    /// org with its data key (`namespace_sync.rs`).
    pub async fn ensure_namespace(
        &self,
        gateway: &str,
        org: &str,
        data_key: &everruns_contracts::dataplane_seal::Key,
    ) -> anyhow::Result<()> {
        use base64::Engine as _;
        let key = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(data_key);
        self.namespace(
            gateway,
            org,
            reqwest::Method::PUT,
            "",
            &serde_json::json!({ "key": key }),
        )
        .await?;
        Ok(())
    }

    /// Send `update`'s changes for `org` to a data plane's namespace API,
    /// as the control plane's outbox does (`namespace_sync.rs`): secrets as
    /// values (opened with `data_key`, the namespace's key), a connection
    /// with its token secret, the policy's taps as `stream_events`.
    pub async fn push(
        &self,
        gateway: &str,
        org: &str,
        data_key: &everruns_contracts::dataplane_seal::Key,
        update: &ConfigUpdate,
    ) -> anyhow::Result<()> {
        use everruns_agentd::dp::ConfigChange;
        use reqwest::Method;
        use serde_json::json;
        let seg = |name: &str| urlencoding::encode(name).into_owned();
        let value = |secret: &everruns_agentd::dp::SealedSecret| -> anyhow::Result<String> {
            let plain = everruns_contracts::dataplane_seal::unseal(data_key, org, secret)
                .map_err(|e| anyhow::anyhow!("secret {}: {e}", secret.secret_id))?;
            Ok(String::from_utf8(plain)?)
        };
        let mut secrets = BTreeMap::new();
        let mut connections = Vec::new();
        let mut rest = Vec::new();
        for change in &update.changes {
            match ConfigChange::parse(change) {
                Some(ConfigChange::Secret(secret)) => {
                    secrets.insert(secret.secret_id.clone(), secret);
                }
                Some(ConfigChange::Connection(connection)) => connections.push(connection),
                Some(change) => rest.push(change),
                None => anyhow::bail!("a change of an unknown kind: {change}"),
            }
        }
        for connection in connections {
            if let Some(key) = connection.connection_id.strip_prefix("setting:") {
                let path = format!("/settings/{}", seg(key));
                self.namespace(gateway, org, Method::PUT, &path, &connection.settings)
                    .await?;
                continue;
            }
            let secret = secrets.remove(&connection.token_secret_id).ok_or_else(|| {
                anyhow::anyhow!(
                    "connection {} without its token secret",
                    connection.connection_id
                )
            })?;
            let refresh = match connection.refresh_owner {
                everruns_agentd::dp::RefreshOwner::DataPlane => "agentd",
                everruns_agentd::dp::RefreshOwner::ControlPlane => "controller",
            };
            let body = json!({
                "value": value(&secret)?,
                "connection": {
                    "id": connection.connection_id,
                    "kind": connection.kind,
                    "settings": connection.settings,
                    "refresh": refresh,
                },
            });
            let path = format!("/secrets/{}", seg(&secret.secret_id));
            self.namespace(gateway, org, Method::PUT, &path, &body)
                .await?;
        }
        for secret in secrets.into_values() {
            let path = format!("/secrets/{}", seg(&secret.secret_id));
            let body = json!({ "value": value(&secret)? });
            self.namespace(gateway, org, Method::PUT, &path, &body)
                .await?;
        }
        for change in rest {
            match change {
                ConfigChange::Agent(agent) => {
                    let path = format!("/agents/{}", seg(&agent.agent_id));
                    let body = json!({ "definition": agent.package, "catalog": agent.card });
                    self.namespace(gateway, org, Method::PUT, &path, &body)
                        .await?;
                }
                ConfigChange::Policy(policy) => {
                    let body = json!({ "stream_events": policy.events });
                    self.namespace(gateway, org, Method::PUT, "", &body).await?;
                }
                ConfigChange::RuntimePolicy(policy) => {
                    let body = serde_json::to_value(policy)?;
                    self.namespace(gateway, org, Method::PUT, "/settings/runtime", &body)
                        .await?;
                }
                ConfigChange::Removal { of, id } => {
                    let path = match of.as_str() {
                        "agent" => format!("/agents/{}", seg(&id)),
                        "secret" => format!("/secrets/{}", seg(&id)),
                        "connection" => match id.strip_prefix("setting:") {
                            Some(key) => format!("/settings/{}", seg(key)),
                            None => format!("/secrets/{}", seg(&id)),
                        },
                        other => anyhow::bail!("a removal of {other}"),
                    };
                    self.namespace(gateway, org, Method::DELETE, &path, &json!(null))
                        .await?;
                }
                ConfigChange::Secret(_) | ConfigChange::Connection(_) => {}
            }
        }
        Ok(())
    }

    /// `method` `/v1/namespaces/{org}{rest}` on a data plane, retried while
    /// it answers 5xx (a directory shard electing a leader answers 503 for
    /// a moment), for up to 30 s; a 4xx fails at once.
    pub async fn namespace(
        &self,
        gateway: &str,
        org: &str,
        method: reqwest::Method,
        rest: &str,
        body: &serde_json::Value,
    ) -> anyhow::Result<serde_json::Value> {
        let path = format!("/v1/namespaces/{org}{rest}");
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(30);
        loop {
            let error = match self.call(gateway, method.clone(), &path, body).await {
                Ok((status, reply)) if status.is_success() => return Ok(reply),
                Ok((status, reply)) if status.is_client_error() => {
                    anyhow::bail!("{method} {path}: {status}: {reply}")
                }
                Ok((status, reply)) => anyhow::anyhow!("{method} {path}: {status}: {reply}"),
                Err(error) => error,
            };
            if tokio::time::Instant::now() >= deadline {
                return Err(error);
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
    }
}

type Reply<T> = Result<Json<T>, (StatusCode, String)>;

fn unavailable() -> (StatusCode, String) {
    (StatusCode::SERVICE_UNAVAILABLE, "control plane down".into())
}

/// `POST /v1/platform/auth/token`, with credentials of the form `Bearer user-<org>`
/// (a member of `<org>`, on this data plane) or `Bearer v1-user` (an org
/// that is not on a data plane).
async fn exchange(
    State(cp): State<FakeCp>,
    headers: axum::http::HeaderMap,
) -> Reply<serde_json::Value> {
    if cp.knobs.down.load(Ordering::SeqCst) {
        return Err(unavailable());
    }
    let credential = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .unwrap_or_default();
    if credential == "v1-user" {
        return Err((StatusCode::CONFLICT, "not on a data plane".into()));
    }
    let Some(org) = credential.strip_prefix("user-") else {
        return Err((StatusCode::UNAUTHORIZED, "sign in".into()));
    };
    let ttl = *cp.knobs.token_ttl_secs.lock();
    let token = cp
        .signer
        .token(org, "dp-local", "sessions:write", ttl)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    cp.knobs.exchanges.fetch_add(1, Ordering::SeqCst);
    Ok(Json(serde_json::json!({
        "token": token,
        "token_type": "Bearer",
        "expires_at_unix": chrono::Utc::now().timestamp() + ttl,
        "org": org,
    })))
}

/// The control plane's own `/v1` API, standing in: it names itself and
/// the call, so a test sees what the edge passed on.
async fn api(
    State(cp): State<FakeCp>,
    method: axum::http::Method,
    uri: axum::http::Uri,
    headers: axum::http::HeaderMap,
) -> Reply<serde_json::Value> {
    if cp.knobs.down.load(Ordering::SeqCst) {
        return Err(unavailable());
    }
    cp.knobs.api_calls.fetch_add(1, Ordering::SeqCst);
    Ok(Json(serde_json::json!({
        "served_by": "control-plane",
        "method": method.as_str(),
        "path": uri.to_string(),
        "authorization": headers
            .get(axum::http::header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok()),
    })))
}

async fn jwks(State(cp): State<FakeCp>) -> Reply<jsonwebtoken::jwk::JwkSet> {
    cp.signer
        .jwks()
        .map(Json)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))
}

async fn allowance(
    State(cp): State<FakeCp>,
    Path(org): Path<String>,
    headers: axum::http::HeaderMap,
    Json(request): Json<AllowanceRequest>,
) -> Reply<AllowanceGrant> {
    cp.admit(&headers)?;
    if cp.knobs.down.load(Ordering::SeqCst) {
        return Err(unavailable());
    }
    let delay = *cp.knobs.allowance_delay_ms.lock();
    if delay > 0 {
        tokio::time::sleep(std::time::Duration::from_millis(delay)).await;
    }
    let answer = {
        let mut ledger = cp.ledger.lock();
        ledger.requests += 1;
        // Settlements are cumulative, so applying one again changes nothing.
        for s in &request.settlements {
            let returned = match ledger.grants.get_mut(&s.grant_id) {
                Some(g) if g.org == org && !g.closed => {
                    g.used = g.used.max(s.used_micros);
                    g.reserved = s.reserved_micros;
                    if s.closed {
                        g.closed = true;
                        Some(g.granted - g.used)
                    } else {
                        None
                    }
                }
                _ => None,
            };
            if let Some(back) = returned {
                *ledger.balances.entry(org.clone()).or_default() += back.max(0);
            }
        }
        if let Some(answer) = ledger.answers.get(&request.request_id) {
            answer.clone()
        } else {
            let balance = ledger.balances.get(&org).copied().unwrap_or(0);
            let amount = request.want_micros.min(balance).max(0);
            let grant_id = format!("grant-{}", ledger.answers.len() + 1);
            let answer = AllowanceGrant {
                grant_id: grant_id.clone(),
                granted_micros: amount,
                spend_until_unix_ms: chrono::Utc::now().timestamp_millis()
                    + *cp.knobs.grant_ttl_ms.lock(),
                reason: (amount == 0 && request.want_micros > 0)
                    .then(|| "budget_exhausted".to_string()),
                per_call_micros: *cp.knobs.per_call_micros.lock(),
            };
            if amount > 0 {
                *ledger.balances.entry(org.clone()).or_default() -= amount;
                ledger.grants.insert(
                    grant_id,
                    IssuedGrant {
                        org: org.clone(),
                        granted: amount,
                        ..Default::default()
                    },
                );
            }
            ledger
                .answers
                .insert(request.request_id.clone(), answer.clone());
            answer
        }
    };
    if FakeCp::lost(&cp.knobs.lose_allowance_replies) {
        return Err(unavailable());
    }
    Ok(Json(answer))
}

/// A task transition the feed carried (`Record::TaskTransition`).
#[derive(Debug, Clone)]
pub struct TaskTransitionSeen {
    pub org: String,
    pub session: String,
    pub transition: String,
    pub task: serde_json::Value,
    pub targets: Vec<everruns_contracts::dataplane::PushTarget>,
}

async fn mutable_ready(
    State(cp): State<FakeCp>,
    headers: axum::http::HeaderMap,
) -> Reply<everruns_agentd::dp::LinkCapabilities> {
    cp.admit(&headers)?;
    if !cp.knobs.mutable_enabled.load(Ordering::SeqCst) {
        return Err((StatusCode::NOT_FOUND, "legacy control plane".into()));
    }
    Ok(Json(everruns_agentd::dp::LinkCapabilities::control_plane()))
}
async fn mutable_feed(
    State(cp): State<FakeCp>,
    headers: axum::http::HeaderMap,
    Json(batch): Json<FeedBatch>,
) -> Reply<FeedAck> {
    cp.admit(&headers)?;
    if !cp.knobs.mutable_enabled.load(Ordering::SeqCst) {
        return Err((StatusCode::NOT_FOUND, "legacy control plane".into()));
    }
    feed(State(cp), headers, Json(batch)).await
}

async fn feed(
    State(cp): State<FakeCp>,
    headers: axum::http::HeaderMap,
    Json(batch): Json<FeedBatch>,
) -> Reply<FeedAck> {
    cp.admit(&headers)?;
    if cp.knobs.down.load(Ordering::SeqCst) {
        return Err(unavailable());
    }
    let mut through = (0, 0);
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64);
    {
        let mut ledger = cp.ledger.lock();
        for record in batch.records {
            through = (record.index, record.ordinal);
            let id = (
                batch.source.clone(),
                batch.incarnation,
                record.index,
                record.ordinal,
            );
            if !ledger.seen.insert(id) {
                ledger.duplicates += 1;
                continue;
            }
            if record.at_unix_ms > 0 {
                ledger.feed_lags.push(now_ms - record.at_unix_ms);
            }
            if record.record.needs_mutable_endpoint() {
                ledger.mutable_records.push(record.record.clone());
            }
            match record.record {
                Record::Usage {
                    attempt_id,
                    cost_micros,
                    ..
                } => match ledger.usage.entry(attempt_id) {
                    std::collections::hash_map::Entry::Occupied(_) => {
                        ledger.usage_repeats += 1;
                    }
                    std::collections::hash_map::Entry::Vacant(slot) => {
                        slot.insert((record.org_id.clone(), cost_micros));
                    }
                },
                Record::Session {
                    session_id,
                    session_version,
                    status,
                    turns,
                    ..
                } => {
                    let current = ledger.sessions.entry(session_id).or_default();
                    if session_version >= current.version {
                        *current = SessionSummary {
                            version: session_version,
                            status,
                            turns,
                        };
                    }
                }
                Record::ConfigApplied { version } => {
                    ledger.config_applied.push((record.org_id.clone(), version));
                }
                Record::OrgEvent { kind, .. } => {
                    ledger.org_events.push((record.org_id.clone(), kind));
                }
                Record::SecretRefreshed {
                    secret_id,
                    revision,
                    ..
                } => {
                    ledger
                        .refreshed
                        .push((record.org_id.clone(), secret_id, revision));
                }
                Record::Event { session_id, event } => {
                    ledger
                        .events
                        .push((record.org_id.clone(), session_id, event));
                }
                Record::Events {
                    session_id,
                    from,
                    to,
                    types,
                    ..
                } => {
                    ledger
                        .event_ranges
                        .push((record.org_id.clone(), session_id, from, to, types));
                }
                Record::TaskTransition {
                    session_id,
                    transition,
                    task,
                    targets,
                } => ledger.task_transitions.push(TaskTransitionSeen {
                    org: record.org_id.clone(),
                    session: session_id,
                    transition,
                    task,
                    targets,
                }),
                Record::Subagent { session_id, origin } => {
                    ledger
                        .subagents
                        .push((record.org_id.clone(), session_id, origin));
                }
                Record::MutableReset { .. }
                | Record::SessionResource { .. }
                | Record::Lease { .. }
                | Record::ScheduleFire { .. }
                | Record::Health { .. }
                | Record::Unknown => {}
            }
        }
    }
    if FakeCp::lost(&cp.knobs.lose_feed_replies) {
        return Err(unavailable());
    }
    Ok(Json(FeedAck {
        source: batch.source,
        incarnation: batch.incarnation,
        stored_through: through,
    }))
}

async fn mutable_reconcile(
    State(cp): State<FakeCp>,
    headers: axum::http::HeaderMap,
    Json(expected): Json<everruns_agentd::dp::MutableAuthority>,
) -> Reply<everruns_agentd::dp::MutableAuthority> {
    cp.admit(&headers)?;
    if !cp.knobs.mutable_enabled.load(Ordering::SeqCst) {
        return Err((StatusCode::NOT_FOUND, "legacy control plane".into()));
    }
    let base = cp
        .knobs
        .mutable_gateway
        .lock()
        .clone()
        .ok_or_else(unavailable)?;
    let key = cp.knobs.mutable_key.lock().ok_or_else(unavailable)?;
    let token = cp
        .knobs
        .mutable_callback_token
        .lock()
        .clone()
        .or_else(|| cp.knobs.link_token.lock().clone());
    let url = format!(
        "{base}/v1/namespaces/{}/sessions/{}/mutable-recovery",
        expected.org, expected.session
    );
    let current = mutable_rpc(&url, &key, token.as_deref(), &expected, None).await?;
    if current != expected {
        return Err((StatusCode::CONFLICT, "source marker changed".into()));
    }
    let request = everruns_contracts::typed_id::EventId::new();
    let proof = everruns_agentd::dp::MutableRecoveryStep {
        authority: current.clone(),
        request,
        activate: false,
    };
    let _ = mutable_rpc(&url, &key, token.as_deref(), &expected, Some(proof.clone())).await?;
    let activated = mutable_rpc(
        &url,
        &key,
        token.as_deref(),
        &expected,
        Some(everruns_agentd::dp::MutableRecoveryStep {
            activate: true,
            ..proof
        }),
    )
    .await?;
    Ok(Json(activated))
}
async fn mutable_rpc(
    url: &str,
    key: &everruns_contracts::dataplane_seal::Key,
    token: Option<&str>,
    authority: &everruns_agentd::dp::MutableAuthority,
    step: Option<everruns_agentd::dp::MutableRecoveryStep>,
) -> Result<everruns_agentd::dp::MutableAuthority, (StatusCode, String)> {
    let call = everruns_agentd::dp::MutableRecoveryCall {
        expires_unix_ms: chrono::Utc::now().timestamp_millis() + 15_000,
        step,
    };
    let secret = everruns_contracts::dataplane_seal::seal(
        key,
        "mutable-recovery",
        &authority.org,
        &format!("mutable-recovery/{}", authority.session),
        1,
        &serde_json::to_vec(&call).map_err(|_| unavailable())?,
        everruns_contracts::dataplane_seal::random_nonce(),
    )
    .map_err(|_| unavailable())?;
    let http = reqwest::Client::new();
    let request = http.post(url).json(&secret);
    let request = match token {
        Some(token) => request.bearer_auth(token),
        None => request,
    };
    request
        .send()
        .await
        .map_err(|_| unavailable())?
        .error_for_status()
        .map_err(|_| unavailable())?
        .json()
        .await
        .map_err(|_| unavailable())
}
