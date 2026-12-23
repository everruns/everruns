//! The shard node command line, for a node binary that brings its host
//! (model providers and tools; agents come from clients).
//!
//! ```text
//! app node    --topology cluster.json --shard 0 --node 1 --data .shard/c0n1
//! app gateway --topology cluster.json --listen 127.0.0.1:7000
//! app restore --topology cluster.json --shard 0 --store s3://... \
//!             --node 1=/var/shard/c0n1 [--at 2026-11-12T09:00:00Z | --survivor /var/shard/c0n3]
//! app restore-org --topology cluster.json --store s3://... --org <org> \
//!             --at 2026-11-12T09:00:00Z
//! app k8s up   # agentd on its own in a Kubernetes cluster (k8s.rs)
//! Platform routing is not part of agentd: the Everruns server carries it
//! (`everruns-server agentd edge ...`, crates/edge).
//! ```
//! A node also serves the gateway API, so a single node is a complete local
//! runtime.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use clap::{Parser, Subcommand};

use crate::cluster::{Topology, TopologySource};
use crate::gateway::Gateway;
use crate::host::Host;
use crate::node::{Node, NodeConfig};
use crate::state::ShardId;
use crate::types::NodeId;

#[derive(Parser)]
#[command(about = "A Raft-replicated shard node for Everruns agents")]
struct Cli {
    /// Operator-owned capability composition, loaded before serving work.
    #[arg(long, global = true, env = "AGENTD_CAPABILITY_CATALOG")]
    capability_catalog: Option<PathBuf>,
    #[command(subcommand)]
    command: Mode,
}

#[derive(Subcommand)]
enum Mode {
    /// Run one node of a shard (plus the gateway API).
    Node {
        #[arg(long, env = "AGENTD_TOPOLOGY")]
        topology: PathBuf,
        #[arg(long)]
        shard: ShardId,
        /// This node's id; unset, one more than the trailing ordinal of
        /// `HOSTNAME` (a StatefulSet pod `shard0-2` is node 3).
        #[arg(long, env = "AGENTD_NODE")]
        node: Option<NodeId>,
        #[arg(long)]
        data: PathBuf,
        /// Object store for session history and snapshot copies, shared by
        /// the whole fleet: `s3://bucket/prefix` (with `AWS_*` settings) or
        /// `file:///dir`.
        #[arg(long, env = "AGENTD_STORE")]
        store: String,
        /// Memory this node may use, in MiB: past it, idle sessions' events
        /// are unloaded (everything the process holds counts, see
        /// `event_allowance`). Leave headroom below the container limit.
        #[arg(long, env = "AGENTD_MEMORY_BUDGET_MB", default_value = "1024")]
        memory_budget_mb: u64,
        /// The memory limit this node's memory pressure is measured against,
        /// in MiB: near it the shard takes no new sessions, then no new input
        /// (see `pressure.rs`). 0: the container's limit.
        #[arg(long, env = "AGENTD_MEMORY_LIMIT_MB", default_value = "0")]
        memory_limit_mb: u64,
        /// Serve Raft on the node's port plus this, on its own threads, so
        /// client load cannot hold up replication (0: on the node's
        /// listener). Every member of a shard must use the same offset.
        #[arg(long, env = "AGENTD_RAFT_PORT_OFFSET", default_value = "0")]
        raft_port_offset: u16,
        /// Also unload sessions idle this many seconds (0: only under pressure).
        /// Decision: 10 minutes by default, as `serve` and the Helm chart
        /// do: an idle session's events otherwise stay resident until the
        /// node is short of memory (memory design, step 3).
        #[arg(long, env = "AGENTD_UNLOAD_IDLE_SECS", default_value = "600")]
        unload_idle_secs: u64,
        /// Turns one node runs at once; more wait in their session's inbox.
        #[arg(long, env = "AGENTD_MAX_TURNS_PER_NODE", default_value = "256")]
        max_turns_per_node: usize,
        /// Turns the shard runs at once while it is short of memory; queued
        /// work waits until memory frees (see `pressure.rs`).
        #[arg(long, env = "AGENTD_PRESSURE_TURNS", default_value = "1024")]
        pressure_turns: usize,
        #[arg(long, default_value = "20000")]
        snapshot_every: u64,
        /// Log entries kept behind each snapshot, for followers that fell
        /// behind; further back they catch up by snapshot. The kept entries
        /// stay in memory (see `node.rs` for the measured cost).
        #[arg(long, default_value = "256")]
        keep_log: u64,
        /// Join a running shard instead of forming it: the node waits until
        /// the shard's leader adds it (`POST /v1/shards/{shard}/nodes`).
        #[arg(long)]
        join: bool,
        /// Address to serve on; required with `--join` when the topology
        /// file does not list this node.
        #[arg(long)]
        listen: Option<String>,
        /// Leave turns to executors outside the shard, which pull them with
        /// credits; at most this many run in the shard at once (0: nodes run
        /// turns themselves).
        #[arg(long, env = "AGENTD_EXECUTOR_CAP", default_value = "0")]
        executor_cap: usize,
        /// The control plane's `/dp/v1` base URL: the leader delivers the
        /// feed there and asks it for spend allowances. Every mode trusts
        /// its origin for injected capabilities and Memory (`run`).
        #[arg(long, env = "AGENTD_CONTROL_PLANE")]
        control_plane: Option<String>,
        /// Named MCP service root: `--service catalog=https://example.com`.
        #[arg(long = "service", value_name = "NAME=URL")]
        services: Vec<String>,
        /// Serve the install API (namespaces, `/v1/stream`) on this node's
        /// own listener, behind the fleet token, and be its shard's control
        /// plane: the feed goes to this node, not to `--control-plane`,
        /// which then only names the controller whose injected capabilities
        /// turns call (`install.rs`, "A node as the install").
        #[arg(long, env = "AGENTD_INSTALL")]
        install: bool,
    },
    /// Run an executor: pull turns from every shard and run them.
    Executor {
        #[arg(long, env = "AGENTD_TOPOLOGY")]
        topology: PathBuf,
        /// This executor's id (unique in the fleet; at least 2^32); unset,
        /// 2^32 plus the trailing ordinal of `HOSTNAME`.
        #[arg(long, env = "AGENTD_EXECUTOR_ID")]
        id: Option<u64>,
        #[arg(long, env = "AGENTD_STORE")]
        store: String,
        /// Turns this executor runs at once.
        #[arg(long, env = "AGENTD_EXECUTOR_SLOTS", default_value = "64")]
        slots: usize,
        /// Sessions kept mirrored after their turn ended.
        #[arg(long, default_value = "4096")]
        mirror_sessions: usize,
        /// Segment and blob cache, in MiB.
        #[arg(long, default_value = "256")]
        cache_mb: usize,
        /// Address for `/health` and `/metrics`.
        #[arg(long)]
        listen: Option<SocketAddr>,
        /// Memory limit in MiB turns are admitted against; 0: the
        /// container's.
        #[arg(long, env = "AGENTD_EXECUTOR_MEMORY_LIMIT_MB", default_value = "0")]
        memory_limit_mb: u64,
        /// Named MCP service root: `--service catalog=https://example.com`.
        #[arg(long = "service", value_name = "NAME=URL")]
        services: Vec<String>,
        /// Discover per-turn MCP servers through an operator's NAME=URL capability.
        #[arg(long, env = "AGENTD_TURN_MCP", value_name = "NAME=URL")]
        turn_mcp: Option<crate::turn_mcp::McpServiceHook>,
        /// Resolve typed credentials through an operator's NAME=URL capability.
        #[arg(long, env = "AGENTD_CREDENTIAL_MCP", value_name = "NAME=URL")]
        credential_mcp: Option<crate::turn_mcp::McpServiceHook>,
        /// Take only quarantined turns, ones whose holders kept dying; run
        /// it with `--slots 1`.
        #[arg(long, env = "AGENTD_EXECUTOR_QUARANTINE")]
        quarantine: bool,
    },
    /// Run the file service (`fsd.rs`): the mount protocol sandboxes'
    /// `fsdmount` folders use, contents straight to the object store, on
    /// its own. `agentd serve` and install
    /// gateways run it in process.
    Fsd {
        #[arg(long, env = "AGENTD_TOPOLOGY")]
        topology: PathBuf,
        #[arg(long, env = "AGENTD_STORE")]
        store: String,
        #[arg(long, env = "AGENTD_FSD_LISTEN")]
        listen: SocketAddr,
    },
    /// Rebuild a shard from its restore points in the object store, as a
    /// new incarnation (`restore.rs`): after it lost quorum, or to take it
    /// back to a moment before a bad release. Stop its nodes first; the
    /// voters are the shard's members in the topology file.
    Restore {
        /// Recover a stopped single-node install. Pass the agentd data directory
        /// (the agentd subdirectory of --data for an all-in-one server).
        #[arg(long, conflicts_with_all = ["topology", "shard", "nodes", "incarnation"])]
        single_node_data: Option<PathBuf>,
        #[arg(
            long,
            env = "AGENTD_TOPOLOGY",
            required_unless_present = "single_node_data"
        )]
        topology: Option<PathBuf>,
        #[arg(long, required_unless_present = "single_node_data")]
        shard: Option<ShardId>,
        #[arg(long, env = "AGENTD_STORE")]
        store: String,
        /// `<node>=<empty data directory>` for each node on this machine.
        #[arg(long = "node", value_parser = parse_node_dir)]
        nodes: Vec<(NodeId, PathBuf)>,
        /// The moment to restore to, Unix milliseconds or RFC 3339; the
        /// newest state without one.
        #[arg(long, value_parser = parse_at)]
        at: Option<i64>,
        /// Seed these nodes from an incarnation already rebuilt on another
        /// machine instead of rebuilding.
        #[arg(long, conflicts_with = "at")]
        incarnation: Option<u64>,
        /// The data directory of a stopped replica that survived: its
        /// snapshot and log extend the object store's (`restore::with_survivor`).
        /// Give it whenever one replica is left; it holds every write that
        /// was answered only once all replicas held it.
        #[arg(long, conflicts_with_all = ["at", "incarnation"])]
        survivor: Option<PathBuf>,
        /// Report what a restore would find, and write nothing.
        #[arg(long)]
        dry_run: bool,
    },
    /// Take one org's sessions back to a moment, where they live now, on a
    /// running fleet (`restore::restore_org`). No other org changes.
    RestoreOrg {
        #[arg(long, env = "AGENTD_TOPOLOGY")]
        topology: PathBuf,
        #[arg(long, env = "AGENTD_STORE")]
        store: String,
        #[arg(long)]
        org: String,
        /// The moment to restore to, Unix milliseconds or RFC 3339.
        #[arg(long, value_parser = parse_at)]
        at: i64,
    },
    /// Where a session is and what it is doing, and how each shard keeps
    /// up (`inspect.rs`). Read only.
    Inspect {
        #[arg(long, env = "AGENTD_TOPOLOGY", conflicts_with = "url")]
        topology: Option<PathBuf>,
        /// Inspect an installed gateway with its API key.
        #[arg(long, env = "AGENTD_URL", conflicts_with = "topology")]
        url: Option<String>,
        #[arg(long, env = "AGENTD_API_KEY")]
        api_key: Option<String>,
        /// Print JSON instead of text.
        #[arg(long)]
        json: bool,
        #[command(subcommand)]
        what: Inspect,
    },
    /// This container's CPU and memory and its machine's, as JSON
    /// (`container.rs`), for load runs that sample every pod. Read only.
    Usage,
    /// Check the object store operations the shard's safety rests on
    /// against the real store (`store_check.rs`), under a scratch prefix
    /// it deletes after. Prints JSON; fails when any check does.
    StoreCheck {
        #[arg(long, env = "AGENTD_STORE")]
        store: String,
    },
    /// Join small objects written before batching into larger ones: prompt
    /// parts and feed archives (`repack.rs`). Safe beside a running shard
    /// and safe to run again. Prints JSON.
    Repack {
        #[arg(long, env = "AGENTD_STORE")]
        store: String,
        /// Only list what a run would read and write.
        #[arg(long)]
        dry_run: bool,
        /// Delete each small object once the one that replaces it was read
        /// back and holds the same bytes. Without this they all stay.
        #[arg(long, conflicts_with = "dry_run")]
        delete_originals: bool,
    },
    /// Run a stateless gateway.
    Gateway {
        #[arg(long, env = "AGENTD_TOPOLOGY")]
        topology: PathBuf,
        #[arg(long)]
        listen: SocketAddr,
        /// Serve an install's push API and stream, and be its shards'
        /// control plane (`install.rs`; the nodes' `AGENTD_CONTROL_PLANE`).
        #[arg(long, env = "AGENTD_INSTALL")]
        install: bool,
        /// PEM certificate chain and key: serve TLS.
        #[arg(long, env = "AGENTD_TLS_CERT", requires = "tls_key")]
        tls_cert: Option<PathBuf>,
        #[arg(long, env = "AGENTD_TLS_KEY", requires = "tls_cert")]
        tls_key: Option<PathBuf>,
        /// PEM CA: require client certificates it signed (mTLS).
        #[arg(long, env = "AGENTD_CLIENT_CA", requires = "tls_cert")]
        client_ca: Option<PathBuf>,
        #[command(flatten)]
        options: InstallOptions,
    },
    /// Run a whole install in one process: a one-node shard, its executor
    /// and the API on one port (`serve.rs`).
    Serve {
        /// Where the install keeps its state.
        #[arg(long, env = "AGENTD_DATA", default_value = ".agentd")]
        data: PathBuf,
        #[arg(long, env = "AGENTD_LISTEN", default_value = "127.0.0.1:7700")]
        listen: SocketAddr,
        /// Localhost only, no auth: for development.
        #[arg(long)]
        dev: bool,
        /// Turns run at once.
        #[arg(long, env = "AGENTD_SLOTS", default_value = "64")]
        slots: usize,
        #[arg(long, env = "AGENTD_MEMORY_BUDGET_MB", default_value = "1024")]
        memory_budget_mb: u64,
        /// Named MCP service root: `--service catalog=https://example.com`.
        #[arg(long = "service", value_name = "NAME=URL")]
        services: Vec<String>,
        /// Discover per-turn MCP servers through an operator's NAME=URL capability.
        #[arg(long, env = "AGENTD_TURN_MCP", value_name = "NAME=URL")]
        turn_mcp: Option<crate::turn_mcp::McpServiceHook>,
        /// Resolve typed credentials through an operator's NAME=URL capability.
        #[arg(long, env = "AGENTD_CREDENTIAL_MCP", value_name = "NAME=URL")]
        credential_mcp: Option<crate::turn_mcp::McpServiceHook>,
        /// PEM certificate chain and key: serve TLS.
        #[arg(long, env = "AGENTD_TLS_CERT", requires = "tls_key")]
        tls_cert: Option<PathBuf>,
        #[arg(long, env = "AGENTD_TLS_KEY", requires = "tls_cert")]
        tls_key: Option<PathBuf>,
        /// PEM CA: require client certificates it signed (mTLS).
        #[arg(long, env = "AGENTD_CLIENT_CA", requires = "tls_cert")]
        client_ca: Option<PathBuf>,
        #[command(flatten)]
        options: InstallOptions,
    },
    /// Transfer install ownership or recover it with the private fleet credential.
    #[command(subcommand)]
    Controller(crate::controller::Controller),
    /// Push every agent file in a folder to an install (`push.rs`).
    Push {
        /// A folder of agent definitions, one `.json` or `.yaml` per agent.
        dir: PathBuf,
        #[arg(long, env = "AGENTD_URL", default_value = "http://127.0.0.1:7700")]
        url: String,
        #[arg(long, env = "AGENTD_API_KEY")]
        api_key: Option<String>,
        /// Delete the install's agents that have no file.
        #[arg(long)]
        prune: bool,
    },
    /// Create a session for a pushed agent and run one prompt.
    Run {
        /// A previously pushed agent id.
        agent: String,
        /// Prompt text, or `-` to read all of standard input.
        prompt: String,
        #[command(flatten)]
        client: crate::run_chat::ClientOptions,
    },
    /// Create a session for a pushed agent and chat until EOF.
    Chat {
        /// A previously pushed agent id.
        agent: String,
        #[command(flatten)]
        client: crate::run_chat::ClientOptions,
    },
    /// Run agentd in a Kubernetes cluster with its Helm chart (`k8s.rs`).
    #[command(subcommand)]
    K8s(crate::k8s::K8sCommand),
}

/// What an install is configured with, wherever it runs.
#[derive(clap::Args, Clone)]
struct InstallOptions {
    /// The object store for history, restore points and the stream
    /// (`serve`: `<data>/store` when unset).
    #[arg(long = "install-store", env = "AGENTD_STORE")]
    store: Option<String>,
    /// Let pushed secrets come from the executor's environment, and push
    /// provider keys found there. On `serve --dev`, enabled by default;
    /// `--env-secrets=false` disables it.
    #[arg(
        long,
        env = "AGENTD_ENV_SECRETS",
        num_args = 0..=1,
        default_missing_value = "true"
    )]
    env_secrets: Option<bool>,
    /// Let pushed secrets use the operator-configured resolver.
    #[arg(long, env = "AGENTD_ALLOW_SECRET_RESOLVER")]
    allow_secret_resolver: bool,
    /// A file of API keys, `id:secret` per line (also `AGENTD_API_KEYS`).
    #[arg(long, env = "AGENTD_API_KEYS_FILE")]
    api_keys_file: Option<PathBuf>,
}

impl InstallOptions {
    fn env_secrets(&self, dev: bool) -> bool {
        self.env_secrets.unwrap_or(dev)
    }

    /// An empty variable (Compose's `${X:-}`) means unset.
    fn normalized(mut self) -> Self {
        self.store = self.store.filter(|s| !s.is_empty());
        self.api_keys_file = self.api_keys_file.filter(|p| !p.as_os_str().is_empty());
        self
    }

    fn auth(&self, dev: bool) -> anyhow::Result<crate::install_auth::Auth> {
        if dev {
            return Ok(crate::install_auth::Auth::open());
        }
        let mut auth = crate::install_auth::Auth::default();
        if let Ok(keys) = std::env::var("AGENTD_API_KEYS") {
            auth = auth.with_keys(&keys)?;
        }
        if let Some(file) = &self.api_keys_file {
            auth = auth.with_keys(&std::fs::read_to_string(file)?)?;
        }
        if let Ok(url) = std::env::var("AGENTD_JWKS_URL")
            && !url.is_empty()
        {
            auth = auth.with_jwks(url);
        }
        Ok(auth)
    }
}

/// A hosted shard must not expose `/dp/v1` or org routes with missing
/// credentials. Standalone `serve` supplies its own link token and auth; an
/// HA install uses its authenticated install gateway in place of a JWKS.
// THREAT[TM-AUTH-042]: require the fleet link in both modes and a JWKS for
// externally hosted org tokens.
fn require_hosted_security(
    token: Option<&str>,
    jwks_url: Option<&str>,
    data_plane: Option<&str>,
    install: bool,
) -> anyhow::Result<()> {
    anyhow::ensure!(
        token.is_some_and(|value| !value.trim().is_empty()),
        "a hosted node needs AGENTD_DP_TOKEN"
    );
    if !install {
        anyhow::ensure!(
            jwks_url.is_some_and(|value| !value.trim().is_empty()),
            "a hosted node needs AGENTD_JWKS_URL"
        );
    }
    require_data_plane(data_plane)
}

fn require_data_plane(data_plane: Option<&str>) -> anyhow::Result<()> {
    anyhow::ensure!(
        data_plane.is_some_and(|value| !crate::org_token::data_plane_ids(value).is_empty()),
        "a hosted data plane needs AGENTD_DATA_PLANE"
    );
    Ok(())
}

fn require_install_link(token: Option<&str>) -> anyhow::Result<()> {
    anyhow::ensure!(
        token.is_some_and(|value| !value.trim().is_empty()),
        "an install gateway needs AGENTD_DP_TOKEN for shard and control-plane requests"
    );
    Ok(())
}

fn require_shard_listener_token(
    listen: SocketAddr,
    token: &crate::node_control::LinkToken,
) -> anyhow::Result<()> {
    anyhow::ensure!(
        listen.ip().is_loopback() || token.is_some(),
        "a non-loopback shard listener needs AGENTD_DP_TOKEN"
    );
    Ok(())
}

#[derive(Subcommand)]
enum Inspect {
    /// Every shard: leader, shipping, snapshot age, load, and each node's lag.
    Shards,
    /// One session: its directory entry, its shard, its claim and its last
    /// events.
    Session { id: String },
    /// Sessions part way through a move, with the directory's view of each.
    Moves,
}

/// The trailing `-N` of `HOSTNAME`: a StatefulSet pod's ordinal, which
/// names its node (decision: no shell in the image to compute it).
fn hostname_ordinal() -> anyhow::Result<u64> {
    let host = std::env::var("HOSTNAME")
        .map_err(|_| anyhow::anyhow!("no id given and HOSTNAME is unset"))?;
    ordinal(&host)
        .ok_or_else(|| anyhow::anyhow!("no id given and HOSTNAME {host:?} ends in no ordinal"))
}

fn ordinal(host: &str) -> Option<u64> {
    host.rsplit_once('-')?.1.parse().ok()
}

fn parse_services(specs: &[String]) -> anyhow::Result<BTreeMap<String, String>> {
    let mut services = BTreeMap::new();
    for spec in specs {
        let (name, root) = spec
            .split_once('=')
            .ok_or_else(|| anyhow::anyhow!("--service must be NAME=URL"))?;
        anyhow::ensure!(
            !name.is_empty()
                && name.len() <= 64
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-'),
            "invalid service name: {name}"
        );
        let parsed = reqwest::Url::parse(root)?;
        anyhow::ensure!(
            matches!(parsed.scheme(), "http" | "https")
                && parsed.host().is_some()
                && parsed.username().is_empty()
                && parsed.password().is_none()
                && parsed.query().is_none()
                && parsed.fragment().is_none(),
            "--service {name} needs an HTTP(S) root without credentials, query, or fragment"
        );
        anyhow::ensure!(
            services
                .insert(name.to_owned(), root.trim_end_matches('/').to_owned())
                .is_none(),
            "duplicate --service {name}"
        );
    }
    Ok(services)
}

pub fn init_tracing() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info,openraft=warn".into()),
        )
        .try_init();
}

/// Parse the command line and run until stopped.
pub async fn run(host: impl Host) -> anyhow::Result<()> {
    run_from(host, std::env::args_os()).await
}

/// [`run`] with the command line given, the program name first: a binary
/// that carries agentd as one of its subcommands (`everruns-server agentd
/// node ...`) passes what follows its own subcommand.
pub async fn run_from<I, T>(host: impl Host, args: I) -> anyhow::Result<()>
where
    I: IntoIterator<Item = T>,
    T: Into<std::ffi::OsString> + Clone,
{
    init_tracing();
    let host: Arc<dyn Host> = Arc::new(host);
    // Decision: the control plane this data plane is linked to serves its
    // injected capabilities and its sessions' Memory; it is often on an
    // internal address (a cluster service, `127.0.0.1` locally), which the
    // MCP client refuses for any other server. Every mode reads it, since
    // nodes and executors both run turns.
    if let Ok(control_plane) = std::env::var("AGENTD_CONTROL_PLANE")
        && !control_plane.is_empty()
    {
        everruns_core::mcp::trust_controller_origin(&control_plane);
    }
    // Any mode may be part of an install: executors then look up a group's
    // secrets in the install's too, and read environment-sourced ones when
    // the install allows them.
    let truthy = |name: &str| {
        std::env::var(name).is_ok_and(|v| matches!(v.as_str(), "1" | "true" | "yes" | "on"))
    };
    if truthy("AGENTD_ENV_SECRETS") {
        crate::secret_sources::allow_env(true);
    }
    if truthy("AGENTD_ALLOW_SECRET_RESOLVER") {
        crate::secret_sources::allow_resolver(true);
    }
    let cli = Cli::parse_from(args);
    let host: Arc<dyn Host> = if let Some(path) = cli.capability_catalog {
        Arc::new(crate::capability_catalog::CatalogHost {
            inner: host,
            catalog: crate::capability_catalog::load(&path)?,
        })
    } else {
        host
    };
    match cli.command {
        Mode::Node {
            topology,
            shard,
            node,
            data,
            store,
            memory_budget_mb,
            memory_limit_mb,
            raft_port_offset,
            unload_idle_secs,
            max_turns_per_node,
            pressure_turns,
            snapshot_every,
            keep_log,
            join,
            listen,
            executor_cap,
            control_plane,
            services,
            install,
        } => {
            if let Some(url) = control_plane.as_deref() {
                anyhow::ensure!(
                    !url.trim().is_empty(),
                    "AGENTD_CONTROL_PLANE must not be empty"
                );
                require_hosted_security(
                    crate::node_control::link_token().as_deref(),
                    std::env::var("AGENTD_JWKS_URL").ok().as_deref(),
                    std::env::var("AGENTD_DATA_PLANE").ok().as_deref(),
                    install,
                )?;
            }
            if install {
                require_install_link(crate::node_control::link_token().as_deref())?;
            }
            let node = match node {
                Some(node) => node,
                None => hostname_ordinal()? + 1,
            };
            let source = TopologySource::File(topology);
            let seeded = source.read()?.shards.get(&shard).cloned();
            let members = match (&seeded, join) {
                (Some(members), false) => members.clone(),
                (None, false) => anyhow::bail!("shard {shard} not in topology (use --join)"),
                (_, true) => Default::default(),
            };
            let addr = listen
                .or_else(|| seeded.and_then(|m| m.get(&node).cloned()))
                .ok_or_else(|| anyhow::anyhow!("node {node}: no address (use --listen)"))?;
            let cfg = NodeConfig {
                shard,
                node_id: node,
                members,
                data_dir: data,
                store: crate::store::Store::open(&store)?,
                memory_budget: memory_budget_mb * 1024 * 1024,
                memory_limit: memory_limit_mb << 20,
                raft_port_offset,
                unload_idle: (unload_idle_secs > 0).then(|| Duration::from_secs(unload_idle_secs)),
                max_turns_per_node,
                pressure_turns,
                snapshot_every,
                keep_log,
                executors: if executor_cap == 0 {
                    crate::node::ExecutorMode::InNode
                } else {
                    crate::node::ExecutorMode::Pull {
                        max_running: executor_cap,
                    }
                },
                control_plane: if install {
                    // The node is its shard's control plane: its feed goes
                    // to its own listener (`serve::install_on_node`).
                    let addr: SocketAddr = addr.parse()?;
                    let mut cp = crate::node_control::ControlPlane::new(format!(
                        "http://127.0.0.1:{}",
                        addr.port()
                    ));
                    cp.controller = control_plane.clone();
                    Some(cp)
                } else {
                    control_plane.map(crate::node_control::ControlPlane::new)
                },
                services: parse_services(&services)?,
            };
            // A node out of memory restarts itself (`pressure`, level 4).
            crate::pressure::enable_restart();
            tokio::select! {
                biased;
                () = crate::pressure::fence_requested() => {
                    std::process::exit(crate::pressure::FENCE_EXIT)
                }
                () = crate::pressure::restart_requested() => {
                    std::process::exit(crate::memwatch::RESTART_EXIT)
                }
                served = async {
                    if install {
                        let store = cfg.store.clone();
                        let listener = bind_retrying(addr.parse()?).await?;
                        serve_node_with(cfg, host, source, listener, join, move |gateway| {
                            crate::serve::install_on_node(gateway, store)
                        })
                        .await
                    } else {
                        serve_node(cfg, host, source, addr.parse()?, join).await
                    }
                } => served,
            }
        }
        Mode::Executor {
            topology,
            id,
            store,
            slots,
            mirror_sessions,
            cache_mb,
            listen,
            memory_limit_mb,
            services,
            turn_mcp,
            credential_mcp,
            quarantine,
        } => {
            let id = match id {
                Some(id) => id,
                None => (1 << 32) + hostname_ordinal()?,
            };
            let cfg = crate::executor::ExecutorConfig {
                id,
                topology: TopologySource::File(topology),
                store: crate::store::Store::open(&store)?.with_cache(cache_mb << 20),
                slots,
                mirror_sessions,
                pull_wait: Duration::from_secs(1),
                memory_limit: memory_limit_mb << 20,
                control_plane: std::env::var("AGENTD_CONTROL_PLANE")
                    .ok()
                    .filter(|url| !url.is_empty()),
                services: parse_services(&services)?,
                turn_mcp,
                credential_mcp,
                link_token: crate::node_control::link_token(),
                quarantine,
            };
            serve_executor(cfg, host, listen).await
        }
        Mode::Fsd {
            topology,
            store,
            listen,
        } => {
            let gateway = Gateway::new(TopologySource::File(topology));
            gateway.set_capability_registry(host.capability_registry());
            gateway.set_capability_catalog(host.capability_catalog());
            let store = crate::store::Store::open(&store)?.with_cache(64 << 20);
            let fsd = crate::fsd::Fsd::new(gateway, store);
            let app = fsd
                .router()
                .route("/health", axum::routing::get(|| async { "ok" }));
            let listener = tokio::net::TcpListener::bind(listen).await?;
            tracing::info!(%listen, "fsd listening");
            axum::serve(listener, app.into_make_service()).await?;
            Ok(())
        }
        Mode::Restore {
            single_node_data,
            topology,
            shard,
            store,
            nodes,
            at,
            incarnation,
            survivor,
            dry_run,
        } => {
            let store = crate::store::Store::open(&store)?;
            let (source, shard, local) = match (single_node_data, topology, shard) {
                (Some(data), None, None) => (
                    crate::single_node::recovery_seed(&data, dry_run)?,
                    0,
                    BTreeMap::from([(1, data.join("node"))]),
                ),
                (None, Some(path), Some(shard)) => (
                    TopologySource::File(path),
                    shard,
                    nodes.into_iter().collect(),
                ),
                _ => anyhow::bail!("give --single-node-data or both --topology and --shard"),
            };
            let report = restore(
                &store,
                &source,
                shard,
                &local,
                RestorePoint {
                    at,
                    survivor,
                    incarnation,
                },
                dry_run,
            )
            .await?;
            println!("{}", serde_json::to_string_pretty(&report)?);
            Ok(())
        }
        Mode::RestoreOrg {
            topology,
            store,
            org,
            at,
        } => {
            let store = crate::store::Store::open(&store)?;
            let gateway = Gateway::new(TopologySource::File(topology));
            gateway.set_capability_registry(host.capability_registry());
            gateway.set_capability_catalog(host.capability_catalog());
            gateway.refresh_registry().await;
            let report = crate::restore::restore_org(&store, &gateway, &org, at).await?;
            println!("{}", serde_json::to_string_pretty(&report)?);
            Ok(())
        }
        Mode::Inspect {
            topology,
            url,
            api_key,
            json,
            what,
        } => match (topology, url) {
            (Some(topology), None) => inspect(Topology::load(&topology)?, json, what).await,
            (None, Some(url)) => inspect_url(&url, api_key.as_deref(), json, what).await,
            _ => anyhow::bail!("give --topology or --url"),
        },
        Mode::Controller(command) => crate::controller::run(command).await,
        Mode::Usage => {
            println!("{}", serde_json::to_string(&crate::container::read())?);
            Ok(())
        }
        Mode::StoreCheck { store } => {
            let checks = crate::store_check::run(&store).await?;
            println!("{}", serde_json::to_string_pretty(&checks)?);
            let failed: Vec<&str> = checks.iter().filter(|c| !c.ok).map(|c| c.name).collect();
            if !failed.is_empty() {
                anyhow::bail!("store checks failed: {}", failed.join(", "));
            }
            Ok(())
        }
        Mode::Repack {
            store,
            dry_run,
            delete_originals,
        } => {
            let store = crate::store::Store::open(&store)?;
            let options = crate::repack::Options {
                dry_run,
                delete_originals,
            };
            let prompts = crate::repack::prompts(&store, options).await?;
            let feed = crate::repack::feed(&store, options).await?;
            let report = serde_json::json!({ "prompts": prompts, "feed": feed });
            println!("{}", serde_json::to_string_pretty(&report)?);
            Ok(())
        }
        Mode::Gateway {
            topology,
            listen,
            install,
            tls_cert,
            tls_key,
            client_ca,
            options,
        } => {
            let tls = match (tls_cert, tls_key) {
                (Some(cert), Some(key)) => Some(crate::install_tls::TlsFiles {
                    cert,
                    key,
                    client_ca,
                }),
                _ => None,
            };
            if install {
                require_install_link(crate::node_control::link_token().as_deref())?;
            }
            let gateway = Gateway::new(TopologySource::File(topology));
            gateway.set_capability_registry(host.capability_registry());
            gateway.set_capability_catalog(host.capability_catalog());
            let mut app = crate::gateway::router(gateway.clone());
            if install {
                app = install_gateway(&gateway, &options, tls.as_ref())?;
            }
            let listener = tokio::net::TcpListener::bind(listen).await?;
            tracing::info!(%listen, install, tls = tls.is_some(), "gateway listening");
            match tls {
                Some(files) => crate::install_tls::serve(listener, app, &files).await?,
                None => axum::serve(listener, app.into_make_service()).await?,
            }
            Ok(())
        }
        Mode::Serve {
            data,
            listen,
            dev,
            slots,
            memory_budget_mb,
            services,
            turn_mcp,
            credential_mcp,
            tls_cert,
            tls_key,
            client_ca,
            options,
        } => {
            let options = options.normalized();
            let tls = match (tls_cert, tls_key) {
                (Some(cert), Some(key)) => Some(crate::install_tls::TlsFiles {
                    cert,
                    key,
                    client_ca,
                }),
                _ => None,
            };
            let scheme = if tls.is_some() { "https" } else { "http" };
            let cfg = crate::serve::ServeConfig {
                data,
                listen,
                store: options.store.clone(),
                dev,
                env_secrets: options.env_secrets(dev),
                allow_secret_resolver: options.allow_secret_resolver,
                auth: options.auth(dev)?,
                slots,
                memory_budget_mb,
                services: parse_services(&services)?,
                turn_mcp,
                credential_mcp,
                tls,
            };
            let mut served = crate::serve::start(cfg, host).await?;
            println!("agentd serving on {scheme}://{}", served.addr);
            // SIGTERM too: in a container agentd is PID 1, which ignores a
            // signal it has no handler for, so `docker stop` would wait out
            // its grace period.
            let mut term =
                tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
            tokio::select! {
                result = served.wait() => return result,
                _ = tokio::signal::ctrl_c() => {},
                _ = term.recv() => {},
            };
            served.shutdown().await;
            Ok(())
        }
        Mode::Push {
            dir,
            url,
            api_key,
            prune,
        } => {
            let pushed = crate::push::push(&url, api_key.as_deref(), &dir, prune).await?;
            for p in &pushed {
                println!("{:<10} {} (revision {})", p.outcome, p.id, p.revision);
            }
            Ok(())
        }
        Mode::Run {
            agent,
            prompt,
            client,
        } => crate::run_chat::run(&agent, &prompt, client).await,
        Mode::Chat { agent, client } => crate::run_chat::chat(&agent, client).await,
        // Blocking: it only waits on kubectl and helm.
        Mode::K8s(command) => tokio::task::spawn_blocking(move || crate::k8s::run(command)).await?,
    }
}

/// A gateway that serves an install (`gateway --install`): the push API
/// and the stream behind the install's auth, and the shards' control plane
/// behind the link's token (`AGENTD_DP_TOKEN`, which the nodes send).
fn install_gateway(
    gateway: &Arc<Gateway>,
    options: &InstallOptions,
    tls: Option<&crate::install_tls::TlsFiles>,
) -> anyhow::Result<axum::Router> {
    let options = &options.clone().normalized();
    let dp_key = crate::executor::data_plane_key()?
        .ok_or_else(|| anyhow::anyhow!("an install's gateway needs AGENTD_DP_KEY"))?;
    let auth = options.auth(false)?;
    anyhow::ensure!(
        auth.has_credentials() || tls.is_some_and(|files| files.client_ca.is_some()),
        "an install needs credentials: AGENTD_API_KEYS, --api-keys-file, AGENTD_JWKS_URL or --client-ca"
    );
    let store = options
        .store
        .as_deref()
        .map(crate::store::Store::open)
        .transpose()?;
    crate::secret_sources::allow_env(options.env_secrets(false));
    crate::secret_sources::allow_resolver(options.allow_secret_resolver);
    let install =
        crate::install::Install::new(crate::install::INSTALL, dp_key, store.clone(), auth.clone());
    gateway.set_install(install.clone());
    if let Some(store) = store.clone() {
        tokio::spawn(crate::install_stream::trim_loop(gateway.clone(), store));
    }
    // As `serve` does: the install's own group, and the environment's
    // provider keys with --env-secrets. Every gateway runs it; both steps
    // are idempotent.
    tokio::spawn(crate::serve::bootstrap(
        gateway.clone(),
        install,
        options.env_secrets(false),
    ));
    let token = crate::node_control::link_token().map(Arc::from);
    let app = crate::gateway::router(gateway.clone())
        // Open, like `serve`'s: probes and `agentd k8s up` read it.
        .route("/health", axum::routing::get(|| async { "ok" }))
        .layer(axum::middleware::from_fn_with_state(
            auth,
            crate::install_auth::check,
        ))
        .merge(crate::install_stream::control_plane(gateway.clone()).layer(
            axum::middleware::from_fn_with_state(token, crate::node_control::require_link_token),
        ));
    // As `serve` does: the file service, which checks its own per-sandbox
    // tokens, so sandboxes mount from the install's public address.
    Ok(match store {
        Some(store) => app.merge(crate::fsd::Fsd::new(gateway.clone(), store).router()),
        None => app,
    })
}

/// What the `restore` command restores from.
struct RestorePoint {
    at: Option<i64>,
    survivor: Option<PathBuf>,
    incarnation: Option<u64>,
}

/// The `restore` command: a dry run, a rebuild, or seeding nodes of a
/// rebuilt incarnation.
async fn restore(
    store: &crate::store::Store,
    topology: &TopologySource,
    shard: ShardId,
    local: &std::collections::BTreeMap<NodeId, PathBuf>,
    point: RestorePoint,
    dry_run: bool,
) -> anyhow::Result<serde_json::Value> {
    let RestorePoint {
        at,
        survivor,
        incarnation,
    } = point;
    if dry_run {
        let found = match &survivor {
            Some(dir) => crate::restore::with_survivor(store, shard, dir).await?,
            None => crate::restore::state_at(store, shard, at).await?,
        };
        return Ok(serde_json::json!({
            "shard": shard,
            "from": found.from.map(|c| serde_json::json!({ "incarnation": c.inc, "index": c.index })),
            "last_index": found.last,
            "clock_ms": found.state.clock_ms,
            "sessions": found.state.sessions.len(),
            "replayed": found.replayed,
            "from_survivor": found.from_survivor,
        }));
    }
    if local.is_empty() {
        anyhow::bail!("name the nodes on this machine with --node <id>=<dir>");
    }
    if let Some(incarnation) = incarnation {
        let mut seeded = serde_json::Map::new();
        for (node, dir) in local {
            let index = crate::restore::seed(store, shard, incarnation, *node, dir).await?;
            seeded.insert(node.to_string(), index.into());
        }
        return Ok(
            serde_json::json!({ "shard": shard, "incarnation": incarnation, "seeded": seeded }),
        );
    }
    let members = topology
        .read()?
        .shards
        .get(&shard)
        .cloned()
        .ok_or_else(|| anyhow::anyhow!("shard {shard} not in topology"))?;
    let rebuilt =
        crate::restore::rebuild(store, shard, &members, local, at, survivor.as_deref()).await?;
    Ok(serde_json::to_value(rebuilt)?)
}

fn parse_node_dir(value: &str) -> Result<(NodeId, PathBuf), String> {
    let (node, dir) = value
        .split_once('=')
        .ok_or_else(|| format!("expected <node>=<dir>, got {value}"))?;
    let node = node.parse().map_err(|e| format!("node id {node}: {e}"))?;
    Ok((node, PathBuf::from(dir)))
}

fn parse_at(value: &str) -> Result<i64, String> {
    value.parse::<i64>().or_else(|_| {
        chrono::DateTime::parse_from_rfc3339(value)
            .map(|t| t.timestamp_millis())
            .map_err(|e| format!("{value}: neither Unix milliseconds nor RFC 3339 ({e})"))
    })
}

/// Start a node and serve its API and the gateway API on `listen`.
pub async fn serve_node(
    cfg: NodeConfig,
    host: Arc<dyn Host>,
    topology: TopologySource,
    listen: SocketAddr,
    join: bool,
) -> anyhow::Result<()> {
    let listener = bind_retrying(listen).await?;
    serve_node_on(cfg, host, topology, listener, join).await
}

/// How long a starting node waits for its port to come free.
const BIND_WAIT: Duration = Duration::from_secs(30);

/// Bind `addr`, waiting up to [`BIND_WAIT`] while it is still in use.
///
/// Decision: a node killed with SIGKILL holds its sockets until the kernel
/// finishes the call it was in (an fsync under load can take seconds), and
/// one started again at once found its port taken and exited: the hour
/// soak lost a node of its shard that way for good (Mac mini, 2026-11-25),
/// and the shard, left with two, stalled. Kubernetes restarts a container
/// that exits, but with a growing backoff; waiting here costs nothing.
async fn bind_retrying(addr: SocketAddr) -> anyhow::Result<tokio::net::TcpListener> {
    let started = std::time::Instant::now();
    loop {
        match tokio::net::TcpListener::bind(addr).await {
            Ok(listener) => return Ok(listener),
            Err(error)
                if error.kind() == std::io::ErrorKind::AddrInUse
                    && started.elapsed() < BIND_WAIT =>
            {
                tracing::warn!(%addr, "port still in use; waiting for it");
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
            Err(error) => return Err(error.into()),
        }
    }
}

/// [`serve_node`] on a listener the caller already bound, so a caller that
/// must know the address first (a test fleet) never gives the port up.
pub async fn serve_node_on(
    cfg: NodeConfig,
    host: Arc<dyn Host>,
    topology: TopologySource,
    listener: tokio::net::TcpListener,
    join: bool,
) -> anyhow::Result<()> {
    serve_node_with(cfg, host, topology, listener, join, |_| axum::Router::new()).await
}

/// [`serve_node_on`] with `extra` routes beside the node's, built from its
/// gateway (`serve.rs` adds the install's own control plane).
pub async fn serve_node_with(
    cfg: NodeConfig,
    host: Arc<dyn Host>,
    topology: TopologySource,
    listener: tokio::net::TcpListener,
    join: bool,
    extra: impl FnOnce(Arc<Gateway>) -> axum::Router,
) -> anyhow::Result<()> {
    let gateway = Gateway::new(topology);
    serve_node_with_gateway(cfg, host, listener, join, gateway, extra).await
}

/// Node listener with the gateway owned by a standalone install. Its route
/// table deliberately excludes install push routes, even when the shared
/// gateway is already configured for the public listener.
pub(crate) async fn serve_node_with_gateway(
    cfg: NodeConfig,
    host: Arc<dyn Host>,
    listener: tokio::net::TcpListener,
    join: bool,
    gateway: Arc<Gateway>,
    extra: impl FnOnce(Arc<Gateway>) -> axum::Router,
) -> anyhow::Result<()> {
    let shard = cfg.shard;
    let id = cfg.node_id;
    let listen = listener.local_addr()?;
    require_shard_listener_token(
        listen,
        &crate::node_control::shard_link_token(cfg.control_plane.as_ref()),
    )?;
    gateway.set_capability_registry(host.capability_registry());
    gateway.set_capability_catalog(host.capability_catalog());
    let node = Node::start(cfg, host).await?;
    let shard_token = node.shard_http.token();
    if let Some(cp) = &node.cfg.control_plane {
        if let Some(key) = &cp.dp_key {
            gateway.set_dp_key(Some(key.0));
        }
        if let Some(url) = &cp.jwks_url {
            gateway.require_org_tokens(Arc::new(crate::org_token::OrgTokens::new(
                Some(url.clone()),
                Some(cp.data_plane.clone()),
            )));
        }
    }
    gateway.set_link_token(shard_token.as_ref().map(ToString::to_string));
    let _ = node.gateway.set(gateway.clone());
    let offset = node.cfg.raft_port_offset;
    let (raft_router, _raft_admission_owner) = crate::network::router(&node, shard_token.clone());
    let (raft, _raft_server) = if offset == 0 {
        (raft_router, None)
    } else {
        let raft_listen = SocketAddr::new(listen.ip(), listen.port().saturating_add(offset));
        let server = node
            .raft_threads
            .serve(raft_listener(raft_listen)?, raft_router)?;
        tracing::info!(shard, node = id, %raft_listen, "raft listening");
        (axum::Router::new(), Some(server))
    };
    let app = crate::api::router(node.clone())
        .merge(raft)
        .merge(crate::exec_api::router(node.clone()))
        .merge(crate::stream::router(node.clone()))
        .merge(crate::api_session::router(node.clone()))
        .merge(crate::api_files::router(node.clone()))
        .merge(crate::sqldb::router(node.clone()))
        .merge(crate::gateway_dp::shard_router(node.clone()))
        .merge(crate::gateway::router_without_install(gateway.clone()))
        .merge(extra(gateway))
        .layer(axum::middleware::from_fn_with_state(
            node.clone(),
            crate::catchup::guard,
        ))
        .layer(axum::middleware::from_fn_with_state(
            shard_token,
            crate::node_control::require_shard_token,
        ));
    tracing::info!(shard, node = id, %listen, "node listening");
    // Decision: serve a make-service, not the router. axum 0.8 serving a
    // `Router` rebuilds its route table (a map of every route) for each
    // connection and keeps it while the connection lives: ~280 MB on a node
    // that 7,000 streams reconnected to after a peer's kill (heap profile,
    // 2026-11-23). `into_make_service` builds it once.
    // The parent is aborted when a standalone install stops. A detached
    // server would keep its saved loopback address bound across a restart.
    let server = tokio_util::task::AbortOnDropHandle::new(tokio::spawn(async move {
        axum::serve(listener, app.into_make_service()).await
    }));
    if !join {
        // Decision: a node that can't form its shard stops serving too, so
        // it reads as down rather than as a member that never elects.
        node.bootstrap().await?;
    }
    node.spawn_loops();
    server.await??;
    Ok(())
}

/// Raft's listener on `addr`, not yet tied to any runtime. Reusing the
/// address lets a restarted node take its port back at once.
fn raft_listener(addr: SocketAddr) -> anyhow::Result<std::net::TcpListener> {
    // Bound after the API port, which waited for the old process to go
    // (`bind_retrying`); a few tries cover the Raft port freeing just after.
    let mut tries = 0;
    loop {
        let socket = if addr.is_ipv4() {
            tokio::net::TcpSocket::new_v4()?
        } else {
            tokio::net::TcpSocket::new_v6()?
        };
        socket.set_reuseaddr(true)?;
        match socket.bind(addr) {
            Ok(()) => return Ok(socket.listen(1024)?.into_std()?),
            Err(error) if error.kind() == std::io::ErrorKind::AddrInUse && tries < 40 => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(250));
            }
            Err(error) => return Err(error.into()),
        }
    }
}

/// How long a draining executor waits for its turns to hand off. Below the
/// pod's termination grace (`infra/k8s/dataplane` in the SaaS repository).
const DRAIN_LIMIT: Duration = Duration::from_secs(60);

/// Run an executor until stopped (SIGTERM drains it first).
pub async fn serve_executor(
    cfg: crate::executor::ExecutorConfig,
    host: Arc<dyn Host>,
    listen: Option<SocketAddr>,
) -> anyhow::Result<()> {
    let executor = crate::executor::Executor::start(cfg, host)?;
    executor.spawn();
    if let Some(listen) = listen {
        let app = crate::executor::router(executor.clone());
        let listener = tokio::net::TcpListener::bind(listen).await?;
        tracing::info!(%listen, "executor listening");
        tokio::spawn(async move { axum::serve(listener, app.into_make_service()).await });
    }
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    tokio::select! {
        _ = term.recv() => {}
        _ = tokio::signal::ctrl_c() => {}
        _ = executor.restart_wanted.notified() => {}
    }
    tracing::info!(running = executor.running(), "draining");
    executor.drain();
    // Decision: a drain waits a bounded time. A turn that cannot hand off
    // (its shard does not answer) would hold the process forever; leaving
    // it costs that turn one step, resumed elsewhere once its claim expires.
    let limit = tokio::time::Instant::now() + DRAIN_LIMIT;
    while executor.running() > 0 && tokio::time::Instant::now() < limit {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    if executor.running() > 0 {
        tracing::warn!(running = executor.running(), "drain limit reached; leaving");
    }
    if executor.wants_restart() {
        // A distinct code, so the restart counts as the executor's own.
        std::process::exit(crate::memwatch::RESTART_EXIT);
    }
    Ok(())
}

/// Write a topology file for `shards` shards of `nodes` nodes each on
/// localhost, ports `base + 100 * shard + node`.
pub fn local_topology(shards: u32, nodes: u64, base: u16) -> Topology {
    let mut topology = Topology {
        directory_shard: 0,
        shards: Default::default(),
    };
    for shard in 0..shards {
        let members = (1..=nodes)
            .map(|node| {
                (
                    node,
                    format!("127.0.0.1:{}", base as u64 + 100 * shard as u64 + node),
                )
            })
            .collect();
        topology.shards.insert(shard, members);
    }
    topology
}

async fn inspect(topology: Topology, json: bool, what: Inspect) -> anyhow::Result<()> {
    use crate::inspect::Target;
    let target = match what {
        Inspect::Shards => Target::Shards,
        Inspect::Session { id } => Target::Session(everruns::SessionId::parse(&id)?),
        Inspect::Moves => Target::Moves,
    };
    println!("{}", crate::inspect::output(topology, json, target).await?);
    Ok(())
}

async fn inspect_url(
    url: &str,
    api_key: Option<&str>,
    json: bool,
    what: Inspect,
) -> anyhow::Result<()> {
    let path = match what {
        Inspect::Shards => "/v1/inspect/shards".to_owned(),
        Inspect::Session { id } => {
            let session = everruns::SessionId::parse(&id)?;
            format!("/v1/inspect/session/{session}")
        }
        Inspect::Moves => "/v1/inspect/moves".to_owned(),
    };
    let url = format!("{}{}?json={json}", url.trim_end_matches('/'), path);
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(120))
        .build()?;
    let mut request = client.get(url);
    if let Some(key) = api_key {
        request = request.bearer_auth(key);
    }
    let response = request.send().await?;
    let status = response.status();
    let body = response.text().await?;
    anyhow::ensure!(status.is_success(), "inspection failed ({status}): {body}");
    println!("{body}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    use super::{
        Cli, InstallOptions, Mode, parse_services, require_data_plane, require_hosted_security,
        require_install_link, require_shard_listener_token,
    };

    #[test]
    fn service_roots_are_named_and_operator_configured() {
        let parsed = Cli::try_parse_from([
            "agentd",
            "serve",
            "--dev",
            "--service",
            "catalog=https://catalog.example/api",
        ])
        .unwrap();
        let Mode::Serve { services, .. } = parsed.command else {
            panic!("serve command");
        };
        assert_eq!(
            parse_services(&services).unwrap()["catalog"],
            "https://catalog.example/api"
        );
        for spec in [
            "missing",
            "bad name=https://example.com",
            "cp=file:///etc",
            "cp=https://user:pass@example.com",
        ] {
            assert!(parse_services(&[spec.to_owned()]).is_err(), "{spec}");
        }
    }

    #[test]
    fn restore_requires_one_layout() {
        let base = ["agentd", "restore", "--store", "memory://"];
        let one = ["--single-node-data", "/data/agentd"];
        let split = ["--topology", "cluster.json", "--shard", "0"];
        assert!(Cli::try_parse_from(base).is_err());
        assert!(Cli::try_parse_from(base.into_iter().chain(one)).is_ok());
        assert!(Cli::try_parse_from(base.into_iter().chain(split)).is_ok());
        assert!(Cli::try_parse_from(base.into_iter().chain(one).chain(split)).is_err());
        assert!(
            Cli::try_parse_from(base.into_iter().chain(one).chain(["--node", "1=/tmp"])).is_err()
        );
    }

    #[test]
    fn inspect_accepts_url_without_topology_and_rejects_both() {
        let parsed = Cli::try_parse_from([
            "agentd",
            "inspect",
            "--url",
            "https://agentd.example.com",
            "shards",
        ])
        .unwrap();
        assert!(matches!(parsed.command, Mode::Inspect { url: Some(_), .. }));
        assert!(
            Cli::try_parse_from([
                "agentd",
                "inspect",
                "--url",
                "https://agentd.example.com",
                "--topology",
                "cluster.json",
                "shards",
            ])
            .is_err()
        );
    }

    #[test]
    fn hosted_modes_refuse_missing_link_and_org_token_configuration() {
        assert!(require_hosted_security(None, Some("https://keys"), Some("dp-a"), false).is_err());
        assert!(require_hosted_security(Some("token"), None, Some("dp-a"), false).is_err());
        assert!(require_hosted_security(Some("token"), Some("https://keys"), None, false).is_err());
        assert!(
            require_hosted_security(Some("token"), Some("https://keys"), Some(", "), false)
                .is_err()
        );
        assert!(
            require_hosted_security(Some("token"), Some("https://keys"), Some("dp-a,old"), false)
                .is_ok()
        );
        // An HA standalone install authenticates at its install gateway; its
        // shard still needs the fleet link and data-plane identity.
        assert!(require_hosted_security(Some("token"), None, Some("agentd"), true).is_ok());
        assert!(require_hosted_security(None, None, Some("agentd"), true).is_err());
        assert!(require_hosted_security(Some("token"), None, None, true).is_err());
        assert!(require_data_plane(None).is_err());
        assert!(require_data_plane(Some("dp-a")).is_ok());
        assert!(require_install_link(None).is_err());
        assert!(require_install_link(Some("token")).is_ok());
        assert!(require_install_link(Some(" ")).is_err());
    }

    #[test]
    fn non_loopback_shard_listener_requires_a_token() {
        assert!(require_shard_listener_token("127.0.0.1:7001".parse().unwrap(), &None).is_ok());
        assert!(require_shard_listener_token("0.0.0.0:7001".parse().unwrap(), &None).is_err());
        assert!(
            require_shard_listener_token(
                "0.0.0.0:7001".parse().unwrap(),
                &Some(std::sync::Arc::from("token")),
            )
            .is_ok()
        );
    }

    #[test]
    fn dev_environment_providers_default_on_but_can_be_disabled() {
        let options = InstallOptions {
            store: None,
            env_secrets: None,
            allow_secret_resolver: false,
            api_keys_file: None,
        };
        assert!(options.env_secrets(true));
        assert!(!options.env_secrets(false));

        let cli = Cli::try_parse_from(["agentd", "serve", "--dev", "--env-secrets=false"]).unwrap();
        let Mode::Serve { dev, options, .. } = cli.command else {
            panic!("expected serve command");
        };
        assert!(!options.env_secrets(dev));

        let cli = Cli::try_parse_from(["agentd", "serve", "--env-secrets"]).unwrap();
        let Mode::Serve { dev, options, .. } = cli.command else {
            panic!("expected serve command");
        };
        assert!(options.env_secrets(dev));
    }

    #[test]
    fn a_statefulset_pod_names_its_ordinal() {
        assert_eq!(super::ordinal("shard0-2"), Some(2));
        assert_eq!(super::ordinal("executors-17"), Some(17));
        assert_eq!(super::ordinal("shard0"), None);
        assert_eq!(super::ordinal("shard0-x"), None);
    }
}

#[cfg(test)]
#[path = "cli_turn_mcp_tests.rs"]
mod turn_mcp_tests;

#[cfg(test)]
#[path = "cli_controller_tests.rs"]
mod controller_tests;
