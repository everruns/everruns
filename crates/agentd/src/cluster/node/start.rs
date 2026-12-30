//! Node construction: defaults stay legacy until an explicitly qualified native binding is supplied.
use super::*;
use crate::{network::Network, sm::StateMachine};
use openraft::{Config, SnapshotPolicy};

impl Node {
    /// Open storage, start Raft and the background loops.
    pub async fn start(cfg: NodeConfig, host: Arc<dyn Host>) -> anyhow::Result<Arc<Self>> {
        #[cfg(unix)]
        if let Some(profile) = cfg.store.native_profile.clone() {
            return profile.start_node(cfg, host, profile.cadence()).await;
        }
        Self::start_using(
            cfg,
            host,
            #[cfg(unix)]
            None,
        )
        .await
    }

    /// Linear internal start capability, selected only by the native profile.
    #[cfg(unix)]
    pub(crate) async fn start_guarded(
        cfg: NodeConfig,
        host: Arc<dyn Host>,
        custody: crate::storage::custody::NodeStorage,
    ) -> anyhow::Result<Arc<Self>> {
        custody.validate(&cfg)?;
        Self::start_using(cfg, host, Some(custody)).await
    }

    async fn start_using(
        mut cfg: NodeConfig,
        host: Arc<dyn Host>,
        #[cfg(unix)] custody: Option<crate::storage::custody::NodeStorage>,
    ) -> anyhow::Result<Arc<Self>> {
        #[cfg(unix)]
        if let Some(storage) = &custody {
            cfg.store = storage.managed.clone();
        } else {
            anyhow::ensure!(
                !cfg.store.native_custody,
                "managed native Store requires the explicit native profile constructor"
            );
            for name in ["native-node-v1.json", "native-node-v1.lock"] {
                match std::fs::symlink_metadata(cfg.data_dir.join(name)) {
                    Ok(_) => anyhow::bail!("legacy Node cannot open a native custody cache"),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => return Err(e.into()),
                }
            }
        }
        let shared = Shared::new(cfg.store.clone(), cfg.shard);
        #[cfg(unix)]
        if let Some(storage) = &custody {
            let _ = shared.custody_checkpoints.set(storage.checkpoints.clone());
        }
        let wal = Wal::open(cfg.data_dir.join("wal"))?;
        #[cfg(unix)]
        let wal = match &custody {
            Some(storage) => wal.with_custody(storage.append.clone()),
            None => wal,
        };
        #[cfg(unix)]
        let shared_store = custody
            .as_ref()
            .map_or_else(|| cfg.store.clone(), |storage| storage.raw.clone());
        #[cfg(not(unix))]
        let shared_store = cfg.store.clone();
        let ship_wal = wal.clone();
        let sm = StateMachine::open(cfg.data_dir.join("snapshots"), shared.clone())?;
        #[cfg(unix)]
        if let Some(storage) = &custody {
            let (incarnation, snapshot) = {
                let state = shared.state.read();
                (state.incarnation, state.last_applied)
            };
            let new_learner = storage.validate_cache(snapshot, wal.clone()).await?;
            if incarnation != storage.incarnation {
                anyhow::ensure!(
                    new_learner && incarnation == 0 && snapshot.is_none(),
                    "native local image has a different stream"
                );
                // This truly empty learner cannot bootstrap/vote until its
                // normal membership/snapshot join; expose the correct scope.
                shared.state.write().incarnation = storage.incarnation;
            }
        }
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
        let network = Network::new(cfg.raft_port_offset, shard_token.clone());
        #[cfg(unix)]
        let network = match wal.custody().and_then(|custody| custody.actor()).cloned() {
            Some(actor) => network.with_actor(actor),
            None => network,
        };
        let (id, network, log) = (cfg.node_id, network, wal.clone());
        let raft = raft_threads
            .run(async move { Raft::new(id, Arc::new(config), network, log, sm).await })
            .await??;
        #[cfg(unix)]
        let batcher = match &custody {
            Some(storage) => crate::batch::Batcher::spawn_guarded(
                raft.clone(),
                storage.raw.clone(),
                &storage.append,
                raft_threads.handle(),
            ),
            None => crate::batch::Batcher::spawn(raft.clone()),
        };
        #[cfg(not(unix))]
        let batcher = crate::batch::Batcher::spawn(raft.clone());
        let http = reqwest::Client::builder()
            .no_proxy() // fleet traffic is direct, whatever the system proxy says
            .pool_max_idle_per_host(256)
            .tcp_nodelay(true)
            .build()?;
        let shard_http = crate::api::shard_http::ShardHttp::new(http.clone(), shard_token);
        let node = Arc::new_cyclic(|weak: &std::sync::Weak<Node>| {
            let hosting = crate::hosting::RaftHosting::new(weak.clone());
            hosting.set_sandboxes(Default::default());
            // Nodes build org agents but never open an org's key: those turns run
            // on executors (`providers.rs`).
            let orgs = Arc::new(crate::providers::OrgProviders::default());
            let services = crate::host::OrgServices {
                providers: orgs.host_providers(host.as_ref()),
                mcp: Arc::new(crate::mcp::OrgMcp::from_env()),
                controller: cfg
                    .control_plane
                    .as_ref()
                    .map(|cp| cp.controller.clone().unwrap_or_else(|| cp.url.clone())),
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
                listings: Default::default(),
                control: Default::default(),
                #[cfg(unix)]
                custody,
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
}
