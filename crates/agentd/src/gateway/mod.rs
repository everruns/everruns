//! The stateless public API: a subset of the Everruns `/v1` session API.
//!
//! A gateway finds a session's shard through the directory (cached), then
//! talks to any node of that shard; nodes forward writes to their leader.
//! Creating and admitting go through the shard nodes' Everruns Engine
//! (`Engine::create_registered`, `Session::send_with_id`): admission returns
//! once Engine's admit command is committed on a quorum, which is the
//! durable receipt. The Everruns-shaped session calls are in
//! `gateway_v1.rs`; a session's stream comes from its stream node
//! (`stream.rs`).

pub mod data_plane;
pub mod fs;
pub mod input;
pub(crate) mod permissions;
pub mod reads;
pub mod sse;
pub(crate) mod storage;
pub(crate) mod storage_batch;
pub mod v1;
pub(crate) mod wait;
pub mod work;

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use everruns_contracts::typed_id::{MessageId, SessionId};
use parking_lot::Mutex;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::api::{Lookup, SessionView, ShardReply, Stats};
use crate::cluster::TopologySource;
use crate::node::Proposed;
use crate::state::{Command, Placed, Response, ShardId};

type ApiError = (StatusCode, String);

fn unavailable(error: impl std::fmt::Display) -> ApiError {
    (StatusCode::SERVICE_UNAVAILABLE, error.to_string())
}

/// A shard short of memory refused new work: the caller retries later
/// (`retry_after` adds the hint as a header).
fn busy(shard: ShardId, retry_after_ms: u64) -> ApiError {
    (
        StatusCode::TOO_MANY_REQUESTS,
        format!("shard {shard} is short of memory; retry after {retry_after_ms} ms"),
    )
}

/// Every 429 tells the caller when to retry.
///
/// Decision: one hint for every refusal (the shard's own, rounded up to
/// seconds), carried as a header by this layer, so the error type stays a
/// status and a message.
async fn retry_after(
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    let mut response = next.run(request).await;
    if response.status() == StatusCode::TOO_MANY_REQUESTS {
        let seconds = crate::pressure::RETRY_AFTER_MS.div_ceil(1000);
        response
            .headers_mut()
            .entry(axum::http::header::RETRY_AFTER)
            .or_insert_with(|| axum::http::HeaderValue::from(seconds));
    }
    response
}

/// How long a gateway call may take, over every member it tries.
const CALL_DEADLINE: Duration = Duration::from_secs(45);

/// How long one try at one member may take.
const ATTEMPT_TIMEOUT: Duration = Duration::from_secs(10);

pub struct Gateway {
    runtime_catalog: std::sync::OnceLock<
        Arc<everruns_contracts::runtime::capability_catalog::CapabilityCatalog>,
    >,
    capabilities: std::sync::OnceLock<Arc<everruns_core::capabilities::CapabilityRegistry>>,
    drivers: std::sync::OnceLock<Arc<everruns::hosting::services::DriverRegistry>>,
    topology: TopologySource,
    /// The directory shard's shard registry, refreshed every second.
    registry: Mutex<crate::api::Registry>,
    /// Each shard's load, refreshed with the registry; placement and the
    /// rebalancer read it.
    loads: Mutex<BTreeMap<ShardId, crate::api::ShardLoad>>,
    pub(crate) http: crate::api::shard_http::ShardHttp,
    cache: moka::sync::Cache<SessionId, ShardId>,
    next: AtomicUsize,
    /// Messages admitted (`accepted`, `duplicate`) and sessions created.
    pub admitted: crate::prom::Counters,
    /// The last minute of admissions, gateway to answer.
    pub admit_window: crate::prom::Window,
    pub created: crate::prom::Counters,
    /// Moves the rebalancer (on this node) started.
    pub rebalanced: crate::prom::Counters,
    /// Org tokens, when required (`org_token`).
    org_tokens: std::sync::OnceLock<Arc<crate::org_token::OrgTokens>>,
    /// Assigned tenants never change; an unassigned session is not cached.
    tenants: Mutex<HashMap<SessionId, String>>,
    /// The data plane's key, when linked (`ControlPlane::dp_key`).
    dp_key: Mutex<Option<everruns_contracts::dataplane_seal::Key>>,
    /// Each shard's stream view, for finding a session's stream node.
    pub(crate) views: crate::stream::Deliver,
    /// The install this gateway serves the push API for (`install.rs`).
    install: std::sync::OnceLock<Arc<crate::install::Install>>,
}

impl Gateway {
    #[expect(
        clippy::expect_used,
        reason = "a client with no TLS config only fails to build when the TLS backend cannot start, and a gateway is useless without one"
    )]
    pub fn new(topology: TopologySource) -> Arc<Self> {
        let gateway = Arc::new(Self {
            runtime_catalog: Default::default(),
            capabilities: Default::default(),
            drivers: Default::default(),
            topology,
            registry: Mutex::default(),
            loads: Mutex::default(),
            http: crate::api::shard_http::ShardHttp::new(
                reqwest::Client::builder()
                    .no_proxy() // fleet traffic is direct, whatever the system proxy says
                    .pool_max_idle_per_host(512)
                    .tcp_nodelay(true)
                    .build()
                    .expect("http client"),
                crate::node_control::link_token().map(Arc::from),
            ),
            // Placement is a hint: moves correct stale entries on use. Cap
            // the hint across long-lived gateways and expire old placements.
            cache: moka::sync::Cache::builder()
                .max_capacity(100_000)
                .time_to_live(Duration::from_secs(30 * 60))
                .build(),
            next: AtomicUsize::new(0),
            admitted: Default::default(),
            admit_window: Default::default(),
            created: Default::default(),
            rebalanced: Default::default(),
            org_tokens: std::sync::OnceLock::new(),
            tenants: Mutex::default(),
            dp_key: Mutex::new(crate::executor::data_plane_key().ok().flatten()),
            views: Default::default(),
            install: std::sync::OnceLock::new(),
        });
        if let Some(tokens) = crate::org_token::OrgTokens::from_env() {
            gateway.require_org_tokens(tokens);
        }
        let weak = Arc::downgrade(&gateway);
        tokio::spawn(async move {
            while let Some(gateway) = weak.upgrade() {
                gateway.refresh_registry().await;
                gateway.refresh_loads().await;
                drop(gateway);
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        });
        gateway
    }

    /// Require `token` on `/install/v1` and send it to internal shard routes.
    /// Operator composition also applies when restoring historical images.
    pub fn set_capability_catalog(
        &self,
        catalog: Option<Arc<everruns_contracts::runtime::capability_catalog::CapabilityCatalog>>,
    ) {
        if let Some(catalog) = catalog {
            let _ = self.runtime_catalog.set(catalog);
        }
    }
    pub(crate) fn project_runtime_image(
        &self,
        image: &mut crate::state::SessionState,
    ) -> anyhow::Result<()> {
        let Some(catalog) = self.runtime_catalog.get() else {
            return Ok(());
        };
        image.definition = Arc::new(
            catalog
                .project(&image.definition)
                .map_err(anyhow::Error::msg)?,
        );
        if let Some(pending) = image.next_definition.as_mut() {
            *pending = catalog.project(pending).map_err(anyhow::Error::msg)?;
        }
        Ok(())
    }

    /// Native capability composition for starter-file resolution.
    pub fn set_capability_registry(
        &self,
        registry: Arc<everruns_core::capabilities::CapabilityRegistry>,
    ) {
        let _ = self.capabilities.set(registry);
    }
    pub(crate) fn capability_registry(
        &self,
    ) -> Arc<everruns_core::capabilities::CapabilityRegistry> {
        self.capabilities
            .get()
            .cloned()
            .unwrap_or_else(crate::host::portable_registry)
    }

    /// The model drivers of the host's build, which its providers may name.
    pub fn set_driver_registry(&self, drivers: Arc<everruns::hosting::services::DriverRegistry>) {
        let _ = self.drivers.set(drivers);
    }

    pub(crate) fn driver_registry(&self) -> Arc<everruns::hosting::services::DriverRegistry> {
        self.drivers
            .get_or_init(|| Arc::new(crate::providers::drivers(&crate::host::StandardHost::new())))
            .clone()
    }

    pub fn set_link_token(&self, token: Option<String>) {
        self.http.set_token(token.map(Arc::from));
    }

    /// Use `key` as the data plane's key.
    pub fn set_dp_key(&self, key: Option<everruns_contracts::dataplane_seal::Key>) {
        *self.dp_key.lock() = key;
    }

    /// The data plane's key; none when this data plane is not linked.
    pub fn dp_key(&self) -> Option<everruns_contracts::dataplane_seal::Key> {
        *self.dp_key.lock()
    }

    pub fn link_token(&self) -> crate::node_control::LinkToken {
        self.http.token()
    }

    /// Require an org token on every `/v1` call (`org_token`).
    pub fn require_org_tokens(&self, tokens: Arc<crate::org_token::OrgTokens>) {
        let _ = self.org_tokens.set(tokens);
    }

    /// `session`'s tenant, read through a Raft read index, then cached once assigned.
    pub(crate) async fn session_tenant(
        &self,
        session: SessionId,
    ) -> Result<Option<String>, ApiError> {
        if let Some(tenant) = self.tenants.lock().get(&session) {
            return Ok(Some(tenant.clone()));
        }
        // Create and Assign are separate commits. A follower's local view
        // may still be unassigned after create returned, so authorization
        // must use a read barrier rather than cache that stale view.
        let tenant: Option<String> = self
            .with_shard(session, |shard| async move {
                match self.read(shard, &Command::Tenant { session }).await? {
                    Response::Value { value } => serde_json::from_value(value)
                        .map(Lookup::Here)
                        .map_err(unavailable),
                    Response::NotFound => Ok(Lookup::Missing),
                    Response::Moved { shard } => Ok(Lookup::Moved { shard }),
                    other => Err(unavailable(format!("tenant: {other:?}"))),
                }
            })
            .await?;
        // A request concurrent with creation may precede Assign even in
        // log order. Only an assigned tenant is immutable and cacheable.
        if let Some(tenant) = &tenant {
            let mut tenants = self.tenants.lock();
            if tenants.len() > 100_000 {
                tenants.clear();
            }
            tenants.insert(session, tenant.clone());
        }
        Ok(tenant)
    }

    /// The fleet's topology: the file (seed nodes and the directory shard)
    /// overlaid with the registry, which holds each shard's live membership.
    ///
    /// Decision: the file only seeds. A shard is added by starting its nodes
    /// (they register with the directory), and a shard's nodes change with
    /// Raft membership changes, so nothing has to edit the file or restart
    /// a gateway.
    pub fn topology(&self) -> Result<crate::cluster::Topology, ApiError> {
        let mut topology = self.topology.read().map_err(unavailable)?;
        let registry = self.registry.lock();
        for (shard, members) in &registry.shards {
            if !members.is_empty() {
                topology.shards.insert(*shard, members.clone());
            }
        }
        // A retired shard is gone even if the seed file still names it.
        topology
            .shards
            .retain(|shard, _| !registry.retired.contains(shard));
        Ok(topology)
    }

    /// Take the directory's registry as read locally by a directory node,
    /// whose own entry may be the stale one a remote read would go through.
    pub(crate) fn set_registry(&self, registry: crate::api::Registry) {
        *self.registry.lock() = registry;
    }

    pub async fn refresh_registry(&self) {
        let _ = self.try_refresh_registry().await;
    }

    /// Refresh from a responding directory replica. Callers that remove
    /// old directory data must not act on a cached view after a failed read.
    pub(crate) async fn try_refresh_registry(&self) -> bool {
        let Ok(topology) = self.topology() else {
            return false;
        };
        // The cached registry may name the directory's old addresses (its
        // shard was rebuilt elsewhere): try the seed file's as well, or a
        // gateway could never learn the new ones (prod 2026-12-18).
        let mut addrs = topology.nodes(topology.directory_shard);
        if let Ok(seed) = self.topology.read() {
            for addr in seed.nodes(topology.directory_shard) {
                if !addrs.contains(&addr) {
                    addrs.push(addr);
                }
            }
        }
        for addr in addrs {
            let response = self
                .http
                .get(format!("http://{addr}/shard/registry"))
                .timeout(Duration::from_secs(2))
                .send()
                .await;
            if let Ok(response) = response
                && response.status().is_success()
                && let Ok(registry) = response.json().await
            {
                *self.registry.lock() = registry;
                return true;
            }
        }
        false
    }

    async fn refresh_loads(&self) {
        let Ok(topology) = self.topology() else {
            return;
        };
        let mut loads = BTreeMap::new();
        for shard in topology.shards.keys().copied() {
            for addr in topology.nodes(shard) {
                let response = self
                    .http
                    .get(format!("http://{addr}/shard/load"))
                    .timeout(Duration::from_secs(2))
                    .send()
                    .await;
                if let Ok(response) = response
                    && response.status().is_success()
                    && let Ok(load) = response.json::<crate::api::ShardLoad>().await
                {
                    loads.insert(shard, load);
                    break;
                }
            }
        }
        *self.loads.lock() = loads;
    }

    /// Shards being emptied: no new sessions, and the rebalancer moves
    /// theirs out.
    pub fn draining(&self) -> std::collections::BTreeSet<ShardId> {
        self.registry.lock().draining.clone()
    }

    pub async fn set_draining(&self, shard: ShardId, drain: bool) -> Result<Json<Value>, ApiError> {
        let directory = self.directory_shard()?;
        if drain && shard == directory {
            // Decision: the directory shard holds the directory; retiring it
            // would need the directory itself to move. Not supported.
            return Err((
                StatusCode::CONFLICT,
                "the directory shard cannot be drained".into(),
            ));
        }
        match self
            .propose(directory, &Command::DrainShard { shard, drain })
            .await?
        {
            Response::Ok | Response::Duplicate => {}
            Response::NotFound => {
                return Err((StatusCode::NOT_FOUND, format!("unknown shard {shard}")));
            }
            other => return Err((StatusCode::CONFLICT, format!("{other:?}"))),
        }
        self.refresh_registry().await;
        let load: crate::api::ShardLoad = self.call(shard, "/shard/load", None).await?;
        Ok(Json(
            json!({ "shard": shard, "draining": drain, "load": load }),
        ))
    }

    /// The last known load of every reachable shard.
    pub fn loads(&self) -> BTreeMap<ShardId, crate::api::ShardLoad> {
        self.loads.lock().clone()
    }

    /// Sessions the rebalancer may move out of `shard` (see `/shard/movable`).
    pub async fn movable(
        &self,
        shard: ShardId,
        n: usize,
        kind: &str,
    ) -> Result<Vec<SessionId>, ApiError> {
        self.call(shard, &format!("/shard/movable?n={n}&kind={kind}"), None)
            .await
    }

    /// Where a new session goes: the less loaded of two random shards.
    ///
    /// Decision: two random choices, not the global minimum. Every gateway
    /// places from a load view up to a second old; all of them sending
    /// every new session to the one emptiest shard would overfill it before
    /// the next refresh, while two choices spread a burst and still steer
    /// clearly away from full shards. The cached load is bumped on each
    /// placement so one gateway's own burst counts at once.
    ///
    /// A shard short of memory (`ShardLoad::closed`) gets none while any other
    /// shard takes them.
    fn place(&self, shards: &[ShardId]) -> ShardId {
        let mut loads = self.loads.lock();
        let open: Vec<ShardId> = shards
            .iter()
            .copied()
            .filter(|c| !loads.get(c).is_some_and(|l| l.closed))
            .collect();
        let shards = if open.is_empty() { shards } else { &open };
        let pick = if shards.len() < 2 {
            shards[0]
        } else {
            let i = rand::random_range(0..shards.len());
            let mut j = rand::random_range(0..shards.len() - 1);
            if j >= i {
                j += 1;
            }
            let (a, b) = (shards[i], shards[j]);
            // A shard with no known load is new or unreachable: prefer the
            // known one unless both are unknown.
            match (loads.get(&a), loads.get(&b)) {
                (Some(la), Some(lb)) => {
                    if lb.score() < la.score() {
                        b
                    } else {
                        a
                    }
                }
                (Some(_), None) | (None, None) => a,
                (None, Some(_)) => b,
            }
        };
        if let Some(load) = loads.get_mut(&pick) {
            load.sessions += 1;
        }
        pick
    }

    pub(crate) fn nodes(&self, shard: ShardId) -> Result<Vec<String>, ApiError> {
        let topology = self.topology()?;
        let nodes = topology.nodes(shard);
        if nodes.is_empty() {
            return Err((StatusCode::NOT_FOUND, format!("unknown shard {shard}")));
        }
        Ok(nodes)
    }

    /// Call `path` on the shard's nodes, starting from a rotating one, until
    /// one answers.
    pub(crate) async fn call<T: DeserializeOwned>(
        &self,
        shard: ShardId,
        path: &str,
        body: Option<&Value>,
    ) -> Result<T, ApiError> {
        self.call_within(shard, path, body, ATTEMPT_TIMEOUT).await
    }

    /// [`call`](Self::call) for a request that may take up to `attempt` at
    /// one member (a long poll).
    pub(crate) async fn call_within<T: DeserializeOwned>(
        &self,
        shard: ShardId,
        path: &str,
        body: Option<&Value>,
        attempt_timeout: Duration,
    ) -> Result<T, ApiError> {
        let nodes = self.nodes(shard)?;
        let start = self.next.fetch_add(1, Ordering::Relaxed);
        // Decision: each try gets at most `ATTEMPT_TIMEOUT`, so a member
        // that accepts connections but never answers (a hung or stopped
        // process; the kernel still completes the handshake) costs one try,
        // not the whole call. Before, one try could outlast the deadline
        // and the gateway never reached the healthy members (found by
        // `prove_follower_catchup.py`). A retried proposal is safe: every
        // command a gateway proposes is idempotent by its id or seed.
        let deadline = Instant::now() + CALL_DEADLINE.max(attempt_timeout * 2);
        let mut last_error = String::new();
        let mut attempt = 0usize;
        while let Some(left) = deadline.checked_duration_since(Instant::now()) {
            let addr = &nodes[(start + attempt) % nodes.len()];
            attempt += 1;
            let url = format!("http://{addr}{path}");
            let request = match body {
                Some(body) => self.http.post(url).json(body),
                None => self.http.get(url),
            };
            match request.timeout(left.min(attempt_timeout)).send().await {
                Ok(response) if response.status().is_success() => {
                    return response.json().await.map_err(unavailable);
                }
                Ok(response) => last_error = format!("{addr}: {}", response.status()),
                Err(error) => last_error = format!("{addr}: {error}"),
            }
            if attempt.is_multiple_of(nodes.len()) {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        }
        Err(unavailable(last_error))
    }

    pub async fn propose(&self, shard: ShardId, command: &Command) -> Result<Response, ApiError> {
        let body = serde_json::to_value(command).map_err(unavailable)?;
        let proposed: Proposed = self.call(shard, "/shard/propose", Some(&body)).await?;
        Ok(proposed.response)
    }

    /// Read shard metadata after its Raft read barrier. During a rolling
    /// upgrade, an old node returns 404 for `/shard/query`; use the old
    /// idempotent proposal path until a new node is available.
    async fn read(&self, shard: ShardId, command: &Command) -> Result<Response, ApiError> {
        let nodes = self.nodes(shard)?;
        let start = self.next.fetch_add(1, Ordering::Relaxed);
        let mut old_node = false;
        let mut last_error = String::new();
        let deadline = Instant::now() + CALL_DEADLINE;
        let mut attempt = 0usize;
        while let Some(left) = deadline.checked_duration_since(Instant::now()) {
            let addr = &nodes[(start + attempt) % nodes.len()];
            attempt += 1;
            let url = format!("http://{addr}/shard/query");
            match self
                .http
                .post(url)
                .json(command)
                .timeout(left.min(ATTEMPT_TIMEOUT))
                .send()
                .await
            {
                Ok(response) if response.status().is_success() => {
                    return response.json().await.map_err(unavailable);
                }
                Ok(response) if response.status() == StatusCode::NOT_FOUND => old_node = true,
                Ok(response) => last_error = format!("{addr}: {}", response.status()),
                Err(error) => last_error = format!("{addr}: {error}"),
            }
            if attempt.is_multiple_of(nodes.len()) {
                if old_node {
                    return self.propose(shard, command).await;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        }
        Err(unavailable(last_error))
    }

    /// Serve `install`'s push API (set before [`router`] is built).
    pub fn set_install(&self, install: Arc<crate::install::Install>) {
        let _ = self.install.set(install);
    }

    pub fn install(&self) -> Option<Arc<crate::install::Install>> {
        self.install.get().cloned()
    }

    pub fn directory_shard(&self) -> Result<ShardId, ApiError> {
        Ok(self.topology()?.directory_shard)
    }

    /// The shard holding `session`'s directory entry.
    pub fn directory_of(&self, session: SessionId) -> Result<ShardId, ApiError> {
        self.slot_owner(crate::state::slot_of(session))
    }

    pub(crate) fn slot_owner(&self, slot: u16) -> Result<ShardId, ApiError> {
        let owner = self.registry.lock().slots.get(&slot).copied();
        match owner {
            Some(shard) => Ok(shard),
            None => self.directory_shard(),
        }
    }

    /// Record that `session` lives in `shard` at `generation`, over the
    /// entry at `previous` (see `Command::Place`).
    pub async fn place_entry(
        &self,
        session: SessionId,
        shard: ShardId,
        generation: u64,
        previous: u64,
    ) -> Result<Response, ApiError> {
        let command = Command::Place {
            session,
            shard,
            generation,
            previous,
        };
        self.directory_command(session, &command).await
    }

    /// `session`'s directory entry, read through a Raft read index.
    pub async fn placement(&self, session: SessionId) -> Result<Option<Placed>, ApiError> {
        match self
            .directory_command(session, &Command::Locate { session })
            .await?
        {
            Response::Placement { current } => Ok(current),
            other => Err(unavailable(format!("locate: {other:?}"))),
        }
    }

    /// Propose `command` to the shard holding `session`'s directory slot,
    /// following a slot that is being handed over.
    async fn directory_command(
        &self,
        session: SessionId,
        command: &Command,
    ) -> Result<Response, ApiError> {
        let mut owner = self.directory_of(session)?;
        for _ in 0..5 {
            let response = if matches!(command, Command::Locate { .. }) {
                self.read(owner, command).await?
            } else {
                self.propose(owner, command).await?
            };
            match response {
                Response::Moved { shard: next } => owner = next,
                other => return Ok(other),
            }
        }
        Err(unavailable("directory slot keeps moving"))
    }

    /// The shard a session lives in, from the cache or the directory.
    pub async fn locate(&self, session: SessionId) -> Result<ShardId, ApiError> {
        let cached = self.cache.get(&session);
        if let Some(shard) = cached {
            // A cached shard that has since retired is stale.
            if self.topology()?.shards.contains_key(&shard) {
                return Ok(shard);
            }
            self.forget(session);
        }
        let mut uncertain = false;
        for attempt in 0..2 {
            if attempt > 0 {
                // The slot may have moved since the last registry refresh.
                self.refresh_registry().await;
            }
            let directory = self.directory_of(session)?;
            // A replica may not have applied a fresh placement yet; ask each.
            // Only an explicit null from every member can prove absence.
            for addr in self
                .nodes(directory)
                .map_err(|(_, message)| unavailable(message))?
            {
                let url = format!("http://{addr}/shard/directory/{session}");
                let response = self
                    .http
                    .get(url)
                    .timeout(Duration::from_secs(5))
                    .send()
                    .await;
                match response {
                    Ok(response) if response.status() == StatusCode::OK => {
                        match response.json::<Option<Placed>>().await {
                            Ok(Some(Placed { shard, .. })) => {
                                self.cache.insert(session, shard);
                                return Ok(shard);
                            }
                            Ok(None) => {}
                            Err(_) => uncertain = true,
                        }
                    }
                    _ => uncertain = true,
                }
            }
        }
        if !uncertain {
            Err((
                StatusCode::NOT_FOUND,
                format!("session {session} not found"),
            ))
        } else {
            Err(unavailable(format!(
                "could not confirm placement for session {session}"
            )))
        }
    }

    pub(crate) fn forget(&self, session: SessionId) {
        self.cache.invalidate(&session);
    }

    /// Run `f` against the session's shard, following moves.
    pub(crate) async fn with_shard<T, F, Fut>(
        &self,
        session: SessionId,
        f: F,
    ) -> Result<T, ApiError>
    where
        F: Fn(ShardId) -> Fut,
        Fut: std::future::Future<Output = Result<Lookup<T>, ApiError>>,
    {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let shard = self.locate(session).await?;
            match f(shard).await? {
                Lookup::Here(value) => return Ok(value),
                Lookup::Moved { shard } => {
                    self.cache.insert(session, shard);
                }
                Lookup::Missing => {
                    self.forget(session);
                    if Instant::now() > deadline {
                        return Err((StatusCode::NOT_FOUND, "session not found".into()));
                    }
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            }
        }
    }

    /// Create a session running the agent `definition` describes (an
    /// Everruns agent package manifest). With `id`, creating is idempotent:
    /// a retry, or a parent re-delegating after a crash, finds the session
    /// it made.
    pub async fn create(
        &self,
        definition: Value,
        shard: Option<ShardId>,
        id: Option<SessionId>,
        tenant: Option<String>,
    ) -> Result<Value, ApiError> {
        self.create_running(definition, shard, id, tenant, None, Joining::default())
            .await
    }

    /// [`Self::create`] for a session of the control plane's agent
    /// `agent_ref` ([`crate::platform::Platform::agent_ref`]), joining it
    /// as `joining` says (its Memory, whether it is being imported).
    pub async fn create_running(
        &self,
        definition: Value,
        shard: Option<ShardId>,
        id: Option<SessionId>,
        tenant: Option<String>,
        agent_ref: Option<String>,
        joining: Joining,
    ) -> Result<Value, ApiError> {
        let Joining {
            memory,
            servers,
            importing,
            subagent,
            owner,
            labels,
        } = joining;
        // Reject a malformed definition here, not at its first turn. Whether
        // a node has the tools and provider it names shows at the turn.
        let agent = crate::host::package(&definition)
            .map_err(|error| (StatusCode::BAD_REQUEST, format!("agent: {error}")))?
            .manifest()
            .name
            .clone();
        // A known id keeps its shard; placing and creating again are no-ops.
        let known = match id {
            Some(session) => self.locate(session).await.ok(),
            None => None,
        };
        let topology = self.topology()?;
        let draining = self.draining();
        let mut shards: Vec<ShardId> = topology
            .shards
            .keys()
            .copied()
            .filter(|c| !draining.contains(c))
            .collect();
        let session = id.unwrap_or_default();
        // Place first: a session the directory cannot find is unreachable,
        // and an orphan placement costs nothing. A shard that started
        // draining since the last registry refresh refuses; pick another.
        // A known session is already placed.
        let requested = shard;
        let shard = loop {
            if let Some(shard) = known {
                break shard;
            }
            if shards.is_empty() {
                return Err(unavailable("no shard takes new sessions"));
            }
            let shard = requested.unwrap_or_else(|| self.place(&shards));
            let placed = self.place_entry(session, shard, 1, 0).await?;
            match placed {
                Response::Ok | Response::Duplicate => break shard,
                // Placed before (a retry the lookup missed): it stays there.
                Response::Placement {
                    current: Some(Placed { shard, .. }),
                } => break shard,
                other if requested.is_some() || shards.len() < 2 => {
                    return Err((StatusCode::CONFLICT, format!("{other:?}")));
                }
                _ => shards.retain(|c| *c != shard),
            }
        };
        let body = json!({
            "definition": definition,
            "tenant": tenant,
            "agent_ref": agent_ref,
            "memory": memory,
            "servers": servers,
            "importing": importing,
            "subagent": subagent,
            "owner": owner,
            "labels": labels,
        });
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let reply: ShardReply = self
                .call(
                    shard,
                    &format!("/shard/sessions/{session}/create"),
                    Some(&body),
                )
                .await?;
            match reply {
                ShardReply::Ok { .. } => break,
                ShardReply::Busy { retry_after_ms } => return Err(busy(shard, retry_after_ms)),
                ShardReply::Frozen | ShardReply::NotFound if Instant::now() < deadline => {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
                // A known session that moved since: it exists.
                ShardReply::Moved { shard } if known.is_some() => {
                    self.cache.insert(session, shard);
                    return Ok(json!({ "id": session, "agent": agent, "shard": shard }));
                }
                other => return Err((StatusCode::CONFLICT, format!("{other:?}"))),
            }
        }
        self.cache.insert(session, shard);
        if known.is_none() {
            self.created.inc(&[]);
        }
        Ok(json!({ "id": session, "agent": agent, "shard": shard }))
    }

    pub async fn admit(
        &self,
        session: SessionId,
        text: String,
        id: Option<MessageId>,
    ) -> Result<Value, ApiError> {
        self.admit_parts(session, text, Vec::new(), id).await
    }

    /// [`Gateway::admit`] for a message with parts other than text (an
    /// image, a file); `parts` replace `text` when given.
    pub async fn admit_parts(
        &self,
        session: SessionId,
        text: String,
        parts: Vec<everruns_core::ContentPart>,
        id: Option<MessageId>,
    ) -> Result<Value, ApiError> {
        self.admit_from(session, text, parts, id, None).await
    }

    /// [`Gateway::admit_parts`] for a message `sender` (a user id, from the
    /// caller's verified org token) wrote, so the session's turns can act
    /// as them (`senders.rs`).
    pub async fn admit_from(
        &self,
        session: SessionId,
        text: String,
        parts: Vec<everruns_core::ContentPart>,
        id: Option<MessageId>,
        sender: Option<String>,
    ) -> Result<Value, ApiError> {
        self.admit_with(session, text, parts, id, sender, None)
            .await
    }

    /// [`Gateway::admit_from`] with the message's runtime controls
    /// (reasoning effort, model, speed), which the turn reads from it.
    pub async fn admit_with(
        &self,
        session: SessionId,
        text: String,
        parts: Vec<everruns_core::ContentPart>,
        id: Option<MessageId>,
        sender: Option<String>,
        controls: Option<everruns_core::Controls>,
    ) -> Result<Value, ApiError> {
        self.admit_message(
            session,
            crate::api::MessageBody {
                text,
                parts,
                id: id.unwrap_or_default(),
                sender,
                controls,
                metadata: None,
                origin: None,
                external_actor: None,
            },
        )
        .await
    }

    /// Only trusted callers construct this body. Public sends strip reserved metadata first.
    pub(crate) async fn admit_message(
        &self,
        session: SessionId,
        message: crate::api::MessageBody,
    ) -> Result<Value, ApiError> {
        let started = Instant::now();
        let body = json!(message);
        let value = self.session_command(session, "messages", &body).await?;
        self.admitted.inc(&[("status", "accepted")]);
        self.admit_window.observe(started.elapsed());
        Ok(value)
    }

    /// Cancel the turn of admitted message `input` (Engine's targeted
    /// cancel: it never hits whichever turn happens to run later).
    pub async fn cancel(
        &self,
        session: SessionId,
        input: MessageId,
        id: Option<uuid::Uuid>,
    ) -> Result<Value, ApiError> {
        let body = json!({ "input": input, "id": id.unwrap_or_else(uuid::Uuid::new_v4) });
        self.session_command(session, "cancel", &body).await
    }

    /// Run a session command (`POST /shard/sessions/{id}/{command}`, which
    /// answers a [`ShardReply`]) on the session's shard, following moves and
    /// waiting out a move's freeze. A refusal is a 409 with its reason.
    pub(crate) async fn session_command(
        &self,
        session: SessionId,
        command: &str,
        body: &Value,
    ) -> Result<Value, ApiError> {
        let deadline = Instant::now() + Duration::from_secs(60);
        // A shard may not know a session its directory entry already names
        // for a moment (a create or a move in flight); longer is missing.
        let missing = Instant::now() + Duration::from_secs(10);
        loop {
            let shard = self.locate(session).await?;
            let reply: ShardReply = self
                .call(
                    shard,
                    &format!("/shard/sessions/{session}/{command}"),
                    Some(body),
                )
                .await?;
            match reply {
                ShardReply::Ok { value } => return Ok(value),
                ShardReply::Moved { shard } => {
                    self.cache.insert(session, shard);
                }
                ShardReply::Frozen if Instant::now() < deadline => {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
                ShardReply::NotFound if Instant::now() < missing => {
                    self.forget(session);
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
                ShardReply::NotFound => {
                    return Err((
                        StatusCode::NOT_FOUND,
                        format!("session {session} not found"),
                    ));
                }
                ShardReply::Refused { reason } => return Err((StatusCode::CONFLICT, reason)),
                ShardReply::Busy { retry_after_ms } => {
                    if command == "messages" {
                        self.admitted.inc(&[("status", "shed")]);
                    }
                    return Err(busy(shard, retry_after_ms));
                }
                other => return Err((StatusCode::CONFLICT, format!("{other:?}"))),
            }
        }
    }

    /// Move a session to `to`. The source shard records the move and its
    /// leader finishes it once the running turn ends (see
    /// `Node::maybe_move`); this waits until the session answers from `to`.
    pub async fn move_session(&self, session: SessionId, to: ShardId) -> Result<Value, ApiError> {
        let from = self.locate(session).await?;
        if from == to {
            return Ok(json!({ "moved": false, "shard": to }));
        }
        let started = Instant::now();
        match self
            .propose(
                from,
                &Command::Freeze {
                    session,
                    to: Some(to),
                },
            )
            .await?
        {
            Response::Ok => {}
            Response::Moved { shard } if shard == to => {}
            other => return Err((StatusCode::CONFLICT, format!("{other:?}"))),
        }
        loop {
            let view: Lookup<SessionView> = self
                .call(from, &format!("/shard/sessions/{session}"), None)
                .await?;
            match view {
                Lookup::Moved { shard } => {
                    self.cache.insert(session, shard);
                    break;
                }
                Lookup::Missing => return Err((StatusCode::NOT_FOUND, "session left".into())),
                Lookup::Here(_) if started.elapsed() > Duration::from_secs(300) => {
                    return Err((StatusCode::ACCEPTED, "move recorded, still running".into()));
                }
                Lookup::Here(_) => tokio::time::sleep(Duration::from_millis(50)).await,
            }
        }
        Ok(json!({
            "moved": true,
            "from": from,
            "to": to,
            "elapsed_ms": started.elapsed().as_millis() as u64,
        }))
    }
}

mod routes;
pub use routes::router;
pub(crate) use routes::router_without_install;

/// How a control plane session joins its shard, beyond its agent.
#[derive(Debug, Clone, Default)]
pub struct Joining {
    /// Its Memory mounts ([`crate::platform::Platform::memory`]).
    pub memory: Vec<String>,
    /// The control plane's servers it calls
    /// ([`crate::platform::Platform::servers`]).
    pub servers: crate::platform::Servers,
    /// A moved v1 session being imported: closed to messages until the
    /// control plane activates it (`state::Command::Importing`).
    pub importing: bool,
    /// The session that started it, when it is a subagent
    /// ([`crate::platform::Platform::origin`]).
    pub subagent: Option<everruns_contracts::dataplane::SubagentOrigin>,
    /// The person who owns it ([`crate::platform::Platform::owner`]).
    pub owner: Option<String>,
    /// Its labels (`install.rs`), immutable.
    pub labels: std::collections::BTreeMap<String, String>,
}

/// Request body budget shared by native gateway clients and front-end routers.
pub fn max_request_bytes() -> usize {
    std::env::var("AGENTD_MAX_REQUEST_MB")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(2)
        * 1024
        * 1024
}

pub(crate) fn parse(session: &str) -> Result<SessionId, ApiError> {
    SessionId::parse(session).map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))
}
