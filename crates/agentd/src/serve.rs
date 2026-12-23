//! `agentd serve`: a whole install in one process (agentd design,
//! "Deployment shapes"): a one-node shard, an executor that runs its turns,
//! the gateway with the push API and the stream, on one public port.
//!
//! ```text
//! agentd serve --dev                          # localhost, no auth
//! agentd serve --data /var/lib/agentd --listen 0.0.0.0:7700 \
//!              --api-keys-file /etc/agentd/keys --store s3://bucket/agentd
//! ```
//!
//! Decisions:
//! - The node and the executor talk over a second listener on loopback
//!   (its address kept in the data directory, so the shard's membership
//!   stays valid across restarts). The public port serves only the API:
//!   the shard's own routes (proposals, Raft) are never reachable from
//!   outside, whatever address the API listens on.
//! - The install is its own shards' control plane (`install_stream.rs`):
//!   the node is linked to it over loopback with a private token kept in
//!   `<data>/fleet.token` (mode 0600), so local operators can recover a lost
//!   controller without exposing recovery authority on the public API, and
//!   spend is metered per group and the feed becomes the stream with no
//!   second mechanism.
//! - The data plane key, which wraps every group's data key, comes from
//!   `AGENTD_DP_KEY` or is made once in `<data>/dp.key` (mode 0600). Losing
//!   it loses every secret pushed to the install, nothing else.
//! - The object store defaults to `<data>/store`: on one disk, the stream,
//!   history and restore points go with the disk (documented: dev and small
//!   teams). Give `--store` an object store for anything else.
//! - Without `--dev` an install refuses to start with no credential: no
//!   anonymous mode outside loopback. `--dev` refuses any address but
//!   loopback.
//! - `--dev` enables environment model keys by default; other installs need
//!   `--env-secrets`. `--env-secrets=false` turns them off explicitly. Each
//!   detected provider key is pushed as an install secret bound to its
//!   provider, read by the executor at the turn.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use everruns_contracts::dataplane_seal as seal;

use crate::cluster::TopologySource;
use crate::host::Host;
use crate::install::{Bind, INSTALL, Install, SecretBody};
use crate::install_auth::Auth;
use crate::node::{ExecutorMode, NodeConfig};
use crate::node_control::{ControlPlane, DpKey};

#[path = "serve_runtime.rs"]
mod lifetime;

pub struct ServeConfig {
    pub data: PathBuf,
    pub listen: SocketAddr,
    /// `None`: `file://<data>/store`.
    pub store: Option<String>,
    pub dev: bool,
    pub env_secrets: bool,
    pub allow_secret_resolver: bool,
    pub auth: Auth,
    /// Turns run at once.
    pub slots: usize,
    pub memory_budget_mb: u64,
    /// Operator-named MCP service roots.
    pub services: BTreeMap<String, String>,
    /// Operator-declared turn MCP discovery.
    pub turn_mcp: Option<crate::turn_mcp::McpServiceHook>,
    pub credential_mcp: Option<crate::turn_mcp::McpServiceHook>,
    /// TLS for the public port (`install_tls.rs`).
    pub tls: Option<crate::install_tls::TlsFiles>,
}

/// The provider keys `--env-secrets` looks for: (variable, provider).
pub const ENV_PROVIDERS: &[(&str, &str)] = &[
    ("OPENAI_API_KEY", "openai"),
    ("ANTHROPIC_API_KEY", "anthropic"),
    ("OPENROUTER_API_KEY", "openrouter"),
    ("GEMINI_API_KEY", "gemini"),
    ("MISTRAL_API_KEY", "mistral"),
];

/// A running install (tests read its address).
pub struct Served {
    pub addr: SocketAddr,
    pub install: Arc<Install>,
    executor: Arc<crate::executor::Executor>,
    tasks: Vec<tokio::task::JoinHandle<anyhow::Result<()>>>,
    runtime: Option<lifetime::Owner>,
}

impl Served {
    /// Run until a task stops; its error, if any.
    pub async fn wait(&mut self) -> anyhow::Result<()> {
        let (done, _, _) = futures::future::select_all(self.tasks.iter_mut()).await;
        self.stop();
        done?
    }

    /// Let running turns hand off before stopping the listeners and node.
    pub async fn shutdown(&mut self) {
        self.executor.drain();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        while self.executor.running() > 0 && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        self.stop();
        for task in &mut self.tasks {
            let _ = task.await;
        }
        // Retain ownership across this await: cancellation still runs Drop,
        // which joins the same closer before the data directory can reopen.
        if let Some(runtime) = &self.runtime {
            runtime.shutdown().await;
        }
        self.runtime.take();
    }

    pub fn stop(&self) {
        self.executor.drain();
        if let Some(runtime) = &self.runtime {
            runtime.stop();
        }
        for task in &self.tasks {
            task.abort();
        }
    }
}

impl Drop for Served {
    fn drop(&mut self) {
        self.stop();
    }
}

/// The data plane key from `AGENTD_DP_KEY`, else `<data>/dp.key`, made once.
pub fn dp_key(data: &Path) -> anyhow::Result<seal::Key> {
    if let Some(key) = crate::executor::data_plane_key()? {
        return Ok(key);
    }
    let path = data.join("dp.key");
    if let Ok(text) = std::fs::read_to_string(&path) {
        return seal::key_from_base64(text.trim())
            .map_err(|e| anyhow::anyhow!("{}: {e:?}", path.display()));
    }
    let key = seal::random_key();
    use base64::Engine as _;
    let text = base64::engine::general_purpose::STANDARD.encode(key);
    write_private(&path, text.as_bytes())?;
    Ok(key)
}

fn write_private(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(bytes)?;
    Ok(())
}

/// Reuse the node's saved loopback address when available. If another
/// process took its ephemeral port, choose and persist a new one.
async fn internal_listener(data: &Path) -> anyhow::Result<tokio::net::TcpListener> {
    let path = data.join("internal.addr");
    if let Ok(addr) = std::fs::read_to_string(&path) {
        match tokio::net::TcpListener::bind(addr.trim()).await {
            Ok(listener) => return Ok(listener),
            Err(error) if error.kind() == std::io::ErrorKind::AddrInUse => {
                tracing::warn!(address = %addr.trim(), "saved internal listener port is occupied; selecting another");
            }
            Err(error) => return Err(error.into()),
        }
    }
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    std::fs::write(&path, listener.local_addr()?.to_string())?;
    Ok(listener)
}

/// The public metrics route is behind the install's normal API auth. Only
/// metrics are forwarded from the node's private loopback listener.
async fn public_metrics(
    http: crate::shard_http::ShardHttp,
    internal_addr: SocketAddr,
) -> axum::response::Response {
    use axum::body::Body;
    use axum::http::{StatusCode, header};
    use axum::response::{IntoResponse, Response};

    let reply = match http
        .get(format!("http://{internal_addr}/metrics"))
        .timeout(Duration::from_secs(10))
        .send()
        .await
    {
        Ok(reply) => reply,
        Err(error) => {
            tracing::warn!(%error, "standalone internal metrics unavailable");
            return StatusCode::BAD_GATEWAY.into_response();
        }
    };
    let status = reply.status();
    let content_type = reply.headers().get(header::CONTENT_TYPE).cloned();
    let mut response = Response::new(Body::from_stream(reply.bytes_stream()));
    *response.status_mut() = status;
    if let Some(content_type) = content_type {
        response
            .headers_mut()
            .insert(header::CONTENT_TYPE, content_type);
    }
    response
}

/// Start an install; it runs until [`Served`] is dropped or stopped.
pub async fn start(cfg: ServeConfig, host: Arc<dyn Host>) -> anyhow::Result<Served> {
    let (runtime, handle) = lifetime::Owner::start(&cfg.data).await?;
    let mut served = handle.spawn(start_on_runtime(cfg, host)).await??;
    served.runtime = Some(runtime);
    Ok(served)
}

async fn start_on_runtime(cfg: ServeConfig, host: Arc<dyn Host>) -> anyhow::Result<Served> {
    if cfg.dev {
        anyhow::ensure!(
            cfg.listen.ip().is_loopback(),
            "--dev serves without auth, so only on a loopback address (not {})",
            cfg.listen
        );
    } else {
        anyhow::ensure!(
            cfg.auth.has_credentials() || cfg.tls.as_ref().is_some_and(|t| t.client_ca.is_some()),
            "an install needs credentials: --api-keys-file, AGENTD_API_KEYS, AGENTD_JWKS_URL or --client-ca (or --dev on localhost)"
        );
    }
    if let Some(files) = &cfg.tls {
        crate::install_tls::config(files)?;
    }
    std::fs::create_dir_all(&cfg.data)?;
    let dp_key = dp_key(&cfg.data)?;
    let store_url = match &cfg.store {
        Some(url) => url.clone(),
        None => format!(
            "file://{}",
            std::fs::canonicalize(&cfg.data)?.join("store").display()
        ),
    };
    let store = crate::store::Store::open(&store_url)?;
    crate::secret_sources::allow_env(cfg.env_secrets);
    crate::secret_sources::allow_resolver(cfg.allow_secret_resolver);

    let internal = internal_listener(&cfg.data).await?;
    let internal_addr = internal.local_addr()?;
    // Reserve the public port before starting background work. The listener
    // is not served until bootstrap finishes below.
    let public = tokio::net::TcpListener::bind(cfg.listen).await?;
    let addr = public.local_addr()?;
    let topology_path = cfg.data.join("topology.json");
    let topology = crate::cluster::Topology {
        directory_shard: 0,
        shards: [(0, [(1, internal_addr.to_string())].into())].into(),
    };
    std::fs::write(&topology_path, serde_json::to_vec_pretty(&topology)?)?;
    let source = TopologySource {
        path: topology_path,
    };

    let link_token = crate::controller::serve_fleet_token(&cfg.data)?;
    let auth = cfg.auth.clone();
    let install = Install::new(INSTALL, dp_key, Some(store.clone()), auth.clone());
    let gateway = crate::gateway::Gateway::new(source.clone());
    gateway.set_capability_registry(host.capability_registry());
    gateway.set_capability_catalog(host.capability_catalog());
    gateway.set_link_token(Some(link_token.clone()));
    gateway.set_dp_key(Some(dp_key));
    gateway.set_install(install.clone());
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
        control_plane: Some(ControlPlane {
            url: format!("http://{internal_addr}"),
            data_plane: "agentd".into(),
            want_micros: 1_000_000,
            per_call_micros: 10_000,
            token: Some(link_token.clone()),
            jwks_url: None,
            dp_key: Some(DpKey(dp_key)),
            controller: None,
            feed_archive: crate::feed_hold::window(),
        }),
        services: cfg.services.clone(),
    };
    let node_host = host.clone();
    let executor = crate::executor::Executor::start_with_gateway(
        crate::executor::ExecutorConfig {
            id: crate::remote::EXECUTOR_IDS,
            topology: source.clone(),
            store: store.clone().with_cache(64 << 20),
            slots: cfg.slots,
            mirror_sessions: 1024,
            pull_wait: Duration::from_secs(1),
            memory_limit: 0,
            control_plane: None,
            services: cfg.services.clone(),
            turn_mcp: cfg.turn_mcp.clone(),
            credential_mcp: cfg.credential_mcp.clone(),
            link_token: Some(link_token.clone()),
            quarantine: false,
        },
        host,
        gateway.clone(),
    )?;
    executor.set_dp_key(dp_key);
    executor.spawn();
    let mut tasks = Vec::new();
    let node_gateway = gateway.clone();
    let token: crate::node_control::LinkToken = Some(Arc::from(link_token.as_str()));
    tasks.push(tokio::spawn(async move {
        crate::cli::serve_node_with_gateway(
            node_cfg,
            node_host,
            internal,
            false,
            node_gateway,
            move |gateway| {
                crate::install_stream::control_plane(gateway).layer(
                    axum::middleware::from_fn_with_state(
                        token,
                        crate::node_control::require_link_token,
                    ),
                )
            },
        )
        .await
    }));

    // Do not expose the public listener until Raft can serve the install's
    // group. If the node stops during startup, surface its error instead of
    // leaving an apparently healthy but unusable API behind.
    tokio::select! {
        ready = bootstrap_once(&gateway, &install, cfg.env_secrets) => ready?,
        stopped = &mut tasks[0] => {
            executor.drain();
            stopped??;
            anyhow::bail!("standalone shard stopped during startup");
        }
    }
    let metrics_http = gateway.http.clone();
    let app = crate::gateway::router(gateway.clone())
        .route("/health", axum::routing::get(|| async { "ok" }))
        .route(
            "/metrics",
            axum::routing::get(move || {
                let http = metrics_http.clone();
                async move { public_metrics(http, internal_addr).await }
            }),
        )
        .layer(axum::middleware::from_fn_with_state(
            auth,
            crate::install_auth::check,
        ))
        // The file service checks its own per-sandbox tokens, not API keys.
        .merge(crate::fsd::Fsd::new(gateway.clone(), store.clone()).router());
    tracing::info!(%addr, dev = cfg.dev, "agentd serving");
    let tls = cfg.tls.clone();
    tasks.push(tokio::spawn(async move {
        match tls {
            Some(files) => crate::install_tls::serve(public, app, &files).await,
            None => Ok(axum::serve(public, app.into_make_service()).await?),
        }
    }));
    tasks.push(tokio::spawn(crate::install_stream::trim_loop_task(
        gateway.clone(),
        store,
    )));
    Ok(Served {
        addr,
        install,
        executor,
        tasks,
        runtime: None,
    })
}

/// Enable the install's own group once its shard elects, and push the
/// environment's provider keys when allowed. Then waits forever. An install's
/// gateways run it too (`gateway --install`, the Helm chart's HA mode).
pub(crate) async fn bootstrap(
    gateway: Arc<crate::gateway::Gateway>,
    install: Arc<Install>,
    env_secrets: bool,
) -> anyhow::Result<()> {
    bootstrap_once(&gateway, &install, env_secrets).await?;
    // Gateways keep the bootstrap task alive alongside their listeners.
    std::future::pending::<()>().await;
    Ok(())
}

async fn bootstrap_once(
    gateway: &Arc<crate::gateway::Gateway>,
    install: &Arc<Install>,
    env_secrets: bool,
) -> anyhow::Result<()> {
    let id = install.id.clone();
    let mut tries = 0u32;
    while let Err((_, error)) = install.ensure_group(gateway, &id).await {
        tries += 1;
        if tries.is_multiple_of(20) {
            tracing::warn!(%error, "the install's group is not enabled yet");
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    if env_secrets {
        for (var, provider) in ENV_PROVIDERS {
            if std::env::var(var).is_ok_and(|v| !v.is_empty()) {
                tracing::info!(provider, "environment model provider detected");
                let body = SecretBody {
                    env: Some((*var).to_owned()),
                    bind: Some(Bind {
                        model: Some((*provider).to_owned()),
                        ..Bind::default()
                    }),
                    ..SecretBody::default()
                };
                let name = format!("env-{provider}");
                if let Err((_, error)) = install.put_secret(gateway, &id, &name, body).await {
                    tracing::warn!(%var, %error, "environment key not pushed");
                }
            }
        }
    }
    Ok(())
}

/// The install a node serves itself (`node --install`): the push API and
/// `/v1/stream` beside the node's own routes, and its shard's control plane.
///
/// Decision: no separate gateway process. A hosted fleet's controller
/// already reaches every node with the fleet token, so the install's routes
/// sit behind the same token on the node listener, and its caller is the
/// fleet's controller. Turning a fleet into an install is then one
/// environment flag, with no new pods, Services or credentials.
pub(crate) fn install_on_node(
    gateway: Arc<crate::gateway::Gateway>,
    store: crate::store::Store,
) -> axum::Router {
    let dp_key = match crate::executor::data_plane_key() {
        Ok(Some(key)) => key,
        _ => {
            tracing::error!("node --install needs AGENTD_DP_KEY; serving no install");
            return axum::Router::new();
        }
    };
    install_on_node_with(gateway, store, dp_key)
}

/// [`install_on_node`], the plane's key given by the caller rather than
/// read from `AGENTD_DP_KEY`: for a fleet that holds one key per plane.
pub fn install_on_node_with(
    gateway: Arc<crate::gateway::Gateway>,
    store: crate::store::Store,
    dp_key: seal::Key,
) -> axum::Router {
    let install = crate::install::Install::new(
        crate::install::INSTALL,
        dp_key,
        Some(store.clone()),
        Auth::default(),
    );
    gateway.set_install(install.clone());
    tokio::spawn(crate::serve::bootstrap(gateway.clone(), install, false));
    tokio::spawn(crate::install_stream::trim_loop(
        gateway.clone(),
        store.clone(),
    ));
    let api = crate::install::routes()
        .merge(crate::install_stream::routes(store))
        .layer(axum::Extension(crate::install::Caller(
            crate::install::FLEET_CALLER.into(),
        )))
        .with_state(gateway.clone());
    // The node listener already requires the fleet token on every route.
    crate::install_stream::control_plane(gateway).merge(api)
}
