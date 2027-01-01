//! Controller identity handoff and fleet-authorized recovery. Authentication
//! credentials are configured separately; changing ownership never reveals or
//! replaces them, the data key, pushed definitions, or the spend ledger.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::get;
use axum::{Extension, Json, Router};
use clap::Subcommand;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::cluster::TopologySource;
use crate::gateway::Gateway;
use crate::group::{GroupOp, valid_controller};
use crate::install::Caller;
use crate::state::{Command, Response};

type ApiError = (StatusCode, String);

pub(crate) fn routes() -> Router<Arc<Gateway>> {
    Router::new().route("/v1/controller", get(show).put(rotate))
}

async fn show(
    State(gateway): State<Arc<Gateway>>,
    Extension(_caller): Extension<Caller>,
) -> Result<Json<Value>, ApiError> {
    let install = gateway
        .install()
        .ok_or((StatusCode::NOT_FOUND, "this gateway runs no install".into()))?;
    let directory = gateway.directory_shard()?;
    let config: Option<crate::control::OrgConfig> = gateway
        .call(directory, &format!("/shard/orgs/{}/full", install.id), None)
        .await?;
    let group = config.and_then(|config| config.group).unwrap_or_default();
    Ok(Json(
        json!({ "controller": group.controller, "revision": group.controller_revision }),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RotateBody {
    controller: String,
    expected_revision: u64,
}

async fn rotate(
    State(gateway): State<Arc<Gateway>>,
    Extension(Caller(caller)): Extension<Caller>,
    Json(body): Json<RotateBody>,
) -> Result<Json<Value>, ApiError> {
    let install = gateway
        .install()
        .ok_or((StatusCode::NOT_FOUND, "this gateway runs no install".into()))?;
    if !valid_controller(&body.controller) {
        return Err((
            StatusCode::BAD_REQUEST,
            "controller must be 1 to 1024 bytes without control characters".into(),
        ));
    }
    // THREAT[TM-AUTH-046]: the caller is supplied by install authentication,
    // never by the request body. Only a current owner can hand off ownership.
    transfer(
        &gateway,
        &install.id,
        caller,
        body.expected_revision,
        Some(body.controller.clone()),
        StatusCode::FORBIDDEN,
    )
    .await?;
    Ok(Json(
        json!({ "controller": body.controller, "revision": body.expected_revision + 1 }),
    ))
}

async fn transfer(
    gateway: &Gateway,
    install: &str,
    expected: String,
    expected_revision: u64,
    controller: Option<String>,
    rejected: StatusCode,
) -> Result<(), ApiError> {
    let directory = gateway.directory_shard()?;
    let report: crate::inspect::ShardReport =
        gateway.call(directory, "/shard/inspect", None).await?;
    if report.active_protocol_version < 4 {
        return Err((
            StatusCode::CONFLICT,
            format!(
                "controller handoff/reset needs protocol 4 (directory shard is at {}); upgrade every voter, then finalize each next version through POST /v1/shards/{directory}/protocol/finalize with {{\"version\":<next>}} (fleet operators can call /shard/protocol/finalize directly)",
                report.active_protocol_version
            ),
        ));
    }
    match gateway
        .propose(
            directory,
            &Command::Group {
                org: install.to_owned(),
                change: GroupOp::Transfer {
                    expected,
                    expected_revision,
                    controller,
                },
                now_ms: crate::node::now_ms(),
            },
        )
        .await?
    {
        Response::Ok | Response::Duplicate => Ok(()),
        Response::Rejected { reason } => Err((rejected, reason)),
        response => Err((
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("unexpected controller response: {response:?}"),
        )),
    }
}

#[derive(Subcommand)]
pub(crate) enum Controller {
    /// Hand off pushes to another configured identity. Authenticate with AGENTD_API_KEY.
    Rotate {
        #[arg(long, env = "AGENTD_URL", default_value = "http://127.0.0.1:7700")]
        url: String,
        /// Authentication identity, not its secret (for example `app-v2`).
        #[arg(long)]
        controller: String,
        /// Revision returned by GET /v1/controller.
        #[arg(long)]
        expected_revision: u64,
    },
    /// Recover a lost owner using AGENTD_DP_TOKEN, then let the next push claim it.
    /// Never served by the public install API. Does not revoke existing API keys.
    Reset {
        #[arg(
            long,
            env = "AGENTD_TOPOLOGY",
            conflicts_with = "data",
            required_unless_present = "data"
        )]
        topology: Option<PathBuf>,
        /// Local `serve` directory holding its mode-0600 fleet token and topology.
        #[arg(long, conflicts_with = "topology")]
        data: Option<PathBuf>,
        #[arg(long, default_value = crate::install::INSTALL)]
        install: String,
        /// Current recorded identity: a stale expectation refuses the reset.
        #[arg(long)]
        expected: String,
        /// Revision returned by `controller show` or GET /v1/controller.
        #[arg(long)]
        expected_revision: u64,
    },
    /// Show the recorded owner and revision using private operator authority.
    Show {
        #[arg(
            long,
            env = "AGENTD_TOPOLOGY",
            conflicts_with = "data",
            required_unless_present = "data"
        )]
        topology: Option<PathBuf>,
        #[arg(long, conflicts_with = "topology")]
        data: Option<PathBuf>,
        #[arg(long, default_value = crate::install::INSTALL)]
        install: String,
    },
}

pub(crate) async fn run(command: Controller) -> anyhow::Result<()> {
    match command {
        Controller::Rotate {
            url,
            controller,
            expected_revision,
        } => {
            anyhow::ensure!(valid_controller(&controller), "invalid controller identity");
            let client = reqwest::Client::builder()
                .timeout(Duration::from_secs(120))
                .build()?;
            let mut request = client
                .put(format!("{}/v1/controller", url.trim_end_matches('/')))
                .json(&json!({ "controller": controller, "expected_revision": expected_revision }));
            if let Ok(api_key) = std::env::var("AGENTD_API_KEY") {
                request = request.bearer_auth(api_key);
            }
            let response = request.send().await?;
            let status = response.status();
            if !status.is_success() {
                let refusal = everruns_contracts::http_body::refusal(response).await;
                anyhow::bail!("controller handoff failed ({status}): {refusal}");
            }
            let body = response.text().await?;
            println!("{body}");
        }
        Controller::Reset {
            topology,
            data,
            install,
            expected,
            expected_revision,
        } => {
            anyhow::ensure!(
                valid_controller(&expected),
                "invalid expected controller identity"
            );
            anyhow::ensure!(crate::install::valid_name(&install), "invalid install id");
            let gateway = operator_gateway(topology, data).await?;
            transfer(
                &gateway,
                &install,
                expected,
                expected_revision,
                None,
                StatusCode::CONFLICT,
            )
            .await
            .map_err(|(status, reason)| {
                anyhow::anyhow!("controller reset failed ({status}): {reason}")
            })?;
            println!(
                "{}",
                json!({ "controller": null, "revision": expected_revision + 1, "next_push_claims": true })
            );
        }
        Controller::Show {
            topology,
            data,
            install,
        } => {
            anyhow::ensure!(crate::install::valid_name(&install), "invalid install id");
            let gateway = operator_gateway(topology, data).await?;
            let directory = gateway
                .directory_shard()
                .map_err(|(_, reason)| anyhow::anyhow!(reason))?;
            let config: Option<crate::control::OrgConfig> = gateway
                .call(directory, &format!("/shard/orgs/{install}/full"), None)
                .await
                .map_err(|(_, reason)| anyhow::anyhow!(reason))?;
            let group = config.and_then(|config| config.group).unwrap_or_default();
            println!(
                "{}",
                json!({ "controller":group.controller, "revision":group.controller_revision })
            );
        }
    }
    Ok(())
}

/// Local ownership of the serve data directory is operator authority. This
/// credential is deliberately separate from the public API keys and data key.
pub(crate) fn serve_fleet_token(data: &std::path::Path) -> anyhow::Result<String> {
    use std::io::Write;
    let path = data.join("fleet.token");
    match read_fleet_token(&path) {
        Ok(token) => return Ok(token),
        Err(error)
            if error
                .downcast_ref::<std::io::Error>()
                .is_some_and(|error| error.kind() == std::io::ErrorKind::NotFound) => {}
        Err(error) => return Err(error),
    }
    use base64::Engine as _;
    let token = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .encode(everruns_contracts::dataplane_seal::random_key());
    // Publish only a complete, synced mode-0600 file. A disk error or crash
    // while creating it cannot leave a partial authoritative token behind.
    let mut temporary = tempfile::Builder::new()
        .prefix("fleet-token-")
        .tempfile_in(data)?;
    temporary.write_all(token.as_bytes())?;
    temporary.as_file().sync_all()?;
    match temporary.persist_noclobber(&path) {
        Ok(_file) => {
            std::fs::File::open(data)?.sync_all()?;
            Ok(token)
        }
        Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => {
            read_fleet_token(&path)
        }
        Err(error) => Err(error.error.into()),
    }
}

fn read_fleet_token(path: &std::path::Path) -> anyhow::Result<String> {
    use std::io::Read;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    // THREAT[TM-AUTH-046]: never follow a symlink or accept a world-readable
    // recovery credential. Bound the read even for a malformed local file.
    let mut file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let metadata = file.metadata()?;
    anyhow::ensure!(
        metadata.is_file() && metadata.permissions().mode() & 0o077 == 0,
        "fleet.token must be a private regular file (mode 0600)"
    );
    let mut token = String::new();
    file.by_ref().take(4097).read_to_string(&mut token)?;
    anyhow::ensure!(
        (24..=4096).contains(&token.len()) && token.bytes().all(|byte| byte.is_ascii_graphic()),
        "invalid private fleet token file"
    );
    Ok(token)
}

async fn operator_gateway(
    topology: Option<PathBuf>,
    data: Option<PathBuf>,
) -> anyhow::Result<Arc<Gateway>> {
    let (topology, token) = match (topology, data) {
        (Some(topology), None) => {
            let token = crate::node_control::link_token()
                .filter(|token| !token.trim().is_empty())
                .ok_or_else(|| {
                    anyhow::anyhow!(
                        "operator command needs the private AGENTD_DP_TOKEN fleet credential"
                    )
                })?;
            (topology, token)
        }
        (None, Some(data)) => (
            data.join("topology.json"),
            read_fleet_token(&data.join("fleet.token"))?,
        ),
        _ => anyhow::bail!("give --data or --topology"),
    };
    let gateway = Gateway::new(TopologySource::File(topology));
    gateway.set_link_token(Some(token));
    gateway.refresh_registry().await;
    Ok(gateway)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_serve_token_is_stable_and_rejects_unsafe_files() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let data = tempfile::tempdir().unwrap();
        let token = serve_fleet_token(data.path()).unwrap();
        assert_eq!(serve_fleet_token(data.path()).unwrap(), token);
        let path = data.path().join("fleet.token");
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(serve_fleet_token(data.path()).is_err());
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        let other = tempfile::tempdir().unwrap();
        symlink(&path, other.path().join("fleet.token")).unwrap();
        assert!(serve_fleet_token(other.path()).is_err());
        std::fs::write(&path, "partial").unwrap();
        assert!(serve_fleet_token(data.path()).is_err());
    }
}
