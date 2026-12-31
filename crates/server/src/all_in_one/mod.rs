//! `everruns-server all-in-one`: the whole of Everruns in one process, for
//! self-hosting with no Docker and no other services
//! (`knowledge/execution/data-plane-v2/all-in-one.md`).
//!
//! One process runs the API (control plane), a one-node data plane v2 shard
//! with its executor, the edge router and the file service
//! (`everruns_agentd::linked`), a bundled PostgreSQL unless `DATABASE_URL`
//! names one, and the console when its files are present. One port serves
//! it all, routed the way the Compose Caddyfile routes it.
//!
//! Decisions:
//! - No v1 workers and no v1 turn loop: new orgs go to the built-in data
//!   plane, and the server's cluster job pool runs every background job
//!   (`background::worker_jobs`). No NATS or Valkey: one process needs no
//!   cross-replica fan-out.
//! - Single instance. A lock on `<data>/everruns.lock` refuses a second
//!   process on the same data directory; scaling out is Compose or Helm.
//! - Configuration is the same environment the server already reads. This
//!   mode only fills in what it owns (loopback addresses, the data plane
//!   link, generated secrets) and never overrides a variable already set.
//! - Generated secrets (the encryption key, the data plane link's token and
//!   key, the sign-in secret, the admin and database passwords) are made once
//!   and kept in `<data>/secrets.env`, mode 0600. Losing the file loses access
//!   to stored secrets, so back it up with the data directory.
//! - Sign-in defaults to `AUTH_MODE=admin`: one admin account, its password
//!   stored in the private secrets file; first start prints only where to find it.
//! - The environment is written before the async runtime starts (`prepare`),
//!   because setting variables while other threads read them is unsound.
//! - A wrapping deployment (SaaS) runs its own server and data plane host
//!   through [`run_with`]: it hands in its server future and the base
//!   `StandardHost` its own agentd binary uses, so this mode composes the same
//!   product as that deployment's separate processes. [`run`] is the OSS
//!   composition of the two.
//! - Hosted chat pages and Applications run here too when `CHAT_DOMAIN` is set
//!   (`chat`): one more Node.js process, reached by hostname on the same port.
//! - The data plane half needs the `all-in-one` cargo feature, which links
//!   agentd into the server. It is off for the server's own test builds (agentd
//!   monomorphized into the server's lib and lib-test ran CI runners out of
//!   memory) and on for every shipped `everruns-server` binary.

#![cfg_attr(not(feature = "all-in-one"), allow(dead_code, unused_imports))]

mod chat;
mod front;
mod secrets;

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail};

use crate::storage::embedded_postgres::PersistentPostgres;

/// The admin sign-in when `AUTH_ADMIN_EMAIL` is not set.
pub const DEFAULT_ADMIN_EMAIL: &str = "admin@everruns.local";
/// The path the API is served under, as in every other deployment.
const API_PREFIX: &str = "/api";
/// The data plane id new orgs are placed on (the Compose one's).
const DATA_PLANE: &str = "local";

/// Archive transport only; local checkpoints, cadence and retention stay unchanged.
#[derive(clap::ValueEnum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveCodec {
    Plain,
    Zstd,
}
#[cfg(feature = "all-in-one")]
impl From<ArchiveCodec> for everruns_agentd::store::ArchiveEncoding {
    fn from(codec: ArchiveCodec) -> Self {
        match codec {
            ArchiveCodec::Plain => Self::Plain,
            ArchiveCodec::Zstd => Self::Zstd,
        }
    }
}

#[derive(clap::Args, Debug, Clone)]
pub struct AllInOneArgs {
    /// Where everything is kept: the database, the data plane's history and
    /// restore points, and the generated secrets. Default: `~/.everruns`.
    #[arg(long, env = "EVERRUNS_DATA_DIR")]
    pub data: Option<PathBuf>,
    /// The one public address.
    #[arg(long, env = "EVERRUNS_LISTEN", default_value = "127.0.0.1:9300")]
    pub listen: SocketAddr,
    /// The address people and sandboxes reach it at, when not `--listen`
    /// (behind a proxy or tunnel). Same as `PUBLIC_APP_URL`.
    #[arg(long, env = "PUBLIC_APP_URL")]
    pub public_url: Option<String>,
    /// The console's files (a Next.js standalone build with `server.js`),
    /// run with `node`. Default: `ui/` beside this binary, when present.
    #[arg(long, env = "EVERRUNS_UI_DIR")]
    pub ui_dir: Option<PathBuf>,
    /// The chat pages' files (the `everruns-chat-ui` standalone build), run
    /// with `node` when `CHAT_DOMAIN` is set. Default: `chat/` beside this
    /// binary, when present.
    #[arg(long, env = "EVERRUNS_CHAT_DIR")]
    pub chat_dir: Option<PathBuf>,
    /// The data plane's object store, `s3://bucket/prefix`. Default: the
    /// data directory.
    #[arg(long, env = "AGENTD_STORE")]
    pub store: Option<String>,
    /// Explicit local archive compression. Every recovery/rollback image must
    /// understand this codec. Omitting it preserves the store's default.
    #[arg(long, value_enum, env = "AGENTD_ARCHIVE_ENCODING")]
    pub archive_encoding: Option<ArchiveCodec>,
    /// Turns run at once.
    #[arg(long, env = "EVERRUNS_TURN_SLOTS", default_value = "32")]
    pub slots: usize,
    /// Memory the data plane may keep sessions in, in MiB.
    #[arg(long, env = "AGENTD_MEMORY_BUDGET_MB", default_value = "1024")]
    pub memory_budget_mb: u64,
}

/// What `prepare` set up before the runtime started.
pub struct Prepared {
    args: AllInOneArgs,
    data: PathBuf,
    /// Held for the process's life: the single-instance lock.
    _lock: std::fs::File,
    control_plane: SocketAddr,
    node_listener: std::net::TcpListener,
    /// `Some` when the bundled PostgreSQL runs: its port and password.
    postgres: Option<(u16, String)>,
    /// `Some` when hosted chat pages are configured.
    chat: Option<chat::Chat>,
    public_url: String,
    /// Whether this start generated a new admin password.
    generated_admin_password: bool,
}

#[cfg(not(feature = "all-in-one"))]
const NOT_BUILT: &str = "this everruns-server was built without all-in-one mode \
    (cargo feature `all-in-one`); use a release binary or `everruns serve`";

/// Take the lock, make the secrets, choose loopback ports and write the
/// environment. Call before any other thread exists.
pub fn prepare(args: AllInOneArgs) -> Result<Prepared> {
    #[cfg(feature = "all-in-one")]
    return prepare_linked(args);
    #[cfg(not(feature = "all-in-one"))]
    {
        let _ = args;
        bail!(NOT_BUILT)
    }
}

/// Run everything until the server stops (SIGTERM or Ctrl+C drains it).
pub async fn run(prepared: Prepared, no_migrations: bool) -> Result<()> {
    #[cfg(feature = "all-in-one")]
    {
        let mut config = crate::server::ServerConfig::from_env();
        config.no_migrations = no_migrations;
        let auth_config = crate::auth::AuthConfig::from_env();
        let server = crate::ServerAppBuilder::new(config)
            .auth(move |db, platform| {
                Arc::new(crate::auth::BuiltinAuthBackend::new(
                    auth_config,
                    db,
                    platform,
                ))
            })
            .run();
        run_with(prepared, server, everruns_agentd::StandardHost::new()).await
    }
    #[cfg(not(feature = "all-in-one"))]
    {
        let _ = (prepared, no_migrations);
        bail!(NOT_BUILT)
    }
}

/// `everruns-server agentd ...`: one data plane role, run by this binary
/// (plain agentd, plus the edge), as the deployments' separate shard,
/// executor, file service and edge processes run it. `args` are what follows
/// `agentd`; `edge` is the platform API router (crates/edge), anything else
/// is agentd's own command line.
pub async fn run_agentd(args: Vec<std::ffi::OsString>) -> Result<()> {
    #[cfg(feature = "all-in-one")]
    return run_agentd_with(everruns_agentd::StandardHost::new(), args).await;
    #[cfg(not(feature = "all-in-one"))]
    {
        let _ = args;
        bail!(NOT_BUILT)
    }
}

/// [`run_agentd`] over a deployment's own `base_host` (the SaaS adds its
/// drivers); plain agentd loads the controller catalog itself.
#[cfg(feature = "all-in-one")]
pub async fn run_agentd_with(
    base_host: everruns_agentd::StandardHost,
    args: Vec<std::ffi::OsString>,
) -> Result<()> {
    let program = || std::iter::once(std::ffi::OsString::from("agentd"));
    if args.first().is_some_and(|mode| mode == "edge") {
        let edge = std::iter::once(std::ffi::OsString::from("edge"));
        return everruns_edge::cli::run_from(edge.chain(args.into_iter().skip(1))).await;
    }
    // Plain agentd: it fetches the controller's catalog itself when linked.
    everruns_agentd::cli::run_from(base_host, program().chain(args)).await
}

/// [`run`] with a deployment's own API server and data plane host.
///
/// `server` is the API, built after [`prepare`] so its configuration reads the
/// environment this mode wrote; it must serve on `HTTP_ADDR`. `base_host` is
/// the host the deployment's separate data plane processes start from; the
/// controller's catalog is composed over it here, as plain agentd does for
/// those processes.
#[cfg(feature = "all-in-one")]
pub async fn run_with<F>(
    prepared: Prepared,
    server: F,
    base_host: everruns_agentd::StandardHost,
) -> Result<()>
where
    F: std::future::Future<Output = Result<()>> + Send + 'static,
{
    run_linked(prepared, server, base_host).await
}

#[cfg(feature = "all-in-one")]
fn prepare_linked(args: AllInOneArgs) -> Result<Prepared> {
    let data = match &args.data {
        Some(dir) => dir.clone(),
        None => default_data_dir()?,
    };
    std::fs::create_dir_all(&data).with_context(|| format!("create {}", data.display()))?;
    restrict(&data)?;
    let data = std::fs::canonicalize(&data)?;
    let lock = lock(&data)?;

    let mut secrets = secrets::Secrets::load_or_create(&data.join("secrets.env"))?;
    let control_plane = crate::app_builder::serve::reserve_loopback()?;
    let node_listener = everruns_agentd::linked::node_listener(&data.join("agentd"))?;
    let node = node_listener.local_addr()?;
    let public_url = args
        .public_url
        .clone()
        .unwrap_or_else(|| public_url_for(args.listen))
        .trim_end_matches('/')
        .to_owned();

    let mut env = Env::default();
    let postgres = if std::env::var_os("DATABASE_URL").is_some() {
        None
    } else {
        let port = free_loopback()?.port();
        let password = secrets.get_or_create("POSTGRES_PASSWORD", secrets::token)?;
        env.set(
            "DATABASE_URL",
            format!("postgres://postgres:{password}@127.0.0.1:{port}/everruns"),
        );
        Some((port, password))
    };
    let cp = format!("http://{control_plane}");
    let api = format!("{cp}{API_PREFIX}");
    env.set("HTTP_ADDR", control_plane.to_string());
    env.set("API_PREFIX", API_PREFIX);
    env.set("PUBLIC_APP_URL", &public_url);
    env.set(
        "SECRETS_ENCRYPTION_KEY",
        secrets.get_or_create("SECRETS_ENCRYPTION_KEY", secrets::encryption_key)?,
    );
    env.set("AUTH_MODE", "admin");
    let mut generated_admin_password = false;
    if env.effective("AUTH_MODE").as_deref() == Some("admin") {
        env.set("AUTH_ADMIN_EMAIL", DEFAULT_ADMIN_EMAIL);
        if std::env::var_os("AUTH_ADMIN_PASSWORD").is_none() {
            let existed = secrets.contains("AUTH_ADMIN_PASSWORD");
            let password = secrets.get_or_create("AUTH_ADMIN_PASSWORD", secrets::token)?;
            generated_admin_password = !existed;
            env.set("AUTH_ADMIN_PASSWORD", password);
        }
    }
    env.set(
        "AUTH_JWT_SECRET",
        secrets.get_or_create("AUTH_JWT_SECRET", secrets::token)?,
    );
    // The data plane link, as Compose wires it between its services.
    let (dp_token, dp_key) = dp_link(&mut secrets, configured)?;
    env.set("EVERRUNS_DEFAULT_DATA_PLANE", DATA_PLANE);
    env.set("EVERRUNS_DEFAULT_DATA_PLANE_URL", format!("http://{node}"));
    env.set("EVERRUNS_DP_TOKEN", &dp_token);
    env.set("EVERRUNS_DP_KEY", &dp_key);
    env.set("AGENTD_DP_TOKEN", &dp_token);
    env.set("AGENTD_DP_KEY", &dp_key);
    env.set("AGENTD_DATA_PLANE", DATA_PLANE);
    env.set("AGENTD_CONTROL_PLANE", &api);
    env.set("AGENTD_JWKS_URL", format!("{api}/.well-known/jwks.json"));
    env.set("INJECTED_CAPABILITIES_BASE_URL", &api);
    env.set("AGENTD_FSD_SANDBOX_URL", &public_url);
    let chat = chat_settings(&mut secrets, postgres.as_ref().map(|(port, _)| *port))?;
    secrets.save()?;
    env.apply();

    Ok(Prepared {
        args,
        data,
        _lock: lock,
        control_plane,
        node_listener,
        postgres,
        chat,
        public_url,
        generated_admin_password,
    })
}

#[cfg(feature = "all-in-one")]
async fn run_linked<F>(
    prepared: Prepared,
    server: F,
    base_host: everruns_agentd::StandardHost,
) -> Result<()>
where
    F: std::future::Future<Output = Result<()>> + Send + 'static,
{
    let Prepared {
        args,
        data,
        _lock,
        control_plane,
        node_listener,
        postgres,
        chat,
        public_url,
        generated_admin_password,
    } = prepared;

    // The edge reaches the node at this address once the listener moves
    // into the linked plane below.
    let node = node_listener.local_addr()?;
    // Reserve the public port first: a taken port fails before any work.
    let public = tokio::net::TcpListener::bind(args.listen)
        .await
        .with_context(|| format!("listen on {}", args.listen))?;

    let postgres = match postgres {
        Some((port, password)) => {
            Some(PersistentPostgres::start(&data.join("postgres"), port, &password).await?)
        }
        None => None,
    };

    let mut server = tokio::spawn(server);
    let cp = format!("http://{control_plane}");
    tokio::select! {
        ready = wait_healthy(&cp) => ready?,
        stopped = &mut server => {
            stopped??;
            bail!("the API server stopped during startup");
        }
    }

    // This mode embeds the same product composition as `everruns-server agentd`. Load
    // the catalog from the API that just became healthy, before any turns run.
    let link_token = everruns_agentd::node_control::link_token()
        .context("all-in-one data plane requires its prepared link token")?;
    let catalog = everruns_agentd::capability_catalog::fetch_from_controller(
        &format!("{cp}{API_PREFIX}"),
        &link_token,
    )
    .await?
    .context("the API serves no runtime capability catalog")?;
    let host = everruns_agentd::capability_catalog::CatalogHost {
        inner: Arc::new(base_host),
        catalog,
    };
    let mut linked = everruns_agentd::linked::start(
        everruns_agentd::linked::LinkedConfig {
            data: data.join("agentd"),
            node_listener,
            control_plane: cp.clone(),
            api_prefix: API_PREFIX.to_owned(),
            store: args.store.clone(),
            archive_encoding: args.archive_encoding.map(Into::into),
            slots: args.slots,
            memory_budget_mb: args.memory_budget_mb,
        },
        Arc::new(host),
    )
    .await?;

    let ui_port = free_loopback()?.port();
    let ui = match ui_dir(args.ui_dir.as_deref()) {
        Some(dir) => front::NodeApp::console(&dir, ui_port, &format!("{cp}{API_PREFIX}"))?,
        None => {
            tracing::info!("no console files found (--ui-dir); serving the API only");
            None
        }
    };
    let chat = start_chat(chat, args.chat_dir.as_deref(), args.listen).await;
    // Product credential exchange and routing stay outside generic agentd.
    // The edge calls the node's session API over loopback, as any client
    // of agentd does, with each caller's namespace token.
    let edge = everruns_edge::Edge::with_prefix(
        &format!("http://{node}"),
        &cp,
        linked.tokens.clone(),
        API_PREFIX,
    );
    let app = front::router(
        linked.router.clone().merge(edge.router()),
        &cp,
        ui.as_ref().map(|_| ui_port),
        chat.as_ref()
            .map(|(chat, _)| (chat.domain.clone(), chat.port)),
    );
    let front = tokio::spawn(async move { axum::serve(public, app.into_make_service()).await });

    println!("Everruns is running at {public_url}");
    if generated_admin_password {
        // THREAT[TM-OBS-006]: startup stdout may be collected by a service or container logger.
        println!(
            "Sign in as {} with the admin password stored in {} (AUTH_ADMIN_PASSWORD)",
            std::env::var("AUTH_ADMIN_EMAIL").unwrap_or_else(|_| DEFAULT_ADMIN_EMAIL.into()),
            data.join("secrets.env").display()
        );
    }
    if let Some((chat, _)) = &chat {
        println!("Chat pages: https://<name>.{}", chat.domain);
    }
    println!("Data: {}", data.display());

    let result = tokio::select! {
        stopped = &mut server => stopped.map_err(anyhow::Error::from).and_then(|r| r),
        stopped = linked.wait() => stopped.and(Err(anyhow::anyhow!("the data plane stopped"))),
        stopped = front => match stopped {
            Ok(Ok(())) => Err(anyhow::anyhow!("the public listener stopped")),
            Ok(Err(error)) => Err(error.into()),
            Err(error) => Err(error.into()),
        },
    };
    linked.shutdown().await;
    drop(ui);
    drop(chat);
    if let Some(postgres) = postgres
        && let Err(error) = postgres.stop().await
    {
        tracing::warn!(%error, "bundled PostgreSQL did not stop cleanly");
    }
    result
}

/// The data directory when none is given: `~/.everruns`.
fn default_data_dir() -> Result<PathBuf> {
    let home = std::env::var_os("HOME").context("HOME is not set; give --data")?;
    Ok(PathBuf::from(home).join(".everruns"))
}

fn restrict(dir: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
        .with_context(|| format!("restrict {}", dir.display()))
}

/// Refuse a second process on the same data directory.
fn lock(data: &Path) -> Result<std::fs::File> {
    use std::os::fd::AsRawFd;
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(data.join("everruns.lock"))?;
    // SAFETY: flock on a descriptor this function owns; no memory is shared.
    let locked = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
    if locked != 0 {
        bail!(
            "another Everruns is running on {} (one process per data directory; \
             scale out with Docker Compose or Helm)",
            data.display()
        );
    }
    Ok(file)
}

/// A loopback address no one listens on now.
fn free_loopback() -> Result<SocketAddr> {
    Ok(std::net::TcpListener::bind("127.0.0.1:0")?.local_addr()?)
}

fn public_url_for(listen: SocketAddr) -> String {
    if listen.ip().is_unspecified() {
        format!("http://localhost:{}", listen.port())
    } else {
        format!("http://{listen}")
    }
}

/// The chat pages' settings, or `None` when they are off. A wrong or partial
/// configuration turns them off with a warning; the server still starts.
#[cfg(feature = "all-in-one")]
fn chat_settings(
    secrets: &mut secrets::Secrets,
    bundled_postgres: Option<u16>,
) -> Result<Option<chat::Chat>> {
    if configured("CHAT_DOMAIN").is_none() {
        return Ok(None);
    }
    let password = match bundled_postgres {
        Some(_) => secrets.get_or_create("CHAT_POSTGRES_PASSWORD", secrets::token)?,
        None => String::new(),
    };
    let database = match bundled_postgres {
        Some(port) => chat::Database::Bundled {
            port,
            password: &password,
        },
        None => chat::Database::External,
    };
    let settings = chat::Chat::from_env(
        configured,
        database,
        || secrets.get_or_create("CHAT_SESSION_KEY", secrets::hex_key),
        free_loopback()?.port(),
    );
    Ok(settings.unwrap_or_else(|error| {
        eprintln!("Chat pages are off: {error}");
        None
    }))
}

/// Start the chat pages when they are configured and their files are here.
/// A failure turns them off, never the server.
#[cfg(feature = "all-in-one")]
async fn start_chat(
    chat: Option<chat::Chat>,
    given_dir: Option<&Path>,
    listen: SocketAddr,
) -> Option<(chat::Chat, front::NodeApp)> {
    let chat = chat?;
    let Some(dir) = chat::dir(given_dir) else {
        tracing::info!("no chat page files found (--chat-dir); serving without them");
        return None;
    };
    // Through this mode's own public port: the edge there sends a session's
    // calls to the data plane.
    let api = format!("{}{API_PREFIX}", loopback_url(listen));
    let started = async {
        if let Some(admin) = configured("DATABASE_URL") {
            chat.provision(&admin).await?;
        }
        front::NodeApp::chat(&dir, chat.child_env(&api))
    }
    .await;
    match started {
        Ok(app) => app.map(|app| (chat, app)),
        Err(error) => {
            tracing::error!(error = format!("{error:#}"), "the chat pages did not start");
            None
        }
    }
}

/// Where this machine reaches its own public port.
fn loopback_url(listen: SocketAddr) -> String {
    if listen.ip().is_unspecified() {
        format!("http://127.0.0.1:{}", listen.port())
    } else {
        format!("http://{listen}")
    }
}

/// The console's directory: the one given, else `ui/` beside the binary.
fn ui_dir(given: Option<&Path>) -> Option<PathBuf> {
    let dir = match given {
        Some(dir) => dir.to_path_buf(),
        None => std::env::current_exe().ok()?.parent()?.join("ui"),
    };
    dir.join("server.js").is_file().then_some(dir)
}

async fn wait_healthy(base: &str) -> Result<()> {
    let http = reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(2))
        .read_timeout(std::time::Duration::from_secs(5))
        .build()?;
    let url = format!("{base}/health");
    // Migrations run before the server listens; a first start takes longest.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(600);
    loop {
        if let Ok(reply) = http.get(&url).timeout(Duration::from_secs(5)).send().await
            && reply.status().is_success()
        {
            return Ok(());
        }
        if tokio::time::Instant::now() > deadline {
            bail!("the API server did not become healthy at {url}");
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

/// The data plane link's bearer token and wrapping key.
///
/// Decision: a deployment that brings its own link (the hosted service moved
/// onto one machine keeps its data plane's token and key) is used as is, so
/// the node holds the same pair the control plane checks; only a fresh
/// install gets generated ones, kept in `secrets.env`.
fn dp_link(
    secrets: &mut secrets::Secrets,
    lookup: impl Fn(&str) -> Option<String>,
) -> Result<(String, String)> {
    let token = match lookup("EVERRUNS_DP_TOKEN") {
        Some(token) => token,
        None => secrets.get_or_create("EVERRUNS_DP_TOKEN", secrets::token)?,
    };
    let key = match lookup("EVERRUNS_DP_KEY") {
        Some(key) => key,
        None => secrets.get_or_create("EVERRUNS_DP_KEY", secrets::dp_key)?,
    };
    Ok((token, key))
}

/// A variable the caller set, when not blank.
fn configured(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .filter(|value| !value.trim().is_empty())
}

/// Variables to write, each only when the environment lacks it.
#[derive(Default)]
struct Env(Vec<(String, String)>);

impl Env {
    fn set(&mut self, name: &str, value: impl AsRef<str>) {
        if std::env::var_os(name).is_none() && !self.0.iter().any(|(n, _)| n == name) {
            self.0.push((name.to_owned(), value.as_ref().to_owned()));
        }
    }

    /// The value the server will see.
    fn effective(&self, name: &str) -> Option<String> {
        std::env::var(name).ok().or_else(|| {
            self.0
                .iter()
                .find(|(n, _)| n == name)
                .map(|(_, v)| v.clone())
        })
    }

    fn apply(self) {
        for (name, value) in self.0 {
            // SAFETY: `prepare` runs before the runtime or any other thread
            // starts, so nothing reads the environment concurrently.
            unsafe { std::env::set_var(name, value) };
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests;

#[cfg(test)]
mod archive_codec_tests {
    use super::*;
    use clap::Parser;
    #[derive(Parser)]
    struct Entry {
        #[command(flatten)]
        args: AllInOneArgs,
    }
    #[test]
    fn explicit_archive_codec_uses_the_all_in_one_entry_point() {
        let args = Entry::try_parse_from(["everruns-server", "--archive-encoding", "zstd"])
            .unwrap()
            .args;
        assert_eq!(args.archive_encoding, Some(ArchiveCodec::Zstd));
        assert!(
            Entry::try_parse_from(["everruns-server", "--archive-encoding", "unsupported"])
                .is_err()
        );
        assert_eq!(
            Entry::try_parse_from(["everruns-server", "--archive-encoding", "plain"])
                .unwrap()
                .args
                .archive_encoding,
            Some(ArchiveCodec::Plain)
        );
    }
}
