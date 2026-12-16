// Everruns API server
// Decision: Uses ServerAppBuilder for composable server setup

use clap::Parser;

use anyhow::Result;
use everruns_core::host::observability::{TelemetryConfig, init_telemetry};
use everruns_server::ServerAppBuilder;
use everruns_server::auth;
use everruns_server::server::ServerConfig;
use std::sync::Arc;

// Decision: jemalloc with a background thread purging freed pages after a
// second, the allocator agentd was measured with (crates/agentd-testkit
// src/bin/testnode.rs). This binary runs every role, the data plane's shard
// nodes and executors included (`everruns-server agentd ...`), and those hold
// far less memory under jemalloc than under mimalloc or glibc malloc. Like
// mimalloc before it, it is a sharded allocator, which a high-concurrency
// Tokio API server wants too. Defined here (the bin crate root) so it applies
// only to this binary, not to library crates.
#[global_allocator]
static GLOBAL: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;

/// jemalloc's options (a C string; `_RJEM_MALLOC_CONF` overrides them).
#[allow(non_upper_case_globals)]
#[unsafe(export_name = "_rjem_malloc_conf")]
pub static malloc_conf: Option<&u8> =
    Some(&b"background_thread:true,dirty_decay_ms:1000,muzzy_decay_ms:0\0"[0]);

/// CLI arguments for everruns-server
#[derive(Parser)]
#[command(name = "everruns-server", about = "Everruns API server")]
struct Args {
    /// Disable automatic database migrations on startup
    #[arg(long)]
    no_migrations: bool,

    /// Probe GET /health on HTTP_ADDR and exit 0 when healthy (for container healthchecks)
    #[arg(long)]
    health_check: bool,

    /// Run the system doctor against this environment's services, print the
    /// report and exit: 1 when a check is a problem, 0 otherwise
    #[arg(long)]
    doctor: bool,

    /// With --doctor, print the report as JSON
    #[arg(long, requires = "doctor")]
    json: bool,

    #[command(subcommand)]
    command: Option<Command>,
}

// Decision: one server binary for every role. The data plane's roles and
// the operator tools are subcommands, not binaries of their own: each extra
// binary linked the same crates under other features, which compiled them
// again in every image build (knowledge/project/release-process.md).
#[derive(clap::Subcommand)]
enum Command {
    /// Run all of Everruns in this one process: the API, a data plane,
    /// the console and (unless DATABASE_URL is set) PostgreSQL, on one port.
    AllInOne(everruns_server::all_in_one::AllInOneArgs),
    /// Run a data plane role with the Everruns product capabilities:
    /// `node`, `executor`, `fsd`, `serve`, the restore tools (see
    /// `agentd --help`), or `edge`, the platform API router.
    #[command(disable_help_flag = true)]
    Agentd {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true, num_args = 0..)]
        args: Vec<std::ffi::OsString>,
    },
    /// Operate data planes: register one, put an org on it, move sessions,
    /// restore steps. Needs DATABASE_URL (`dataplane help`).
    #[command(disable_help_flag = true)]
    Dataplane {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true, num_args = 0..)]
        args: Vec<String>,
    },
    /// Migrate DATABASE_URL to the current schema, as startup does, including
    /// adopting the migration baseline (plain `sqlx migrate run` cannot).
    Migrate,
    /// Re-encrypt secrets after a key rotation (`reencrypt-secrets --help`).
    #[command(disable_help_flag = true)]
    ReencryptSecrets {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true, num_args = 0..)]
        args: Vec<String>,
    },
}

fn main() -> Result<()> {
    let args = Args::parse();
    // Decision: the all-in-one mode writes its environment before the
    // runtime's threads exist (`all_in_one::prepare`), so the runtime is
    // built here rather than by `#[tokio::main]`.
    let all_in_one = match &args.command {
        Some(Command::AllInOne(options)) => {
            Some(everruns_server::all_in_one::prepare(options.clone())?)
        }
        _ => None,
    };
    // The server's startup futures are deep: run on the main thread under
    // `#[tokio::main]` they had its 8 MiB stack, but spawned onto a worker
    // (all-in-one mode) they overflow tokio's 2 MiB default on arm64 macOS.
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_stack_size(8 * 1024 * 1024)
        .build()?
        .block_on(run(args, all_in_one))
}

async fn run(args: Args, all_in_one: Option<everruns_server::all_in_one::Prepared>) -> Result<()> {
    match args.command {
        Some(Command::Agentd { args }) => {
            return everruns_server::all_in_one::run_agentd(args).await;
        }
        Some(Command::Dataplane { args }) => {
            return everruns_server::domains::data_plane::operator_cli::run(args).await;
        }
        Some(Command::Migrate) => return migrate().await,
        Some(Command::ReencryptSecrets { args }) => {
            return everruns_server::storage::encryption_rotation::cli::run(args).await;
        }
        _ => {}
    }
    if args.health_check {
        let addr = ServerConfig::from_env().addr;
        match everruns_server::health_probe::probe(&addr, std::time::Duration::from_secs(3)) {
            Ok(()) => std::process::exit(0),
            Err(err) => {
                eprintln!("health check failed: {err}");
                std::process::exit(1);
            }
        }
    }

    if args.doctor {
        use everruns_server::domains::system::doctor::preflight;
        let report = preflight::run().await?;
        if args.json {
            println!("{}", serde_json::to_string_pretty(&report)?);
        } else {
            print!("{}", preflight::render(&report));
        }
        std::process::exit(preflight::exit_code(&report));
    }

    // Initialize telemetry (guard must stay alive for the lifetime of the application)
    let mut telemetry_config = TelemetryConfig::from_env();
    if telemetry_config.service_name == "everruns" {
        telemetry_config.service_name = "everruns-server".to_string();
    }
    if telemetry_config.log_filter.is_none() {
        // All-in-one prints its sign-in to a person's terminal; request logs
        // at debug would bury it.
        telemetry_config.log_filter = Some(if all_in_one.is_some() {
            "info,openraft=warn".to_string()
        } else {
            "everruns_api=debug,tower_http=debug".to_string()
        });
    }
    telemetry_config.service_version = Some(env!("CARGO_PKG_VERSION").to_string());
    let _telemetry_guard = init_telemetry(telemetry_config);
    // Pre-compile the embedded CPython payload (see ensure_cpython_warm).
    everruns_integrations::bashkit::shell_code_mode::ensure_cpython_warm();

    if let Some(prepared) = all_in_one {
        return everruns_server::all_in_one::run(prepared, args.no_migrations).await;
    }

    // Load server config from environment
    let mut config = ServerConfig::from_env();
    config.no_migrations = args.no_migrations;

    // Start server with built-in auth backend (OSS default)
    let auth_config = auth::AuthConfig::from_env();
    ServerAppBuilder::new(config)
        .auth(move |db, platform| {
            Arc::new(auth::BuiltinAuthBackend::new(auth_config, db, platform))
        })
        .run()
        .await
}

/// `everruns-server migrate`: the admin container's `migrate` command.
async fn migrate() -> Result<()> {
    use anyhow::Context as _;
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::from_default_env()
                .add_directive("everruns_server=info".parse()?),
        )
        .init();
    let database_url = std::env::var("DATABASE_URL").context("DATABASE_URL not set")?;
    let pool = sqlx::PgPool::connect(&database_url)
        .await
        .context("Failed to connect to database")?;
    everruns_server::setup::migrations::run(&pool).await?;
    println!("Migrations complete");
    Ok(())
}
