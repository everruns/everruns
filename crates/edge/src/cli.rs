//! The platform edge as a command (`everruns-edge ...`, also
//! `agentd edge ...` and `everruns-server agentd edge ...`);
//! legacy AGENTD_* settings stay compatible.
use clap::Parser;
use everruns_agentd::{cluster::TopologySource, gateway::Gateway, org_token::OrgTokens};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Parser, Debug)]
#[command(name = "edge", version, about = "Everruns platform API edge router")]
struct Options {
    /// agentd's public API: the edge calls it as any client does, with the
    /// caller's namespace token.
    #[arg(long, env = "AGENTD_EDGE_AGENTD")]
    agentd: String,
    /// The fleet's topology, for the sandbox file protocol only (`--store`).
    #[arg(long, env = "AGENTD_TOPOLOGY")]
    topology: Option<PathBuf>,
    #[arg(long, env = "AGENTD_EDGE_LISTEN")]
    listen: SocketAddr,
    /// The control plane's root URL; api-prefix applies to its API and JWKS.
    #[arg(long, env = "AGENTD_EDGE_CONTROL_PLANE")]
    control_plane: String,
    #[arg(long, env = "AGENTD_JWKS_URL")]
    jwks_url: Option<String>,
    #[arg(long, env = "AGENTD_DATA_PLANE")]
    data_plane: Option<String>,
    #[arg(long, env = "AGENTD_EDGE_API_PREFIX", default_value = "")]
    api_prefix: String,
    /// With a store, serve the sandbox file protocol in this process too.
    #[arg(long, env = "AGENTD_STORE")]
    store: Option<String>,
}

/// Parse the edge's command line, the program name first, and serve until
/// stopped.
pub async fn run_from<I, T>(args: I) -> anyhow::Result<()>
where
    I: IntoIterator<Item = T>,
    T: Into<std::ffi::OsString> + Clone,
{
    serve(Options::parse_from(args)).await
}

async fn serve(options: Options) -> anyhow::Result<()> {
    everruns_agentd::cli::init_tracing();
    anyhow::ensure!(
        options
            .data_plane
            .as_deref()
            .is_some_and(|value| !everruns_agentd::org_token::data_plane_ids(value).is_empty()),
        "a hosted data plane needs AGENTD_DATA_PLANE"
    );
    let jwks = options.jwks_url.unwrap_or_else(|| {
        format!(
            "{}{}/.well-known/jwks.json",
            options.control_plane.trim_end_matches('/'),
            options.api_prefix.trim_end_matches('/')
        )
    });
    let tokens = Arc::new(OrgTokens::new(Some(jwks), options.data_plane));
    let edge = crate::Edge::with_prefix(
        &options.agentd,
        &options.control_plane,
        tokens,
        &options.api_prefix,
    );
    let mut app = edge.router();
    if let Some(store) = options.store {
        let topology = options
            .topology
            .ok_or_else(|| anyhow::anyhow!("the file service (--store) needs --topology"))?;
        let gateway = Gateway::new(TopologySource::File(topology));
        let store = everruns_agentd::store::Store::open(&store)?.with_cache(64 << 20);
        app = everruns_agentd::fsd::Fsd::new(gateway, store)
            .router()
            .merge(app);
    }
    let listener = tokio::net::TcpListener::bind(options.listen).await?;
    tracing::info!(listen=%options.listen,control_plane=%options.control_plane,"platform edge listening");
    axum::serve(listener, app.into_make_service()).await?;
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    #[test]
    fn previous_edge_flags_and_prefix_are_accepted_without_a_subcommand() {
        let options = Options::try_parse_from([
            "edge",
            "--agentd",
            "http://agentd:7700",
            "--topology",
            "fleet.json",
            "--listen",
            "127.0.0.1:7100",
            "--control-plane",
            "http://cp",
            "--api-prefix",
            "/api",
            "--data-plane",
            "a,b",
            "--store",
            "memory://",
        ])
        .unwrap();
        assert_eq!(options.api_prefix, "/api");
        assert_eq!(options.control_plane, "http://cp");
        assert_eq!(options.data_plane.as_deref(), Some("a,b"));
        assert_eq!(options.agentd, "http://agentd:7700");
    }
}
