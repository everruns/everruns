//! `everruns serve`: run all of Everruns on this machine, natively, with no
//! Docker: the API, a data plane, the console and a bundled PostgreSQL in one
//! process on one port (`everruns-server all-in-one`).
//!
//! Decisions:
//! - The CLI stays small; the server (much larger) is downloaded on first use
//!   from this CLI's own GitHub release, checked against its published
//!   SHA-256, and kept per version under the user's data directory. A server
//!   from another version is never used: the CLI and the server it starts
//!   come from one release.
//! - The console is the release's `everruns-ui.tar.gz`, run with Node.js
//!   when `node` is installed; without either the API still serves.
//! - `--server-bin` runs a binary you already have (a source build), and
//!   skips the download.
//! - The server runs as a child: once it answers, the CLI signs itself in to
//!   it (profile `serve`), as `everruns docker up` does, then waits for it.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use clap::Args;
use sha2::{Digest, Sha256};

const RELEASES: &str = "https://github.com/everruns/everruns/releases/download";
/// The CLI profile `serve` signs in.
const PROFILE: &str = "serve";
/// The server's admin sign-in when `AUTH_ADMIN_EMAIL` is not set
/// (`everruns_server::all_in_one::DEFAULT_ADMIN_EMAIL`).
const DEFAULT_ADMIN_EMAIL: &str = "admin@everruns.local";

#[derive(Args, Debug)]
#[command(
    after_help = "# Run Everruns on this machine, console on http://127.0.0.1:9300\n\
everruns serve\n\n\
# Serve on every interface, reached at a public address\n\
everruns serve --listen 0.0.0.0:9300 --public-url https://agents.example.com"
)]
pub struct ServeArgs {
    /// Where everything is kept (database, history, secrets). Default:
    /// `~/.everruns`.
    #[arg(long)]
    pub data: Option<PathBuf>,
    /// The address to serve on.
    #[arg(long, default_value = "127.0.0.1:9300")]
    pub listen: String,
    /// The address people and sandboxes reach it at, when not `--listen`
    /// (behind a proxy or tunnel).
    #[arg(long)]
    pub public_url: Option<String>,
    /// Run this server binary instead of downloading this release's.
    #[arg(long, env = "EVERRUNS_SERVER_BIN")]
    pub server_bin: Option<PathBuf>,
    /// The console's files, instead of this release's.
    #[arg(long)]
    pub ui_dir: Option<PathBuf>,
    /// Download the server again even when it is already here.
    #[arg(long)]
    pub reinstall: bool,
}

pub async fn run(args: ServeArgs) -> Result<()> {
    let (server, ui) = match &args.server_bin {
        Some(bin) => (bin.clone(), args.ui_dir.clone()),
        None => {
            let installed = install(env!("CARGO_PKG_VERSION"), args.reinstall).await?;
            (installed.server, args.ui_dir.clone().or(installed.ui))
        }
    };
    let base = local_base(&args.listen);
    // Something already answering here would pass the health wait below and
    // get the CLI signed in to it; refuse before starting a second server.
    if answers_health(&base).await {
        bail!(
            "something is already serving on {} (another `everruns serve`?); stop it or pass --listen",
            args.listen
        );
    }
    let mut command = tokio::process::Command::new(&server);
    command.arg("all-in-one").arg("--listen").arg(&args.listen);
    if let Some(data) = &args.data {
        command.arg("--data").arg(data);
    }
    if let Some(url) = &args.public_url {
        command.arg("--public-url").arg(url);
    }
    if let Some(ui) = &ui {
        command.arg("--ui-dir").arg(ui);
    }
    let child = command
        .spawn()
        .with_context(|| format!("run {}", server.display()))?;

    let data = args.data.clone();
    let startup = async move {
        if wait_healthy(&base).await
            && let Err(error) = sign_in(&base, data.as_deref()).await
        {
            eprintln!("Everruns is up, but signing the CLI in failed: {error:#}");
        }
    };
    wait_for(child, startup).await
}

/// Run `startup` beside the server and wait for it to exit. Ctrl+C reaches
/// the server from the terminal directly, and a SIGTERM sent to this process
/// is passed on from the first moment, so it drains either way and is never
/// left running without this process.
#[cfg(unix)]
async fn wait_for(
    mut child: tokio::process::Child,
    startup: impl std::future::Future<Output = ()>,
) -> Result<()> {
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    let mut startup = std::pin::pin!(startup);
    let mut started = false;
    let mut stopping = false;
    loop {
        tokio::select! {
            status = child.wait() => {
                let status = status?;
                // A stop the person asked for is not an error, even one that
                // lands before the server has installed its own handler.
                if stopping {
                    return Ok(());
                }
                return exited(status);
            }
            () = &mut startup, if !started => started = true,
            _ = term.recv() => {
                stopping = true;
                if let Some(id) = child.id().and_then(|id| i32::try_from(id).ok())
                    && let Some(pid) = rustix::process::Pid::from_raw(id)
                {
                    let _ = rustix::process::kill_process(pid, rustix::process::Signal::TERM);
                }
            }
            _ = tokio::signal::ctrl_c() => stopping = true,
        }
    }
}

#[cfg(not(unix))]
async fn wait_for(
    _child: tokio::process::Child,
    _startup: impl std::future::Future<Output = ()>,
) -> Result<()> {
    bail!("everruns serve runs on macOS and Linux; on Windows use `everruns docker up`")
}

fn exited(status: std::process::ExitStatus) -> Result<()> {
    if status.success() {
        Ok(())
    } else {
        bail!("the Everruns server stopped ({status})")
    }
}

/// The address this machine reaches `listen` at.
fn local_base(listen: &str) -> String {
    match listen.rsplit_once(':') {
        Some((host, port)) if host == "0.0.0.0" || host == "[::]" => {
            format!("http://127.0.0.1:{port}")
        }
        _ => format!("http://{listen}"),
    }
}

/// Whether anything answers `/health` at `base` right now.
async fn answers_health(base: &str) -> bool {
    let Ok(http) = reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(1))
        .read_timeout(std::time::Duration::from_secs(2))
        .build()
    else {
        return false;
    };
    http.get(format!("{base}/health"))
        .send()
        .await
        .is_ok_and(|reply| reply.status().is_success())
}

/// Whether the server answered `/health` before giving up (first starts run
/// migrations and download PostgreSQL, so allow minutes).
async fn wait_healthy(base: &str) -> bool {
    let Ok(http) = reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(2))
        .read_timeout(std::time::Duration::from_secs(5))
        .build()
    else {
        return false;
    };
    for _ in 0..1200 {
        if let Ok(reply) = http
            .get(format!("{base}/health"))
            .timeout(std::time::Duration::from_secs(5))
            .send()
            .await
            && reply.status().is_success()
        {
            return true;
        }
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    }
    eprintln!("Everruns did not answer at {base}/health; the CLI is not signed in.");
    false
}

/// Point the `serve` CLI profile at it, with the admin sign-in the server
/// generated, as `everruns docker up` does.
async fn sign_in(base: &str, data: Option<&Path>) -> Result<()> {
    if std::env::var("AUTH_MODE").is_ok_and(|mode| mode != "admin") {
        return Ok(());
    }
    let data = match data {
        Some(dir) => dir.to_path_buf(),
        None => crate::user_dirs::home_dir()
            .context("HOME is not set")?
            .join(".everruns"),
    };
    let password = match std::env::var("AUTH_ADMIN_PASSWORD") {
        Ok(password) => password,
        Err(_) => std::fs::read_to_string(data.join("secrets.env"))
            .context("read the generated secrets")?
            .lines()
            .find_map(|line| line.strip_prefix("AUTH_ADMIN_PASSWORD="))
            .map(str::to_owned)
            .context("no admin password in secrets.env")?,
    };
    let email =
        std::env::var("AUTH_ADMIN_EMAIL").unwrap_or_else(|_| DEFAULT_ADMIN_EMAIL.to_owned());
    let api_url = format!("{base}/api");
    let signed_in = Box::pin(crate::commands::docker::signin::ensure_profile(
        &api_url,
        &api_url,
        PROFILE,
        crate::commands::docker::signin::Credentials {
            auth: crate::commands::docker::AuthChoice::Single,
            email: &email,
            password: &password,
            password_hint: "set AUTH_ADMIN_PASSWORD, or the one in secrets.env",
        },
        if std::io::IsTerminal::is_terminal(&std::io::stdin()) {
            crate::commands::docker::signin::SwitchPolicy::Ask
        } else {
            crate::commands::docker::signin::SwitchPolicy::Never
        },
    ))
    .await?;
    let hint = if signed_in.current {
        "everruns agents list".to_owned()
    } else {
        format!("everruns --profile {} agents list", signed_in.profile)
    };
    eprintln!(
        "CLI signed in as {} (profile '{}'); try `{hint}`",
        signed_in.email, signed_in.profile
    );
    Ok(())
}

struct Installed {
    server: PathBuf,
    ui: Option<PathBuf>,
}

/// This release's server and console under the data directory, downloaded
/// when missing.
async fn install(version: &str, reinstall: bool) -> Result<Installed> {
    let triple = target_triple()?;
    let dir = crate::user_dirs::data_dir()
        .context("no data directory for this user")?
        .join("everruns")
        .join("server")
        .join(version);
    let server = dir.join("everruns-server");
    let ui = dir.join("ui");
    let http = reqwest::Client::builder()
        .user_agent(concat!("everruns-cli/", env!("CARGO_PKG_VERSION")))
        .build()?;
    let base = format!("{RELEASES}/v{version}");
    if reinstall || !server.is_file() {
        std::fs::create_dir_all(&dir)?;
        let archive = format!("everruns-server-{triple}.tar.gz");
        eprintln!("Downloading the Everruns {version} server ({triple})...");
        fetch_and_unpack(&http, &base, &archive, &dir)
            .await
            .with_context(|| format!("download {archive} from the v{version} release"))?;
        if !server.is_file() {
            bail!("{archive} did not contain everruns-server");
        }
    }
    if reinstall || !ui.join("server.js").is_file() {
        let staging = dir.join("ui.download");
        let _ = std::fs::remove_dir_all(&staging);
        std::fs::create_dir_all(&staging)?;
        match fetch_and_unpack(&http, &base, "everruns-ui.tar.gz", &staging).await {
            Ok(()) => {
                let _ = std::fs::remove_dir_all(&ui);
                std::fs::rename(&staging, &ui)?;
            }
            Err(error) => {
                let _ = std::fs::remove_dir_all(&staging);
                eprintln!(
                    "The console is not available for v{version} ({error:#}); serving the API only."
                );
            }
        }
    }
    Ok(Installed {
        server,
        ui: ui.join("server.js").is_file().then_some(ui),
    })
}

/// Download `archive` and its `.sha256`, check it, and unpack it into `into`.
async fn fetch_and_unpack(
    http: &reqwest::Client,
    base: &str,
    archive: &str,
    into: &Path,
) -> Result<()> {
    let expected = http
        .get(format!("{base}/{archive}.sha256"))
        .send()
        .await?
        .error_for_status()?
        .text()
        .await?;
    let expected = expected
        .split_whitespace()
        .next()
        .context("empty checksum file")?
        .to_ascii_lowercase();
    let bytes = http
        .get(format!("{base}/{archive}"))
        .send()
        .await?
        .error_for_status()?
        .bytes()
        .await?;
    let actual = hex(&Sha256::digest(&bytes));
    if actual != expected {
        bail!("checksum mismatch for {archive}: expected {expected}, got {actual}");
    }
    let file = tempfile::NamedTempFile::new_in(into)?;
    std::fs::write(file.path(), &bytes)?;
    let status = std::process::Command::new("tar")
        .arg("-xzf")
        .arg(file.path())
        .arg("-C")
        .arg(into)
        .status()
        .context("run tar")?;
    if !status.success() {
        bail!("tar could not unpack {archive}");
    }
    Ok(())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The release asset suffix for this machine.
fn target_triple() -> Result<&'static str> {
    Ok(match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => "x86_64-unknown-linux-gnu",
        ("linux", "aarch64") => "aarch64-unknown-linux-gnu",
        ("macos", "aarch64") => "aarch64-apple-darwin",
        ("macos", "x86_64") => "x86_64-apple-darwin",
        (os, arch) => bail!(
            "no Everruns server build for {os}/{arch}; use `everruns docker up`, or build \
             one from source and pass --server-bin"
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unspecified_listen_address_is_reached_on_loopback() {
        assert_eq!(local_base("0.0.0.0:9300"), "http://127.0.0.1:9300");
        assert_eq!(local_base("127.0.0.1:9400"), "http://127.0.0.1:9400");
    }

    #[test]
    fn checksums_are_lowercase_hex() {
        assert_eq!(hex(&[0x00, 0xab, 0x10]), "00ab10");
    }

    #[test]
    fn this_machine_has_a_server_build() {
        // The CLI's own release targets are the server's too.
        assert!(target_triple().is_ok());
    }
}
