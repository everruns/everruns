//! One node of a shard: a Raft replica, an Everruns Engine executor, and
//! (while it leads) the shard's dispatcher.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;

use std::sync::Arc;
use std::time::{Duration, Instant};

use everruns_contracts::typed_id::SessionId;
use openraft::error::RaftError;
use openraft::{BasicNode, Config, SnapshotPolicy};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use tokio::sync::{Mutex as AsyncMutex, broadcast};

use crate::host::Host;
use crate::metrics::Metrics;
use crate::network::Network;
use crate::sm::{Shared, StateMachine};
use crate::state::{Change, Command, Placed, Response, ShardId};
use crate::types::{NodeId, Raft};
use crate::wal::Wal;

mod health;
mod membership;
pub mod protocol;
mod scheduler;
mod slots;
use scheduler::LoadCounts;

/// How long a prepared copy waits for its source's move before asking the
/// directory itself.
const PREPARED_GRACE: Duration = Duration::from_secs(2);

/// How a node is started.
#[derive(Debug, Clone)]
pub struct NodeConfig {
    pub shard: ShardId,
    pub node_id: NodeId,
    /// Every member of the shard, this node included: id -> `host:port`.
    pub members: BTreeMap<NodeId, String>,
    pub data_dir: PathBuf,
    /// Session history segments and snapshot copies.
    pub store: crate::store::Store,
    /// Unload idle sessions when resident events exceed this many bytes.
    pub memory_budget: u64,
    /// Memory pressure is measured against this many bytes (0: the
    /// container's limit, see `pressure::limit_bytes`).
    pub memory_limit: u64,
    /// Serve Raft on this node's port plus this, on Raft's own threads (0:
    /// on the node's listener and threads). Every member of a shard must use
    /// the same offset. See `network::Isolation`.
    pub raft_port_offset: u16,
    /// Also unload sessions idle this long (`None`: only under pressure).
    pub unload_idle: Option<Duration>,
    /// Turns one node runs at once. A session whose turn would exceed it
    /// waits, queued, until a slot frees.
    pub max_turns_per_node: usize,
    /// Turns the shard runs at once while it is short of memory (Full or
    /// worse, see `pressure.rs`); queued work waits until memory frees.
    pub pressure_turns: usize,
    /// Entries between snapshots.
    pub snapshot_every: u64,
    /// Entries kept behind each snapshot. A follower further behind than
    /// this catches up by snapshot (a copy of the whole shard).
    pub keep_log: u64,
    /// Who runs the shard's turns.
    pub executors: ExecutorMode,
    /// The control plane this shard reports to and asks for allowances
    /// (`None`: grants come through the shard API).
    pub control_plane: Option<crate::node_control::ControlPlane>,
    /// Operator-named MCP service roots used when hydrating definitions.
    pub services: BTreeMap<String, String>,
}

/// Who runs a shard's turns.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ExecutorMode {
    /// Each node runs turns itself (shards alone, plan step 5).
    #[default]
    InNode,
    /// Executors outside the shard pull turns with credits (step 6); at most
    /// `max_running` turns run in the shard at once (the per-shard cap).
    Pull { max_running: usize },
}

/// What a proposal returned, as sent between nodes.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Proposed {
    pub response: Response,
    pub index: u64,
}

/// The runtime turns execute on.
///
/// Decision: turns (model calls, tools, JSON over whole sessions) run on
/// their own threads, apart from Raft and the API. On one shared runtime a
/// burst of turns delayed append handlers past openraft's per-append
/// deadline, so a follower under load stopped catching up.
#[expect(
    clippy::expect_used,
    reason = "a runtime fails to build only when the process cannot start threads, and no turn could run then"
)]
fn turn_runtime() -> &'static tokio::runtime::Handle {
    static RUNTIME: std::sync::OnceLock<tokio::runtime::Runtime> = std::sync::OnceLock::new();
    RUNTIME
        .get_or_init(|| {
            tokio::runtime::Builder::new_multi_thread()
                .thread_name("shard-turn")
                .enable_all()
                .build()
                .expect("turn runtime")
        })
        .handle()
}

/// The Everruns Engine a node or an executor runs sessions with.
///
/// Decision: the Engine builds agents from definitions the shard keeps, not a
/// fixed registry: a build is (definition key, definition format), and a
/// definition is whatever a client sent. The shard replicates the definition
/// with the session, so any node or executor, of any deploy, can rebuild it
/// (see `hosting::BUILD_ID`). Sessions' workspaces live in the shard
/// (`hosting::files`).
pub fn engine(
    hosting: crate::hosting::RaftHosting,
    host: Arc<dyn Host>,
    orgs: Option<crate::host::OrgServices>,
) -> everruns::Engine {
    hosting.set_host_services(host.as_ref());
    hosting.set_capability_registry(host.capability_registry());
    if let Some(catalog) = host.capability_catalog() {
        hosting.set_capability_catalog(catalog);
    }
    everruns::Engine::builder()
        .hosting(hosting.clone())
        .definition_environment(hosting.files())
        .hydrator(move |definition: &everruns::hosting::AgentDefinition| {
            let definition = &definition.runtime_agent.agent;
            let agent = crate::host::hydrate(&*host, definition, orgs.as_ref())
                .map_err(everruns_contracts::error::AgentLoopError::config)?;
            Ok(everruns::hosting::Hydrated {
                agent,
                harness: None,
            })
        })
        .build()
}

pub fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

pub struct Node {
    pub cfg: NodeConfig,
    pub raft: Raft,
    pub shared: Arc<Shared>,
    pub wal: Wal,
    /// Fleet-only HTTP requests; never used for control-plane URLs.
    pub(crate) shard_http: crate::shard_http::ShardHttp,
    pub http: reqwest::Client,
    /// Deltas of the sessions this node is the stream node of.
    pub live: crate::stream::LiveHub,
    /// Where deltas of epochs this node runs go, when another node is the
    /// session's stream node.
    pub deliver: crate::stream::Deliver,
    pub host: Arc<dyn Host>,
    pub metrics: Metrics,
    /// Counters and histograms for `/metrics`.
    pub prom: crate::prom::Prom,
    /// Sessions this node runs an activation of now.
    running: Mutex<HashSet<SessionId>>,
    /// Peers the leader recently reached, for executor placement.
    alive: Mutex<HashMap<NodeId, Instant>>,
    /// Sessions the dispatcher asked an executor to activate, and when;
    /// cleared once the session's claim shows.
    dispatched: Mutex<HashMap<SessionId, Instant>>,
    /// Engine's session authority, backed by this shard.
    pub hosting: crate::hosting::RaftHosting,
    /// The Everruns Engine this node runs sessions with.
    pub engine: everruns::Engine,
    /// Running turns per executor and tenant, recounted at most every 100 ms.
    load: Mutex<Option<LoadCounts>>,
    batcher: crate::batch::Batcher,
    /// Reaches other shards, for finishing moves.
    pub gateway: std::sync::OnceLock<Arc<crate::gateway::Gateway>>,
    /// Sessions whose move this leader is finishing.
    moving: Mutex<HashSet<SessionId>>,
    /// Ships the committed log to the object store while this node leads.
    pub(crate) shipper: crate::ship::Shipper,
    /// The shard's members (voters and learners) as Raft last committed
    /// them, refreshed by the liveness loop.
    members: parking_lot::RwLock<BTreeMap<NodeId, String>>,
    /// One leader-local membership transition at a time. The learner must
    /// catch up before the next request computes a new voter set.
    membership_change: AsyncMutex<()>,
    /// Credits from executors outside the shard (`ExecutorMode::Pull`).
    pub dispatch: crate::dispatch::Dispatch,
    /// How close the shard's nodes are to their memory limits.
    pub pressure: crate::pressure::Pressure,
    /// Whether this follower is far behind its leader (`catchup.rs`).
    pub catchup: Arc<crate::catchup::CatchUp>,
    /// Raft's own threads, when it has them; dropped with the node.
    pub raft_threads: crate::network::Isolation,
    /// Tenants that may not start turns, polled from the directory.
    pub tenants: crate::tenants::TenantView,
    pub(crate) control: crate::node_control::ControlLink,
}

impl Node {
    /// Open storage, start Raft and the background loops.
    pub async fn start(cfg: NodeConfig, host: Arc<dyn Host>) -> anyhow::Result<Arc<Self>> {
        let shared = Shared::new(cfg.store.clone(), cfg.shard);
        let wal = Wal::open(cfg.data_dir.join("wal"))?;
        let (shared_store, ship_wal) = (cfg.store.clone(), wal.clone());
        let sm = StateMachine::open(cfg.data_dir.join("snapshots"), shared.clone())?;
        let config = Config {
            cluster_name: format!("shard-{}", cfg.shard),
            // Decision: elections wait 1.5 to 3 s. At 0.4 to 0.8 s a
            // follower on a loaded host, catching up by snapshot, timed out
            // between chunks, called an election and cancelled its own
            // catch-up, over and over (75k-session run). Failover takes a
            // second or two longer; a shard that can't heal costs far more.
            //
            // Decision: heartbeats every 300 ms, not 150. openraft gives
            // every append one heartbeat interval, and an append that misses
            // it is retried from the same entry: at 150 ms, followers on a
            // host running flat out missed it again and again and their
            // shards stopped committing (EKS run 43774871232). New entries do
            // not wait for a heartbeat, so this costs no commit latency.
            heartbeat_interval: 300,
            election_timeout_min: 1_500,
            election_timeout_max: 3_000,
            // Raw bytes now (see `network::SnapshotChunk`): fewer, larger
            // chunks.
            snapshot_max_chunk_size: 16 << 20,
            max_payload_entries: 256,
            // Decision: each node snapshots at its own point, a tenth of
            // the interval apart (node 1 every N entries, node 2 every
            // 1.1 N, ...). At one shared N every replica built its snapshot
            // at the same moment, so the memory peak of a build hit the
            // whole shard at once: in run 45077134741 all three nodes of a
            // shard ran out of memory together and the shard lost quorum.
            snapshot_policy: SnapshotPolicy::LogsSinceLast(crate::sm::staggered(
                cfg.snapshot_every,
                cfg.node_id,
            )),
            // A follower further behind than this gets a snapshot.
            //
            // Decision: keep 256 entries by default, not 2048. The kept
            // entries stay parsed in memory, about four times their encoded
            // size, and at full load entries average about 60 KB: 2048 of
            // them held about 500 MB per node. At 37 000 sessions per shard
            // that tail took nodes from about 1.2 GB to 1.8 GB idle and
            // from 1.6 GB to 2.6 GB at peak, for the same throughput, and
            // it is what pushed six nodes past one machine's memory in the
            // 75 000-session run. A follower that falls further behind
            // catches up by snapshot instead, about 10 s at 42 000 sessions
            // (`prove_follower_catchup.py`). Serving the tail from the
            // segment files instead of memory is the follow-up.
            max_in_snapshot_log_to_keep: cfg.keep_log,
            // Shipping a snapshot of tens of thousands of sessions takes
            // longer than openraft's default.
            install_snapshot_timeout: 30_000,
            ..Default::default()
        }
        .validate()?;
        let shard_token = crate::node_control::shard_link_token(cfg.control_plane.as_ref());
        let raft_threads = crate::network::Isolation::new(cfg.raft_port_offset)?;
        let (id, network, log) = (
            cfg.node_id,
            Network::new(cfg.raft_port_offset, shard_token.clone()),
            wal.clone(),
        );
        let raft = raft_threads
            .run(async move { Raft::new(id, Arc::new(config), network, log, sm).await })
            .await??;
        let batcher = crate::batch::Batcher::spawn(raft.clone());
        let http = reqwest::Client::builder()
            .no_proxy() // fleet traffic is direct, whatever the system proxy says
            .pool_max_idle_per_host(256)
            .tcp_nodelay(true)
            .build()?;
        let shard_http = crate::shard_http::ShardHttp::new(http.clone(), shard_token);
        let node = Arc::new_cyclic(|weak: &std::sync::Weak<Node>| {
            let hosting = crate::hosting::RaftHosting::new(weak.clone());
            hosting.set_sandboxes(Default::default());
            // Nodes build org agents but never open an org's key: those turns run
            // on executors (`providers.rs`).
            let orgs = Arc::new(crate::providers::OrgProviders::default());
            let services = crate::host::OrgServices {
                providers: orgs.host_providers(host.as_ref()),
                mcp: Arc::new(crate::mcp::OrgMcp::from_env()),
                controller: cfg.control_plane.as_ref().map(|cp| cp.url.clone()),
                services: cfg.services.clone(),
            };
            let engine = engine(hosting.clone(), host.clone(), Some(services));
            Self {
                batcher,
                raft,
                shared,
                wal,
                shard_http,
                http,
                live: Default::default(),
                deliver: Default::default(),
                host,
                metrics: Metrics::default(),
                prom: Default::default(),
                running: Mutex::default(),
                alive: Mutex::default(),
                dispatched: Mutex::default(),
                tenants: Default::default(),
                hosting,
                engine,
                load: Mutex::default(),
                gateway: std::sync::OnceLock::new(),
                moving: Mutex::default(),
                shipper: crate::ship::Shipper::new(shared_store, cfg.shard, ship_wal),
                members: parking_lot::RwLock::new(cfg.members.clone()),
                membership_change: AsyncMutex::new(()),
                dispatch: Default::default(),
                control: Default::default(),
                pressure: crate::pressure::Pressure::new(crate::pressure::limit_bytes(
                    cfg.memory_limit >> 20,
                    cfg.memory_budget,
                )),
                catchup: Default::default(),
                raft_threads,
                cfg,
            }
        });
        let weak = Arc::downgrade(&node);
        let _ = node.shared.on_change.set(Box::new(move |change| {
            let (Change::Session(session) | Change::Event(session, _)) = change;
            let Some(node) = weak.upgrade() else { return };
            let frozen = matches!(change, Change::Session(_))
                && node
                    .shared
                    .state
                    .read()
                    .sessions
                    .get(session)
                    .is_some_and(crate::state::SessionState::hands_off);
            node.hosting.changed(*session, frozen);
        }));
        Ok(node)
    }

    /// Form the shard if it has never been initialized. Every member calls
    /// this with the same membership, which Raft allows.
    pub async fn bootstrap(&self) -> anyhow::Result<()> {
        if self.raft.is_initialized().await? {
            return Ok(());
        }
        let members: BTreeMap<NodeId, BasicNode> = self
            .cfg
            .members
            .iter()
            .map(|(id, addr)| (*id, BasicNode { addr: addr.clone() }))
            .collect();
        match self.raft.initialize(members).await {
            Ok(()) => Ok(()),
            Err(RaftError::APIError(_)) => Ok(()),
            Err(error) => Err(error.into()),
        }
    }

    pub fn spawn_loops(self: &Arc<Self>) {
        tokio::spawn(self.clone().ship_loop());
        tokio::spawn(self.clone().scheduler_loop());
        tokio::spawn(self.clone().liveness_loop());
        tokio::spawn(self.clone().unload_loop());
        crate::memwatch::spawn(self.cfg.data_dir.clone());
        tokio::spawn(self.clone().pressure_loop());
        tokio::spawn(self.clone().catchup_loop());
        tokio::spawn(self.clone().register_loop());
        tokio::spawn(self.clone().rebalance_loop());
        tokio::spawn(self.clone().slot_cleanup_loop());
        tokio::spawn(self.clone().control_loop());
        tokio::spawn(self.clone().tenants_loop());
        tokio::spawn(self.clone().restore_points_loop());
        tokio::spawn(self.clone().protocol_loop());
        tokio::spawn(self.clone().schedule_quota_recovery_loop());
        tokio::spawn(self.clone().mutable_recovery_loop());
    }

    /// On the directory shard's leader: move work from the busiest shard to
    /// the least busy one, a few sessions at a time.
    ///
    /// Decision: placement alone cannot balance. A session placed today may
    /// run a turn for days, and a shard added later starts empty while the
    /// old ones keep every long turn they hold. So running turns move too:
    /// the source shard parks a turn at its next step boundary and the
    /// target resumes it from the log (see `maybe_move`). Moves are bounded
    /// per round and by the source's moves in flight, and need a clear gap
    /// (4 turns, and a fifth of the busiest shard's work),
    /// so the fleet does not churn sessions back and forth.
    async fn rebalance_loop(self: Arc<Self>) {
        let mut tick = tokio::time::interval(Duration::from_secs(5));
        loop {
            tick.tick().await;
            let Some(gateway) = self.gateway.get() else {
                continue;
            };
            if !self.is_leader() || gateway.directory_shard().ok() != Some(self.cfg.shard) {
                continue;
            }
            let all = gateway.loads();
            let draining = gateway.draining();
            // Turn slots the shard's work costs, rounded up (see `ShardLoad::work`).
            let work = |l: &crate::api::ShardLoad| l.work().ceil() as u64;
            // Shards that take sessions; draining ones only give.
            let loads: BTreeMap<ShardId, crate::api::ShardLoad> = all
                .iter()
                .filter(|(shard, _)| !draining.contains(shard))
                .map(|(shard, load)| (*shard, *load))
                .collect();
            let mut plan: Vec<(&str, ShardId, ShardId, u64)> = Vec::new();
            // Draining shards empty out first, busy and idle sessions alike,
            // spread over the shards that take sessions, least loaded first.
            let mut targets: Vec<(ShardId, f64)> = loads
                .iter()
                .filter(|(_, l)| !l.closed)
                .map(|(c, l)| (*c, l.score()))
                .collect();
            targets.sort_by(|a, b| a.1.total_cmp(&b.1));
            // A shard short of memory (`pressure.rs`) moves idle sessions to
            // the least loaded shard that is not.
            if let Some((cold, _)) = targets.first() {
                for (&shard, load) in loads.iter().filter(|(_, l)| l.closed && l.sessions > 0) {
                    plan.push(("idle", shard, *cold, 32u64.saturating_sub(load.moving)));
                }
            }
            if !targets.is_empty() {
                for (&shard, load) in all
                    .iter()
                    .filter(|(c, l)| draining.contains(c) && l.sessions > 0)
                {
                    // Every running turn may go at once: each parks at its
                    // own next step, so the moves spread out by themselves.
                    // A drain moves every turn, waiting ones too.
                    let busy = load.active + load.queued;
                    let idle = 128u64.saturating_sub(load.moving);
                    let k = targets.len() as u64;
                    for (i, (target, _)) in targets.iter().enumerate() {
                        let share = |n: u64| n / k + u64::from((i as u64) < n % k);
                        plan.push(("drain", shard, *target, share(busy)));
                        plan.push(("drain-idle", shard, *target, share(idle)));
                    }
                }
            }
            let hottest = loads.iter().max_by_key(|(_, l)| work(l));
            let coldest = loads.iter().min_by_key(|(_, l)| work(l));
            if let (true, Some((&hot, hot_load)), Some((&cold, cold_load))) =
                (loads.len() >= 2 && plan.is_empty(), hottest, coldest)
            {
                // A session still moving out counts as the cold shard's
                // already, or every round would move the same gap again.
                let gap = work(hot_load)
                    .saturating_sub(work(cold_load))
                    .saturating_sub(2 * hot_load.moving);
                if hot != cold && gap >= 4.max(work(hot_load) / 5) {
                    // Moves in flight out of one shard: 8, or a quarter of
                    // its work when that is more (each waits up to a step
                    // to park).
                    let cap = 8.max(work(hot_load) / 4);
                    let n = (gap / 2).min(cap.saturating_sub(hot_load.moving));
                    plan.push(("busy", hot, cold, n));
                } else {
                    // Idle sessions are future work: even out their count.
                    let biggest = loads.iter().max_by_key(|(_, l)| l.sessions);
                    let smallest = loads.iter().min_by_key(|(_, l)| l.sessions);
                    if let (Some((&big, big_load)), Some((&small, small_load))) =
                        (biggest, smallest)
                    {
                        let gap = big_load
                            .sessions
                            .saturating_sub(small_load.sessions)
                            .saturating_sub(2 * big_load.moving);
                        if big != small && gap > 50 && gap > big_load.sessions / 5 {
                            let n = (gap / 2).min(32u64.saturating_sub(big_load.moving));
                            plan.push(("idle", big, small, n));
                        }
                    }
                }
            }
            for (kind, from, to, n) in plan {
                if n > 0 {
                    self.start_moves(gateway, kind, from, to, n).await;
                }
            }
            let takers: Vec<ShardId> = loads.keys().copied().collect();
            self.rebalance_slots(gateway, &takers, &draining).await;
        }
    }

    /// Directory leader: spread the directory's slots evenly over the
    /// shards that take sessions, and empty draining shards of theirs. A few
    /// slots per round; each hand-over seals the slot in its old shard,
    /// copies its entries to the new one, then reassigns it here.
    async fn rebalance_slots(
        &self,
        gateway: &crate::gateway::Gateway,
        takers: &[ShardId],
        draining: &std::collections::BTreeSet<ShardId>,
    ) {
        if takers.is_empty() {
            return;
        }
        let directory = self.cfg.shard;
        let assigned = self.shared.state.read().slots.clone();
        let owner = |slot: u16| assigned.get(&slot).copied().unwrap_or(directory);
        let mut held: BTreeMap<ShardId, Vec<u16>> = takers.iter().map(|c| (*c, vec![])).collect();
        let mut leaving = Vec::new();
        for slot in 0..crate::state::SLOTS {
            let shard = owner(slot);
            match held.get_mut(&shard) {
                Some(slots) if !draining.contains(&shard) => slots.push(slot),
                _ => leaving.push(slot),
            }
        }
        let mut moves = Vec::new();
        for _ in 0..32 {
            // `takers` is not empty, so `held` never is.
            let Some((&small, small_slots)) = held.iter().min_by_key(|(_, s)| s.len()) else {
                break;
            };
            let small_len = small_slots.len();
            let slot = match leaving.pop() {
                Some(slot) => slot,
                None => {
                    let Some((&big, slots)) = held.iter().max_by_key(|(_, s)| s.len()) else {
                        break;
                    };
                    if slots.len() <= small_len + 1 {
                        break;
                    }
                    let Some(slot) = held.get_mut(&big).and_then(Vec::pop) else {
                        break;
                    };
                    slot
                }
            };
            if let Some(slots) = held.get_mut(&small) {
                slots.push(slot);
            }
            moves.push((slot, owner(slot), small));
        }
        for (slot, from, to) in moves {
            let path = format!("/shard/slots/{slot}/handoff?to={to}");
            let copied: Result<usize, _> = gateway
                .call(from, &path, Some(&serde_json::json!({})))
                .await;
            if let Err((_, error)) = copied {
                tracing::debug!(slot, from, to, %error, "slot hand-over failed");
                return;
            }
            if let Err(error) = self.propose(Command::AssignSlot { slot, to }).await {
                tracing::debug!(slot, %error, "slot assignment failed");
                return;
            }
            // Gateways learn the new owner within a registry refresh; until
            // then the old one still answers lookups (a stale answer leads
            // to a forward). Then it forgets the entries.
            if let Some(gw) = self.gateway.get().cloned() {
                tokio::spawn(async move {
                    tokio::time::sleep(Duration::from_secs(10)).await;
                    let _ = gw.propose(from, &Command::DropSlot { slot }).await;
                });
            }
            tracing::info!(slot, from, to, "directory slot moved");
        }
        gateway.refresh_registry().await;
    }

    /// Freeze up to `n` of `from`'s movable sessions for a move to `to`.
    /// Fire and forget: the source's leader finishes each move.
    async fn start_moves(
        &self,
        gateway: &crate::gateway::Gateway,
        kind: &str,
        from: ShardId,
        to: ShardId,
        n: u64,
    ) {
        let which = if kind.ends_with("idle") {
            "idle"
        } else {
            "busy"
        };
        let sessions = match gateway.movable(from, n as usize, which).await {
            Ok(sessions) => sessions,
            Err((_, error)) => {
                tracing::debug!(%error, "rebalance: no movable sessions");
                return;
            }
        };
        if sessions.is_empty() {
            return;
        }
        tracing::info!(from, to, kind, count = sessions.len(), "rebalancing");
        for session in sessions {
            let command = Command::Freeze {
                session,
                to: Some(to),
            };
            match gateway.propose(from, &command).await {
                Ok(Response::Ok) => gateway.rebalanced.inc(&[("kind", kind)]),
                Ok(other) => tracing::debug!(%session, ?other, "rebalance freeze refused"),
                Err((_, error)) => tracing::debug!(%session, %error, "rebalance freeze failed"),
            }
        }
    }

    /// While this node leads, keep the shard's entry in the directory's shard
    /// registry equal to its Raft membership: that is how a new shard joins
    /// the fleet and how gateways learn a shard's nodes changed.
    async fn register_loop(self: Arc<Self>) {
        let mut registered: Option<BTreeMap<NodeId, String>> = None;
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        loop {
            tick.tick().await;
            if !self.is_leader() {
                registered = None;
                continue;
            }
            let Some(gateway) = self.gateway.get() else {
                continue;
            };
            let members = self.members();
            if registered.as_ref() == Some(&members) {
                continue;
            }
            let Ok(directory) = gateway.directory_shard() else {
                continue;
            };
            let local_protocol = self.shared.state.read().active_protocol_version();
            // Decision (prod 2026-12-18): the directory shard registers itself
            // through its own log, never through a gateway. A gateway finds
            // a shard's nodes in the directory's registry, so after a restore
            // at new addresses (a namespace move) the directory's own entry
            // still names the old ones: routing this write through it could
            // never land, and every call to the shard failed until DNS for
            // the old name was faked.
            let own_directory = directory == self.cfg.shard;
            let directory_protocol = if own_directory {
                local_protocol
            } else {
                gateway
                    .call::<crate::inspect::ShardReport>(directory, "/shard/inspect", None)
                    .await
                    .map(|report| report.active_protocol_version)
                    .unwrap_or(1)
            };
            let command = if local_protocol >= 4 && directory_protocol >= 4 {
                Command::RegisterQuotaShard {
                    shard: self.cfg.shard,
                    members: members.clone().into_iter().collect(),
                    active_protocol: local_protocol,
                    empty_metered_schedules: !self
                        .shared
                        .state
                        .read()
                        .schedule_inventory
                        .has_metered(),
                }
            } else {
                Command::RegisterShard {
                    shard: self.cfg.shard,
                    members: members.clone().into_iter().collect(),
                }
            };
            let proposed = if own_directory {
                self.propose(command)
                    .await
                    .map(|(response, _)| response)
                    .map_err(|error| {
                        (
                            axum::http::StatusCode::SERVICE_UNAVAILABLE,
                            format!("{error:#}"),
                        )
                    })
            } else {
                gateway.propose(directory, &command).await
            };
            match proposed {
                Ok(Response::Ok | Response::Duplicate) => {
                    // The gateway sharing this node routes by the new entry
                    // now; a directory node reads it from its own state, as
                    // a remote read would go through the stale entry.
                    if own_directory {
                        let registry = crate::api::Registry::of(&self.shared.state.read());
                        gateway.set_registry(registry);
                    } else {
                        gateway.refresh_registry().await;
                    }
                    tracing::info!(shard = self.cfg.shard, ?members, "shard registered");
                    registered = Some(members);
                }
                Ok(other) => tracing::debug!(
                    ?other,
                    "shard registration refused; finalize protocol4 for an empty new shard when quota is active"
                ),
                Err((_, error)) => tracing::debug!(%error, "shard registration failed"),
            }
        }
    }

    /// Unload idle sessions, coldest first, while resident events exceed the
    /// memory budget (down to 80% of it), and any idle past `unload_idle`.
    ///
    /// Decision: unloading is a replica-local choice, not a Raft command. It
    /// changes where events live (memory or the object store), never what
    /// they are, so replicas may differ in what they hold resident and still
    /// apply every command identically. Writing segments is not: the leader
    /// writes them and records each with `Stored`, so a replica drops only
    /// events the shard's one copy in the store already holds.
    async fn unload_loop(self: Arc<Self>) {
        let mut tick = tokio::time::interval(Duration::from_millis(500));
        let mut last_snapshot = Instant::now();
        let mut last_index_sweep = Instant::now();
        // Return freed pages to the OS after unloading or purging.
        let mut trim = false;
        loop {
            tick.tick().await;
            if std::mem::take(&mut trim) {
                // Purging every jemalloc arena can take time; keep it off
                // the shard's async runtime after a snapshot or unload.
                let _ = tokio::task::spawn_blocking(release_free_pages).await;
            }
            // Encoded WAL backlog drives snapshot/purge spacing even though
            // only its disk index is resident. Preserve the existing work
            // budget and exclude the follower catch-up window behind the last
            // snapshot, so retained old entries cannot trigger idle rebuilds.
            let took = Duration::from_millis(
                self.shared
                    .snapshot_ms
                    .load(std::sync::atomic::Ordering::Relaxed),
            );
            let snapshot = self
                .raft
                .metrics()
                .borrow()
                .snapshot
                .map_or(0, |id| id.index);
            let backlog = match self.wal.held_after(snapshot).await {
                Ok(bytes) => bytes,
                Err(error) => {
                    tracing::warn!(%error, "WAL backlog sampling failed; requesting a conservative snapshot");
                    u64::MAX
                }
            };
            if crate::sm::log_wants_snapshot(
                backlog,
                self.cfg.memory_budget,
                self.cfg.node_id,
                last_snapshot.elapsed(),
                took,
            ) {
                last_snapshot = Instant::now();
                let _ = self.raft.trigger().snapshot().await;
                trim = true;
            }
            self.shared.sweep_watchers();
            if last_index_sweep.elapsed() >= Duration::from_secs(60) {
                self.shared.sweep_local_indexes();
                last_index_sweep = Instant::now();
            }
            let (bytes, _) = self.shared.resident();
            let budget = crate::sm::event_allowance(
                self.cfg.memory_budget,
                crate::api::rss_mb() << 20,
                bytes,
            );
            if self.is_leader() {
                // Idle sessions' events wait a minute to be stored, unless
                // the node needs them unloaded sooner (`Shared::flush`).
                let idle_for = if bytes > budget * 8 / 10 {
                    Duration::ZERO
                } else {
                    self.cfg
                        .unload_idle
                        .map_or(crate::sm::FLUSH_IDLE_AFTER, |age| {
                            age.min(crate::sm::FLUSH_IDLE_AFTER)
                        })
                };
                self.store_events(idle_for).await;
            }
            let mut sessions = Vec::new();
            let (bytes, events) = self.shared.resident();
            if bytes > budget {
                let per_event = (bytes / events.max(1) as u64).max(1);
                let mut to_free = bytes.saturating_sub(budget * 8 / 10) / per_event;
                let resident: HashMap<SessionId, usize> = {
                    let state = self.shared.state.read();
                    state
                        .sessions
                        .iter()
                        .map(|(id, s)| (*id, s.events.len()))
                        .collect()
                };
                for id in self.shared.unload_candidates() {
                    if to_free == 0 {
                        break;
                    }
                    to_free =
                        to_free.saturating_sub(resident.get(&id).copied().unwrap_or(0) as u64);
                    sessions.push(id);
                }
            }
            if let Some(age) = self.cfg.unload_idle {
                sessions.extend(self.shared.idle_longer_than(age));
            }
            let mut freed = self.shared.unload_many(sessions);
            // Still over: trim the stored history of busy sessions too.
            if self.shared.resident().0 > budget {
                for (id, _) in self.shared.largest_resident() {
                    freed += self.shared.trim(id);
                    if self.shared.resident().0 <= budget * 8 / 10 {
                        break;
                    }
                }
            }
            trim |= freed > 0;
            self.metrics
                .unloaded_events
                .fetch_add(freed as u64, std::sync::atomic::Ordering::Relaxed);
            tracing::debug!(freed, "unloaded idle sessions");
        }
    }

    pub fn leader(&self) -> Option<NodeId> {
        crate::pressure::live_leader(&self.raft)
    }

    /// The address of this shard's leader, as this node knows it.
    pub fn leader_addr(&self) -> Option<String> {
        self.leader().and_then(|id| self.member_addr(id))
    }

    pub fn is_leader(&self) -> bool {
        self.leader() == Some(self.cfg.node_id)
    }

    /// Commit `command` through the leader, wherever it is, and return the
    /// state machine's answer with the entry's index.
    ///
    /// Retries across leader changes. A retried command may already have
    /// committed (the reply was lost); every command is idempotent for that
    /// reason (message ids, event ids, claims).
    pub async fn propose(&self, command: Command) -> anyhow::Result<(Response, u64)> {
        anyhow::ensure!(
            !command.requires_protocol_finalize() && !matches!(command, Command::Part { .. }),
            "protocol ratchets and assembled parts need the checked internal write path"
        );
        let active = self.shared.state.read().active_protocol_version();
        anyhow::ensure!(
            command.minimum_write_protocol() <= active,
            "command needs protocol {} but shard is at {active}",
            command.minimum_write_protocol()
        );
        if active >= 4
            && (crate::mutable_projection::requests_mutable(&command)
                || crate::node_mutable_projection::enabling(&command))
        {
            Box::pin(self.maybe_enable_mutable(&command)).await?;
        }
        let started = Instant::now();
        // THREAT[TM-DURABLE-017]: replay accepts legacy WAL entries, but a
        // new leader must not commit an unfenced detach from an old caller.
        if crate::detach::unfenced_proposal(&command) {
            return Ok((
                Response::Rejected {
                    reason: "a detached call requires its execution epoch holder and fence".into(),
                },
                0,
            ));
        }
        if std::env::var_os("AGENTD_PROF").is_some() {
            static KINDS: std::sync::LazyLock<parking_lot::Mutex<(Instant, HashMap<String, u64>)>> =
                std::sync::LazyLock::new(|| {
                    parking_lot::Mutex::new((Instant::now(), HashMap::new()))
                });
            let kind = serde_json::to_value(&command)
                .ok()
                .and_then(|v| {
                    let op = v.get("op")?.as_str()?.to_string();
                    let sub = v
                        .get("command")
                        .and_then(|c| c.get("type").or(c.get("kind")))
                        .and_then(|t| t.as_str())
                        .map(|t| format!("/{t}"))
                        .unwrap_or_default();
                    let sub2 = v
                        .get("change")
                        .map(|c| match c {
                            serde_json::Value::Object(m) => format!(
                                "/{}",
                                m.iter()
                                    .next()
                                    .map(|(k, v)| if k == "op" || k == "type" {
                                        v.as_str().unwrap_or("").to_string()
                                    } else {
                                        k.clone()
                                    })
                                    .unwrap_or_default()
                            ),
                            serde_json::Value::String(t) => format!("/{t}"),
                            _ => String::new(),
                        })
                        .unwrap_or_default();
                    Some(format!("{op}{sub}{sub2}"))
                })
                .unwrap_or_default();
            let mut k = KINDS.lock();
            *k.1.entry(kind).or_default() += 1;
            if k.0.elapsed() > Duration::from_secs(20) {
                k.0 = Instant::now();
                let mut v: Vec<_> = k.1.drain().collect();
                v.sort_by_key(|v| std::cmp::Reverse(v.1));
                tracing::info!(target: "everruns_agentd::prof", ?v, "proposals");
            }
        }
        let owners = |session: SessionId| {
            self.shared
                .state
                .read()
                .sessions
                .get(&session)
                .and_then(|s| s.tenant.clone())
        };
        let mut command = crate::payload::offload(&self.shared.store, &owners, command).await?;
        let deadline = started + Duration::from_secs(15);
        let mut backoff = Duration::from_millis(10);
        loop {
            let attempt = if self.is_leader() {
                // THREAT[TM-DURABLE-018]: callers cannot choose the time used
                // to decide whether their execution lease is still live.
                // A caller may be on another host with a skewed clock. The
                // accepting leader chooses the time used for lease fences;
                // replicas use only the committed value during apply.
                command = command.at_leader_time(now_ms());
                if let Some(refused) = self.refusal(&command) {
                    return Ok((refused, 0));
                }
                match self.batcher.submit(command.clone()).await {
                    Ok((response, index)) if index > 0 && crate::ship::ships_first(&command) => {
                        self.ship_first(index, deadline)
                            .await
                            .map(|()| (response, index))
                    }
                    other => other,
                }
            } else {
                match self.leader().and_then(|id| self.member_addr(id)) {
                    Some(addr) => {
                        let t = Instant::now();
                        let r = self.forward(&addr, &command).await;
                        crate::prof::add("forward", t, 1);
                        r
                    }
                    None => Err(anyhow::anyhow!("no leader for shard {}", self.cfg.shard)),
                }
            };
            match attempt {
                Ok(done) => {
                    self.metrics.propose.record(started.elapsed());
                    self.prom.propose_seconds.observe(&[], started.elapsed());
                    return Ok(done);
                }
                Err(error) if Instant::now() >= deadline => return Err(error),
                Err(error) => tracing::debug!(%error, "proposal retry"),
            }
            tokio::time::sleep(backoff).await;
            backoff = (backoff * 2).min(Duration::from_millis(200));
        }
    }

    async fn forward(&self, addr: &str, command: &Command) -> anyhow::Result<(Response, u64)> {
        let reply: Proposed = self
            .shard_http
            .post(format!("http://{addr}/shard/propose"))
            .json(command)
            .timeout(Duration::from_secs(10))
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        Ok((reply.response, reply.index))
    }

    // ---------------------------------------------------------------- executor

    fn all_sessions(&self) -> Vec<SessionId> {
        self.shared.state.read().sessions.keys().copied().collect()
    }

    /// Run Engine's activation of `session` here, unless one already runs.
    ///
    /// Engine claims an epoch, drives the session (start, steer or resume a
    /// turn, drain queued input) and releases. Input admitted while the
    /// epoch is being released is picked up here at once, without waiting
    /// for the dispatcher.
    pub fn activate(self: &Arc<Self>, session: SessionId) {
        if !self.running.lock().insert(session) {
            return;
        }
        let node = self.clone();
        turn_runtime().spawn(async move {
            for _ in 0..64 {
                let running = Running::new(&node);
                let started = Instant::now();
                let t = Instant::now();
                let activated = node.engine.activate(session).await;
                crate::prof::add("activation", t, 1);
                match activated {
                    Ok(()) => {
                        // Handed back for a move (the session is frozen or
                        // already gone): the turn continues in its new shard.
                        let _ = node.hosting.caught_up(session).await;
                        let moved =
                            node.shared
                                .state
                                .read()
                                .sessions
                                .get(&session)
                                .is_none_or(|s| {
                                    s.placement == crate::state::Placement::Frozen
                                        && s.authority.runnable
                                });
                        let outcome = if moved { "parked" } else { "completed" };
                        running.done(outcome, started.elapsed());
                    }
                    Err(error) => {
                        let lost = error.to_string().contains("lease");
                        running.done(if lost { "lost" } else { "error" }, started.elapsed());
                        tracing::warn!(%session, %error, "activation stopped");
                        break;
                    }
                }
                if node.hosting.caught_up(session).await.is_err() {
                    break;
                }
                let again = node
                    .shared
                    .state
                    .read()
                    .sessions
                    .get(&session)
                    .is_some_and(|s| {
                        s.placement == crate::state::Placement::Live
                            && s.authority.holder.is_none()
                            && s.authority.owed(now_ms())
                    });
                if !again {
                    break;
                }
            }
            node.running.lock().remove(&session);
        });
    }

    pub fn running_count(&self) -> usize {
        self.running.lock().len()
    }

    // --------------------------------------------------------------- scheduler

    /// While this node leads: send sessions that owe work to an executor.
    async fn scheduler_loop(self: Arc<Self>) {
        let mut changes = self.shared.changes.subscribe();
        let mut tick = tokio::time::interval(Duration::from_millis(250));
        loop {
            let candidates: Vec<SessionId> = tokio::select! {
                change = changes.recv() => match change {
                    Ok(Change::Session(session)) => vec![session],
                    // Not sent on this channel (`Shared::publish`).
                    Ok(Change::Event(..)) => continue,
                    Err(broadcast::error::RecvError::Lagged(_)) => self.all_sessions(),
                    Err(broadcast::error::RecvError::Closed) => return,
                },
                _ = tick.tick() => {
                    self.hosting.sweep();
                    if self.is_leader() { crate::platform::fire_due(&self).await; }
                    if self.cfg.executors != ExecutorMode::InNode {
                        let state = self.shared.state.read();
                        self.dispatch.retain(|s| state.sessions.contains_key(s));
                    }
                    self.all_sessions()
                }
            };
            if !self.is_leader() {
                continue;
            }
            for session in candidates {
                self.schedule(session);
            }
        }
    }

    /// Finish the move of a frozen session whose epoch is gone: install it
    /// in the target shard, repoint the directory, forward from here. Every
    /// step is idempotent, so a new leader simply runs the move again.
    ///
    /// Decision: a running turn does not hold a move up until it ends (a
    /// turn may run for days). Freezing raises the epoch's hand-off flag;
    /// Engine's driver hands the epoch back at its next step boundary
    /// (`SessionActorStore::hand_off_actor`) and the target shard resumes the
    /// open turn from the journal. An epoch whose holder stopped answering
    /// expires, and the move goes ahead without it.
    fn maybe_move(self: &Arc<Self>, session: SessionId) {
        let to = {
            let state = self.shared.state.read();
            let Some(s) = state.sessions.get(&session) else {
                return;
            };
            if s.placement == crate::state::Placement::Prepared {
                drop(state);
                self.settle_prepared(session);
                return;
            }
            if s.placement != crate::state::Placement::Frozen {
                return;
            }
            let Some(to) = s.moving_to else {
                return;
            };
            // An expired epoch can no longer write: the move goes ahead
            // and the target's next activation supersedes it.
            if s.authority.executing(now_ms()) {
                return; // hands off at its next step
            }
            to
        };
        if !self.moving.lock().insert(session) {
            return;
        }
        let node = self.clone();
        tokio::spawn(async move {
            if let Err(error) = node.finish_move(session, to).await {
                tracing::warn!(%session, to, %error, "move step failed; retrying");
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
            node.moving.lock().remove(&session);
        });
    }

    /// The move protocol, after the `Moves` model: the source (leaving at
    /// generation `g`) installs a prepared copy at `g + 1` in the target,
    /// the directory commits `g + 1` over `g` (the ownership transfer), the
    /// target activates its copy, and the source forwards. A target that
    /// refuses the copy abandons the move: the directory takes the session
    /// back here at `g + 2`, above anything the move may have installed.
    async fn finish_move(&self, session: SessionId, to: ShardId) -> anyhow::Result<()> {
        if to == self.cfg.shard {
            self.propose(crate::moves::unfreeze(self.cfg.shard, session))
                .await?;
            return Ok(());
        }
        let gateway = self
            .gateway
            .get()
            .ok_or_else(|| anyhow::anyhow!("no gateway to reach shard {to}"))?;
        // End the epoch through the log first, so nothing writes to the
        // leaving copy after it is taken (see `Command::Revoke`).
        match self
            .propose(Command::Revoke {
                session,
                now_ms: now_ms(),
            })
            .await?
            .0
        {
            Response::Ok => {}
            Response::Moved { .. } | Response::NotFound => return Ok(()), // already forwarded
            other => anyhow::bail!("revoke: {other:?}"),
        }
        // History stays in the object store; only metadata and the
        // unflushed tail travel.
        let Some(image) = self.shared.image(session, 0, true).await else {
            return Ok(()); // already forwarded
        };
        let mut image = image?;
        let leaving = image.generation;
        image.generation = leaving + 1;
        let imported = gateway
            .propose(
                to,
                &Command::Import {
                    session,
                    image: Box::new(image),
                },
            )
            .await
            .map_err(|(status, error)| anyhow::anyhow!("import: {status} {error}"))?;
        if let Response::Rejected { reason } = &imported {
            tracing::warn!(%session, to, %reason, "target refused the session; abandoning the move");
        }
        let proposed = crate::moves::after_import(self.cfg.shard, to, leaving, &imported)
            .map_err(anyhow::Error::msg)?;
        let placed = gateway
            .place_entry(session, proposed.shard, proposed.generation, leaving)
            .await
            .map_err(|(status, error)| anyhow::anyhow!("place: {status} {error}"))?;
        let current =
            crate::moves::after_place(leaving, proposed, &placed).map_err(anyhow::Error::msg)?;
        self.settle_move(session, leaving, current).await
    }

    /// Finish the move the directory committed: `current` is the entry
    /// above `leaving`, this shard's departing copy.
    async fn settle_move(
        &self,
        session: SessionId,
        leaving: u64,
        current: Placed,
    ) -> anyhow::Result<()> {
        for (shard, command) in crate::moves::settle(self.cfg.shard, session, leaving, current) {
            let response = if shard == self.cfg.shard {
                self.propose(command).await?.0
            } else {
                let gateway = self
                    .gateway
                    .get()
                    .ok_or_else(|| anyhow::anyhow!("no gateway to reach shard {shard}"))?;
                gateway
                    .propose(shard, &command)
                    .await
                    .map_err(|(status, error)| anyhow::anyhow!("{status} {error}"))?
            };
            if !crate::moves::step_done(&response) {
                anyhow::bail!("move step refused by shard {shard}: {response:?}");
            }
        }
        if current.shard == self.cfg.shard {
            tracing::info!(%session, "move abandoned; session stays");
            return Ok(());
        }
        tracing::info!(%session, to = current.shard, "session moved");
        Ok(())
    }

    /// A prepared copy whose move stalled (its source died after the
    /// directory committed, or the move was abandoned): ask the directory.
    /// Committed here: activate it. Placed elsewhere at its generation or
    /// later: drop it. Neither yet: the move is still running.
    fn settle_prepared(self: &Arc<Self>, session: SessionId) {
        if !self.moving.lock().insert(session) {
            return;
        }
        let node = self.clone();
        tokio::spawn(async move {
            // Give the source's own move the first chance.
            tokio::time::sleep(PREPARED_GRACE).await;
            if let Err(error) = node.settle_prepared_now(session).await {
                tracing::warn!(%session, %error, "prepared copy not settled; retrying");
            }
            node.moving.lock().remove(&session);
        });
    }

    async fn settle_prepared_now(&self, session: SessionId) -> anyhow::Result<()> {
        let generation = {
            let state = self.shared.state.read();
            match state.sessions.get(&session) {
                Some(s) if s.placement == crate::state::Placement::Prepared => s.generation,
                _ => return Ok(()),
            }
        };
        let gateway = self
            .gateway
            .get()
            .ok_or_else(|| anyhow::anyhow!("no gateway to reach the directory"))?;
        let current = gateway
            .placement(session)
            .await
            .map_err(|(status, error)| anyhow::anyhow!("locate: {status} {error}"))?;
        let Some(command) =
            crate::moves::settle_prepared(self.cfg.shard, session, generation, current)
        else {
            return Ok(());
        };
        self.propose(command).await?;
        Ok(())
    }

    fn schedule(self: &Arc<Self>, session: SessionId) {
        self.maybe_move(session);
        let now = now_ms();
        let (executor, tenant) = {
            let state = self.shared.state.read();
            let Some(s) = state.sessions.get(&session) else {
                self.dispatched.lock().remove(&session);
                return;
            };
            if s.placement != crate::state::Placement::Live {
                return;
            }
            let a = &s.authority;
            // Decision: an expired epoch counts as gone. Its writes are
            // refused from expiry on (Everruns' lease contract), so the
            // session is claimable at once; a node that restarted, or lost
            // the session, holds nothing up.
            if a.executing(now) {
                self.dispatched.lock().remove(&session);
                return;
            }
            if !a.owed(now) || a.binding.is_none() {
                return;
            }
            if matches!(self.cfg.executors, ExecutorMode::Pull { .. }) {
                self.dispatch.mark(session, a.attempts);
                self.dispatch
                    .require_runtime(session, crate::runtime_services::required_at_claim(s));
            }
            if self.tenants.admit(s.tenant.as_deref()) != crate::tenants::Admit::Yes {
                return; // suspended, deleted, or no word from the directory
            }
            if !self.allowance_ready(&state, s, now) {
                return; // the control loop is asking for its tenant's money
            }
            if let Some(limit) = self.tenants.turn_limit(s.tenant.as_deref())
                && self.running_for_tenant(&state, &s.tenant) >= limit as usize
            {
                return; // the group's cap; the next tick looks again
            }
            // Decision: a started turn whose epoch expired is admitted work;
            // only finishing it frees memory (R9 soak 2026-11-26: held back,
            // 2,700 turns stuck "running" for 50 minutes).
            if self.holds_turns(&state) && a.open.is_none() {
                if matches!(self.cfg.executors, ExecutorMode::Pull { .. }) {
                    self.dispatch.queue(session);
                }
                return;
            }
            if self
                .dispatched
                .lock()
                .get(&session)
                .is_some_and(|at| at.elapsed() < Duration::from_secs(1))
            {
                return;
            }
            if let ExecutorMode::Pull { max_running } = self.cfg.executors {
                // Decision: the per-shard cap counts every unexpired epoch,
                // so one hot shard can't take the whole executor pool.
                if self.running_turns(&state) >= max_running {
                    self.dispatch.queue(session);
                    return;
                }
                let tenant = s.tenant.clone();
                drop(state);
                match self.dispatch.offer(session) {
                    Some(_) => {
                        self.dispatched.lock().insert(session, Instant::now());
                        self.bump_running();
                        self.bump_tenant(&tenant);
                    }
                    None => self.dispatch.queue(session),
                }
                return;
            }
            // Decision: a shard starts no more turns than its nodes have
            // slots for. Past that, CPU contention delays Raft heartbeats
            // and lease renewals, leaders change and turns rerun: the shard
            // slows down more the more it is asked. Owed work waits instead
            // (and counts toward the shard's load, so placement and the
            // rebalancer steer work elsewhere).
            let Some(executor) =
                self.pick_executor(&state, None, Some(self.cfg.max_turns_per_node))
            else {
                return;
            };
            (executor, s.tenant.clone())
        };
        self.bump_tenant(&tenant);
        self.dispatched.lock().insert(session, Instant::now());
        if executor == self.cfg.node_id {
            self.activate(session);
            return;
        }
        let Some(addr) = self.member_addr(executor) else {
            return;
        };
        let node = self.clone();
        tokio::spawn(async move {
            let sent = node
                .shard_http
                .post(format!("http://{addr}/shard/activate/{session}"))
                .timeout(Duration::from_secs(2))
                .send()
                .await;
            if sent.is_err() {
                node.dispatched.lock().remove(&session);
            }
        });
    }

    /// The live member with the fewest active turns. The leader counts as
    /// busier so turns prefer followers and a leader change leaves most
    /// in-flight steps where they are.
    /// With `limit`, `None` when every live member already runs that many.
    fn pick_executor(
        &self,
        state: &crate::state::ShardState,
        avoid: Option<NodeId>,
        limit: Option<usize>,
    ) -> Option<NodeId> {
        let alive = self.alive_members();
        let mut cache = self.counted(state);
        let counts = &mut cache.as_mut()?.nodes;
        let me = self.cfg.node_id;
        let pick = alive
            .iter()
            .filter(|id| Some(**id) != avoid || alive.len() == 1)
            .min_by_key(|id| {
                let count = counts.get(id).copied().unwrap_or(0);
                (count * 2 + usize::from(**id == me) * 3, **id)
            })
            .copied()
            .unwrap_or(me);
        if limit.is_some_and(|limit| counts.get(&pick).copied().unwrap_or(0) >= limit) {
            return None;
        }
        *counts.entry(pick).or_insert(0) += 1;
        Some(pick)
    }

    /// Hand waiting sessions to the credits executors just offered.
    pub fn offer_waiting(self: &Arc<Self>) {
        for session in self.dispatch.waiting_for_credits() {
            self.schedule(session);
        }
    }
}

/// Counts an activation in `/metrics`: running while alive, then one
/// outcome (`completed`, `lost`, `error`).
// Decision: node metrics carry no agent label. A label per agent makes one
// series (and a histogram's dozen) per distinct agent on every node, which
// grows with the fleet; per-agent and per-organization figures come from
// Monitoring history instead (`control::Feed::report`).
struct Running {
    node: Arc<Node>,
    done: bool,
}

impl Running {
    fn new(node: &Arc<Node>) -> Self {
        node.prom.turns_running.add(&[], 1);
        Self {
            node: node.clone(),
            done: false,
        }
    }

    fn done(mut self, outcome: &str, elapsed: Duration) {
        self.node.prom.turns_executed.inc(&[("outcome", outcome)]);
        self.node.prom.turn_seconds.observe(&[], elapsed);
        self.done = true;
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.node.prom.turns_running.add(&[], -1);
        if !self.done {
            self.node.prom.turns_executed.inc(&[("outcome", "error")]);
        }
    }
}

/// Hand freed heap pages (unloaded events, purged log) back to the OS.
/// `agentd` and `agentd-testnode` use jemalloc, so glibc's `malloc_trim`
/// cannot release their arenas. Run this on a blocking thread.
fn release_free_pages() {
    let result = purge_all_arenas();
    if result != 0 {
        tracing::debug!(errno = result, "jemalloc arena purge failed");
    }
}

fn purge_all_arenas() -> libc::c_int {
    // SAFETY: `arena.4096.purge` is a void mallctl action. All four data
    // pointers are null and its input length is zero, as jemalloc requires.
    // 4096 is MALLCTL_ARENAS_ALL in the pinned jemalloc 5.3.1.
    unsafe {
        tikv_jemalloc_sys::mallctl(
            c"arena.4096.purge".as_ptr(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            0,
        )
    }
}

#[cfg(test)]
mod jemalloc_tests {
    #[test]
    fn all_arena_purge_accepts_void_mallctl() {
        assert_eq!(super::purge_all_arenas(), 0);
    }
}
