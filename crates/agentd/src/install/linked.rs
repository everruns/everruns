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
//!   a node level 4 restart would take it down too. For the same reason its
//!   memory is measured against the machine (`pressure::shared_process_limit`).

use std::path::PathBuf;
use std::sync::Arc;

use crate::host::Host;
use crate::install::single_node::SingleNode;
use crate::node_control::ControlPlane;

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
    /// Explicit archive codec; None preserves the selected store profile.
    pub archive_encoding: Option<crate::store::ArchiveEncoding>,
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
    migration_checkpoint: Option<tokio::sync::oneshot::Receiver<Arc<crate::node::Node>>>,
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
        crate::install::single_node::drain(&self.executor).await;
        if let Some(receiver) = self.migration_checkpoint.take() {
            match tokio::time::timeout(std::time::Duration::from_secs(5), receiver).await {
                Ok(Ok(node)) => {
                    if node.checkpoint_legacy_migration().await.is_err() {
                        tracing::error!(
                            "legacy migration checkpoint failed; migration must remain blocked"
                        );
                    }
                }
                _ => tracing::error!(
                    "legacy migration node unavailable; migration must remain blocked"
                ),
            }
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

pub use crate::install::single_node::node_listener;

/// Start the node, the executor and the edge.
pub async fn start(cfg: LinkedConfig, host: Arc<dyn Host>) -> anyhow::Result<Linked> {
    let prepare_migration = match std::env::var("AGENTD_PREPARE_NATIVE_MIGRATION")
        .ok()
        .as_deref()
    {
        None | Some("0") => false,
        Some("1") => true,
        _ => anyhow::bail!("AGENTD_PREPARE_NATIVE_MIGRATION must be 0 or 1"),
    };
    let (migration_tx, migration_rx) = tokio::sync::oneshot::channel();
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
    let store = archive_store(crate::store::Store::open(&store_url)?, cfg.archive_encoding)?;

    cfg.node_listener.set_nonblocking(true)?;
    let node_listener = tokio::net::TcpListener::from_std(cfg.node_listener)?;
    let node_addr = node_listener.local_addr()?;
    // The node receives its own feed. Only injected services use the controller.
    let mut cp = ControlPlane::new(format!("http://{node_addr}"));
    cp.controller = Some(control_plane.clone());
    let SingleNode {
        node: mut node_cfg,
        executor: executor_cfg,
        gateway,
    } = SingleNode::new(
        &cfg.data,
        node_addr,
        &store,
        cfg.slots,
        cfg.memory_budget_mb,
        cp,
        Default::default(),
    )?;
    node_cfg.memory_limit = crate::pressure::shared_process_limit(node_cfg.memory_budget);
    let data_plane = std::env::var("AGENTD_DATA_PLANE").ok();
    let jwks = std::env::var("AGENTD_JWKS_URL")
        .ok()
        .filter(|url| !url.is_empty())
        .unwrap_or_else(|| format!("{control_plane}/.well-known/jwks.json"));
    let tokens = Arc::new(crate::org_token::OrgTokens::new(Some(jwks), data_plane));
    gateway.require_org_tokens(tokens.clone());
    let executor =
        crate::executor::Executor::start_with_gateway(executor_cfg, host.clone(), gateway.clone())?;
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
            move |gateway, node| {
                if prepare_migration {
                    let _ = migration_tx.send(node);
                }
                crate::serve::install_on_node(gateway, install_store)
            },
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
        migration_checkpoint: prepare_migration.then_some(migration_rx),
        tasks,
    })
}

// Select before starting any executor. The native profile owns its own codec;
// an explicit plain override must fail rather than partly starting a plane.
fn archive_store(
    store: crate::store::Store,
    choice: Option<crate::store::ArchiveEncoding>,
) -> anyhow::Result<crate::store::Store> {
    match choice {
        None => Ok(store),
        Some(encoding) => store.with_archive_encoding(encoding),
    }
}
#[cfg(test)]
mod archive_tests {
    use super::*;
    use crate::store::{ArchiveEncoding, Store};
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn explicit_native_codec_preserves_the_managed_writer() {
        for profile in ["native-v1+", "native-v2+"] {
            let root = tempfile::tempdir().unwrap();
            let uri = format!(
                "{profile}{}",
                url::Url::from_directory_path(root.path().join("native")).unwrap()
            );
            crate::NativePrimary::initialize_empty(&uri).unwrap();
            let store = Store::open(&uri).unwrap();
            let authority = store.native_profile.clone().unwrap();
            let selected = archive_store(store, Some(ArchiveEncoding::Zstd)).unwrap();
            assert_eq!(selected.archive_encoding, ArchiveEncoding::Zstd);
            assert!(Arc::ptr_eq(
                selected.native_profile.as_ref().unwrap(),
                &authority
            ));
            assert!(selected.local_archives.is_none());
            assert!(
                archive_store(selected, Some(ArchiveEncoding::Plain))
                    .unwrap_err()
                    .to_string()
                    .contains("native profile requires compressed archives")
            );
        }
    }
    #[test]
    fn codec_choice_is_explicit_and_rejects_unsupported_stores_before_runtime_start() {
        use everruns_cli_contract::archive::ArchiveCodec;
        assert_eq!(
            ArchiveEncoding::from(ArchiveCodec::Plain),
            ArchiveEncoding::Plain
        );
        assert_eq!(
            ArchiveEncoding::from(ArchiveCodec::Zstd),
            ArchiveEncoding::Zstd
        );
        let root = tempfile::tempdir().unwrap();
        let uri = url::Url::from_directory_path(root.path()).unwrap();
        assert_eq!(
            archive_store(Store::open(uri.as_str()).unwrap(), None)
                .unwrap()
                .archive_encoding,
            ArchiveEncoding::Plain
        );
        let compressed = archive_store(
            Store::open(uri.as_str()).unwrap(),
            Some(ArchiveEncoding::Zstd),
        );
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        assert_eq!(compressed.unwrap().archive_encoding, ArchiveEncoding::Zstd);
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        assert!(compressed.is_err());
        assert!(
            archive_store(
                Store::open("memory:///").unwrap(),
                Some(ArchiveEncoding::Zstd)
            )
            .is_err()
        );
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            let native_uri = format!(
                "native-v1+{}",
                url::Url::from_directory_path(root.path().join("native")).unwrap()
            );
            assert!(
                archive_store(
                    Store::open(&native_uri).unwrap(),
                    Some(ArchiveEncoding::Plain)
                )
                .is_err()
            );
            assert_eq!(
                archive_store(Store::open(&native_uri).unwrap(), None)
                    .unwrap()
                    .archive_encoding,
                ArchiveEncoding::Zstd
            );
        }
    }
}
