//! One shard, one pull executor and one shared gateway. The caller owns
//! authentication, controller selection, public routing and process lifetime.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use crate::cluster::{Topology, TopologySource};
use crate::executor::{Executor, ExecutorConfig};
use crate::gateway::Gateway;
use crate::node::{ExecutorMode, NodeConfig};
use crate::node_control::ControlPlane;
use crate::store::Store;

/// The node's loopback listener: its saved address when free, else a new
/// one, saved. Blocking, so a caller can learn the address before it starts
/// its runtime (the control plane registers the node at that address).
pub fn node_listener(data: &Path) -> anyhow::Result<std::net::TcpListener> {
    std::fs::create_dir_all(data)?;
    let path = data.join("internal.addr");
    if path.try_exists()? {
        let addr = std::fs::read_to_string(&path)?
            .trim()
            .parse::<SocketAddr>()?;
        anyhow::ensure!(
            addr.ip().is_loopback() && addr.port() != 0,
            "internal.addr must name a loopback address and a nonzero port"
        );
        match std::net::TcpListener::bind(addr) {
            Ok(listener) => return Ok(listener),
            Err(error) if error.kind() == std::io::ErrorKind::AddrInUse => {
                tracing::warn!(address = %addr, "saved node port is occupied; selecting another");
            }
            Err(error) => return Err(error.into()),
        }
    }
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    std::fs::write(&path, listener.local_addr()?.to_string())?;
    Ok(listener)
}

/// Both first start and offline recovery use the same membership.
fn write_seed(data: &Path, addr: SocketAddr) -> anyhow::Result<Topology> {
    let seed = Topology {
        directory_shard: 0,
        shards: [(0, [(1, addr.to_string())].into())].into(),
    };
    std::fs::write(
        data.join("topology.json"),
        serde_json::to_vec_pretty(&seed)?,
    )?;
    Ok(seed)
}

pub(crate) fn recovery_seed(data: &Path, dry_run: bool) -> anyhow::Result<TopologySource> {
    if dry_run {
        // A replay needs no voters. Never touch a live listener or its files.
        return Ok(TopologySource::File(data.join("topology.json")));
    }
    anyhow::ensure!(
        !data.join("node").try_exists()?,
        "restore needs a fresh node directory"
    );
    let listener = node_listener(data)?;
    Ok(TopologySource::Fixed(write_seed(
        data,
        listener.local_addr()?,
    )?))
}

pub(crate) struct SingleNode {
    pub node: NodeConfig,
    pub executor: ExecutorConfig,
    pub gateway: Arc<Gateway>,
}

impl SingleNode {
    pub fn new(
        data: &Path,
        addr: SocketAddr,
        store: &Store,
        slots: usize,
        memory_budget_mb: u64,
        cp: ControlPlane,
        services: BTreeMap<String, String>,
    ) -> anyhow::Result<Self> {
        let seed = write_seed(data, addr)?;
        let members = seed.shards[&0].clone();
        let source = TopologySource::Fixed(seed);
        let executor = ExecutorConfig {
            id: crate::remote::EXECUTOR_IDS,
            topology: source.clone(),
            store: store.clone().with_cache(64 << 20),
            slots,
            mirror_sessions: 1024,
            pull_wait: Duration::from_secs(1),
            memory_limit: 0,
            control_plane: cp.controller.clone(),
            services: services.clone(),
            turn_mcp: None,
            credential_mcp: None,
            link_token: cp.token.clone(),
            quarantine: false,
        };
        let node = NodeConfig {
            shard: 0,
            node_id: 1,
            members,
            data_dir: data.join("node"),
            store: store.clone(),
            memory_budget: memory_budget_mb << 20,
            memory_limit: 0,
            raft_port_offset: 0,
            unload_idle: Some(Duration::from_secs(600)),
            max_turns_per_node: slots,
            pressure_turns: slots,
            snapshot_every: 20_000,
            keep_log: 256,
            executors: ExecutorMode::Pull { max_running: slots },
            control_plane: Some(cp),
            services,
        };
        Ok(Self {
            node,
            executor,
            gateway: Gateway::new(source),
        })
    }
}

pub(crate) async fn drain(executor: &Executor) {
    executor.drain();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    while executor.running() > 0 && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_listener_must_stay_private_and_stable() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        for invalid in ["0.0.0.0:7001", "127.0.0.1:0", "example.com:7001"] {
            std::fs::write(dir.path().join("internal.addr"), invalid)?;
            assert!(node_listener(dir.path()).is_err());
        }
        Ok(())
    }

    #[test]
    fn recovery_reuses_the_startup_address_and_refuses_an_existing_node() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let data = dir.path().join("agentd");
        recovery_seed(&data, true)?;
        assert!(!data.exists());
        let seed = recovery_seed(&data, false)?.read()?;
        let address = node_listener(&data)?.local_addr()?;
        assert_eq!(seed.shards[&0][&1], address.to_string());
        std::fs::create_dir(data.join("node"))?;
        assert!(recovery_seed(&data, false).is_err());
        Ok(())
    }

    #[tokio::test]
    async fn embedded_seed_survives_a_changed_recovery_file() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let addr = "127.0.0.1:7701".parse()?;
        let mut cp = ControlPlane::new(format!("http://{addr}"));
        cp.controller = Some("http://127.0.0.1:7702/api".into());
        cp.token = Some("fixture".into());
        let single = SingleNode::new(
            dir.path(),
            addr,
            &Store::open("memory://")?,
            7,
            64,
            cp,
            BTreeMap::new(),
        )?;
        let file = dir.path().join("topology.json");
        let split = TopologySource::File(file.clone());
        assert_eq!(split.read()?.shards[&0], single.node.members);
        std::fs::write(file, br#"{"shards":{}}"#)?;
        assert!(split.read()?.shards.is_empty());
        assert_eq!(
            single.executor.topology.read()?.shards[&0],
            single.node.members
        );
        assert_eq!(
            single
                .gateway
                .topology()
                .map_err(|(_, message)| anyhow::anyhow!(message))?
                .shards[&0],
            single.node.members
        );
        assert_eq!(single.executor.slots, single.node.max_turns_per_node);
        assert_eq!(single.executor.link_token.as_deref(), Some("fixture"));
        assert_eq!(
            single.executor.control_plane.as_deref(),
            Some("http://127.0.0.1:7702/api")
        );
        Ok(())
    }
}
