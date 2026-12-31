//! The leader's link to the control plane (cp-dp-protocol.md): it delivers
//! the shard's feed and asks for its tenants' spend allowances.
//!
//! Decisions:
//! - Everything the loop sends comes from committed state and every answer
//!   goes back through Raft, so a leader change loses nothing and repeats
//!   nothing: the next leader resends unacknowledged feed records under
//!   their ids, and an unanswered allowance request under its id (the
//!   tenant's answered-request count names it), which the control plane
//!   answers once.
//! - Delivered feed records are archived in the object store before the
//!   acknowledgement leaves state (`feed/<source>/<incarnation>/...`), so a
//!   restored control plane can ask for them again (`POST
//!   /install/v1/feed/replay`). An archive that fails keeps the records in
//!   state; they are sent again and the control plane deduplicates them.
//!   Batches are archived together, about one object a minute
//!   (`feed_hold.rs`).
//! - Both directions of the link carry the data plane's token (`Authorization:
//!   Bearer`, `AGENTD_DP_TOKEN`) when one is set; mTLS replaces it with the
//!   EKS deployment (step 10).
//! - Once a minute the leader measures its members (`GET /shard/usage`) and
//!   commits a `Report`; applying it counts the population from state and
//!   queues the `Health` feed record, so a report survives a leader change
//!   like any other record. It rides the feed rather than a side channel:
//!   Monitoring history then needs no second link, and nothing in it
//!   depends on the control plane being reachable that minute.
//! - A metered session's turn waits while its tenant has no money here and
//!   the control plane has not refused it: with the control plane down,
//!   turns run until the allowances are spent, then new turns wait. A
//!   refusal (`budget_exhausted`, ...) lets the turn start and end
//!   exhausted, and the loop keeps asking now and then.

use everruns_contracts::error_causes::WithCauses as _;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use parking_lot::Mutex;

use crate::control::NodeReport;
use crate::dp::{AllowanceGrant, AllowanceRequest, FeedAck, FeedBatch};
use crate::node::{Node, now_ms};
use crate::state::{Command, SessionState, ShardState};

/// Where a shard's control plane is, and what to ask it for.
#[derive(Debug, Clone)]
pub struct ControlPlane {
    /// Base URL serving `/install/v1`: the node's own install.
    pub url: String,
    /// This data plane's id in the control plane.
    pub data_plane: String,
    /// What one allowance request asks for.
    pub want_micros: i64,
    /// The most one provider call may cost, when a grant does not say.
    pub per_call_micros: i64,
    /// The link's shared secret (`AGENTD_DP_TOKEN`), sent as a bearer token
    /// and required on `/install/v1`.
    pub token: Option<String>,
    /// Where the control plane's org token keys are (`AGENTD_JWKS_URL`);
    /// set, the gateway requires org tokens (`org_token`).
    pub jwks_url: Option<String>,
    /// The data plane's key (`AGENTD_DP_KEY`), which unwraps an org's data
    /// key: the gateway seals what a request hands it for the control plane
    /// (a push config's signing secret) with it.
    pub dp_key: Option<DpKey>,
    /// The controller whose injected capabilities and Memory this node's
    /// own turns call, when it is not `url`: a node that is its install's
    /// control plane delivers its feed to itself (`url`) while its turns
    /// still call the controller (`AGENTD_CONTROL_PLANE`).
    pub controller: Option<String>,
    /// How long delivered feed records may wait to be archived together
    /// (`feed_hold.rs`); zero archives each batch as it is delivered.
    pub feed_archive: Duration,
}

/// The data plane's key, kept out of `Debug` output.
#[derive(Clone)]
pub struct DpKey(pub everruns_contracts::dataplane_seal::Key);

impl std::fmt::Debug for DpKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DpKey(..)")
    }
}

impl ControlPlane {
    pub fn new(url: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            // The plane's own id: the first one listed (`data_plane_ids`).
            data_plane: std::env::var("AGENTD_DATA_PLANE")
                .ok()
                .and_then(|d| crate::org_token::data_plane_ids(&d).into_iter().next())
                .unwrap_or_else(|| "dp-local".into()),
            want_micros: 1_000_000,
            per_call_micros: 10_000,
            token: link_token(),
            jwks_url: std::env::var("AGENTD_JWKS_URL")
                .ok()
                .filter(|u| !u.is_empty()),
            dp_key: crate::executor::data_plane_key().ok().flatten().map(DpKey),
            controller: None,
            feed_archive: crate::stream::feed_hold::window(),
        }
    }

    /// Stream an unchanged archived feed envelope through the authenticated link.
    pub(crate) fn post_feed_archive(
        &self,
        http: &reqwest::Client,
        content_length: u64,
        body: reqwest::Body,
    ) -> reqwest::RequestBuilder {
        self.post(http, crate::dp::FEED_PATH)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .header(reqwest::header::CONTENT_LENGTH, content_length)
            .body(body)
            .timeout(Duration::from_secs(60))
    }

    /// A request to the control plane at `path`, with the link's token.
    pub fn post(&self, http: &reqwest::Client, path: &str) -> reqwest::RequestBuilder {
        let request = http.post(format!("{}{path}", self.url));
        match &self.token {
            Some(token) => request.bearer_auth(token),
            None => request,
        }
    }
}

/// The link's shared secret, from `AGENTD_DP_TOKEN` (empty: none).
pub fn link_token() -> Option<String> {
    std::env::var("AGENTD_DP_TOKEN")
        .ok()
        .filter(|t| !t.is_empty())
}

/// The link's token as the routes that check it hold it (none: open).
pub type LinkToken = Option<Arc<str>>;

/// The token protecting a node's peer routes. Standalone supplies it in its
/// control-plane config; hosted roles read the operator's environment.
pub fn shard_link_token(cp: Option<&ControlPlane>) -> LinkToken {
    cp.and_then(|cp| cp.token.clone())
        .or_else(link_token)
        .filter(|token| !token.trim().is_empty())
        .map(Arc::from)
}

/// Refuse an `/install/v1` call that lacks the link's token, when one is set.
pub async fn require_link_token(
    axum::extract::State(token): axum::extract::State<LinkToken>,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    if let Some(token) = token {
        let sent = request
            .headers()
            .get(axum::http::header::AUTHORIZATION)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.strip_prefix("Bearer "));
        if !sent.is_some_and(|sent| same_secret(sent.as_bytes(), token.as_bytes())) {
            return (
                axum::http::StatusCode::UNAUTHORIZED,
                "the data plane token is missing or wrong",
            )
                .into_response();
        }
    }
    next.run(request).await
}

/// Whether peer routes take a request that carries no token at all, for one
/// rolling restart onto fleet-token authentication (`AGENTD_PEER_TOKEN_OPTIONAL`).
///
/// Decision (prod 2026-12-06): a node that requires the fleet token on
/// `/raft/*` cannot take appends from peers still on a build that sends
/// none, so the first restarted node of a rolling update never caught up
/// and the roll stopped with one replica down. With this set, the new
/// nodes accept tokenless peer calls (a wrong token is still refused) and
/// send the token themselves; once every node runs the new build, the next
/// roll drops the setting and the routes are strict again.
pub fn peer_token_optional() -> bool {
    static OPTIONAL: OnceLock<bool> = OnceLock::new();
    *OPTIONAL.get_or_init(|| {
        let optional = std::env::var("AGENTD_PEER_TOKEN_OPTIONAL")
            .is_ok_and(|v| matches!(v.trim(), "1" | "true" | "yes"));
        if optional {
            tracing::warn!(
                "AGENTD_PEER_TOKEN_OPTIONAL is set: peer routes accept calls without the \
                 fleet token until the next roll"
            );
        }
        optional
    })
}

/// [`require_link_token`] for peer routes (`/raft/*`, `/shard/*`,
/// `/metrics`): while [`peer_token_optional`], a call with no
/// `Authorization` header passes.
pub async fn require_peer_token(
    axum::extract::State(token): axum::extract::State<LinkToken>,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    peer_token_check(peer_token_optional(), token, request, next).await
}

async fn peer_token_check(
    optional: bool,
    token: LinkToken,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    if optional
        && !request
            .headers()
            .contains_key(axum::http::header::AUTHORIZATION)
    {
        return next.run(request).await;
    }
    require_link_token(axum::extract::State(token), request, next).await
}

/// Apply the fleet link token to node-only routes on the shared listener.
/// Public gateway routes retain their own org or install authentication.
// THREAT[TM-AUTH-043]: shard mutations and metrics require fleet authority.
pub async fn require_shard_token(
    axum::extract::State(token): axum::extract::State<LinkToken>,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    let path = request.uri().path();
    if path == "/shard" || path.starts_with("/shard/") || path == "/metrics" {
        require_peer_token(axum::extract::State(token), request, next).await
    } else {
        next.run(request).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Router, http::StatusCode, routing::get};
    use tower::ServiceExt;

    /// prod 2026-12-06: a node on the new build must take appends from a
    /// peer that sends no token while the roll is under way, and only then.
    #[tokio::test]
    async fn an_optional_peer_token_admits_tokenless_calls_but_never_a_wrong_token() {
        for (optional, authorization, expected) in [
            (true, None, StatusCode::OK),
            (true, Some("Bearer link-secret"), StatusCode::OK),
            (true, Some("Bearer wrong"), StatusCode::UNAUTHORIZED),
            (false, None, StatusCode::UNAUTHORIZED),
            (false, Some("Bearer link-secret"), StatusCode::OK),
        ] {
            let app = Router::new()
                .route("/raft/append", get(|| async { StatusCode::OK }))
                .layer(axum::middleware::from_fn(
                    move |request: axum::extract::Request, next: axum::middleware::Next| {
                        peer_token_check(
                            optional,
                            Some(Arc::<str>::from("link-secret")),
                            request,
                            next,
                        )
                    },
                ));
            let mut request = axum::http::Request::builder().uri("/raft/append");
            if let Some(value) = authorization {
                request = request.header(axum::http::header::AUTHORIZATION, value);
            }
            let response = app
                .oneshot(request.body(axum::body::Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(response.status(), expected, "{optional} {authorization:?}");
        }
    }

    #[tokio::test]
    async fn link_token_only_accepts_authorization_bearer() {
        let app = Router::new()
            .route("/install/v1/test", get(|| async { StatusCode::OK }))
            .layer(axum::middleware::from_fn_with_state(
                Some(Arc::<str>::from("link-secret")),
                require_link_token,
            ));

        for (authorization, org_header, cookie, expected) in [
            (Some("Bearer link-secret"), None, None, StatusCode::OK),
            (None, Some("link-secret"), None, StatusCode::UNAUTHORIZED),
            (
                None,
                None,
                Some("everruns_org_token=link-secret"),
                StatusCode::UNAUTHORIZED,
            ),
            (
                Some("Bearer wrong"),
                Some("link-secret"),
                Some("everruns_org_token=link-secret"),
                StatusCode::UNAUTHORIZED,
            ),
        ] {
            let mut request = axum::http::Request::builder().uri("/install/v1/test");
            if let Some(value) = authorization {
                request = request.header(axum::http::header::AUTHORIZATION, value);
            }
            if let Some(value) = org_header {
                request = request.header("X-Everruns-Org-Token", value);
            }
            if let Some(value) = cookie {
                request = request.header(axum::http::header::COOKIE, value);
            }
            let response = app
                .clone()
                .oneshot(request.body(axum::body::Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(response.status(), expected);
        }
    }

    #[tokio::test]
    async fn shard_and_metrics_routes_require_the_fleet_token() {
        let app = Router::new()
            .route("/health", get(|| async { StatusCode::OK }))
            .route("/v1/test", get(|| async { StatusCode::OK }))
            .route("/shard/stats", get(|| async { StatusCode::OK }))
            .route("/metrics", get(|| async { StatusCode::OK }))
            .layer(axum::middleware::from_fn_with_state(
                Some(Arc::<str>::from("fleet-secret")),
                require_shard_token,
            ));

        for (path, authorization, expected) in [
            ("/health", None, StatusCode::OK),
            ("/v1/test", None, StatusCode::OK),
            ("/shard/stats", None, StatusCode::UNAUTHORIZED),
            ("/metrics", None, StatusCode::UNAUTHORIZED),
            (
                "/shard/stats",
                Some("Bearer wrong"),
                StatusCode::UNAUTHORIZED,
            ),
            ("/shard/stats", Some("Bearer fleet-secret"), StatusCode::OK),
            ("/metrics", Some("Bearer fleet-secret"), StatusCode::OK),
        ] {
            let mut request = axum::http::Request::builder().uri(path);
            if let Some(value) = authorization {
                request = request.header(axum::http::header::AUTHORIZATION, value);
            }
            let response = app
                .clone()
                .oneshot(request.body(axum::body::Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(response.status(), expected, "{path}");
        }
    }
}

/// Compare two secrets in time that doesn't depend on where they differ.
pub fn same_secret(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Feed records per batch.
pub(crate) const FEED_BATCH: usize = 256;
/// How often a refused tenant asks again.
const ASK_AGAIN: Duration = Duration::from_secs(2);

/// Incarnation, primary feed position and its immutable archived population.
type PendingHealthArchive = (u64, (u64, u32), crate::store::feed_replay::HealthArchiveRef);

#[derive(Default)]
pub struct ControlLink {
    pub(crate) mutable_probe: tokio::sync::Mutex<Option<Instant>>,
    pub(crate) mutable_ready: std::sync::atomic::AtomicBool,
    /// Tenants with a request in flight, and when refused ones last asked.
    asking: Mutex<BTreeSet<String>>,
    refused_at: Mutex<BTreeMap<String, Instant>>,
    /// The `used_micros` each grant last reported to the control plane, by
    /// (tenant, grant id): an idle tenant whose usage moved past it settles
    /// again, so the group's spend shows recorded usage after its turns
    /// instead of the whole reservation until the grant closes.
    reported: Mutex<BTreeMap<(String, String), i64>>,
    /// A feed delivery is in flight.
    delivering: std::sync::atomic::AtomicBool,
    /// Delivered records waiting for their archive, and how many.
    pub(crate) feed_hold: tokio::sync::Mutex<crate::stream::feed_hold::Held>,
    pub(crate) feed_held: std::sync::atomic::AtomicUsize,
    /// The held records, for the stream's readers.
    pub(crate) feed_readable: Mutex<crate::stream::feed_hold::HeldFeed>,
    pub(crate) health_retry: Mutex<(u32, Option<Instant>)>,
    pub(crate) health_archive: Mutex<Option<PendingHealthArchive>>,
}

impl Node {
    /// Whether `s` may start a turn as far as money goes.
    pub(crate) fn allowance_ready(&self, state: &ShardState, s: &SessionState, now: i64) -> bool {
        if self.cfg.control_plane.is_none() {
            return true;
        }
        let Some(tenant) = s.tenant.as_deref() else {
            return true;
        };
        state
            .allowances
            .tenants
            .get(tenant)
            .is_some_and(|a| a.spendable(now) > 0 || a.refused.is_some())
    }

    pub(crate) async fn control_loop(self: Arc<Self>) {
        let Some(cp) = self.cfg.control_plane.clone() else {
            return;
        };
        let mut tick = tokio::time::interval(Duration::from_millis(200));
        let mut reported = 0i64;
        loop {
            tick.tick().await;
            if !self.is_leader() {
                self.control
                    .feed_held
                    .store(0, std::sync::atomic::Ordering::Release);
                continue;
            }
            // The minute that just ended. A new leader reports it again
            // even when the old one did; the control plane keeps the first.
            let minute = now_ms().div_euclid(60_000) * 60_000 - 60_000;
            if minute > reported {
                reported = minute;
                let node = self.clone();
                tokio::spawn(async move {
                    if let Err(error) = node.report_minute(minute).await {
                        tracing::debug!(error = %error.with_causes(), "minute report failed");
                    }
                });
            }
            // Decision: one feed delivery at a time, off the loop. Inline,
            // a slow feed answer (up to its 5 s timeout) held back the
            // allowance requests below, and a turn waiting for money waited
            // for the feed too.
            if !self
                .control
                .delivering
                .swap(true, std::sync::atomic::Ordering::AcqRel)
            {
                let node = self.clone();
                let cp = cp.clone();
                tokio::spawn(async move {
                    if let Err(error) = node.deliver_feed(&cp).await {
                        tracing::debug!(error = %error.with_causes(), "feed delivery failed");
                    }
                    node.control
                        .delivering
                        .store(false, std::sync::atomic::Ordering::Release);
                });
            }
            for tenant in self.tenants_to_ask(&cp) {
                let node = self.clone();
                let cp = cp.clone();
                tokio::spawn(async move {
                    if let Err(error) = node.ask(&cp, &tenant).await {
                        tracing::debug!(%tenant, error = %error.with_causes(), "allowance request failed");
                    }
                    node.control.asking.lock().remove(&tenant);
                });
            }
        }
    }

    /// Measure every member for `minute` and commit the shard's report
    /// (`Command::Report`), which the feed carries to Monitoring. A member
    /// that does not answer in two seconds is counted as not answering.
    pub(crate) async fn report_minute(&self, minute: i64) -> anyhow::Result<()> {
        use crate::api::NodeUsage;
        let members = self.members();
        let others = members
            .iter()
            .filter(|(id, _)| **id != self.cfg.node_id)
            .map(|(_, addr)| {
                let request = self
                    .shard_http
                    .get(format!("http://{addr}/shard/usage"))
                    .timeout(Duration::from_secs(2));
                async move {
                    request
                        .send()
                        .await
                        .ok()?
                        .error_for_status()
                        .ok()?
                        .json::<NodeUsage>()
                        .await
                        .ok()
                }
            });
        let answered: Vec<NodeUsage> = std::iter::once(crate::api::node_usage(self))
            .chain(
                futures::future::join_all(others)
                    .await
                    .into_iter()
                    .flatten(),
            )
            .collect();
        let fullest = answered.iter().max_by_key(|u| u.rss_bytes);
        let busiest = answered
            .iter()
            .max_by(|a, b| a.cpu_cores.total_cmp(&b.cpu_cores));
        let report = NodeReport {
            minute_unix_ms: minute,
            at_unix_ms: now_ms(),
            term: self.raft.metrics().borrow().current_term,
            leader: self.cfg.node_id.to_string(),
            nodes: members.len().max(1) as u32,
            nodes_answering: answered.len() as u32,
            rss_peak_bytes: fullest.map_or(0, |u| u.rss_bytes),
            memory_limit_bytes: fullest.map_or(0, |u| u.memory_limit_bytes),
            cpu_peak_cores: busiest.map_or(0.0, |u| u.cpu_cores),
            cpu_limit_cores: busiest.map_or(0.0, |u| u.cpu_limit_cores),
            admit_p99_ms: answered.iter().map(|u| u.admit_p99_ms).max().unwrap_or(0),
            ship_lag_p99_ms: answered
                .iter()
                .map(|u| u.ship_lag_p99_ms)
                .max()
                .unwrap_or(0),
        };
        self.propose(Command::Report { report }).await?;
        Ok(())
    }

    async fn deliver_feed(&self, cp: &ControlPlane) -> anyhow::Result<()> {
        let mut held = self.control.feed_hold.lock().await;
        {
            let state = self.shared.state.read();
            held.check(state.incarnation.max(1), state.feed.acked);
        }
        self.show_held(&held);
        let result = self.deliver_batch(cp, &mut held).await;
        self.control
            .feed_held
            .store(held.len(), std::sync::atomic::Ordering::Release);
        self.show_held(&held);
        result
    }

    async fn deliver_batch(
        &self,
        cp: &ControlPlane,
        held: &mut crate::stream::feed_hold::Held,
    ) -> anyhow::Result<()> {
        let feed_cap = crate::pressure::feed_cap(self.cfg.memory_budget);
        // A shard is retired once its feed is acknowledged.
        let draining = self.shared.state.read().draining.contains(&self.cfg.shard);
        let window = if draining {
            Duration::ZERO
        } else {
            cp.feed_archive
        };
        if held.due(window, feed_cap) {
            self.archive_held(held).await?;
        }
        let mut batch = FeedBatch {
            data_plane: cp.data_plane.clone(),
            source: self.source(),
            incarnation: self.incarnation(),
            records: Vec::new(),
        };
        let shared = self.shared.clone();
        let base = feed_json_size(&batch, crate::dp::FEED_INGEST_MAX_BYTES)?;
        let sent = held.through();
        batch.records = match tokio::task::spawn_blocking(move || {
            let state = shared.state.read();
            let through = state.feed.custody.as_ref().map(|seal| seal.through);
            let start = state.feed.records.partition_point(|record| {
                sent.is_some_and(|sent| (record.index, record.ordinal) <= sent)
            });
            feed_prefix(
                state.feed.records.range(start..).take_while(|record| {
                    through.is_none_or(|through| (record.index, record.ordinal) <= through)
                }),
                base,
            )
        })
        .await?
        {
            Ok(records) => records,
            Err(error) => {
                // It delivers and acknowledges the front of the feed.
                self.archive_held(held).await?;
                if self.deliver_live_health(cp).await? {
                    return Ok(());
                }
                return Err(error);
            }
        };
        let urgent = crate::stream::feed_hold::urgent(&batch.records);
        if urgent {
            self.archive_held(held).await?;
        }
        batch.records = self
            .custody_prefix(batch.records, batch.incarnation)
            .await?;
        let records = std::mem::take(&mut batch.records);
        let base = feed_json_size(&batch, crate::dp::FEED_INGEST_MAX_BYTES)?;
        batch.records =
            tokio::task::spawn_blocking(move || feed_prefix(records.iter(), base)).await??;
        if batch.records.is_empty() {
            return Ok(());
        }
        let ack: FeedAck = cp
            .post(
                &self.http,
                if batch
                    .records
                    .iter()
                    .any(|r| r.record.needs_mutable_endpoint())
                {
                    crate::dp::FEED_MUTABLE_PATH
                } else {
                    crate::dp::FEED_PATH
                },
            )
            .json(&batch)
            .timeout(Duration::from_secs(5))
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        let (through, accepted) = acknowledged_prefix(&batch, &ack)?;
        // A legacy pointer may be durably queued while its synchronous
        // compatibility effects hold the prefix. Retain it without adding
        // a no-progress acknowledgement to Raft on every delivery tick.
        if accepted == 0 {
            return Ok(());
        }
        if !urgent && !window.is_zero() {
            batch.records.truncate(accepted);
            let bytes = feed_json_size(&batch, usize::MAX)?;
            let acked = self.shared.state.read().feed.acked;
            self.hold(held, batch.incarnation, acked, batch.records, bytes);
            if held.due(window, feed_cap) {
                self.archive_held(held).await?;
            }
            return Ok(());
        }
        let delivered = &batch.records[..accepted];
        self.cfg
            .store
            .put_feed(&batch.source, batch.incarnation, delivered)
            .await?;
        self.propose(Command::FeedAcked { through }).await?;
        Ok(())
    }

    /// The shard's incarnation as a feed and grant number: 1 for a shard
    /// never rebuilt, then the number its rebuild claimed (`restore.rs`).
    pub(crate) fn incarnation(&self) -> u64 {
        self.shared.state.read().incarnation.max(1)
    }

    pub(crate) fn source(&self) -> String {
        format!("shard-{}", self.cfg.shard)
    }

    /// Resend `source`'s archived feed from `from_index` (feed replay).
    pub async fn replay_feed(
        &self,
        source: &str,
        incarnation: u64,
        from_index: u64,
    ) -> anyhow::Result<usize> {
        let cp = self
            .cfg
            .control_plane
            .clone()
            .ok_or_else(|| anyhow::anyhow!("no control plane configured"))?;
        let mut after = from_index.checked_sub(1).map(|index| (index, u32::MAX));
        let mut total = 0usize;
        let mut event_replay_verified = false;
        loop {
            let page = self
                .cfg
                .store
                .feed_page(source, incarnation, after, FEED_BATCH)
                .await?;
            if page.is_empty() {
                break;
            }
            let page = Arc::new(page);
            let mut offset = 0;
            while offset < page.len() {
                if let crate::store::feed_replay::FeedItem::Health(reference) = &page[offset] {
                    self.replay_health_population(&cp, source, incarnation, reference.clone())
                        .await?;
                    offset += 1;
                    total = total
                        .checked_add(1)
                        .ok_or_else(|| anyhow::anyhow!("feed replay count overflow"))?;
                    continue;
                }
                let mut batch = FeedBatch {
                    data_plane: cp.data_plane.clone(),
                    source: source.to_owned(),
                    incarnation,
                    records: Vec::new(),
                };
                let base = feed_json_size(&batch, crate::dp::FEED_INGEST_MAX_BYTES)?;
                let held = page.clone();
                batch.records = tokio::task::spawn_blocking(move || {
                    feed_prefix(
                        held[offset..].iter().map_while(|item| match item {
                            crate::store::feed_replay::FeedItem::Record(record) => Some(record),
                            crate::store::feed_replay::FeedItem::Health(_) => None,
                        }),
                        base,
                    )
                })
                .await??;
                if batch
                    .records
                    .iter()
                    .any(|record| matches!(&record.record, crate::dp::Record::Events { .. }))
                {
                    anyhow::ensure!(
                        batch.records.iter().all(|record| !matches!(
                            &record.record,
                            crate::dp::Record::Events { custody: None, .. }
                        )),
                        "legacy event pointers have no immutable replay authority"
                    );
                    if !event_replay_verified {
                        let request =
                            self.http
                                .get(format!("{}{}", cp.url, crate::dp::CAPABILITIES_PATH));
                        let request = match &cp.token {
                            Some(token) => request.bearer_auth(token),
                            None => request,
                        };
                        let mut reply = request
                            .timeout(Duration::from_secs(5))
                            .send()
                            .await?
                            .error_for_status()?;
                        let mut body = Vec::new();
                        while let Some(chunk) = reply.chunk().await? {
                            anyhow::ensure!(
                                body.len().saturating_add(chunk.len()) <= 64 << 10,
                                "replay capability metadata exceeds bound"
                            );
                            body.extend_from_slice(&chunk);
                        }
                        let capabilities: crate::dp::LinkCapabilities =
                            serde_json::from_slice(&body)?;
                        anyhow::ensure!(
                            capabilities.supports(crate::dp::FEED_EVENT_ESCROW),
                            "event replay requires a control plane supporting feed.event_escrow"
                        );
                        event_replay_verified = true;
                    }
                }
                let ack: FeedAck = cp
                    .post(
                        &self.http,
                        if batch
                            .records
                            .iter()
                            .any(|r| r.record.needs_mutable_endpoint())
                        {
                            crate::dp::FEED_MUTABLE_PATH
                        } else {
                            crate::dp::FEED_PATH
                        },
                    )
                    .json(&batch)
                    .timeout(Duration::from_secs(10))
                    .send()
                    .await?
                    .error_for_status()?
                    .json()
                    .await?;
                let (_, accepted) = acknowledged_prefix(&batch, &ack)?;
                anyhow::ensure!(
                    accepted > 0,
                    "control plane replay acknowledgment made no progress"
                );
                offset += accepted;
                total = total
                    .checked_add(accepted)
                    .ok_or_else(|| anyhow::anyhow!("feed replay count overflow"))?;
            }
            after = page
                .last()
                .map(crate::store::feed_replay::FeedItem::position);
        }
        Ok(total)
    }

    /// Tenants running or owing turns here that are low on money, or hold
    /// grants to settle as closed; marked as asking.
    fn tenants_to_ask(&self, cp: &ControlPlane) -> Vec<String> {
        let now = now_ms();
        let state = self.shared.state.read();
        let busy: BTreeSet<&str> = state
            .sessions
            .values()
            .filter(|s| s.turn_running() || s.authority.owed(now))
            .filter_map(|s| s.tenant.as_deref())
            .collect();
        let mut asking = self.control.asking.lock();
        let mut refused_at = self.control.refused_at.lock();
        let reported = self.control.reported.lock();
        let mut out = Vec::new();
        let tenants: BTreeSet<&str> = busy
            .iter()
            .copied()
            .chain(state.allowances.tenants.keys().map(String::as_str))
            .collect();
        for tenant in tenants {
            if asking.contains(tenant) {
                continue;
            }
            let allowance = state.allowances.tenants.get(tenant);
            let closable = allowance.is_some_and(|a| a.settlements(now).iter().any(|s| s.closed));
            let low = busy.contains(tenant)
                && allowance.is_none_or(|a| a.spendable(now) < cp.want_micros / 4);
            let unsettled = !busy.contains(tenant)
                && allowance.is_some_and(|a| {
                    a.settlements(now).iter().any(|s| {
                        let key = (tenant.to_owned(), s.grant_id.clone());
                        reported.get(&key).copied().unwrap_or(0) != s.used_micros
                    })
                });
            let refused = allowance.is_some_and(|a| a.refused.is_some());
            if refused
                && !closable
                && refused_at
                    .get(tenant)
                    .is_some_and(|at| at.elapsed() < ASK_AGAIN)
            {
                continue;
            }
            if low || closable || unsettled {
                if refused {
                    refused_at.insert(tenant.to_owned(), Instant::now());
                }
                asking.insert(tenant.to_owned());
                out.push(tenant.to_owned());
            }
        }
        out
    }

    /// Ask the control plane for `tenant`'s allowance, settling its grants,
    /// and commit the answer.
    async fn ask(&self, cp: &ControlPlane, tenant: &str) -> anyhow::Result<()> {
        let now = now_ms();
        let (request, settlements, busy) = {
            let state = self.shared.state.read();
            let allowance = state.allowances.tenants.get(tenant);
            let busy = state.sessions.values().any(|s| {
                s.tenant.as_deref() == Some(tenant) && (s.turn_running() || s.authority.owed(now))
            });
            (
                allowance.map_or(0, |a| a.requests),
                allowance.map(|a| a.settlements(now)).unwrap_or_default(),
                busy,
            )
        };
        let body = AllowanceRequest {
            request_id: format!(
                "{}/{}/{tenant}/{request}",
                self.source(),
                self.incarnation()
            ),
            shard: self.source(),
            incarnation: self.incarnation(),
            want_micros: if busy { cp.want_micros } else { 0 },
            settlements: settlements.clone(),
        };
        let grant: AllowanceGrant = cp
            .post(&self.http, &crate::dp::allowances_path(tenant))
            .json(&body)
            .timeout(Duration::from_secs(5))
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        let granted = (grant.granted_micros > 0).then(|| {
            (
                grant.grant_id.clone(),
                crate::allowance::Grant {
                    granted_micros: grant.granted_micros,
                    per_call_micros: grant.per_call_micros.unwrap_or(cp.per_call_micros),
                    spend_until_ms: grant.spend_until_unix_ms,
                    used_micros: 0,
                    overrun_micros: 0,
                },
            )
        });
        {
            let mut reported = self.control.reported.lock();
            for s in &settlements {
                let key = (tenant.to_owned(), s.grant_id.clone());
                if s.closed {
                    reported.remove(&key);
                } else {
                    reported.insert(key, s.used_micros);
                }
            }
        }
        let refused = match (&granted, body.want_micros) {
            (None, want) if want > 0 => Some(grant.reason.unwrap_or_else(|| "exhausted".into())),
            _ => None,
        };
        self.propose(Command::Allowance {
            tenant: tenant.to_owned(),
            request,
            grant: granted,
            refused,
            closed: settlements
                .into_iter()
                .filter(|s| s.closed)
                .map(|s| s.grant_id)
                .collect(),
        })
        .await?;
        Ok(())
    }
}

/// Count without allocating JSON, stopping serialization at the hard bound.
fn feed_json_size(value: &impl serde::Serialize, limit: usize) -> anyhow::Result<usize> {
    struct Count {
        bytes: usize,
        limit: usize,
    }
    impl std::io::Write for Count {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            if bytes.len() > self.limit.saturating_sub(self.bytes) {
                return Err(std::io::Error::other("feed record exceeds its byte limit"));
            }
            self.bytes += bytes.len();
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut count = Count { bytes: 0, limit };
    serde_json::to_writer(&mut count, value)?;
    Ok(count.bytes)
}

/// Retain only one bounded encoded prefix. Ordinary sends run this off the
/// async runtime before cloning records; replay uses the same wire limit.
fn feed_prefix<'a>(
    records: impl Iterator<Item = &'a crate::dp::FeedRecord>,
    base: usize,
) -> anyhow::Result<Vec<crate::dp::FeedRecord>> {
    const TARGET: usize = 1 << 20;
    let max = crate::dp::FEED_INGEST_MAX_BYTES;
    anyhow::ensure!(base < max, "feed metadata exceeds its byte limit");
    let mut out = Vec::new();
    let mut bytes = base;
    for record in records.take(FEED_BATCH) {
        if !out.is_empty() && bytes >= TARGET {
            break;
        }
        let size = match feed_json_size(record, max - base) {
            Ok(size) => size.saturating_add(1),
            Err(error) if out.is_empty() => return Err(error),
            Err(_) => break,
        };
        if bytes.saturating_add(size) > max {
            anyhow::ensure!(!out.is_empty(), "feed record exceeds its byte limit");
            break;
        }
        if !out.is_empty() && bytes + size > TARGET {
            break;
        }
        bytes += size;
        out.push(record.clone());
    }
    Ok(out)
}

/// A lost ack can leave the CP ahead of this leader. Archive every resent
/// prefix before dropping it; never let an ahead cursor skip unarchived rows.
fn acknowledged_prefix(batch: &FeedBatch, ack: &FeedAck) -> anyhow::Result<((u64, u32), usize)> {
    anyhow::ensure!(
        ack.source == batch.source && ack.incarnation == batch.incarnation,
        "feed acknowledgment identifies a different source"
    );
    let through = batch.records.last().map_or(ack.stored_through, |record| {
        ack.stored_through.min((record.index, record.ordinal))
    });
    let accepted = batch
        .records
        .iter()
        .take_while(|record| (record.index, record.ordinal) <= through)
        .count();
    Ok((through, accepted))
}

#[cfg(test)]
mod feed_batch_tests {
    use super::*;
    fn row(index: u64, bytes: usize) -> crate::dp::FeedRecord {
        crate::dp::FeedRecord {
            index,
            ordinal: 0,
            org_id: "org".into(),
            at_unix_ms: 0,
            labels: Default::default(),
            record: crate::dp::Record::OrgEvent {
                kind: "test".into(),
                detail: "x".repeat(bytes),
            },
        }
    }
    fn batch(records: Vec<crate::dp::FeedRecord>) -> FeedBatch {
        FeedBatch {
            data_plane: "plane".into(),
            source: "shard".into(),
            incarnation: 1,
            records,
        }
    }
    #[test]
    fn batches_bound_encoded_bytes_before_cloning_a_prefix() {
        let input = [row(1, 700_000), row(2, 700_000), row(3, 700_000)];
        let base = feed_json_size(&batch(Vec::new()), crate::dp::FEED_INGEST_MAX_BYTES).unwrap();
        let prefix = feed_prefix(input.iter(), base).unwrap();
        assert_eq!(prefix.len(), 1);
        assert_eq!(prefix[0].index, 1);
        let encoded = serde_json::to_vec(&batch(prefix)).unwrap();
        assert!(encoded.len() <= crate::dp::FEED_INGEST_MAX_BYTES);
        assert!(feed_prefix([row(1, crate::dp::FEED_INGEST_MAX_BYTES)].iter(), base).is_err());
    }
    #[test]
    fn oversized_health_is_not_cloned_into_an_ordinary_or_sealed_prefix() {
        let mut huge = row(2, 0);
        huge.record = crate::dp::Record::Health {
            minute_unix_ms: 60_000,
            term: 1,
            leader: "node".into(),
            nodes: 1,
            nodes_answering: 1,
            sessions: 1,
            running_turns: 0,
            lag_ms: 0,
            queued: 0,
            resumed_turns: 0,
            forwarded: 0,
            rss_peak_bytes: 0,
            memory_limit_bytes: 0,
            cpu_peak_cores: 0.0,
            cpu_limit_cores: 0.0,
            admit_p99_ms: 0,
            ship_lag_p99_ms: 0,
            orgs: (0..100_000)
                .map(|_| crate::dp::OrgHealth {
                    org_id: "org".into(),
                    sessions: 1,
                    running_turns: 0,
                    queued: 0,
                    agents_working: 0,
                })
                .collect(),
        };
        let input = [row(1, 1), huge];
        let base = feed_json_size(&batch(Vec::new()), crate::dp::FEED_INGEST_MAX_BYTES).unwrap();
        let selected = feed_prefix(input.iter(), base).unwrap();
        assert_eq!(selected.len(), 1);
        assert_eq!(selected[0].index, 1);
        assert!(
            feed_prefix(input[1..].iter(), base).is_err(),
            "front Health needs streaming handoff"
        );
        let through = (1, 0);
        let sealed = feed_prefix(
            input
                .iter()
                .take_while(|row| (row.index, row.ordinal) <= through),
            base,
        )
        .unwrap();
        assert_eq!(sealed.len(), 1);
        assert!(
            matches!(&input[1].record,crate::dp::Record::Health{orgs,..} if orgs.len()==100_000)
        );
    }

    #[test]
    fn an_ahead_ack_cannot_skip_the_next_unarchived_prefix() {
        let batch = batch(vec![row(1, 1), row(2, 1)]);
        let ack = FeedAck {
            source: batch.source.clone(),
            incarnation: 1,
            stored_through: (4, 0),
        };
        assert_eq!(acknowledged_prefix(&batch, &ack).unwrap(), ((2, 0), 2));
        let wrong = FeedAck {
            source: "other".into(),
            ..ack
        };
        assert!(acknowledged_prefix(&batch, &wrong).is_err());
    }
}
