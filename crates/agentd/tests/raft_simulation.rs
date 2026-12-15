//! Seeded simulation of one three-node shard: the real log, state machine
//! and openraft, wired through an in-memory network that drops, delays and
//! partitions messages, while nodes are killed and restarted from their
//! disks. Small snapshot thresholds make lagging and restarted nodes catch
//! up by snapshot install as well as by log.
//!
//! What must hold after every run, once the faults stop:
//! - every write the shard acknowledged is in every node's state;
//! - every node's state is the same (state machine safety);
//! - nothing appears that no client wrote;
//! - no node ever saw the committed leader go backwards.
//!
//! Decision: the check is per leader id, not per term. openraft 0.9 runs
//! without `single-term-leader`, so a leader id is (term, node) and two
//! candidates can both win one term, the higher node id taking over; a
//! busy machine makes that split election happen. What Raft safety needs
//! is that a node only ever follows a newer leader id than the last one.
//!
//! The leader also ships the committed log to an object store while the
//! faults run. At the end every node is lost at once, and the shard is
//! rebuilt from the store alone (archived snapshot plus shipped log): every
//! acknowledged write the shipper had reached is in the rebuilt state, and
//! nothing else that nobody wrote.
//!
//! The fault schedule comes from the seed. The interleaving does not
//! replay bit for bit (openraft draws its own election timeouts and the
//! fsyncs run on blocking threads); exact replay needs a simulated runtime,
//! a follow-up the design lists.
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use everruns::SessionId;
use everruns::hosting::SessionBinding;
use everruns::hosting::spi::session_commands::SessionCommand;
use everruns_agentd::authority::WriteOp;
use everruns_agentd::ship::Shipper;
use everruns_agentd::sm::{Shared, StateMachine};
use everruns_agentd::state::{Command, Response};
use everruns_agentd::store::Store;
use everruns_agentd::types::{NodeId, Raft, TypeConfig};
use everruns_agentd::wal::Wal;
use everruns_contracts::runtime::message::RuntimeMessage;
use everruns_contracts::typed_id::{EventId, MessageId};
use everruns_core::events::EventData;
use openraft::error::{
    InstallSnapshotError, NetworkError, RPCError, RaftError, RemoteError, Unreachable,
};
use openraft::network::{RPCOption, RaftNetwork, RaftNetworkFactory};
use openraft::raft::{
    AppendEntriesRequest, AppendEntriesResponse, InstallSnapshotRequest, InstallSnapshotResponse,
    VoteRequest, VoteResponse,
};
use openraft::{BasicNode, Config, SnapshotPolicy};
use parking_lot::Mutex;
use serde_json::{Value, json};

/// xorshift64*: a seed replays the same fault schedule.
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n.max(1)
    }
    fn chance(&mut self, percent: u64) -> bool {
        self.below(100) < percent
    }
}

const NODES: [NodeId; 3] = [1, 2, 3];

/// The simulated network: who is up, who can reach whom, how lossy it is.
struct Router {
    rafts: Mutex<HashMap<NodeId, Raft>>,
    /// Directed links that cannot carry messages. A one-way cut models a
    /// peer that can receive Raft RPCs but cannot send them back.
    cut: Mutex<BTreeSet<(NodeId, NodeId)>>,
    /// Percent of messages lost.
    loss: Mutex<u64>,
    rng: Mutex<Rng>,
}

impl Router {
    fn reachable(&self, from: NodeId, to: NodeId) -> bool {
        let cut = self.cut.lock();
        !cut.contains(&(from, to))
    }

    /// The target, if the message gets through; after a random delay.
    async fn deliver(&self, from: NodeId, to: NodeId) -> Result<Raft, std::io::Error> {
        let (delay, lost) = {
            let mut rng = self.rng.lock();
            let loss = *self.loss.lock();
            (rng.below(20), rng.chance(loss))
        };
        tokio::time::sleep(Duration::from_millis(delay)).await;
        if lost {
            return Err(std::io::Error::other("lost"));
        }
        if !self.reachable(from, to) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::ConnectionRefused,
                "partitioned",
            ));
        }
        self.rafts
            .lock()
            .get(&to)
            .cloned()
            .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::ConnectionRefused, "node down"))
    }
}

#[derive(Clone)]
struct Net {
    from: NodeId,
    router: Arc<Router>,
}

struct Peer {
    from: NodeId,
    to: NodeId,
    router: Arc<Router>,
}

impl RaftNetworkFactory<TypeConfig> for Net {
    type Network = Peer;
    async fn new_client(&mut self, target: NodeId, _node: &BasicNode) -> Peer {
        Peer {
            from: self.from,
            to: target,
            router: self.router.clone(),
        }
    }
}

fn unreachable<E: std::error::Error>(
    error: std::io::Error,
) -> RPCError<NodeId, BasicNode, RaftError<NodeId, E>> {
    if error.kind() == std::io::ErrorKind::ConnectionRefused {
        RPCError::Unreachable(Unreachable::new(&error))
    } else {
        RPCError::Network(NetworkError::new(&error))
    }
}

impl RaftNetwork<TypeConfig> for Peer {
    async fn append_entries(
        &mut self,
        rpc: AppendEntriesRequest<TypeConfig>,
        _option: RPCOption,
    ) -> Result<AppendEntriesResponse<NodeId>, RPCError<NodeId, BasicNode, RaftError<NodeId>>> {
        let raft = self
            .router
            .deliver(self.from, self.to)
            .await
            .map_err(unreachable)?;
        raft.append_entries(rpc)
            .await
            .map_err(|error| RPCError::RemoteError(RemoteError::new(self.to, error)))
    }

    async fn install_snapshot(
        &mut self,
        rpc: InstallSnapshotRequest<TypeConfig>,
        _option: RPCOption,
    ) -> Result<
        InstallSnapshotResponse<NodeId>,
        RPCError<NodeId, BasicNode, RaftError<NodeId, InstallSnapshotError>>,
    > {
        let raft = self
            .router
            .deliver(self.from, self.to)
            .await
            .map_err(unreachable)?;
        raft.install_snapshot(rpc)
            .await
            .map_err(|error| RPCError::RemoteError(RemoteError::new(self.to, error)))
    }

    async fn vote(
        &mut self,
        rpc: VoteRequest<NodeId>,
        _option: RPCOption,
    ) -> Result<VoteResponse<NodeId>, RPCError<NodeId, BasicNode, RaftError<NodeId>>> {
        let raft = self
            .router
            .deliver(self.from, self.to)
            .await
            .map_err(unreachable)?;
        raft.vote(rpc)
            .await
            .map_err(|error| RPCError::RemoteError(RemoteError::new(self.to, error)))
    }
}

struct Shard {
    root: tempfile::TempDir,
    router: Arc<Router>,
    shared: Mutex<HashMap<NodeId, Arc<Shared>>>,
    /// The fleet's object store, shared by every node.
    store: Store,
    shippers: Mutex<HashMap<NodeId, Arc<Shipper>>>,
    /// Every committed (term, leader) a node reported, and any report
    /// older than one the same node made before.
    leaders: Arc<Mutex<BTreeSet<(u64, NodeId)>>>,
    regressions: Arc<Mutex<Vec<String>>>,
}

impl Shard {
    fn dir(&self, node: NodeId) -> PathBuf {
        self.root.path().join(format!("n{node}"))
    }

    async fn start(&self, node: NodeId) {
        let shared = Shared::new(self.store.clone(), 0);
        let wal = Wal::open(self.dir(node).join("wal")).unwrap();
        self.shippers.lock().insert(
            node,
            Arc::new(Shipper::new(self.store.clone(), 0, wal.clone())),
        );
        let sm = StateMachine::open(self.dir(node).join("snapshots"), shared.clone()).unwrap();
        let config = Config {
            cluster_name: "sim".into(),
            heartbeat_interval: 50,
            election_timeout_min: 200,
            election_timeout_max: 400,
            max_payload_entries: 16,
            snapshot_policy: SnapshotPolicy::LogsSinceLast(40),
            max_in_snapshot_log_to_keep: 8,
            purge_batch_size: 1,
            ..Default::default()
        }
        .validate()
        .unwrap();
        let raft = Raft::new(
            node,
            Arc::new(config),
            Net {
                from: node,
                router: self.router.clone(),
            },
            wal,
            sm,
        )
        .await
        .unwrap();
        // Record every committed leader this node sees; it must only move
        // forward, across restarts too (the vote is on disk).
        let mut metrics = raft.metrics();
        let leaders = self.leaders.clone();
        let regressions = self.regressions.clone();
        let mut last = metrics
            .borrow()
            .current_leader
            .map(|leader| (metrics.borrow().vote.leader_id().term, leader));
        tokio::spawn(async move {
            while metrics.changed().await.is_ok() {
                let m = metrics.borrow().clone();
                let Some(leader) = m.current_leader else {
                    continue;
                };
                let seen = (m.vote.leader_id().term, leader);
                if last.is_some_and(|last| seen < last) {
                    regressions
                        .lock()
                        .push(format!("node {node}: {seen:?} after {last:?}"));
                }
                last = Some(seen);
                leaders.lock().insert(seen);
            }
        });
        self.shared.lock().insert(node, shared);
        self.router.rafts.lock().insert(node, raft);
    }

    async fn kill(&self, node: NodeId) {
        let raft = self.router.rafts.lock().remove(&node);
        if let Some(raft) = raft {
            let _ = raft.shutdown().await;
        }
        self.shared.lock().remove(&node);
    }

    fn up(&self) -> Vec<NodeId> {
        let mut up: Vec<_> = self.router.rafts.lock().keys().copied().collect();
        up.sort_unstable();
        up
    }

    fn raft(&self, node: NodeId) -> Option<Raft> {
        self.router.rafts.lock().get(&node).cloned()
    }

    /// Write through whichever node says it leads. `Some(Some(index))`: the
    /// shard acknowledged it at that log index; `None`: the outcome is
    /// unknown.
    async fn write_reply(&self, command: Command, rng: &mut Rng) -> Option<(Response, u64)> {
        let up = self.up();
        if up.is_empty() {
            return None;
        }
        let first = up[rng.below(up.len() as u64) as usize];
        let raft = self.raft(first)?;
        let target = raft.current_leader().await.unwrap_or(first);
        let raft = self.raft(target)?;
        let result =
            tokio::time::timeout(Duration::from_millis(1500), raft.client_write(command)).await;
        match result {
            Ok(Ok(response)) => Some((response.data, response.log_id.index)),
            _ => None,
        }
    }

    async fn write(&self, command: Command, rng: &mut Rng) -> Option<Option<u64>> {
        self.write_reply(command, rng)
            .await
            .map(|(response, index)| {
                // A retry of a write that already landed answers Duplicate.
                matches!(response, Response::Ok | Response::Duplicate).then_some(index)
            })
    }

    /// One shipping round, on whichever node leads (as `Node::ship_loop`).
    async fn ship(&self) -> Option<u64> {
        for node in self.up() {
            let raft = self.raft(node)?;
            let shipper = self.shippers.lock().get(&node).cloned()?;
            let leading = raft.metrics().borrow().current_leader == Some(node);
            if let Some(shared) = self.shared.lock().get(&node).cloned() {
                shared.set_leading(leading);
            }
            if !leading {
                shipper.reset();
                continue;
            }
            let applied = raft
                .metrics()
                .borrow()
                .last_applied
                .map_or(0, |id| id.index);
            return shipper.ship(applied, 0).await.ok();
        }
        None
    }

    fn directory(&self, node: NodeId) -> HashMap<SessionId, u32> {
        let shared = self.shared.lock().get(&node).cloned().unwrap();
        let state = shared.state.read();
        state.directory.iter().map(|(k, v)| (*k, v.shard)).collect()
    }
}

/// Initial commands run before faults, but still wait for the first election.
async fn initial_write(shard: &Shard, command: Command, rng: &mut Rng) -> Response {
    for _ in 0..100 {
        if let Some((response, _)) = shard.write_reply(command.clone(), rng).await {
            return response;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the initialized shard did not accept an initial command");
}

async fn run(seed: u64) {
    let mut rng = Rng::new(seed);
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(&format!("file://{}", root.path().join("store").display())).unwrap();
    let shard = Shard {
        store,
        shippers: Mutex::default(),
        root,
        router: Arc::new(Router {
            rafts: Mutex::default(),
            cut: Mutex::default(),
            loss: Mutex::new(0),
            rng: Mutex::new(Rng::new(seed ^ 0xA5A5)),
        }),
        shared: Mutex::default(),
        leaders: Arc::default(),
        regressions: Arc::default(),
    };
    for node in NODES {
        shard.start(node).await;
    }
    let members: BTreeMap<NodeId, BasicNode> = NODES
        .iter()
        .map(|id| (*id, BasicNode::new(format!("n{id}"))))
        .collect();
    shard.raft(1).unwrap().initialize(members).await.unwrap();

    // Keep a real session under the same failures as the directory writes.
    // The binding makes Claim and fenced Write exercise the replicated
    // authority, not just directory placement.
    let actor = SessionId::new();
    let definition = json!({ "name": "sim" });
    let binding = serde_json::to_value(SessionBinding {
        framework: 1,
        behavior: everruns_agentd::hosting::build_for(
            &definition,
            everruns_agentd::hosting::BUILD_ID,
        ),
        harness: None,
        environment: None,
        metadata: Value::Null,
    })
    .unwrap();
    let created = initial_write(
        &shard,
        Command::Host {
            session: actor,
            command: SessionCommand::Create { binding },
            definition: Some(definition),
            now_ms: 1_000,
            seed: EventId::new(),
            blobs: false,
        },
        &mut rng,
    )
    .await;
    assert!(matches!(created, Response::Value { .. }), "{created:?}");
    let assigned = initial_write(
        &shard,
        Command::Assign {
            session: actor,
            tenant: "sim-org".into(),
            labels: Default::default(),
        },
        &mut rng,
    )
    .await;
    assert!(matches!(assigned, Response::Ok), "{assigned:?}");
    let first_message = RuntimeMessage::user("begin");
    let first_input = first_message.id;
    let admitted = initial_write(
        &shard,
        Command::Host {
            session: actor,
            command: SessionCommand::Admit {
                message: Box::new(first_message),
                cancelled: false,
                context: None,
            },
            definition: None,
            now_ms: 1_001,
            seed: EventId::new(),
            blobs: false,
        },
        &mut rng,
    )
    .await;
    assert!(matches!(admitted, Response::Value { .. }), "{admitted:?}");
    let claim_id = EventId::new();
    let claim = Command::Claim {
        injected_runtime: false,
        session: actor,
        holder: "sim-executor".into(),
        node: 1,
        ttl_ms: 1_000_000,
        now_ms: 1_002,
        claim_id: Some(claim_id),
    };
    let claimed = initial_write(&shard, claim.clone(), &mut rng).await;
    let Response::Value { value } = claimed else {
        panic!("initial Claim failed: {claimed:?}");
    };
    let fence = value["fence"].as_u64().expect("Claim returned a fence");
    let replayed = initial_write(&shard, claim, &mut rng).await;
    assert!(
        matches!(&replayed, Response::Value { value } if value["fence"].as_u64() == Some(fence)),
        "seed {seed}: a lost Claim reply minted another epoch: {replayed:?}"
    );

    let mut kills = 0;
    let mut directed_cuts = 0;
    let mut written: HashMap<SessionId, u32> = HashMap::new();
    let mut acked: HashMap<SessionId, u32> = HashMap::new();
    let mut acked_at: Vec<(SessionId, u32, u64)> = Vec::new();
    let mut attempted_records = BTreeSet::new();
    let mut acked_records = Vec::new();
    let mut attempted_inputs = HashSet::from([first_input]);
    let mut acked_inputs: Vec<(MessageId, u64)> = Vec::new();
    let mut shipped = 0u64;
    let mut last_ship = tokio::time::Instant::now();
    for step in 0..400u32 {
        if last_ship.elapsed() >= everruns_agentd::ship::SHIP_EVERY {
            last_ship = tokio::time::Instant::now();
            if let Some(through) = shard.ship().await {
                shipped = shipped.max(through);
            }
        }
        // One fault decision per step.
        match rng.below(100) {
            0..=3 => {
                let node = NODES[rng.below(3) as usize];
                if shard.up().len() == 3 {
                    shard.kill(node).await;
                    kills += 1;
                }
            }
            4..=9 => {
                for node in NODES {
                    if !shard.up().contains(&node) {
                        shard.start(node).await;
                    }
                }
            }
            10..=12 => {
                let a = NODES[rng.below(3) as usize];
                let b = NODES[rng.below(3) as usize];
                if a != b {
                    shard.router.cut.lock().insert((a, b));
                    directed_cuts += 1;
                }
            }
            13..=17 => shard.router.cut.lock().clear(),
            18..=19 => *shard.router.loss.lock() = rng.below(30),
            _ => {}
        }
        let session = SessionId::new();
        let target = step % 7;
        written.insert(session, target);
        // A client retries a while, as a gateway does; each try is a
        // separate proposal, so an earlier try may land too (still the
        // same placement).
        for _ in 0..5 {
            let command = Command::Place {
                session,
                shard: target,
                generation: 1,
                previous: 0,
            };
            if let Some(outcome) = shard.write(command, &mut rng).await {
                if let Some(index) = outcome {
                    acked.insert(session, target);
                    acked_at.push((session, target, index));
                }
                break;
            }
            tokio::time::sleep(Duration::from_millis(50 + rng.below(100))).await;
        }
        if step % 20 == 0 {
            let key = format!("sim/{seed}/{step}");
            attempted_records.insert(key.clone());
            let command = Command::Write {
                session: actor,
                fence,
                change: WriteOp::Commit {
                    key: key.clone(),
                    value: json!(step),
                    absent: true,
                },
                now_ms: 1_003 + i64::from(step),
            };
            for _ in 0..5 {
                match shard.write_reply(command.clone(), &mut rng).await {
                    Some((
                        Response::Value {
                            value: Value::Bool(_),
                        },
                        index,
                    )) => {
                        acked_records.push((key.clone(), step, index));
                        break;
                    }
                    Some((other, _)) => panic!("seed {seed}: fenced write failed: {other:?}"),
                    None => tokio::time::sleep(Duration::from_millis(50)).await,
                }
            }
        }
        if step % 40 == 0 {
            let message = RuntimeMessage::user(format!("input {step}"));
            attempted_inputs.insert(message.id);
            let input = message.id;
            let command = Command::Host {
                session: actor,
                command: SessionCommand::Admit {
                    message: Box::new(message),
                    cancelled: false,
                    context: None,
                },
                definition: None,
                now_ms: 1_003 + i64::from(step),
                seed: EventId::new(),
                blobs: false,
            };
            for _ in 0..5 {
                match shard.write_reply(command.clone(), &mut rng).await {
                    Some((Response::Value { .. }, index)) => {
                        acked_inputs.push((input, index));
                        break;
                    }
                    Some((other, _)) => panic!("seed {seed}: Host Admit failed: {other:?}"),
                    None => tokio::time::sleep(Duration::from_millis(50)).await,
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(rng.below(30))).await;
    }

    // Disaster: every node is lost at once. Rebuild from the store alone.
    let up = shard.up();
    for node in &up {
        shard.kill(*node).await;
    }
    let restored = everruns_agentd::restore::state_at(&shard.store, 0, None)
        .await
        .unwrap();
    assert!(
        restored.last >= shipped,
        "seed {seed}: restore reached {} of {shipped} shipped",
        restored.last
    );
    let mut covered = 0;
    for (session, target, index) in &acked_at {
        if *index <= shipped {
            covered += 1;
            assert_eq!(
                restored.state.directory.get(session).map(|p| p.shard),
                Some(*target),
                "seed {seed}: restore lost shipped write {session} at {index}"
            );
        }
    }
    for (session, placed) in &restored.state.directory {
        assert_eq!(
            written.get(session),
            Some(&placed.shard),
            "seed {seed}: restore holds {session}, which nobody wrote"
        );
    }
    let restored_actor = restored.state.sessions.get(&actor);
    for (key, step, index) in &acked_records {
        if *index <= shipped {
            assert_eq!(
                restored_actor.and_then(|session| session.authority.records.get(key)),
                Some(&json!(step)),
                "seed {seed}: restore lost shipped fenced write {key} at {index}"
            );
        }
    }
    let restored_inputs: HashSet<_> = restored_actor
        .into_iter()
        .flat_map(|session| &session.events)
        .filter_map(|event| match &event.data {
            EventData::InputMessage(data) => Some(data.message.id),
            _ => None,
        })
        .collect();
    for (input, index) in &acked_inputs {
        if *index <= shipped {
            assert!(
                restored_inputs.contains(input),
                "seed {seed}: restore lost shipped input {input} at {index}"
            );
        }
    }
    eprintln!(
        "seed {seed}: restored through {} from a snapshot at {}, {covered} acknowledged writes shipped",
        restored.last,
        restored.from.as_ref().map_or(0, |c| c.index)
    );

    // Heal: everything up, nothing lost or cut, then let the shard settle.
    shard.router.cut.lock().clear();
    *shard.router.loss.lock() = 0;
    for node in NODES {
        if !shard.up().contains(&node) {
            shard.start(node).await;
        }
    }
    // A blank write through the leader commits everything before it.
    let mut settled = false;
    for _ in 0..200 {
        if shard
            .write(
                Command::Place {
                    session: SessionId::new(),
                    shard: 99,
                    generation: 1,
                    previous: 0,
                },
                &mut rng,
            )
            .await
            .is_some()
        {
            settled = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(settled, "seed {seed}: the healed shard elects a leader");
    let mut converged = false;
    for _ in 0..400 {
        let applied: Vec<Option<u64>> = NODES
            .iter()
            .map(|node| {
                shard
                    .raft(*node)
                    .and_then(|raft| raft.metrics().borrow().last_applied.map(|id| id.index))
            })
            .collect();
        let last_log = NODES
            .iter()
            .filter_map(|node| {
                shard
                    .raft(*node)
                    .and_then(|raft| raft.metrics().borrow().last_log_index)
            })
            .max();
        if applied.iter().all(|a| a.is_some() && *a == last_log) {
            converged = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(converged, "seed {seed}: every node applies the whole log");

    let reference = shard.directory(1);
    let reference_records = shard.shared.lock()[&1].state.read().sessions[&actor]
        .authority
        .records
        .clone();
    for node in NODES {
        let directory = shard.directory(node);
        assert_eq!(
            directory, reference,
            "seed {seed}: node {node} diverged from node 1"
        );
        for (session, target) in &acked {
            assert_eq!(
                directory.get(session),
                Some(target),
                "seed {seed}: node {node} lost acknowledged write {session}"
            );
        }
        for (session, target) in &directory {
            if *target == 99 {
                continue;
            }
            assert_eq!(
                written.get(session),
                Some(target),
                "seed {seed}: node {node} holds {session}, which nobody wrote"
            );
        }
        let shared = shard.shared.lock()[&node].clone();
        let state = shared.state.read();
        let records = &state.sessions[&actor].authority.records;
        assert_eq!(
            records, &reference_records,
            "seed {seed}: node {node} lost session writes"
        );
        for (key, step, _) in &acked_records {
            assert_eq!(records.get(key), Some(&json!(step)));
        }
        for key in records.keys().filter(|key| key.starts_with("sim/")) {
            assert!(
                attempted_records.contains(key),
                "seed {seed}: unwritten record {key}"
            );
        }
        let inputs: Vec<_> = state.sessions[&actor]
            .events
            .iter()
            .filter_map(|event| match &event.data {
                EventData::InputMessage(data) => Some(data.message.id),
                _ => None,
            })
            .collect();
        assert_eq!(
            inputs
                .iter()
                .filter(|actual| **actual == first_input)
                .count(),
            1,
            "seed {seed}: node {node} lost the initial input"
        );
        for (input, _) in &acked_inputs {
            assert_eq!(
                inputs.iter().filter(|actual| **actual == *input).count(),
                1,
                "seed {seed}: node {node} lost or duplicated input {input}"
            );
        }
        for input in inputs {
            assert!(
                attempted_inputs.contains(&input),
                "seed {seed}: node {node} has unwritten input {input}"
            );
        }
    }
    let regressions = shard.regressions.lock().clone();
    assert!(
        regressions.is_empty(),
        "seed {seed}: a committed leader went backwards: {regressions:?}"
    );
    assert!(
        acked.len() > 100,
        "seed {seed}: the shard made progress ({} of 400 acknowledged)",
        acked.len()
    );
    assert!(
        acked_records.len() > 5,
        "seed {seed}: only {} fenced writes acknowledged",
        acked_records.len()
    );
    assert!(
        directed_cuts > 0,
        "seed {seed}: no directed partition was injected"
    );
    let snapshots: Vec<Option<u64>> = NODES
        .iter()
        .map(|node| {
            shard
                .raft(*node)
                .and_then(|raft| raft.metrics().borrow().snapshot.map(|id| id.index))
        })
        .collect();
    eprintln!(
        "seed {seed}: {} of 400 acknowledged, {} leaders, {kills} kills, {directed_cuts} directed cuts, snapshots at {snapshots:?}",
        acked.len(),
        shard.leaders.lock().len(),
    );
    for node in NODES {
        shard.kill(node).await;
    }
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn a_shard_under_kills_partitions_and_loss_keeps_every_acknowledged_write() {
    for seed in 0..12 {
        run(seed).await;
    }
}
