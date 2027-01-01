//! `agentd`: the data plane v2 binary self-hosted installs and
//! production run. One binary, by subcommand: a shard `node`, an `executor`,
//! and the restore tools (`cli.rs`). Platform routing runs in its own binary (`everruns-edge`, crates/edge). It serves no models
//! or tools of its own: an org's providers come from the control plane, as
//! sealed connections (`providers.rs`), and agents from their definitions.
//!
//! Decision: a separate binary from `agentd-testnode`, which adds simulated
//! models, test tools and a stub MCP egress for the test fleets and load
//! runs; none of that belongs in an install.

// Decision: jemalloc, as `agentd-testnode` measured (its doc has the numbers):
// glibc malloc held three times the Raft leader's live heap and never gave
// it back.
#[global_allocator]
static ALLOCATOR: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;

/// jemalloc's options (a C string; `_RJEM_MALLOC_CONF` overrides them).
#[allow(non_upper_case_globals)]
#[unsafe(export_name = "_rjem_malloc_conf")]
pub static malloc_conf: Option<&u8> =
    Some(&b"background_thread:true,dirty_decay_ms:1000,muzzy_decay_ms:0\0"[0]);

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args: Vec<std::ffi::OsString> = std::env::args_os().collect();
    if args.get(1).is_some_and(|role| role == "edge") {
        return run_edge(&args[2..]);
    }
    everruns_agentd::cli::run(everruns_agentd::StandardHost::new()).await
}

/// `agentd edge ...`: hand over to the platform edge beside this binary.
///
/// Decision: the edge is Everruns' platform router, not part of agentd, but
/// the data plane image starts agentd and every deployment names a role as
/// its first argument (`node`, `executor`, `fsd`, `edge`). Handing `edge` to
/// the `everruns-edge` binary in the same image keeps that contract, so a
/// Compose file or chart works with any image. A directory that holds the
/// whole server instead (as data plane images did until 2026-12-31) still
/// works through `everruns-server agentd edge`.
fn run_edge(rest: &[std::ffi::OsString]) -> anyhow::Result<()> {
    let dir = std::env::current_exe()?
        .parent()
        .map(std::path::Path::to_path_buf)
        .unwrap_or_default();
    let edge = dir.join("everruns-edge");
    let server = dir.join("everruns-server");
    let mut command = if edge.is_file() {
        std::process::Command::new(edge)
    } else if server.is_file() {
        let mut command = std::process::Command::new(server);
        command.arg("agentd").arg("edge");
        command
    } else {
        anyhow::bail!(
            "`edge` is the Everruns platform router: run `everruns-edge` \
             (the data plane image carries it beside agentd)"
        );
    };
    command.args(rest);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        Err(command.exec().into())
    }
    #[cfg(not(unix))]
    {
        let status = command.status()?;
        std::process::exit(status.code().unwrap_or(1));
    }
}
