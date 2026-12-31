//! Memory pressure: how a shard takes on less work before a node runs out of
//! memory.
//!
//! Decision: a node past its container's memory limit is killed, its shard
//! loses a replica, and the node's rejoin (snapshot, log replay, catch-up)
//! needs more memory still: in EKS run 43747035567 one node went round that
//! loop five times. Unloading events (`Node::unload_loop`) frees what can
//! be freed; past that, the shard stops taking on work, in two steps:
//!
//! - **Full** (a node at 85% of its limit): the shard is closed to new
//!   sessions. Gateways place them in other shards, and the rebalancer moves
//!   idle sessions out to shards that are not full.
//! - **Shedding** (92%): the shard refuses new sessions and new input
//!   outright. Callers get 429 with a retry hint; turns already admitted
//!   keep running and finish, which is what frees memory again.
//!
//! At either level the shard also starts no more turns than its
//! `pressure_turns` floor (`Node::schedule`): input it already queued
//! waits. A turn already started is resumed at every level: it is admitted
//! work, and finishing it is what frees memory. A slow shard otherwise draws the shared executor pool into itself,
//! since its turns hold executor credits longer (EKS run 44355318472: 17,000
//! running turns in a shard that lost a node, three nodes out of memory).
//!
//! Decision: Full only steers, it does not refuse. A gateway has already
//! written a session's directory entry when it creates the session on its
//! shard, so a refused create comes back to the same shard on retry; steering
//! by the load view (a second old at most) sends the next ones elsewhere
//! instead.
//!
//! - **Emergency** (95%): the shard refuses new work as when shedding and
//!   starts no turns at all. Turns already running finish, which frees
//!   memory; a turn started now would only add to it.
//!
//! Past Emergency a node restarts itself rather than wait for the kernel's
//! kill (level 4): at 98% of its limit, or at Emergency for
//! [`EMERGENCY_FOR`]. It marks the restart in its memory heartbeat (so it is
//! not counted as a kill), stops Raft (its followers elect at once instead
//! of after a lost heartbeat) and exits with `memwatch::RESTART_EXIT`;
//! Kubernetes starts it again from its disk. Decision: only while every
//! voter answers, so a restart never takes the shard's second voter down
//! with the first; a node whose voter is already gone waits for it instead.
//!
//! Decision: the restart is exclusive across the shard's voting replicas, not only
//! within a process. All of a shard's nodes hold the same sessions, so they
//! tend to run hot together, and each answering "every voter is up" in the
//! same second would restart them all (codex review, 2026-11-24). A node
//! whose restart is due first announces it in its reading (`pending`) and
//! waits [`ANNOUNCE`], longer than two rounds of asking plus a read's
//! timeout, so every voter has seen it. It restarts only if every voter still
//! answers and none is restarting, catching up after a restart, or pending
//! with a lower node id. A two-voter membership cannot spare one voter.
//! Of nodes due together the lowest id goes; the
//! others wait until it is back and caught up. Not a Raft-committed grant:
//! that would add a command older replicas cannot apply mid-upgrade, and a
//! restart already needs every voter answering, which is stricter than a
//! quorum. Learners do not gate a voter's restart. A peer that predates
//! these fields never blocks.
//! A restart frees what a kill frees, without a kill's torn writes, and
//! shows as its own count (`agentd_memory_actions_total{action="restart"}`)
//! rather than as an out-of-memory kill. Only the `node` binary exits
//! ([`enable_restart`]); a test fleet shares one process and only counts.
//!
//! Decision: memory is read as the kernel kills on it, the container's
//! working bytes (`memwatch::reading`), not the resident set; outside a
//! container (local fleets) the resident set stands in.
//!
//! The levels have hysteresis (clear at 80%, 88% and 92%), so a shard does not
//! flap at a boundary. The level is the shard's, not the node's: every node
//! holds every session of its shard, so the worst node decides. Each node
//! asks its peers every second; a peer that does not answer for 5 s (down,
//! or not started) does not count.
//!
//! A shard whose leader stops committing sheds the same way. Decision: in
//! EKS run 43774871232 three shards stopped committing for about 20 minutes
//! each (replication kept missing its deadline, see `network::Isolation`).
//! Every request waited out its 15 s proposal deadline, clients retried, and
//! the waiting requests filled the nodes' memory until they were killed. A
//! leader whose log has entries it has not applied, and whose applied index
//! has not moved for [`STALL_AFTER`], refuses new sessions and input with
//! the same retry hint until it commits again.
//!
//! Work already running is never refused: claims, appends, outcomes and
//! moves all go through. Shedding new input bounds how far the log grows
//! while a node is short of memory, which also bounds what a rejoining
//! node must catch up on.

use everruns_contracts::error_causes::WithCauses as _;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use axum::Json;
use axum::extract::State;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use crate::node::Node;
use crate::state::{Command, Response};
use crate::types::NodeId;

/// Permille of the limit at which a level starts, and at which it clears.
const FULL_AT: u64 = 850;
const FULL_CLEAR: u64 = 800;
const SHED_AT: u64 = 920;
const SHED_CLEAR: u64 = 880;
const EMERG_AT: u64 = 950;
const EMERG_CLEAR: u64 = 920;
/// Permille of its own limit at which a node restarts itself.
const RESTART_AT: u64 = 980;
/// How long a node's own reading may stay at Emergency before it restarts.
pub const EMERGENCY_FOR: Duration = Duration::from_secs(30);
/// How long a due restart is announced before it happens: two rounds of
/// asking voters (1 s each) plus a read's timeout, so every voter has read it.
pub const ANNOUNCE: Duration = Duration::from_secs(3);
/// How long a restarting leader waits for its successor to take over.
pub const HAND_OVER: Duration = Duration::from_secs(5);

/// Set by the `node` binary: a node that wants a restart may exit.
static RESTART_ENABLED: AtomicBool = AtomicBool::new(false);
static RESTART: tokio::sync::Notify = tokio::sync::Notify::const_new();

/// Let this process restart itself out of memory (the `node` binary).
pub fn enable_restart() {
    RESTART_ENABLED.store(true, Ordering::Relaxed);
}

/// Resolves once a node of this process asks to restart.
pub async fn restart_requested() {
    RESTART.notified().await;
}

/// The shard's leader as `raft` knows it; none once it stopped on a fatal
/// error. Its metrics then freeze at the last leader it knew, often itself,
/// and executors and gateways asking it would send work to a dead core
/// (`Node::fence`).
pub fn live_leader(raft: &crate::types::Raft) -> Option<NodeId> {
    let m = raft.metrics();
    let m = m.borrow();
    m.running_state
        .is_ok()
        .then_some(m.current_leader)
        .flatten()
}

static FENCE: tokio::sync::Notify = tokio::sync::Notify::const_new();

/// Exit status of a node whose Raft stopped on a fatal storage error.
pub const FENCE_EXIT: i32 = 74;

/// Resolves once a node of this process fenced itself (`Node::fence`).
pub async fn fence_requested() {
    FENCE.notified().await;
}

/// A peer reading older than this does not count.
const PEER_STALE: Duration = Duration::from_secs(5);
/// A leader whose applied index has not moved this long while it has
/// entries to apply has stalled.
pub const STALL_AFTER: Duration = Duration::from_secs(5);

/// How long a refused caller should wait before trying again. Long enough
/// for a few unload rounds and for running turns to finish; short enough
/// that a caller does not sit idle long once memory frees.
pub const RETRY_AFTER_MS: u64 = 2_000;

/// How close a shard's nodes are to their memory limits.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    #[default]
    Ok,
    /// No new sessions.
    Full,
    /// No new sessions and no new input.
    Shedding,
    /// No new sessions, no new input, no new turns.
    Emergency,
}

impl Level {
    fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Full,
            2 => Self::Shedding,
            3 => Self::Emergency,
            _ => Self::Ok,
        }
    }

    /// The level after a reading of `permille`, from `self`.
    pub fn next(self, permille: u64) -> Self {
        if permille >= EMERG_AT || (self == Self::Emergency && permille >= EMERG_CLEAR) {
            Self::Emergency
        } else if permille >= SHED_AT || (self >= Self::Shedding && permille >= SHED_CLEAR) {
            Self::Shedding
        } else if permille >= FULL_AT || (self >= Self::Full && permille >= FULL_CLEAR) {
            Self::Full
        } else {
            Self::Ok
        }
    }
}

/// One node's reading, as `/shard/pressure` answers it.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct Reading {
    pub rss: u64,
    pub limit: u64,
    /// A restart is due here and announced (module notes).
    #[serde(default)]
    pub pending: bool,
    /// This node is restarting itself.
    #[serde(default)]
    pub restarting: bool,
    /// This node is catching up (after a restart, say).
    #[serde(default)]
    pub behind: bool,
}

impl Reading {
    pub fn permille(&self) -> u64 {
        (self.rss.saturating_mul(1000)) / self.limit.max(1)
    }
}

/// New work a shedding shard refuses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Work {
    Session,
    Input,
}

pub struct Pressure {
    /// This node's memory limit in bytes.
    pub limit: u64,
    own: AtomicU64,
    peers: Mutex<BTreeMap<NodeId, (u64, Instant)>>,
    level: AtomicU8,
    /// The leader's applied index when it last moved, and when.
    progress: Mutex<(u64, Instant)>,
    stalled: AtomicBool,
    /// Refusals since start, by what was refused.
    pub shed_sessions: AtomicU64,
    /// New work refused because the feed was full (`Node::feed_full`).
    pub feed_refused: AtomicU64,
    pub shed_inputs: AtomicU64,
    /// Since when this node's own reading has been at Emergency.
    hot_since: Mutex<Option<Instant>>,
    /// This node asked to restart itself.
    restarting: AtomicBool,
    memory_shutdown_started: AtomicBool,
    /// This node fenced itself after Raft stopped on a fatal error.
    fenced: AtomicBool,
    /// Since when this node's restart has been due and announced.
    pending_since: Mutex<Option<Instant>>,
    /// This node is catching up (`catchup`), as its reading tells peers.
    behind: AtomicBool,
    /// Each peer's restart flags from its last reading, and when.
    peer_flags: Mutex<BTreeMap<NodeId, (Reading, Instant)>>,
    /// What memory made the node do, by `action`.
    pub actions: crate::prom::Counters,
}

impl Pressure {
    pub fn new(limit: u64) -> Self {
        Self {
            limit,
            own: AtomicU64::new(0),
            peers: Mutex::default(),
            level: AtomicU8::new(0),
            progress: Mutex::new((0, Instant::now())),
            stalled: AtomicBool::new(false),
            shed_sessions: AtomicU64::new(0),
            shed_inputs: AtomicU64::new(0),
            feed_refused: AtomicU64::new(0),
            hot_since: Mutex::new(None),
            restarting: AtomicBool::new(false),
            memory_shutdown_started: AtomicBool::new(false),
            fenced: AtomicBool::new(false),
            pending_since: Mutex::new(None),
            // The API can answer before bootstrap starts the pressure loop.
            // A peer must not treat that unchecked startup window as ready.
            behind: AtomicBool::new(true),
            peer_flags: Mutex::default(),
            actions: crate::prom::Counters::default(),
        }
    }

    pub fn own(&self) -> Reading {
        Reading {
            rss: self.own.load(Ordering::Relaxed),
            limit: self.limit,
            pending: self.pending_since.lock().is_some(),
            restarting: self.restarting.load(Ordering::Relaxed),
            behind: self.behind.load(Ordering::Relaxed),
        }
    }

    /// Whether this node is catching up, for its reading.
    pub fn set_behind(&self, behind: bool) {
        self.behind.store(behind, Ordering::Relaxed);
    }

    /// Record this node's memory in use and recompute the shard's level.
    pub fn record_own(&self, rss: u64) -> Level {
        self.own.store(rss, Ordering::Relaxed);
        self.update()
    }

    pub fn record_peer(&self, node: NodeId, reading: Reading) -> Level {
        self.peer_flags
            .lock()
            .insert(node, (reading, Instant::now()));
        self.peers
            .lock()
            .insert(node, (reading.permille(), Instant::now()));
        self.update()
    }

    /// The worst fresh reading of the shard's nodes, in permille.
    pub fn shard_permille(&self) -> u64 {
        let own = self.own().permille();
        let peers = self.peers.lock();
        peers
            .values()
            .filter(|(_, at)| at.elapsed() < PEER_STALE)
            .map(|(p, _)| *p)
            .fold(own, u64::max)
    }

    fn update(&self) -> Level {
        let was = self.level();
        let level = was.next(self.shard_permille());
        if level == Level::Emergency && was != Level::Emergency {
            self.actions.inc(&[("action", "emergency")]);
        }
        self.level.store(level as u8, Ordering::Relaxed);
        level
    }

    /// Whether this node (`me`) should restart itself now (level 4), from
    /// its own reading: at [`RESTART_AT`], or at Emergency for
    /// [`EMERGENCY_FOR`]; announced for [`ANNOUNCE`] first, and only while
    /// every voter answers (`voters_answer`) and none holds the restart
    /// (module notes). Once.
    pub fn restart_due(&self, voters_answer: bool, me: NodeId) -> bool {
        self.restart_due_at(voters_answer, me, Instant::now())
    }

    fn restart_due_at(&self, voters_answer: bool, me: NodeId, now: Instant) -> bool {
        let own = self.own().permille();
        let hot = {
            let mut since = self.hot_since.lock();
            if own >= EMERG_AT {
                since.get_or_insert(now);
            } else if own < EMERG_CLEAR {
                *since = None;
            }
            *since
        };
        let due = own >= RESTART_AT || hot.is_some_and(|t| now.duration_since(t) >= EMERGENCY_FOR);
        let since = {
            let mut pending = self.pending_since.lock();
            if !due {
                *pending = None;
                return false;
            }
            *pending.get_or_insert(now)
        };
        let waited = now.duration_since(since);
        if !voters_answer || waited < ANNOUNCE || self.peer_holds_restart(me, now) {
            return false;
        }
        !self.restarting.swap(true, Ordering::Relaxed)
    }

    /// A fresh peer reading that rules this node's restart out: the peer is
    /// unobserved, restarting, catching up, or pending with a lower id.
    fn peer_holds_restart(&self, me: NodeId, now: Instant) -> bool {
        self.peer_flags.lock().iter().any(|(id, (r, at))| {
            now.saturating_duration_since(*at) < PEER_STALE
                && (r.rss == 0 || r.restarting || r.behind || (r.pending && *id < me))
        })
    }

    /// The peer to hand leadership to before a restart: the lowest id whose
    /// fresh reading is neither restarting nor behind.
    pub(crate) fn successor(&self, me: NodeId, now: Instant) -> Option<NodeId> {
        self.peer_flags
            .lock()
            .iter()
            .filter(|(id, (r, at))| {
                **id != me
                    && now.saturating_duration_since(*at) < PEER_STALE
                    && r.rss > 0
                    && !r.restarting
                    && !r.behind
            })
            .map(|(id, _)| *id)
            .min()
    }

    pub fn restarting(&self) -> bool {
        self.restarting.load(Ordering::Relaxed)
    }

    /// A normal stop is expected only once the enabled memory-restart path
    /// actually starts Raft shutdown, not merely after restart admission.
    fn fatal_requires_fence(&self, fatal: &openraft::error::Fatal<NodeId>) -> bool {
        !(matches!(fatal, openraft::error::Fatal::Stopped)
            && self.memory_shutdown_started.load(Ordering::Relaxed))
    }

    fn begin_fence(&self, fatal: &openraft::error::Fatal<NodeId>) -> bool {
        self.fatal_requires_fence(fatal) && !self.fenced.swap(true, Ordering::Relaxed)
    }

    pub fn level(&self) -> Level {
        Level::from_u8(self.level.load(Ordering::Relaxed))
    }

    /// Record Raft's progress: whether this node leads, its last log index
    /// and its applied index. Returns whether the shard has stalled.
    pub fn record_progress(&self, leader: bool, last_log: u64, applied: u64) -> bool {
        self.record_progress_at(leader, last_log, applied, Instant::now())
    }

    fn record_progress_at(&self, leader: bool, last_log: u64, applied: u64, now: Instant) -> bool {
        let mut progress = self.progress.lock();
        if !leader || applied >= last_log || applied != progress.0 {
            *progress = (applied, now);
        }
        let stalled = now.duration_since(progress.1) >= STALL_AFTER;
        self.stalled.store(stalled, Ordering::Relaxed);
        stalled
    }

    pub fn stalled(&self) -> bool {
        self.stalled.load(Ordering::Relaxed)
    }

    /// The level the shard acts on: shedding while stalled.
    pub fn effective(&self) -> Level {
        if self.stalled() {
            Level::Shedding
        } else {
            self.level()
        }
    }

    /// Whether the shard refuses `work` now; counts the refusal.
    pub fn refuses(&self, work: Work) -> bool {
        let refused = self.effective() >= Level::Shedding;
        if refused {
            match work {
                Work::Session => &self.shed_sessions,
                Work::Input => &self.shed_inputs,
            }
            .fetch_add(1, Ordering::Relaxed);
        }
        refused
    }
}

/// The new work `command` brings, if any.
pub(crate) fn work_of(command: &Command) -> Option<Work> {
    use everruns::hosting::spi::session_commands::SessionCommand;
    match command {
        Command::Host { command, .. } => match command {
            SessionCommand::Create { .. } => Some(Work::Session),
            SessionCommand::Admit { .. } => Some(Work::Input),
            _ => None,
        },
        _ => None,
    }
}

/// Voters whose memory and restart state matter to this node. A missing
/// voter address or a two-voter quorum makes restart readiness false.
fn voting_peers(
    membership: &openraft::StoredMembership<NodeId, openraft::BasicNode>,
    me: NodeId,
) -> (Vec<(NodeId, String)>, bool, BTreeSet<NodeId>) {
    let voters: BTreeSet<NodeId> = membership.membership().voter_ids().collect();
    let expected = voters.len() - usize::from(voters.contains(&me));
    // A one-voter shard can restart itself. In a two-voter config, or a
    // joint transition still requiring a singleton voter, taking that
    // voter down loses quorum.
    let quorum_safe = membership
        .membership()
        .get_joint_config()
        .iter()
        .all(|config| {
            !config.contains(&me) || config.len() >= 3 || (voters.len() == 1 && config.len() == 1)
        });
    let peers: Vec<_> = membership
        .nodes()
        .filter(|&(id, node)| voters.contains(id) && *id != me && !node.addr.is_empty())
        .map(|(id, node)| (*id, node.addr.clone()))
        .collect();
    let ready = !voters.is_empty() && quorum_safe && peers.len() == expected;
    (peers, ready, voters)
}

impl Node {
    /// Leader: refuse new work while shipping is behind its bound (callers
    /// retry a frozen session, so the loss window holds) or while the shard
    /// sheds load. Work already admitted keeps going.
    pub(crate) fn refusal(&self, command: &Command) -> Option<Response> {
        let work = work_of(command)?;
        if self.shipper.behind() {
            return Some(Response::Frozen);
        }
        if self.feed_full() {
            self.pressure.feed_refused.fetch_add(1, Ordering::Relaxed);
            return Some(Response::Busy {
                retry_after_ms: RETRY_AFTER_MS,
            });
        }
        self.pressure.refuses(work).then_some(Response::Busy {
            retry_after_ms: RETRY_AFTER_MS,
        })
    }

    /// Whether the records waiting for the control plane fill their cap.
    ///
    /// Decision: the feed (usage, summaries, org events, health) is
    /// replicated state the control plane drains (`deliver_feed`); while it
    /// cannot (down, slow, unreachable) the feed grew without bound on every
    /// node. A record is never dropped: it is what bills a model call. So
    /// the feed has a cap in the memory ledger, like the Raft log's, and a
    /// full feed refuses new sessions and input with a retry hint until the
    /// control plane catches up. Turns already admitted finish; the records
    /// they add are bounded by the work already queued.
    pub(crate) fn feed_full(&self) -> bool {
        self.shared.state.read().feed.held_bytes() > feed_cap(self.cfg.memory_budget)
    }

    /// Whether the shard, short of memory, starts no more turns now.
    ///
    /// Decision: at Full or worse a shard starts no turns past
    /// `pressure_turns`. In EKS run 44355318472 a shard that lost a node to
    /// chaos committed slowly, so its turns held executor credits longer and
    /// the shared pool piled into it (2,600 to 17,000 running turns in four
    /// minutes, the other shards steady at 2,700); its other two nodes ran
    /// out of memory three times. Refusing new input (Shedding) did not stop
    /// it: the input was already queued. Below the floor the shard still
    /// makes progress, so memory that only finished turns free does get
    /// freed.
    ///
    /// At Emergency it starts none. A turn already open is not held
    /// (`Node::schedule`).
    pub(crate) fn holds_turns(&self, state: &crate::state::ShardState) -> bool {
        match self.pressure.effective() {
            Level::Emergency => true,
            Level::Ok => false,
            _ => self.running_turns(state) >= self.cfg.pressure_turns,
        }
    }

    /// Fence this node after its Raft stopped on a fatal error.
    ///
    /// Decision: a storage error Raft cannot get past (a full disk, a failed
    /// write) stops the node's Raft core but not its process: its metrics
    /// freeze at the last leader it knew, often itself, so it kept claiming
    /// leadership while the other replicas elected a new leader, and turns
    /// queued behind it stalled (disk full on the Mac mini, 2026-11-24: 1,315
    /// inputs waiting 19 minutes). `leader()` reports none once Raft has
    /// stopped, and the `node` binary exits with [`FENCE_EXIT`] so the
    /// orchestrator restarts it; a test fleet, sharing one process, counts.
    fn fence(&self, fatal: &openraft::error::Fatal<NodeId>) {
        if !self.pressure.begin_fence(fatal) {
            return;
        }
        self.pressure.actions.inc(&[("action", "fence")]);
        tracing::error!(shard = self.cfg.shard, node = self.cfg.node_id, %fatal,
            "raft stopped on a fatal error: fencing this node");
        if RESTART_ENABLED.load(Ordering::Relaxed) {
            FENCE.notify_one();
        }
    }

    /// Level 4: restart this node before the kernel kills it (module notes).
    async fn restart_for_memory(&self) {
        let own = self.pressure.own();
        self.pressure.actions.inc(&[("action", "restart")]);
        if !RESTART_ENABLED.load(Ordering::Relaxed) {
            tracing::error!(
                shard = self.cfg.shard,
                permille = own.permille(),
                "out of memory: a restart is due, but this process may not exit"
            );
            return;
        }
        tracing::error!(
            shard = self.cfg.shard,
            node = self.cfg.node_id,
            permille = own.permille(),
            "out of memory: restarting before the kernel kills this node"
        );
        crate::memwatch::note_restart(&self.cfg.data_dir);
        if self.is_leader() {
            self.hand_over().await;
        }
        self.pressure
            .memory_shutdown_started
            .store(true, Ordering::Relaxed);
        if let Err(error) = self.raft.shutdown().await {
            tracing::warn!(error = %error.with_causes(), "raft did not stop cleanly");
        }
        let running_state = self.raft.metrics().borrow().running_state.clone();
        if let Err(fatal) = running_state
            && self.pressure.fatal_requires_fence(&fatal)
        {
            self.fence(&fatal);
            return;
        }
        RESTART.notify_one();
    }

    /// A leader about to restart asks an up-to-date follower to call an
    /// election, and waits up to [`HAND_OVER`] for leadership to move.
    ///
    /// Decision: openraft 0.9 has no leader transfer, and stopping Raft does
    /// not make followers elect: they wait out their election timeout (1.5
    /// to 3 s), while a restarted node is back in about a second and calls
    /// its own election first. In the U13 proof the restarted leader took
    /// leadership back every time; turns waited on its catch-up instead of
    /// moving on. A follower's election, with a log as long as the leader's,
    /// wins: the leader votes for it and steps down.
    async fn hand_over(&self) {
        let me = self.cfg.node_id;
        let Some(addr) = self
            .pressure
            .successor(me, Instant::now())
            .and_then(|id| self.members().get(&id).cloned())
        else {
            return;
        };
        let asked = self
            .shard_http
            .post(format!("http://{addr}/shard/pressure"))
            .timeout(Duration::from_secs(2))
            .send()
            .await;
        if asked.is_err() {
            return;
        }
        let deadline = Instant::now() + HAND_OVER;
        while Instant::now() < deadline && live_leader(&self.raft) == Some(me) {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// Every second: read this node's resident set and ask the shard's other
    /// voters for theirs.
    pub(crate) async fn pressure_loop(self: Arc<Self>) {
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        let mut was = Level::Ok;
        let mut was_stalled = false;
        loop {
            tick.tick().await;
            self.pressure.set_behind(self.catchup.behind());
            self.pressure
                .record_own(crate::memwatch::reading(self.cfg.memory_limit).0);
            let stalled = {
                let metrics = self.raft.metrics().borrow().clone();
                if let Err(fatal) = &metrics.running_state {
                    self.fence(fatal);
                }
                self.pressure.record_progress(
                    metrics.state == openraft::ServerState::Leader,
                    metrics.last_log_index.unwrap_or(0),
                    metrics.last_applied.map_or(0, |id| id.index),
                )
            };
            if stalled != was_stalled {
                tracing::warn!(
                    shard = self.cfg.shard,
                    stalled,
                    "shard commit progress changed"
                );
                was_stalled = stalled;
            }
            let (peers, voters_ready, voters) = voting_peers(
                &self.raft.metrics().borrow().membership_config,
                self.cfg.node_id,
            );
            self.pressure
                .peer_flags
                .lock()
                .retain(|id, _| voters.contains(id));
            self.pressure
                .peers
                .lock()
                .retain(|id, _| voters.contains(id));
            let asked = peers.len();
            let readings = futures::future::join_all(peers.into_iter().map(|(id, addr)| {
                let http = self.shard_http.clone();
                async move {
                    let reading = http
                        .get(format!("http://{addr}/shard/pressure"))
                        .timeout(Duration::from_millis(800))
                        .send()
                        .await
                        .ok()?
                        .json::<Reading>()
                        .await
                        .ok()?;
                    Some((id, reading))
                }
            }))
            .await;
            let mut level = self.pressure.level();
            let mut answered = 0;
            for (id, reading) in readings.into_iter().flatten() {
                answered += 1;
                level = self.pressure.record_peer(id, reading);
            }
            if self
                .pressure
                .restart_due(voters_ready && answered == asked, self.cfg.node_id)
            {
                self.restart_for_memory().await;
            }
            if level != was {
                tracing::warn!(
                    shard = self.cfg.shard,
                    ?was,
                    ?level,
                    permille = self.pressure.shard_permille(),
                    "shard memory pressure changed"
                );
                was = level;
            }
        }
    }
}

/// `/shard/pressure`: a node's reading, and a successor's take-over.
pub fn route() -> axum::routing::MethodRouter<Arc<Node>> {
    axum::routing::get(reading).post(take_over)
}

/// `POST /shard/pressure`: the shard's leader is about to restart for
/// memory; this follower calls an election so leadership moves first
/// (`Node::hand_over`).
pub async fn take_over(State(node): State<Arc<Node>>) -> axum::http::StatusCode {
    match node.raft.trigger().elect().await {
        Ok(()) => axum::http::StatusCode::OK,
        Err(_) => axum::http::StatusCode::SERVICE_UNAVAILABLE,
    }
}

/// `GET /shard/pressure`: this node's own reading.
pub async fn reading(State(node): State<Arc<Node>>) -> Json<Reading> {
    Json(node.pressure.own())
}

pub fn write_metrics(p: &Pressure, w: &mut crate::prom::Writer) {
    w.gauge(
        "agentd_shard_memory_limit_bytes",
        "Memory limit memory pressure is measured against.",
        p.limit as f64,
    );
    w.gauge(
        "agentd_shard_memory_pressure",
        "The worst of the shard's nodes' resident set, as a share of its limit.",
        p.shard_permille() as f64 / 1000.0,
    );
    w.gauge(
        "agentd_shard_overload_level",
        "0: taking work, 1: full (no new sessions placed here), 2: shedding (new sessions and input refused), 3: emergency (no new turns either).",
        p.effective() as u8 as f64,
    );
    w.gauge(
        "agentd_shard_commit_stalled",
        "1 while this node leads and has not applied an entry for 5 s with entries to apply.",
        f64::from(u8::from(p.stalled())),
    );
    w.counter(
        "agentd_shard_shed_sessions_total",
        "New sessions refused while shedding load.",
        p.shed_sessions.load(Ordering::Relaxed) as f64,
    );
    w.counter(
        "agentd_shard_shed_inputs_total",
        "New input refused while shedding load.",
        p.shed_inputs.load(Ordering::Relaxed) as f64,
    );
    w.counter(
        "agentd_shard_feed_refused_total",
        "New sessions and input refused while the feed waiting for the control plane was full.",
        p.feed_refused.load(Ordering::Relaxed) as f64,
    );
    w.gauge(
        "agentd_memory_level",
        "What memory makes this node do: 0 ok, 1 full, 2 shedding, 3 emergency, 4 restarting.",
        if p.restarting() {
            4.0
        } else {
            f64::from(p.effective() as u8)
        },
    );
    w.counters(
        "agentd_memory_actions_total",
        "What memory made this node do: emergency (entered level 3), restart (level 4).",
        &p.actions,
    );
    w.counter(
        "agentd_memory_restarts_total",
        "Restarts this node did before its memory limit, across restarts.",
        crate::memwatch::restarts() as f64,
    );
}

/// The node's memory by source, and each capped source's cap: the memory
/// design's ledger. `unaccounted` is live heap beyond the counted sources
/// (the remainder the design keeps under 15% of the limit); `fragmentation`
/// is what the allocator holds beyond live bytes.
pub(crate) fn write_ledger(
    node: &Node,
    w: &mut crate::prom::Writer,
    wal: crate::wal::WalDiagnostics,
) {
    let events = node.shared.resident().0;
    let log = wal.resident_bytes;
    w.gauge(
        "agentd_shard_wal_held_bytes",
        "Resident WAL index payload and writer buffer capacity; disk backlog is separate.",
        log as f64,
    );
    w.gauge(
        "agentd_shard_wal_backlog_bytes",
        "Encoded unpurged WAL bytes on disk; not resident memory.",
        wal.held_bytes as f64,
    );

    let (feed, inline_files, state_memory) = {
        let state = node.shared.state.read();
        let inline_files = state
            .sessions
            .values()
            .map(|session| session.files.inline_bytes())
            .fold(0, u64::saturating_add);
        (
            state.feed.held_bytes(),
            inline_files,
            crate::state_memory::StateMemory::of(&state),
        )
    };
    state_memory.write_metrics(w);
    let heap = crate::heap::heap();
    let allocated = heap.allocated_mb << 20;
    let unaccounted = allocated.saturating_sub(
        events
            .saturating_add(log)
            .saturating_add(feed)
            .saturating_add(inline_files),
    );
    w.gauge(
        "agentd_memory_unaccounted_bytes",
        "Live heap bytes beyond resident events, inline files, the Raft log and the feed.",
        unaccounted as f64,
    );
    let base = crate::prom::render(&[
        ("shard", &node.cfg.shard.to_string()),
        ("node", &node.cfg.node_id.to_string()),
    ]);
    let row = |source: &str, bytes: u64| (crate::prom::render(&[("source", source)]), bytes as f64);
    w.family(
        "agentd_memory_bytes",
        "gauge",
        "The node's memory by source (events, inline_files, raft_log and feed counted, unaccounted live heap, allocator fragmentation).",
        &base,
        [
            row("events", events),
            row("inline_files", inline_files),
            row("raft_log", log),
            row("feed", feed),
            row("unaccounted", unaccounted),
            row(
                "fragmentation",
                (heap.resident_mb << 20).saturating_sub(allocated),
            ),
        ],
    );
    w.family(
        "agentd_memory_cap_bytes",
        "gauge",
        "Where each capped source is held down: events unload past the budget, the log snapshots past a sixteenth of it, a feed past its cap refuses new work.",
        &base,
        [
            row("events", node.cfg.memory_budget),
            row("raft_log", node.cfg.memory_budget / 16),
            row("feed", feed_cap(node.cfg.memory_budget)),
        ],
    );
}

/// The most the feed may hold: a sixteenth of the memory budget, as the
/// Raft log, and never under 4 MiB (8,192 records), so a small node still
/// rides out a short control plane outage.
pub(crate) fn feed_cap(budget: u64) -> u64 {
    (budget / 16).max(4 << 20)
}

/// The memory limit of the container this process runs in, if it has one
/// (cgroup v2, then v1).
pub fn container_limit() -> Option<u64> {
    let v2_limit = crate::memwatch::working().1;
    if v2_limit > 0 {
        return Some(v2_limit);
    }

    std::fs::read_to_string("/sys/fs/cgroup/memory/memory.limit_in_bytes")
        .ok()
        .and_then(|text| parse_limit(&text))
}

fn parse_limit(text: &str) -> Option<u64> {
    // "max" (v2) or a page-rounded i64::MAX (v1) mean no limit.
    text.trim().parse::<u64>().ok().filter(|v| *v < 1 << 50)
}

/// The limit pressure is measured against: `configured` MiB if set, else
/// the container's, else a third over the memory budget (the headroom the
/// deployments give, 12 GiB for a 9 GiB budget).
pub fn limit_bytes(configured_mb: u64, budget: u64) -> u64 {
    if configured_mb > 0 {
        return configured_mb << 20;
    }
    container_limit().unwrap_or_else(|| limit_for_budget(budget))
}

fn limit_for_budget(budget: u64) -> u64 {
    budget / 3 * 4
}

/// The limit of a node that shares its process with other servers (the
/// all-in-one install), in bytes; 0 leaves [`limit_bytes`] to decide.
///
/// Decision: that process holds the API server, the executor and the edge
/// besides the shard, so a third over the session budget says nothing about
/// how much of the machine is left. On a 15 GiB machine with a 4 GiB budget the
/// limit was 5.3 GiB: a three-minute burst that peaked at 6 GiB after a restart
/// had the shard refuse messages and report "out of memory" with half of the
/// machine free (prod, 2026-12-30). Three quarters of the machine leaves room
/// for the database beside it. A container's own limit still decides.
pub fn shared_process_limit(budget: u64) -> u64 {
    if container_limit().is_some() {
        return 0;
    }
    std::fs::read_to_string("/proc/meminfo")
        .ok()
        .and_then(|text| machine_memory(&text))
        .map_or(0, |machine| machine_share(machine, budget))
}

fn machine_share(machine: u64, budget: u64) -> u64 {
    (machine / 4 * 3).max(limit_for_budget(budget))
}

/// `MemTotal` of `/proc/meminfo`, in bytes.
fn machine_memory(meminfo: &str) -> Option<u64> {
    let kib = meminfo
        .lines()
        .find_map(|line| line.strip_prefix("MemTotal:"))?
        .trim()
        .strip_suffix("kB")?;
    kib.trim().parse::<u64>().ok().map(|kib| kib << 10)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shared_process_is_measured_against_its_machine() {
        let meminfo = "MemTotal:       15987712 kB\nMemFree:         6618112 kB\n";
        let machine = machine_memory(meminfo).unwrap();
        assert_eq!(machine, 15_987_712 << 10);
        // The burst of 2026-12-30 (6 GiB) stays under the first level.
        let limit = machine_share(machine, 4 << 30);
        assert!((6u64 << 30) * 1000 / limit < FULL_AT, "{limit}");
        // Never below what the session budget alone would give.
        assert_eq!(machine_share(2 << 30, 4 << 30), limit_for_budget(4 << 30));
        assert_eq!(machine_memory("MemFree: 1 kB\n"), None);
    }

    #[test]
    fn restart_readiness_counts_voters_but_not_learners() {
        let nodes: BTreeMap<NodeId, openraft::BasicNode> = (1..=4)
            .map(|id| {
                (
                    id,
                    openraft::BasicNode {
                        addr: format!("127.0.0.1:{id}"),
                    },
                )
            })
            .collect();
        let membership = openraft::StoredMembership::new(
            None,
            openraft::Membership::new(vec![BTreeSet::from([1, 2, 3])], nodes.clone()),
        );
        let (peers, ready, voters) = voting_peers(&membership, 1);
        assert_eq!(peers.iter().map(|(id, _)| *id).collect::<Vec<_>>(), [2, 3]);
        assert!(ready);
        assert!(!voters.contains(&4));

        let mut missing = nodes.clone();
        missing.remove(&3);
        let membership = openraft::StoredMembership::new(
            None,
            openraft::Membership::new(vec![BTreeSet::from([1, 2, 3])], missing),
        );
        assert!(!voting_peers(&membership, 1).1);

        let two_voters = openraft::StoredMembership::new(
            None,
            openraft::Membership::new(vec![BTreeSet::from([1, 2])], nodes.clone()),
        );
        assert!(!voting_peers(&two_voters, 1).1);
        let joint = openraft::StoredMembership::new(
            None,
            openraft::Membership::new(
                vec![BTreeSet::from([1, 2, 3]), BTreeSet::from([1, 2])],
                nodes,
            ),
        );
        assert!(!voting_peers(&joint, 1).1);
        let singleton_joint = openraft::StoredMembership::new(
            None,
            openraft::Membership::new(
                vec![BTreeSet::from([1]), BTreeSet::from([1, 2, 3])],
                BTreeMap::from([
                    (1, openraft::BasicNode { addr: "a".into() }),
                    (2, openraft::BasicNode { addr: "b".into() }),
                    (3, openraft::BasicNode { addr: "c".into() }),
                ]),
            ),
        );
        assert!(!voting_peers(&singleton_joint, 1).1);
        let single = openraft::StoredMembership::new(
            None,
            openraft::Membership::new(
                vec![BTreeSet::from([1])],
                BTreeMap::from([(1, openraft::BasicNode { addr: "a".into() })]),
            ),
        );
        assert!(voting_peers(&single, 1).1);
    }

    #[test]
    fn a_leader_that_stops_applying_sheds_until_it_applies_again() {
        let p = Pressure::new(1 << 30);
        let t0 = Instant::now();
        let at = |secs| t0 + Duration::from_secs(secs);
        assert!(!p.record_progress_at(true, 110, 100, at(0)));
        assert!(!p.record_progress_at(true, 120, 100, at(4)), "not yet");
        assert!(p.record_progress_at(true, 130, 100, at(5)));
        assert_eq!(p.effective(), Level::Shedding);
        assert!(p.refuses(Work::Input));
        assert_eq!(p.shed_inputs.load(Ordering::Relaxed), 1);
        assert!(
            !p.record_progress_at(true, 130, 101, at(6)),
            "applied moved"
        );
        assert_eq!(p.effective(), Level::Ok);
        assert!(!p.refuses(Work::Session));
        // Nothing to apply, or not the leader: never stalled.
        assert!(!p.record_progress_at(true, 101, 101, at(20)));
        assert!(!p.record_progress_at(false, 200, 101, at(40)));
    }

    #[test]
    fn levels_have_hysteresis() {
        use Level::*;
        assert_eq!(Ok.next(849), Ok);
        assert_eq!(Ok.next(850), Full);
        assert_eq!(Full.next(810), Full, "stays full until 80%");
        assert_eq!(Full.next(799), Ok);
        assert_eq!(Full.next(920), Shedding);
        assert_eq!(Ok.next(940), Shedding, "a jump skips Full");
        assert_eq!(Shedding.next(890), Shedding, "stays shedding until 88%");
        assert_eq!(Shedding.next(870), Full, "then still full");
        assert_eq!(Shedding.next(500), Ok);
        assert_eq!(Shedding.next(950), Emergency);
        assert_eq!(Ok.next(990), Emergency, "a jump skips the steps");
        assert_eq!(Emergency.next(930), Emergency, "stays until 92%");
        assert_eq!(Emergency.next(919), Shedding, "then still shedding");
        assert_eq!(Emergency.next(100), Ok);
    }

    #[test]
    fn the_feed_cap_is_a_sixteenth_of_the_budget_with_a_floor() {
        assert_eq!(feed_cap(9 << 30), (9 << 30) / 16);
        assert_eq!(
            feed_cap(16 << 20),
            4 << 20,
            "a small node still holds 8,192 records"
        );
        assert_eq!(feed_cap(16 << 20) / crate::control::FEED_RECORD_BYTES, 8192);
    }

    #[test]
    fn a_node_restarts_at_98_percent_or_after_30_s_of_emergency() {
        let p = Pressure::new(1000);
        let t0 = Instant::now();
        let at = |secs| t0 + Duration::from_secs(secs);
        p.record_own(960);
        assert!(!p.restart_due_at(true, 1, at(0)));
        assert!(!p.restart_due_at(true, 1, at(29)));
        // A dip below Emergency's clear starts the clock over.
        p.record_own(900);
        assert!(!p.restart_due_at(true, 1, at(30)));
        p.record_own(960);
        assert!(!p.restart_due_at(true, 1, at(31)));
        assert!(
            !p.restart_due_at(false, 1, at(61)),
            "due and announced, but not while a peer is gone"
        );
        assert!(p.own().pending, "the due restart is announced");
        assert!(p.restart_due_at(true, 1, at(64)));
        assert!(!p.restart_due_at(true, 1, at(65)), "once");
        let p = Pressure::new(1000);
        p.record_own(985);
        assert!(!p.restart_due_at(true, 1, t0), "at 98%, announced first");
        assert!(p.restart_due_at(true, 1, t0 + ANNOUNCE), "then restarts");
        assert_eq!(p.actions.get(&[("action", "emergency")]), 1);
    }

    fn admitted_memory_restart() -> Pressure {
        let pressure = Pressure::new(1000);
        pressure.record_own(985);
        let now = Instant::now();
        assert!(!pressure.restart_due_at(true, 1, now));
        assert!(pressure.own().pending);
        assert!(!pressure.restarting());
        assert!(pressure.restart_due_at(true, 1, now + ANNOUNCE));
        assert!(pressure.restarting());
        pressure
    }

    #[test]
    fn normal_raft_stop_is_expected_only_after_memory_shutdown_starts() {
        use openraft::error::Fatal;
        let ordinary = Pressure::new(1000);
        assert!(ordinary.begin_fence(&Fatal::Stopped));
        assert!(!ordinary.begin_fence(&Fatal::Stopped), "fence only once");

        let pending = Pressure::new(1000);
        pending.record_own(985);
        assert!(!pending.restart_due_at(true, 1, Instant::now()));
        assert!(pending.own().pending);
        assert!(
            pending.begin_fence(&Fatal::Stopped),
            "pending is not admitted"
        );

        let admitted = admitted_memory_restart();
        assert!(
            admitted.begin_fence(&Fatal::Stopped),
            "admission without actual shutdown must still fence"
        );

        let restarting = admitted_memory_restart();
        restarting
            .memory_shutdown_started
            .store(true, Ordering::Relaxed);
        assert!(!restarting.begin_fence(&Fatal::Stopped));
        assert!(!restarting.fenced.load(Ordering::Relaxed));
        assert!(!restarting.begin_fence(&Fatal::Stopped));
        assert!(
            restarting.begin_fence(&Fatal::Panicked),
            "expected stop cannot hide a later panic"
        );
    }

    #[test]
    fn storage_failure_and_panic_still_fence_during_memory_restart() {
        use openraft::error::Fatal;
        let failures = [
            Fatal::Panicked,
            Fatal::StorageError(openraft::StorageError::from_io_error(
                openraft::ErrorSubject::Store,
                openraft::ErrorVerb::Write,
                std::io::Error::from_raw_os_error(libc::EIO),
            )),
            Fatal::StorageError(openraft::StorageError::from_io_error(
                openraft::ErrorSubject::Store,
                openraft::ErrorVerb::Write,
                std::io::Error::from_raw_os_error(libc::ENOSPC),
            )),
        ];
        for fatal in failures {
            let restarting = admitted_memory_restart();
            restarting
                .memory_shutdown_started
                .store(true, Ordering::Relaxed);
            assert!(!restarting.begin_fence(&Fatal::Stopped));
            assert!(restarting.fatal_requires_fence(&fatal));
            assert!(restarting.begin_fence(&fatal), "must fence {fatal:?}");
            assert!(restarting.fenced.load(Ordering::Relaxed));
            assert!(!restarting.begin_fence(&fatal), "fence only once");
            assert!(
                restarting.fatal_requires_fence(&fatal),
                "an already-latched fatal must still block the restart notification"
            );
        }
    }

    /// A node at its threshold still waits for every voter and a free
    /// restart slot after a minute; two simultaneous restarts lose quorum.
    #[test]
    fn a_node_held_at_98_percent_still_waits_for_its_voters_after_a_minute() {
        let t0 = Instant::now();
        let at = |secs| t0 + Duration::from_secs(secs);
        let p = Pressure::new(1000);
        p.record_own(985);
        assert!(!p.restart_due_at(false, 3, at(0)));
        assert!(!p.restart_due_at(false, 3, at(59)), "peers silent: waits");
        assert!(!p.restart_due_at(false, 3, at(60)), "still waits");
        p.peer_flags.lock().insert(
            1,
            (
                Reading {
                    behind: true,
                    ..Default::default()
                },
                at(60),
            ),
        );
        assert!(
            !p.restart_due_at(true, 3, at(60)),
            "a catching-up voter still blocks it"
        );
        p.peer_flags.lock().clear();
        assert!(p.restart_due_at(true, 3, at(61)), "then restarts safely");
        let p = Pressure::new(1000);
        p.record_own(960);
        assert!(!p.restart_due_at(false, 3, at(0)));
        assert!(
            !p.restart_due_at(false, 3, at(200)),
            "Emergency alone waits for its peers"
        );
    }

    /// The successor is the lowest-id peer that answered lately and is
    /// neither restarting nor behind.
    #[test]
    fn a_restarting_leader_hands_over_to_an_up_to_date_peer() {
        let p = Pressure::new(1000);
        let now = Instant::now();
        let reading = |restarting, behind| Reading {
            rss: 100,
            restarting,
            behind,
            ..Pressure::new(1000).own()
        };
        assert_eq!(p.successor(3, now), None, "no peer heard from");
        p.peer_flags.lock().insert(1, (reading(false, true), now));
        p.peer_flags.lock().insert(2, (reading(false, false), now));
        assert_eq!(p.successor(3, now), Some(2), "node 1 is behind");
        p.peer_flags.lock().insert(1, (reading(false, false), now));
        assert_eq!(p.successor(3, now), Some(1));
        assert_eq!(
            p.successor(3, now + PEER_STALE),
            None,
            "readings gone stale"
        );
    }

    #[test]
    fn a_legacy_zero_rss_reading_cannot_authorize_restart_or_handoff() {
        let candidate = Pressure::new(1000);
        let now = Instant::now();
        candidate.record_own(985);
        let unobserved = Reading {
            limit: 1000,
            ..Default::default()
        };
        // An older producer can expose zero RSS before its first loop update,
        // with behind defaulting false. The caller must still fail closed.
        candidate.peer_flags.lock().insert(2, (unobserved, now));
        assert!(!candidate.restart_due_at(true, 1, now));
        assert!(!candidate.restart_due_at(true, 1, now + ANNOUNCE));
        assert_eq!(candidate.successor(1, now + ANNOUNCE), None);

        let observed = Reading {
            rss: 100,
            ..unobserved
        };
        candidate
            .peer_flags
            .lock()
            .insert(2, (observed, now + ANNOUNCE));
        assert_eq!(candidate.successor(1, now + ANNOUNCE), Some(2));
        assert!(candidate.restart_due_at(true, 1, now + ANNOUNCE));
    }

    #[test]
    fn an_unchecked_voter_does_not_authorize_a_peers_restart() {
        let candidate = Pressure::new(1000);
        let voter = Pressure::new(1000);
        let now = Instant::now();
        candidate.record_own(985);
        assert!(voter.own().behind);
        candidate.peer_flags.lock().insert(2, (voter.own(), now));
        assert!(!candidate.restart_due_at(true, 1, now));
        assert!(!candidate.restart_due_at(true, 1, now + ANNOUNCE));

        voter.record_own(100);
        assert!(voter.own().behind, "RSS alone is not catch-up evidence");
        candidate
            .peer_flags
            .lock()
            .insert(2, (voter.own(), now + ANNOUNCE));
        assert!(!candidate.restart_due_at(true, 1, now + ANNOUNCE));

        voter.set_behind(false);
        assert!(!voter.own().behind);
        candidate
            .peer_flags
            .lock()
            .insert(2, (voter.own(), now + ANNOUNCE));
        assert!(candidate.restart_due_at(true, 1, now + ANNOUNCE + Duration::from_secs(1)));
    }

    #[test]
    fn replicas_hot_together_restart_one_at_a_time() {
        // Three replicas of one shard at 98% in the same second, each asking
        // the others every second: the review's race. Only the lowest id
        // restarts; the others wait while it is down and catching up.
        let nodes: Vec<(NodeId, Pressure)> = (1..=3).map(|id| (id, Pressure::new(1000))).collect();
        for (_, pressure) in &nodes {
            pressure.set_behind(false); // All three completed their startup check.
        }
        let t0 = Instant::now();
        let mut restarted = vec![];
        for tick in 0..20u64 {
            let now = t0 + Duration::from_secs(tick);
            for (_, p) in &nodes {
                p.record_own(990);
            }
            let readings: Vec<(NodeId, Reading)> =
                nodes.iter().map(|(id, p)| (*id, p.own())).collect();
            for (id, p) in &nodes {
                for (peer, r) in &readings {
                    if peer != id {
                        p.peer_flags.lock().insert(*peer, (*r, now));
                    }
                }
            }
            for (id, p) in &nodes {
                if p.restart_due_at(true, *id, now) {
                    restarted.push((*id, tick));
                }
            }
        }
        assert_eq!(
            restarted,
            vec![(1, 3)],
            "one replica, the lowest id, after the announcement"
        );
    }

    #[test]
    fn a_peer_catching_up_holds_the_restart() {
        let p = Pressure::new(1000);
        let t0 = Instant::now();
        p.record_own(990);
        let behind = Reading {
            rss: 100,
            limit: 1000,
            behind: true,
            ..Default::default()
        };
        p.peer_flags.lock().insert(2, (behind, t0));
        assert!(!p.restart_due_at(true, 1, t0));
        assert!(
            !p.restart_due_at(true, 1, t0 + ANNOUNCE),
            "a peer is catching up"
        );
        let caught_up = Reading {
            rss: 100,
            limit: 1000,
            ..Default::default()
        };
        p.peer_flags.lock().insert(2, (caught_up, t0 + ANNOUNCE));
        assert!(p.restart_due_at(true, 1, t0 + ANNOUNCE + Duration::from_secs(1)));
    }

    #[test]
    fn the_worst_fresh_node_decides() {
        let p = Pressure::new(1000);
        assert_eq!(p.record_own(500), Level::Ok);
        assert_eq!(
            p.record_peer(
                2,
                Reading {
                    rss: 900,
                    limit: 1000,
                    ..Default::default()
                }
            ),
            Level::Full
        );
        assert!(!p.refuses(Work::Session), "full only steers");
        assert!(!p.refuses(Work::Input));
        assert_eq!(
            p.record_peer(
                3,
                Reading {
                    rss: 930,
                    limit: 1000,
                    ..Default::default()
                }
            ),
            Level::Shedding
        );
        assert!(p.refuses(Work::Session));
        assert!(p.refuses(Work::Input));
        assert_eq!(p.shed_sessions.load(Ordering::Relaxed), 1);
        assert_eq!(p.shed_inputs.load(Ordering::Relaxed), 1);
        // A peer that stops answering stops counting.
        p.peers.lock().insert(3, (930, Instant::now() - PEER_STALE));
        p.peers.lock().insert(2, (500, Instant::now()));
        assert_eq!(p.record_own(500), Level::Ok);
    }

    #[test]
    fn container_limits_parse() {
        assert_eq!(parse_limit("12884901888\n"), Some(12 << 30));
        assert_eq!(parse_limit("max\n"), None);
        assert_eq!(parse_limit("9223372036854771712\n"), None);
        assert_eq!(limit_bytes(100, 0), 100 << 20);
    }
}
