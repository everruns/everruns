//! Executors outside the shard (data plane v2 step 6): the wire between an
//! executor and the shards whose sessions it runs, and the executor's mirror
//! of those sessions.
//!
//! Decisions:
//! - An executor runs Engine's own activation against the same hosting code
//!   a shard node uses ([`crate::hosting::RaftHosting`]). Only where that
//!   code reaches the shard differs: a node proposes through Raft and reads
//!   its replica; an executor sends the same [`Command`]s over HTTP and
//!   reads a **mirror**, a [`ShardState`] holding just the sessions it runs.
//!   One authority implementation, so the executor cannot drift from it.
//! - Every proposal's reply carries the session as the shard holds it right
//!   after the write (a [`SessionDelta`]): metadata whole, events only past
//!   what the mirror has, and the workspace only when it differs from the
//!   mirror's copy (it may hold up to `files::QUOTA` inline). Reads after an executor's own writes therefore
//!   cost no extra round trip, and a turn's waited writes stay the only
//!   waits. Writes by others (input, cancel, a freeze for a move) reach the
//!   mirror through a long poll per running session ([`watch`](Remote::watch)).
//! - A delta is the session at one applied index, so a newer one replaces
//!   an older one whole; a late reply never rolls the mirror back.
//! - History stays where the shard put it: the mirror reads stored segments
//!   from the object store directly, through the executor's segment cache.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::Duration;

use everruns_contracts::typed_id::SessionId;
use everruns_core::events::Event;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use crate::sm::Shared;
use crate::state::{Command, Left, Response, SessionState, ShardId, ShardState};
use crate::types::NodeId;

/// An executor's id. Executors and shard nodes share one id space in an
/// epoch's holder record; executors use ids from [`EXECUTOR_IDS`] up.
pub type ExecutorId = NodeId;

/// The first executor id: below it, ids name shard nodes.
pub const EXECUTOR_IDS: ExecutorId = 1 << 32;

/// A session as a shard sends it to an executor.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionDelta {
    /// Committed write format, not the binary readable range. Missing on old nodes.
    #[serde(default = "crate::protocol::version_one")]
    pub active_protocol: u32,
    /// The shard's applied index the view was taken at.
    pub applied: u64,
    /// The session, with only the events past the executor's `since` (and
    /// its definition only when the executor asked for the whole session).
    #[serde(default)]
    pub session: Option<Box<SessionState>>,
    /// Where the session went, when it is no longer here.
    #[serde(default)]
    pub left: Option<Left>,
    /// The view is the whole session (the executor sent no `since`).
    /// Decision: an explicit flag, because a session's definition may be
    /// null (one bound through Engine's own binding), so a null definition
    /// cannot mark a partial view.
    #[serde(default)]
    pub whole: bool,
    /// The view leaves the session's workspace out: it is as the executor
    /// holds it, at this mark ([`delta_held`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files_kept: Option<crate::files::Mark>,
}

/// `POST /shard/exec/propose`.
#[derive(Debug, Serialize, Deserialize)]
pub struct ExecPropose {
    pub session: SessionId,
    /// The last sequence the executor's mirror holds (`None`: send it all).
    pub since: Option<i32>,
    pub command: Command,
    /// The workspace copy the mirror holds (`None`: send it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files: Option<crate::files::Mark>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ExecProposed {
    pub response: Response,
    pub index: u64,
    pub delta: SessionDelta,
    /// The shard's leader, as a hint for the next call.
    #[serde(default)]
    pub leader: Option<String>,
}

/// `POST /shard/exec/pull`: `credits` free slots offered to this shard.
#[derive(Debug, Serialize, Deserialize)]
pub struct PullRequest {
    pub executor: ExecutorId,
    pub credits: usize,
    /// How long the shard may hold the credits before returning them.
    pub wait_ms: u64,
    /// A quarantine executor: it takes only turns whose holders kept
    /// dying (`dispatch.rs`, "quarantine").
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub quarantine: bool,
    /// New declarations are offered only to executors that advertise this
    /// runtime adapter; old callers deserialize as unsupported.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub injected_runtime: bool,
    /// Total execution slots, independent of this pull's free credits. Legacy
    /// executors omit it and cannot authorize a new runtime capability.
    #[serde(default)]
    pub capacity: usize,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct PullReply {
    /// Sessions to activate, one credit each.
    pub sessions: Vec<SessionId>,
    /// Set when the node asked is not the leader: ask this one.
    #[serde(default)]
    pub leader: Option<String>,
    /// Each session's tenant, in the order of `sessions` (the executor's
    /// own suspension check, see `tenants.rs`).
    #[serde(default)]
    pub tenants: Vec<Option<String>>,
}

pub use crate::stream::LiveBatch;

/// `session` as an executor needs it: whole but for the events at or below
/// `since` (and without its definition when `since` is set: the executor
/// already holds it).
pub fn view(s: &SessionState, since: Option<i32>) -> SessionState {
    let after = since.unwrap_or(0);
    SessionState {
        record: s.record.clone(),
        agent: s.agent.clone(),
        definition: if since.is_none() {
            s.definition.clone()
        } else {
            Arc::new(serde_json::Value::Null)
        },
        definition_ref: None,
        // The executor running the session hands its epoch back while one
        // waits (`SessionState::redefining`).
        next_definition: s.next_definition.clone(),
        created_ms: s.created_ms,
        offloaded: s.offloaded,
        segments: s.segments.clone(),
        events: s.resident_after(after).to_vec(),
        authority: s.authority.clone(),
        placement: s.placement,
        tenant: s.tenant.clone(),
        generation: s.generation,
        moving_to: s.moving_to,
        revert_pending: s.revert_pending,
        importing: s.importing,
        turn_start: s.turn_start,
        checkpoints: s.checkpoints.clone(),
        files: s.files.clone(),
        platform: s.platform.clone(),
        sqldb: s.sqldb.clone(),
        branch: s.branch,
        labels: s.labels.clone(),
        blobs: s.blobs,
        mutation_revision: s.mutation_revision,
        mutable_projection: s.mutable_projection,
        mutable_baseline_revision: s.mutable_baseline_revision,
        mutable_catalog_size: s.mutable_catalog_size,
        state_revision: s.state_revision,
    }
}

/// The delta of `session` at `applied` from `state`.
pub fn delta(
    state: &ShardState,
    applied: u64,
    session: SessionId,
    since: Option<i32>,
) -> SessionDelta {
    delta_held(state, applied, session, since, None)
}

/// [`delta`] for an executor whose mirror holds the session's workspace at
/// `files`.
pub fn delta_held(
    state: &ShardState,
    applied: u64,
    session: SessionId,
    since: Option<i32>,
    files: Option<&crate::files::Mark>,
) -> SessionDelta {
    let held = state.sessions.get(&session);
    let files_kept = held
        .map(|s| s.files.mark())
        .filter(|mark| since.is_some() && files == Some(mark));
    SessionDelta {
        active_protocol: state.active_protocol_version(),
        applied,
        session: held.map(|s| {
            let mut view = view(s, since);
            if files_kept.is_some() {
                view.files = crate::files::Files::default();
            }
            Box::new(view)
        }),
        left: state.forwarded.get(&session).copied(),
        whole: since.is_none(),
        files_kept,
    }
}

/// Fold `delta` into the mirror. `false` when the mirror's events and the
/// delta's do not join up (the caller then fetches the session whole).
pub fn merge(state: &mut ShardState, session: SessionId, delta: SessionDelta) -> bool {
    let Some(mut new) = delta.session else {
        state.sessions.remove(&session);
        if let Some(left) = delta.left {
            state.forwarded.insert(session, left);
        }
        return true;
    };
    state.forwarded.remove(&session);
    let seq = |e: &Event| e.sequence.unwrap_or(0);
    if delta.whole {
        // Replaces whatever the mirror held.
    } else if let Some(old) = state.sessions.remove(&session) {
        // A restore took the session back (`Command::Revert`): the mirror's
        // events past the point are not its history any more.
        if old.branch != new.branch {
            return false;
        }
        // A new definition (`Command::Redefine`, taken at a claim) moves
        // the build key; a partial view does not carry it.
        let build = |s: &SessionState| {
            s.authority
                .binding
                .as_ref()
                .map(|b| b.behavior.agent.clone())
        };
        if build(&old) != build(&new) {
            return false;
        }
        new.definition = old.definition;
        if let Some(mark) = &delta.files_kept {
            // Kept only if the mirror still holds the copy the view
            // matched; otherwise fetch the session whole.
            if old.files.mark() != *mark {
                return false;
            }
            new.files = old.files;
        } else if new.files.unloaded() && old.files.mark() == new.files.mark() {
            // The shard unloaded a list this mirror still holds: keep it.
            new.files = old.files;
        }
        // The mirror may have dropped more than the shard (a resting mirror,
        // `Remote::rest`): what it dropped is stored, so its own point
        // stands while the shard's segments still reach it.
        new.offloaded = new.offloaded.max(old.offloaded.min(new.flushed()));
        let first_new = new.events.first().map(seq);
        let mut events: Vec<Event> = old
            .events
            .into_iter()
            .filter(|e| seq(e) > new.offloaded && first_new.is_none_or(|first| seq(e) < first))
            .collect();
        events.append(&mut new.events);
        new.events = events;
    } else {
        return false; // a partial view of a session the mirror never held
    }
    let dense = new
        .events
        .iter()
        .enumerate()
        .all(|(i, e)| seq(e) == new.offloaded + 1 + i as i32);
    if !dense {
        return false;
    }
    state.sessions.insert(session, *new);
    true
}

/// An executor's link to the shards: proposals over HTTP, and the mirror
/// its hosting reads.
pub struct Remote {
    pub id: ExecutorId,
    capacity: std::sync::atomic::AtomicUsize,
    /// The mirror: the sessions this executor runs (or ran recently).
    pub shared: Arc<Shared>,
    http: crate::api::shard_http::ShardHttp,
    /// Each shard's members, from the topology.
    shards: parking_lot::RwLock<BTreeMap<ShardId, BTreeMap<NodeId, String>>>,
    /// Each shard's leader, as last heard.
    leaders: Mutex<HashMap<ShardId, String>>,
    /// The shard each mirrored session was pulled from.
    homes: Mutex<HashMap<SessionId, ShardId>>,
    /// Per session, the shard's applied index of the mirror's copy.
    applied: Mutex<HashMap<SessionId, u64>>,
    protocols: Mutex<HashMap<ShardId, u32>>,
    /// Mirrored sessions not running here: their mirrors keep only what
    /// the object store does not hold yet ([`rest`](Self::rest)).
    resting: Mutex<std::collections::HashSet<SessionId>>,
    /// Round trips and payload, for the bench.
    pub calls: crate::prom::Counters,
    /// Where live deltas go (each session's stream node).
    deliver: crate::stream::Deliver,
    /// Pull as a quarantine executor ([`PullRequest::quarantine`]).
    quarantine: std::sync::atomic::AtomicBool,
}

/// How long one call to one member may take.
const ATTEMPT: Duration = Duration::from_secs(10);
/// How long a call may take over every member it tries.
const DEADLINE: Duration = Duration::from_secs(20);

impl Remote {
    pub fn new(id: ExecutorId, store: crate::store::Store) -> anyhow::Result<Arc<Self>> {
        let http = crate::api::shard_http::ShardHttp::new(
            reqwest::Client::builder()
                .no_proxy()
                .pool_max_idle_per_host(256)
                .tcp_nodelay(true)
                .build()?,
            crate::node_control::link_token().map(Arc::from),
        );
        Ok(Arc::new(Self {
            id,
            capacity: Default::default(),
            shared: Shared::new(store, ShardId::MAX),
            http,
            shards: Default::default(),
            leaders: Default::default(),
            resting: Default::default(),
            homes: Default::default(),
            applied: Default::default(),
            protocols: Default::default(),
            calls: Default::default(),
            deliver: Default::default(),
            quarantine: Default::default(),
        }))
    }

    /// Declared total slots accompany both polls and zero-credit heartbeats.
    pub fn set_capacity(&self, capacity: usize) {
        self.capacity
            .store(capacity, std::sync::atomic::Ordering::Relaxed);
    }

    /// Pull as a quarantine executor from now on.
    pub fn set_quarantine(&self, quarantine: bool) {
        self.quarantine
            .store(quarantine, std::sync::atomic::Ordering::Relaxed);
    }

    pub(crate) fn set_link_token(&self, token: Option<String>) {
        self.http.set_token(token.map(Arc::from));
    }

    /// Set the shards this executor serves and their members.
    pub fn set_shards(&self, shards: BTreeMap<ShardId, BTreeMap<NodeId, String>>) {
        *self.shards.write() = shards;
    }

    pub fn shards(&self) -> Vec<ShardId> {
        self.shards.read().keys().copied().collect()
    }

    /// Ask a leader for due leases across all its sessions, including ones
    /// this executor has never mirrored or has evicted.
    pub async fn due_leases(
        &self,
        shard: ShardId,
    ) -> anyhow::Result<Vec<(SessionId, everruns_contracts::runtime::LeasedResource)>> {
        self.post(shard, "/shard/leases/due", &(), ATTEMPT).await
    }

    /// `session` runs from `shard`.
    ///
    /// Decision: a session that moved drops its mirror. Applied indices
    /// belong to one shard's log, so the old shard's index would make the new
    /// shard's views look late and be ignored (found by the qualification
    /// suite: a session moved back and forth stalled on a stale mirror).
    /// `true` when it moved: the caller drops its own positions too.
    pub fn bind(&self, session: SessionId, shard: ShardId) -> bool {
        let previous = self.homes.lock().insert(session, shard);
        let moved = previous.is_some_and(|previous| previous != shard);
        if moved {
            // `applied` before the state, as `absorb` takes them.
            let mut applied = self.applied.lock();
            let mut state = self.shared.state.write();
            state.sessions.remove(&session);
            state.forwarded.remove(&session);
            applied.remove(&session);
        }
        moved
    }

    /// The shard `session` runs from. Decision: a session nothing bound
    /// here belongs to the only shard when the fleet has one (a link that
    /// serves one shard, as the hosting conformance drives it); with more
    /// shards only a pull says where a session lives.
    pub fn home(&self, session: SessionId) -> Option<ShardId> {
        if let Some(shard) = self.homes.lock().get(&session).copied() {
            return Some(shard);
        }
        let shards = self.shards.read();
        (shards.len() == 1)
            .then(|| shards.keys().next().copied())
            .flatten()
    }

    /// Drop `session` from the mirror.
    pub fn evict(&self, session: SessionId) {
        self.shared.state.write().sessions.remove(&session);
        self.applied.lock().remove(&session);
        self.homes.lock().remove(&session);
        self.resting.lock().remove(&session);
    }

    /// `session` stopped running here: drop its mirror's stored events, now
    /// and after every later refresh, until it runs again.
    ///
    /// Decision (executor heap profile, 8k coding sessions, 2026-11-27):
    /// mirrors of sessions that had finished their turns held 88% of an
    /// executor's memory, every event they last fetched, and a watch or a
    /// whole refresh brought them back. A resting mirror keeps its metadata
    /// and the unstored tail; its next turn pages older events from the
    /// object store, as a node does after unloading a session.
    pub fn rest(&self, session: SessionId) {
        self.resting.lock().insert(session);
        if let Some(s) = self.shared.state.write().sessions.get_mut(&session) {
            s.drop_stored();
        }
    }

    /// `session` runs here again: its mirror fills as refreshes bring
    /// events in.
    pub fn wake(&self, session: SessionId) {
        self.resting.lock().remove(&session);
    }

    pub fn mirrored(&self) -> usize {
        self.shared.state.read().sessions.len()
    }

    /// The workspace copy the mirror holds of `session`.
    fn files_mark(&self, session: SessionId) -> Option<crate::files::Mark> {
        let state = self.shared.state.read();
        state.sessions.get(&session).map(|s| s.files.mark())
    }

    fn since(&self, session: SessionId) -> Option<i32> {
        let state = self.shared.state.read();
        state
            .sessions
            .get(&session)
            .map(|s| s.last_sequence().unwrap_or(0))
    }

    /// Fold `delta`, as `shard` answered it, in unless the mirror already
    /// holds a newer copy, and announce a newer copy on the mirror
    /// (`Shared::publish_at`).
    ///
    /// Decision: only the shard the session is bound to may move the mirror.
    /// Applied indices belong to one shard's log, so a reply from the shard a
    /// session left (a long poll or write still in flight across the move)
    /// would set an index the new shard's log has not reached: every reply
    /// from the new shard then looks late and is dropped, the mirror keeps
    /// the old shard's "moved", and the turn retries for good (load run 5's
    /// lost turn). The check holds the `applied` lock, which `bind` takes
    /// after rebinding, so a reply checked before a rebind is cleared by it.
    ///
    /// Decision: every path that refreshes the mirror announces, not only
    /// the watch, as every applied change does on a node. An input that
    /// reaches the mirror in the reply to this executor's own write (a
    /// claim renewal, an append) moves the mirror past it, so the watch,
    /// which waits for changes after the mirror, would never report it.
    fn absorb(&self, session: SessionId, shard: ShardId, delta: SessionDelta) -> bool {
        let (merged, advanced, at) = {
            let mut applied = self.applied.lock();
            if self.home(session) != Some(shard) {
                return true; // from a shard the session is not bound to
            }
            let current = applied.get(&session).copied().unwrap_or(0);
            if delta.applied < current {
                return true; // late: the mirror is newer
            }
            let at = delta.applied;
            let protocol = delta.active_protocol;
            let mut state = self.shared.state.write();
            if merge(&mut state, session, delta) {
                applied.insert(session, at);
                self.protocols.lock().insert(shard, protocol);
                if self.resting.lock().contains(&session)
                    && let Some(s) = state.sessions.get_mut(&session)
                {
                    s.drop_stored();
                }
                (true, at > current, at)
            } else {
                state.sessions.remove(&session);
                applied.remove(&session);
                (false, false, at)
            }
        };
        if advanced {
            self.shared
                .publish_at(crate::state::Change::Session(session), at);
        }
        merged
    }

    pub(crate) fn active_protocol(&self, session: SessionId) -> u32 {
        self.home(session)
            .and_then(|shard| self.protocols.lock().get(&shard).copied())
            .unwrap_or(1)
    }

    /// The members of `shard`, its last known leader first.
    fn targets(&self, shard: ShardId) -> Vec<String> {
        let mut targets: Vec<String> = self
            .shards
            .read()
            .get(&shard)
            .map(|m| m.values().cloned().collect())
            .unwrap_or_default();
        if let Some(leader) = self.leaders.lock().get(&shard).cloned() {
            targets.retain(|t| *t != leader);
            targets.insert(0, leader);
        }
        targets
    }

    fn heard_leader(&self, shard: ShardId, leader: Option<String>) {
        if let Some(leader) = leader {
            self.leaders.lock().insert(shard, leader);
        }
    }

    /// POST `body` to `path` on `shard`, trying its members in turn.
    pub async fn post<B: Serialize, T: serde::de::DeserializeOwned>(
        &self,
        shard: ShardId,
        path: &str,
        body: &B,
        timeout: Duration,
    ) -> anyhow::Result<T> {
        let deadline = tokio::time::Instant::now() + DEADLINE.max(timeout);
        let mut last = anyhow::anyhow!("shard {shard} has no members");
        loop {
            for addr in self.targets(shard) {
                let sent = self
                    .http
                    .post(format!("http://{addr}{path}"))
                    .json(body)
                    .timeout(timeout)
                    .send()
                    .await;
                match sent {
                    Ok(reply) if reply.status().is_success() => {
                        self.calls.inc(&[("call", path_kind(path))]);
                        return Ok(reply.json().await?);
                    }
                    Ok(reply) => {
                        last = anyhow::anyhow!("{addr}{path}: {}", reply.status());
                    }
                    Err(error) => last = error.into(),
                }
                if self.leaders.lock().get(&shard) == Some(&addr) {
                    self.leaders.lock().remove(&shard);
                }
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(last);
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// POST `body` to `path` on `shard`, asking each member at most once:
    /// for a poll that paces itself, where retrying in a tight loop would
    /// only load a shard that cannot answer yet.
    pub(crate) async fn post_each<B: Serialize, T: serde::de::DeserializeOwned>(
        &self,
        shard: ShardId,
        path: &str,
        body: &B,
        timeout: Duration,
    ) -> anyhow::Result<T> {
        let mut last = anyhow::anyhow!("shard {shard} has no members");
        for addr in self.targets(shard) {
            let sent = self
                .http
                .post(format!("http://{addr}{path}"))
                .json(body)
                .timeout(timeout)
                .send()
                .await;
            match sent {
                Ok(reply) if reply.status().is_success() => return Ok(reply.json().await?),
                Ok(reply) => last = anyhow::anyhow!("{addr}{path}: {}", reply.status()),
                Err(error) => last = error.into(),
            }
        }
        Err(last)
    }

    /// POST `body` to `path` on `shard` once: a write whose outcome must not
    /// be guessed (a host call that changes something). Only a member that
    /// could not be connected to is passed over for the next, since the
    /// request never left; a timeout, a dropped connection or an error
    /// status is returned as it is, because the write may have happened.
    pub async fn post_once<B: Serialize, T: serde::de::DeserializeOwned>(
        &self,
        shard: ShardId,
        path: &str,
        body: &B,
        timeout: Duration,
    ) -> anyhow::Result<T> {
        let mut last = anyhow::anyhow!("shard {shard} has no members");
        for addr in self.targets(shard) {
            let sent = self
                .http
                .post(format!("http://{addr}{path}"))
                .json(body)
                .timeout(timeout)
                .send()
                .await;
            match sent {
                Ok(reply) if reply.status().is_success() => {
                    self.calls.inc(&[("call", path_kind(path))]);
                    return Ok(reply.json().await?);
                }
                Ok(reply) => anyhow::bail!("{addr}{path}: {}", reply.status()),
                Err(error) if error.is_connect() => {
                    last = error.into();
                    if self.leaders.lock().get(&shard) == Some(&addr) {
                        self.leaders.lock().remove(&shard);
                    }
                }
                Err(error) => return Err(error.into()),
            }
        }
        Err(last)
    }

    fn shard_of(&self, session: SessionId) -> anyhow::Result<ShardId> {
        self.home(session)
            .ok_or_else(|| anyhow::anyhow!("session {session} is not bound to a shard here"))
    }

    /// Commit `command` in `session`'s shard and fold the session as it
    /// stands after the write into the mirror.
    pub async fn propose(
        &self,
        session: SessionId,
        command: Command,
    ) -> anyhow::Result<(Response, u64)> {
        let shard = self.shard_of(session)?;
        let mut since = self.since(session);
        for _ in 0..2 {
            let body = ExecPropose {
                session,
                since,
                command: command.clone(),
                files: since.and_then(|_| self.files_mark(session)),
            };
            let reply: ExecProposed = self
                .post(shard, "/shard/exec/propose", &body, ATTEMPT)
                .await?;
            self.heard_leader(shard, reply.leader);
            if self.absorb(session, shard, reply.delta) {
                return Ok((reply.response, reply.index));
            }
            // The mirror lost its place; the command is idempotent, so
            // send it again for the whole session.
            since = None;
        }
        anyhow::bail!("mirror of {session} could not catch up")
    }

    /// Fetch `session` from its shard, at `min_index` or later.
    pub async fn refresh(&self, session: SessionId, min_index: u64) -> anyhow::Result<()> {
        let shard = self.shard_of(session)?;
        let mut since = self.since(session);
        for _ in 0..2 {
            let delta = self.fetch(shard, session, since, min_index, 0, 0).await?;
            if self.absorb(session, shard, delta) {
                return Ok(());
            }
            since = None;
        }
        anyhow::bail!("mirror of {session} could not catch up")
    }

    async fn fetch(
        &self,
        shard: ShardId,
        session: SessionId,
        since: Option<i32>,
        min_index: u64,
        changed_after: u64,
        wait_ms: u64,
    ) -> anyhow::Result<SessionDelta> {
        let body = ViewRequest {
            session,
            since,
            min_index,
            changed_after,
            wait_ms,
            files: since.and_then(|_| self.files_mark(session)),
        };
        self.post(
            shard,
            "/shard/exec/view",
            &body,
            ATTEMPT + Duration::from_millis(wait_ms),
        )
        .await
        .map_err(|e| anyhow::anyhow!("view of {session} in shard {shard} at {min_index}: {e:#}"))
    }

    /// The mirror holds `session` as of `index` or later.
    pub async fn caught_up(&self, session: SessionId, index: u64) -> anyhow::Result<()> {
        let have = self.applied.lock().get(&session).copied();
        let present = self.shared.state.read().sessions.contains_key(&session);
        if present && have.is_some_and(|have| have >= index) {
            return Ok(());
        }
        self.calls.inc(&[("waited", "view")]);
        self.refresh(session, index).await
    }

    /// Wait (up to `wait`) for `session` to change in its shard past what the
    /// mirror holds, and fold the change in. `true` when it changed.
    pub async fn watch(&self, session: SessionId, wait: Duration) -> anyhow::Result<bool> {
        let shard = self.shard_of(session)?;
        let after = self.applied.lock().get(&session).copied().unwrap_or(0);
        let since = self.since(session);
        let delta = self
            .fetch(shard, session, since, 0, after, wait.as_millis() as u64)
            .await?;
        let changed = delta.applied > after;
        if !self.absorb(session, shard, delta) {
            self.refresh(session, 0).await?;
        }
        Ok(changed)
    }

    /// Offer `credits` slots to `shard` and take the sessions it hands out.
    pub async fn pull(
        &self,
        shard: ShardId,
        credits: usize,
        wait: Duration,
    ) -> anyhow::Result<Vec<(SessionId, Option<String>)>> {
        let body = PullRequest {
            executor: self.id,
            injected_runtime: true,
            capacity: self.capacity.load(std::sync::atomic::Ordering::Relaxed),
            credits,
            wait_ms: wait.as_millis() as u64,
            quarantine: self.quarantine.load(std::sync::atomic::Ordering::Relaxed),
        };
        for _ in 0..3 {
            let reply: PullReply = self
                .post(shard, "/shard/exec/pull", &body, wait + ATTEMPT)
                .await?;
            match reply.leader {
                Some(leader) if reply.sessions.is_empty() => {
                    self.leaders.lock().insert(shard, leader);
                }
                _ => {
                    let mut tenants = reply.tenants.into_iter();
                    return Ok(reply
                        .sessions
                        .into_iter()
                        .map(|s| (s, tenants.next().flatten()))
                        .collect());
                }
            }
        }
        Ok(Vec::new())
    }

    /// Send an epoch's live deltas to the session's stream node. Best
    /// effort.
    pub async fn live(&self, batch: LiveBatch) {
        let Ok(shard) = self.shard_of(batch.session) else {
            return;
        };
        let seeds = self.targets(shard);
        if self
            .deliver
            .send_shard(&self.http, shard, &seeds, batch)
            .await
        {
            self.calls.inc(&[("call", "live")]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use everruns_core::events::{EventContext, SessionActivatedData};

    fn event(session: SessionId, seq: i32) -> Event {
        let mut event = Event::new(
            session,
            EventContext::default(),
            SessionActivatedData {
                turn_id: everruns_contracts::typed_id::TurnId::new(),
                input_message_id: everruns_contracts::typed_id::MessageId::new(),
            },
        );
        event.sequence = Some(seq);
        event
    }

    fn session(
        id: SessionId,
        events: std::ops::RangeInclusive<i32>,
        offloaded: i32,
    ) -> SessionState {
        SessionState {
            definition: Arc::new(serde_json::json!({ "name": "a" })),
            offloaded,
            events: events.map(|seq| event(id, seq)).collect(),
            ..Default::default()
        }
    }

    /// However the mirror moves forward (a watch, or the reply to the
    /// executor's own write), Engine's waiters hear it; a stale reply does
    /// not wake them.
    #[test]
    fn every_newer_copy_is_announced_and_a_late_one_is_not() {
        let remote = Remote::new(
            crate::remote::EXECUTOR_IDS,
            crate::store::Store::open("memory://").unwrap(),
        )
        .unwrap();
        let heard = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = heard.clone();
        let _ = remote.shared.on_change.set(Box::new(move |_| {
            count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }));
        let id = SessionId::new();
        remote.bind(id, 0);
        let mut shard = ShardState::default();
        shard.sessions.insert(id, session(id, 1..=5, 0));
        assert!(remote.absorb(id, 0, delta(&shard, 10, id, None)));
        shard.sessions.insert(id, session(id, 1..=6, 0));
        // The reply to a renewal brings the new input with it.
        assert!(remote.absorb(id, 0, delta(&shard, 12, id, Some(5))));
        assert_eq!(heard.load(std::sync::atomic::Ordering::SeqCst), 2);
        // An older reply that arrives late changes nothing.
        assert!(remote.absorb(id, 0, delta(&shard, 11, id, Some(5))));
        assert_eq!(heard.load(std::sync::atomic::Ordering::SeqCst), 2);
        assert_eq!(
            remote.shared.state.read().sessions[&id].last_sequence(),
            Some(6)
        );
    }

    /// A reply from the shard a session left that lands after the session
    /// was bound to its new shard changes nothing. Found by load run 5: the
    /// old shard's long poll returned after the move with its own, higher
    /// log index, so every reply from the new shard looked late, the mirror
    /// kept saying "moved", and the turn retried for good.
    #[test]
    fn a_late_reply_from_the_shard_a_session_left_is_ignored() {
        let remote = Remote::new(
            crate::remote::EXECUTOR_IDS,
            crate::store::Store::open("memory://").unwrap(),
        )
        .unwrap();
        let id = SessionId::new();
        let mut old = ShardState::default();
        old.sessions.insert(id, session(id, 1..=5, 0));
        remote.bind(id, 0);
        assert!(remote.absorb(id, 0, delta(&old, 900, id, None)));
        // Moved: shard 1 holds it now, at a lower index of its own log.
        assert!(remote.bind(id, 1));
        let mut new = ShardState::default();
        new.sessions.insert(id, session(id, 1..=6, 0));
        assert!(remote.absorb(id, 1, delta(&new, 40, id, None)));
        // The old shard's long poll returns now: the session left it.
        old.sessions.remove(&id);
        old.forwarded.insert(
            id,
            Left {
                history_branch: None,
                mutation_revision: 0,
                mutable_projection: false,
                shard: 1,
                generation: 2,
            },
        );
        assert!(remote.absorb(id, 0, delta(&old, 950, id, Some(5))));
        // The new shard's next reply still lands.
        new.sessions.insert(id, session(id, 1..=7, 0));
        assert!(remote.absorb(id, 1, delta(&new, 41, id, Some(6))));
        let state = remote.shared.state.read();
        assert_eq!(state.sessions[&id].last_sequence(), Some(7));
        assert!(!state.forwarded.contains_key(&id));
    }

    /// A resting mirror keeps only the unstored tail, whatever refreshes
    /// bring (a whole view included), and fills again once it runs here.
    #[test]
    fn a_resting_mirror_holds_only_what_the_store_does_not() {
        let remote = Remote::new(
            crate::remote::EXECUTOR_IDS,
            crate::store::Store::open("memory://").unwrap(),
        )
        .unwrap();
        let id = SessionId::new();
        remote.bind(id, 0);
        let mut shard = ShardState::default();
        let mut s = session(id, 1..=100, 0);
        s.segments.push(crate::store::SegRef::legacy(1, 90, 0));
        shard.sessions.insert(id, s.clone());
        assert!(remote.absorb(id, 0, delta(&shard, 10, id, None)));
        let held = |remote: &Remote| {
            let state = remote.shared.state.read();
            let s = &state.sessions[&id];
            (s.offloaded, s.events.len(), s.last_sequence())
        };
        assert_eq!(held(&remote), (0, 100, Some(100)));

        remote.rest(id);
        assert_eq!(held(&remote), (90, 10, Some(100)), "the tail stays");
        // New events join the dropped history, which the shard still holds.
        s.events.push(event(id, 101));
        shard.sessions.insert(id, s.clone());
        assert!(remote.absorb(id, 0, delta(&shard, 11, id, Some(100))));
        assert_eq!(held(&remote), (90, 11, Some(101)));
        // A whole view brings everything back, and it is dropped again.
        assert!(remote.absorb(id, 0, delta(&shard, 12, id, None)));
        assert_eq!(held(&remote), (90, 11, Some(101)));

        remote.wake(id);
        assert!(remote.absorb(id, 0, delta(&shard, 13, id, None)));
        assert_eq!(held(&remote), (0, 101, Some(101)), "running mirrors fill");
    }

    /// A mirror's workspace crosses the wire once, not with every reply.
    ///
    /// Prod data plane, 2026-12-06: executor-1 took 690 GB from its shard
    /// leader in 7 h (27 MB/s, cross-zone) while running one coding session.
    /// Every propose reply and every watch carried the session's whole
    /// workspace (inline files up to `files::QUOTA`), though only its new
    /// events had changed.
    #[test]
    fn a_mirrored_workspace_is_sent_again_only_when_it_changes() {
        let remote = Remote::new(
            crate::remote::EXECUTOR_IDS,
            crate::store::Store::open("memory://").unwrap(),
        )
        .unwrap();
        let id = SessionId::new();
        remote.bind(id, 0);
        let mut shard = ShardState::default();
        let mut s = session(id, 1..=5, 0);
        let file = "x".repeat(crate::files::INLINE_MAX);
        let puts = (0..64)
            .map(|i| crate::files::Change::Put {
                path: format!("/repo/{i}.rs"),
                encoding: "text".into(),
                content: crate::files::Content::Inline { data: file.clone() },
                size: file.len() as u64,
                readonly: false,
                if_absent: false,
                expected: None,
            })
            .collect();
        s.files.commit("sync".into(), puts, 1);
        shard.sessions.insert(id, s.clone());
        assert!(remote.absorb(id, 0, delta(&shard, 10, id, None)));

        // A new event, the workspace as it was: only the event comes.
        s.events.push(event(id, 6));
        shard.sessions.insert(id, s.clone());
        let held = remote.files_mark(id);
        let reply = delta_held(&shard, 11, id, remote.since(id), held.as_ref());
        let bytes = serde_json::to_vec(&reply).unwrap().len();
        assert!(bytes < 16 * 1024, "{bytes} bytes for one new event");
        assert!(remote.absorb(id, 0, reply));
        {
            let state = remote.shared.state.read();
            assert_eq!(state.sessions[&id].last_sequence(), Some(6));
            assert_eq!(state.sessions[&id].files, s.files, "the mirror keeps it");
        }

        // A changed workspace comes whole.
        s.files.commit(
            "edit".into(),
            vec![crate::files::Change::Delete {
                path: "/repo/0.rs".into(),
                recursive: false,
            }],
            2,
        );
        shard.sessions.insert(id, s.clone());
        let held = remote.files_mark(id);
        let reply = delta_held(&shard, 12, id, remote.since(id), held.as_ref());
        assert!(remote.absorb(id, 0, reply));
        let state = remote.shared.state.read();
        assert_eq!(state.sessions[&id].files, s.files);
        assert!(!state.sessions[&id].files.entries.contains_key("/repo/0.rs"));
    }

    /// A view that kept a workspace the mirror no longer holds does not
    /// join up: the session is fetched whole.
    #[test]
    fn a_kept_workspace_the_mirror_does_not_hold_asks_for_the_whole_session() {
        let id = SessionId::new();
        let mut shard = ShardState::default();
        let mut s = session(id, 1..=2, 0);
        s.files.commit("a".into(), vec![], 1);
        shard.sessions.insert(id, s.clone());
        let mut mirror = ShardState::default();
        assert!(merge(&mut mirror, id, delta(&shard, 1, id, None)));
        let mut other = s.files.clone();
        other.commit("b".into(), vec![], 2);
        let partial = delta_held(&shard, 2, id, Some(2), Some(&s.files.mark()));
        assert!(partial.files_kept.is_some());
        mirror.sessions.get_mut(&id).unwrap().files = other;
        assert!(!merge(&mut mirror, id, partial));
    }

    #[test]
    fn a_delta_appends_only_new_events() {
        let id = SessionId::new();
        let mut shard = ShardState::default();
        shard.sessions.insert(id, session(id, 1..=5, 0));
        let mut mirror = ShardState::default();
        assert!(merge(&mut mirror, id, delta(&shard, 10, id, None)));
        shard.sessions.insert(id, session(id, 1..=8, 0));
        let partial = delta(&shard, 12, id, Some(5));
        assert_eq!(partial.session.as_ref().unwrap().events.len(), 3);
        assert!(partial.session.as_ref().unwrap().definition.is_null());
        assert!(merge(&mut mirror, id, partial));
        let held = &mirror.sessions[&id];
        assert_eq!(held.last_sequence(), Some(8));
        assert!(!held.definition.is_null(), "the definition stays");
    }

    #[test]
    fn an_offload_drops_stored_events_from_the_mirror() {
        let id = SessionId::new();
        let mut mirror = ShardState::default();
        let mut shard = ShardState::default();
        shard.sessions.insert(id, session(id, 1..=6, 0));
        assert!(merge(&mut mirror, id, delta(&shard, 1, id, None)));
        shard.sessions.insert(id, session(id, 5..=7, 4));
        assert!(merge(&mut mirror, id, delta(&shard, 2, id, Some(6))));
        let held = &mirror.sessions[&id];
        assert_eq!(held.offloaded, 4);
        assert_eq!(held.events.first().and_then(|e| e.sequence), Some(5));
        assert_eq!(held.last_sequence(), Some(7));
    }

    #[test]
    fn a_gap_asks_for_the_whole_session() {
        let id = SessionId::new();
        let mut mirror = ShardState::default();
        let mut shard = ShardState::default();
        shard.sessions.insert(id, session(id, 1..=3, 0));
        assert!(merge(&mut mirror, id, delta(&shard, 1, id, None)));
        shard.sessions.insert(id, session(id, 1..=9, 0));
        // The executor claims to hold 6, but holds only 3.
        assert!(!merge(&mut mirror, id, delta(&shard, 2, id, Some(6))));
        // A partial view of a session the mirror never held.
        let mut other = ShardState::default();
        assert!(!merge(&mut other, id, delta(&shard, 2, id, Some(2))));
    }

    #[test]
    fn a_restored_session_is_fetched_whole_again() {
        let id = SessionId::new();
        let mut mirror = ShardState::default();
        let mut shard = ShardState::default();
        shard.sessions.insert(id, session(id, 1..=9, 0));
        assert!(merge(&mut mirror, id, delta(&shard, 1, id, None)));
        // Taken back to 5 on a new branch: the mirror's 6..=9 are not its
        // history any more, so a partial view does not join up.
        let mut restored = session(id, 1..=6, 0);
        restored.branch = 7;
        shard.sessions.insert(id, restored);
        assert!(!merge(&mut mirror, id, delta(&shard, 2, id, Some(9))));
        assert!(merge(&mut mirror, id, delta(&shard, 3, id, None)));
        assert_eq!(mirror.sessions[&id].last_sequence(), Some(6));
    }

    #[test]
    fn a_session_that_left_leaves_the_mirror() {
        let id = SessionId::new();
        let mut mirror = ShardState::default();
        let mut shard = ShardState::default();
        shard.sessions.insert(id, session(id, 1..=2, 0));
        assert!(merge(&mut mirror, id, delta(&shard, 1, id, None)));
        shard.sessions.remove(&id);
        shard.forwarded.insert(
            id,
            Left {
                history_branch: None,
                mutation_revision: 0,
                mutable_projection: false,
                shard: 3,
                generation: 2,
            },
        );
        assert!(merge(&mut mirror, id, delta(&shard, 2, id, Some(2))));
        assert!(!mirror.sessions.contains_key(&id));
        assert_eq!(mirror.forwarded[&id].shard, 3);
    }
}

/// `POST /shard/exec/view`: the session, once the node applied `min_index`;
/// with `wait_ms`, once it changed after `changed_after` (or the wait ran
/// out).
#[derive(Debug, Serialize, Deserialize)]
pub struct ViewRequest {
    pub session: SessionId,
    pub since: Option<i32>,
    #[serde(default)]
    pub min_index: u64,
    #[serde(default)]
    pub changed_after: u64,
    #[serde(default)]
    pub wait_ms: u64,
    /// The workspace copy the mirror holds (`None`: send it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files: Option<crate::files::Mark>,
}

fn path_kind(path: &str) -> &'static str {
    match path {
        "/shard/exec/propose" => "propose",
        "/shard/exec/view" => "view",
        "/shard/exec/pull" => "pull",
        _ => "other",
    }
}

#[cfg(test)]
mod batch_protocol_tests {
    use super::*;

    #[test]
    fn a_legacy_view_cannot_authorize_new_batch_commands() {
        let view: SessionDelta = serde_json::from_value(serde_json::json!({
            "applied": 1, "session": null, "left": null, "whole": true,
        }))
        .unwrap();
        assert_eq!(view.active_protocol, 1);
        let shard = ShardState {
            active_protocol_version: 3,
            ..Default::default()
        };
        let view = delta(&shard, 1, SessionId::new(), None);
        assert_eq!(view.active_protocol, 3);
        let current = ShardState {
            active_protocol_version: crate::protocol::MAX_PROTOCOL_VERSION,
            ..Default::default()
        };
        assert_eq!(
            delta(&current, 1, SessionId::new(), None).active_protocol,
            crate::protocol::MAX_PROTOCOL_VERSION
        );
    }

    #[test]
    fn moving_to_an_unknown_shard_discards_the_old_shards_batch_authorization() {
        let remote = Remote::new(
            EXECUTOR_IDS,
            crate::store::Store::open("memory://").unwrap(),
        )
        .unwrap();
        let session = SessionId::new();
        remote.bind(session, 1);
        let shard = ShardState {
            active_protocol_version: 4,
            ..Default::default()
        };
        assert!(remote.absorb(session, 1, delta(&shard, 10, session, None)));
        assert_eq!(remote.active_protocol(session), 4);
        remote.bind(session, 2);
        assert_eq!(remote.active_protocol(session), 1);
        // A higher-index reply from the old home is still not permission.
        assert!(remote.absorb(session, 1, delta(&shard, 100, session, None)));
        assert_eq!(remote.active_protocol(session), 1);
    }
}
