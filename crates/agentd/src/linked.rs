//! A data plane linked to a control plane in the same process: what
//! `everruns-server all-in-one` runs beside the API (all-in-one design,
//! `knowledge/execution/data-plane-v2/all-in-one.md`).
//!
//! It is the Compose data plane (`infra/docker-compose`) folded into one
//! process: one node of shard 0, an executor that pulls the node's turns,
//! and the file service. The product embedder composes its edge router from
//! [`Linked::gateway`] and [`Linked::tokens`] beside [`Linked::router`].
//!
//! Decisions:
//! - The node listens on loopback only; its address is kept in
//!   `<data>/internal.addr` so the shard's membership stays valid across
//!   restarts (as `serve.rs` does). Nothing outside the process reaches it.
//! - The link to the control plane is the hosted one, from the environment
//!   (`AGENTD_CONTROL_PLANE`, `AGENTD_DP_TOKEN`, `AGENTD_DP_KEY`,
//!   `AGENTD_JWKS_URL`, `AGENTD_DATA_PLANE`), which the caller sets before its
//!   runtime starts: the node, executor and edge then behave exactly as their
//!   separate deployments do, and no second linking path exists to test.
//! - The object store defaults to `<data>/store`; `AGENTD_STORE` (an
//!   `s3://` URL) moves history and restore points off the disk.
//! - The node is the install (`node --install`): the control plane drives
//!   it through the namespace API and reads its feed from `/v1/stream`.
//! - No memory-pressure process restarts: the process also holds the API, so
//!   a node level 4 restart would take it down too.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use crate::cluster::{Topology, TopologySource};
use crate::host::Host;
use crate::node::{ExecutorMode, NodeConfig};
use crate::node_control::ControlPlane;

/// The executor's id: the first one past the node ids, as Compose names it.
const EXECUTOR_ID: u64 = 1 << 32;

pub struct LinkedConfig {
    /// Node data, topology and (by default) the object store.
    pub data: PathBuf,
    /// The node's loopback listener, from [`node_listener`].
    pub node_listener: std::net::TcpListener,
    /// The control plane's address, without its API prefix.
    pub control_plane: String,
    /// The path the API is served under (`/api`).
    pub api_prefix: String,
    /// `None`: `file://<data>/store`.
    pub store: Option<String>,
    /// Turns run at once.
    pub slots: usize,
    pub memory_budget_mb: u64,
}

/// A running linked data plane.
pub struct Linked {
    /// The file service; the embedder merges its product edge on the public port.
    pub router: axum::Router,
    /// Shared node/executor gateway used by the embedding application's edge.
    pub gateway: Arc<crate::gateway::Gateway>,
    /// The linked plane's configured JWKS and accepted data-plane identities.
    pub tokens: Arc<crate::org_token::OrgTokens>,
    executor: Arc<crate::executor::Executor>,
    tasks: Vec<tokio::task::JoinHandle<anyhow::Result<()>>>,
}

impl Linked {
    /// Run until a part stops; its error, if any.
    pub async fn wait(&mut self) -> anyhow::Result<()> {
        let (done, _, _) = futures::future::select_all(self.tasks.iter_mut()).await;
        done?
    }

    /// Let running turns hand off, then stop the node.
    pub async fn shutdown(&mut self) {
        self.executor.drain();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        while self.executor.running() > 0 && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        for task in &self.tasks {
            task.abort();
        }
    }
}

impl Drop for Linked {
    fn drop(&mut self) {
        self.executor.drain();
        for task in &self.tasks {
            task.abort();
        }
    }
}

/// The node's loopback listener: its saved address when free, else a new
/// one, saved. Blocking, so a caller can learn the address before it starts
/// its runtime (the control plane registers the node at that address).
pub fn node_listener(data: &Path) -> anyhow::Result<std::net::TcpListener> {
    std::fs::create_dir_all(data)?;
    let path = data.join("internal.addr");
    if let Ok(addr) = std::fs::read_to_string(&path) {
        match std::net::TcpListener::bind(addr.trim()) {
            Ok(listener) => return Ok(listener),
            Err(error) if error.kind() == std::io::ErrorKind::AddrInUse => {
                tracing::warn!(address = %addr.trim(), "saved node port is occupied; selecting another");
            }
            Err(error) => return Err(error.into()),
        }
    }
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    std::fs::write(&path, listener.local_addr()?.to_string())?;
    Ok(listener)
}

/// Start the node, the executor and the edge.
pub async fn start(cfg: LinkedConfig, host: Arc<dyn Host>) -> anyhow::Result<Linked> {
    std::fs::create_dir_all(&cfg.data)?;
    let control_plane = format!(
        "{}{}",
        cfg.control_plane.trim_end_matches('/'),
        cfg.api_prefix.trim_end_matches('/')
    );
    // The control plane serves injected capabilities and Memory on its
    // loopback address, which the MCP client refuses for any other server.
    everruns_core::mcp::trust_controller_origin(&control_plane);

    let store_url = match &cfg.store {
        Some(url) => url.clone(),
        None => {
            let dir = cfg.data.join("store");
            std::fs::create_dir_all(&dir)?;
            format!("file://{}", std::fs::canonicalize(dir)?.display())
        }
    };
    let store = crate::store::Store::open(&store_url)?;

    cfg.node_listener.set_nonblocking(true)?;
    let node_listener = tokio::net::TcpListener::from_std(cfg.node_listener)?;
    let node_addr: SocketAddr = node_listener.local_addr()?;
    let topology_path = cfg.data.join("topology.json");
    let topology = Topology {
        directory_shard: 0,
        shards: [(0, [(1, node_addr.to_string())].into())].into(),
    };
    std::fs::write(&topology_path, serde_json::to_vec_pretty(&topology)?)?;
    let source = TopologySource {
        path: topology_path,
    };

    let node_cfg = NodeConfig {
        shard: 0,
        node_id: 1,
        members: topology.shards[&0].clone(),
        data_dir: cfg.data.join("node"),
        store: store.clone(),
        memory_budget: cfg.memory_budget_mb << 20,
        memory_limit: 0,
        raft_port_offset: 0,
        unload_idle: Some(Duration::from_secs(600)),
        max_turns_per_node: cfg.slots,
        pressure_turns: cfg.slots,
        snapshot_every: 20_000,
        keep_log: 256,
        executors: ExecutorMode::Pull {
            max_running: cfg.slots,
        },
        // The node is the install (`serve::install_on_node`): its feed goes to
        // its own listener, its turns call the control plane.
        control_plane: Some({
            let mut cp = ControlPlane::new(format!("http://{node_addr}"));
            cp.controller = Some(control_plane.clone());
            cp
        }),
        services: Default::default(),
    };
    let data_plane = std::env::var("AGENTD_DATA_PLANE").ok();
    let jwks = std::env::var("AGENTD_JWKS_URL")
        .ok()
        .filter(|url| !url.is_empty())
        .unwrap_or_else(|| format!("{control_plane}/.well-known/jwks.json"));
    let tokens = Arc::new(crate::org_token::OrgTokens::new(Some(jwks), data_plane));
    let gateway = crate::gateway::Gateway::new(source.clone());
    gateway.require_org_tokens(tokens.clone());
    let executor = crate::executor::Executor::start_with_gateway(
        crate::executor::ExecutorConfig {
            id: EXECUTOR_ID,
            topology: source.clone(),
            store: store.clone().with_cache(64 << 20),
            slots: cfg.slots,
            mirror_sessions: 1024,
            pull_wait: Duration::from_secs(1),
            memory_limit: 0,
            control_plane: Some(control_plane.clone()),
            services: Default::default(),
            turn_mcp: None,
            credential_mcp: None,
            link_token: crate::node_control::link_token(),
            quarantine: false,
        },
        host.clone(),
        gateway.clone(),
    )?;
    if let Some(key) = crate::executor::data_plane_key()? {
        executor.set_dp_key(key);
        gateway.set_dp_key(Some(key));
    }
    executor.spawn();

    let mut tasks = Vec::new();
    let node_gateway = gateway.clone();
    let install_store = store.clone();
    tasks.push(tokio::spawn(async move {
        crate::cli::serve_node_with_gateway(
            node_cfg,
            host,
            node_listener,
            false,
            node_gateway,
            move |gateway| crate::serve::install_on_node(gateway, install_store),
        )
        .await
    }));

    let router = crate::fsd::Fsd::new(gateway.clone(), store.with_cache(64 << 20)).router();
    tracing::info!(node = %node_addr, store = %store_url, "linked data plane started");
    Ok(Linked {
        router,
        gateway,
        tokens,
        executor,
        tasks,
    })
}
