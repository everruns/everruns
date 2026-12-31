//! The directory shard's reads behind the namespace API (`install.rs`,
//! `namespace_sessions.rs`), feed replay on a node, and the link
//! capabilities a controller's nodes read.
//!
//! Decisions:
//! - Config is one command in the directory shard's Raft (`install.rs`
//!   `push`); these routes only read it.
//! - The directory reads are answered by its leader only (a follower
//!   answers 503 and the gateway tries the next member), so a create right
//!   after a push sees that push.
//! - `ConfigDiff` takes what the restored controller knows in the request
//!   body (`POST .../config/unknown`): the data plane can't tell on its own
//!   which of its revisions a restored database lost.
//! - The private `/dp/v1/orgs/...` routes a control plane once drove are
//!   gone (2026-12-25): the namespace API is the one way in.

use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};

use crate::dp::{
    AgentDefinition, CommandStatus, ConfigDiff, ConfigKnown, ConfigPosition, SealedSecret,
};
use crate::gateway::Gateway;
use crate::node::Node;

/// The largest session command body: a whole file or database, base64
/// encoded (a third larger), with room for the JSON around it.
pub(crate) const COMMAND_MAX: usize = {
    let file = crate::api_files::FILE_MAX * 2;
    let database =
        (everruns::database::runtime::limits::MAX_DB_SIZE_BYTES as usize) / 3 * 4 + (1 << 20);
    if file > database { file } else { database }
};

type ApiError = (StatusCode, String);

pub(crate) async fn capabilities(
    State(gateway): State<Arc<Gateway>>,
) -> Json<crate::dp::LinkCapabilities> {
    let mut capabilities = crate::dp::LinkCapabilities::data_plane();
    if gateway.install().is_some() {
        // A standalone gateway also consumes its nodes' feed. Keep one route
        // owner and advertise only the install consumer's implemented methods.
        capabilities
            .features
            .extend(crate::install_stream::control_capabilities(&gateway).features);
    }
    if runtime_ready::fleet(&gateway).await {
        capabilities
            .features
            .insert(crate::dp::INJECTED_RUNTIME_SERVICES.into());
    }
    Json(capabilities)
}

mod runtime_ready;

/// The directory shard's reads, and feed replay, on a node.
pub fn shard_router(node: Arc<Node>) -> Router {
    Router::new()
        .route("/shard/orgs/{org}/config", get(shard_position))
        .route("/shard/orgs/{org}/agents/{agent}", get(shard_agent))
        .route(
            "/shard/orgs/{org}/catalog/agents/{agent}",
            get(shard_catalog_agent),
        )
        .route(
            "/shard/orgs/{org}/catalog/harnesses/{harness}",
            get(shard_catalog_harness),
        )
        .route("/shard/orgs/{org}/full", get(shard_full))
        .route("/shard/orgs/{org}/taps", get(shard_taps))
        .route("/shard/orgs/{org}/commands/{command}", get(shard_command))
        .route("/shard/orgs/{org}/diff", post(shard_diff))
        .route(
            "/shard/orgs/{org}/secrets/{secret}",
            get(shard_secret).post(shard_secret),
        )
        .route(
            "/shard/orgs/{org}/data-key",
            get(shard_data_key).post(shard_data_key),
        )
        .route(
            "/shard/orgs/{org}/runtime-policy",
            get(shard_runtime_policy).post(shard_runtime_policy),
        )
        .route(
            "/shard/orgs/{org}/connections/{connection}",
            get(shard_connection).post(shard_connection),
        )
        .route(
            "/shard/sessions/labelled",
            post(crate::install::shard_labelled),
        )
        .route("/shard/tenants", get(shard_tenants).post(shard_tenants))
        .route("/shard/orgs", get(shard_orgs))
        .route(
            "/shard/feed/archive",
            post(crate::stream::feed_replay_api::shard_feed_archive),
        )
        .route(
            "/shard/feed/tail",
            post(crate::install_stream::tail::shard_feed_tail),
        )
        .with_state(node.clone())
        .merge(crate::model_listing::router(node.clone()))
        .merge(admin_router(node))
}

/// The directory's live namespaces (orgs with a data key, not dropped).
async fn shard_orgs(State(node): State<Arc<Node>>) -> Result<Json<Vec<String>>, ApiError> {
    leader_only(&node)?;
    let state = node.shared.state.read();
    Ok(Json(
        state
            .orgs
            .orgs
            .iter()
            .filter(|(_, c)| !c.deleted && c.data_key.is_some())
            .map(|(org, _)| org.clone())
            .collect(),
    ))
}

/// Feed replay on a node, behind the link's token.
fn admin_router(node: Arc<Node>) -> Router {
    Router::new()
        .route(
            crate::dp::FEED_REPLAY_PATH,
            post(crate::stream::feed_replay_api::replay),
        )
        .layer(axum::middleware::from_fn_with_state(
            node.cfg
                .control_plane
                .as_ref()
                .map_or_else(crate::node_control::link_token, |cp| cp.token.clone())
                .map(Arc::from),
            crate::node_control::require_link_token,
        ))
        .with_state(node)
}

/// `definition` running the pinned sandbox `entry`: it replaces the
/// agent's other compute (a shell, the workspace's own file tools), as the
/// platform's workers apply a managed sandbox.
pub(crate) fn with_capability(definition: &mut serde_json::Value, entry: serde_json::Value) {
    if !definition["capabilities"].is_array() {
        definition["capabilities"] = serde_json::json!([]);
    }
    if let Some(capabilities) = definition["capabilities"].as_array_mut() {
        capabilities.retain(|c| {
            let id = c["ref"].as_str().or_else(|| c.as_str()).unwrap_or_default();
            !crate::sandbox::REPLACED.contains(&id)
        });
        capabilities.push(entry);
    }
}

impl Gateway {
    /// `org`'s current revision of `agent`.
    /// The org's agent whose card names the host's agent `agent`, if any.
    pub async fn catalog_agent(
        &self,
        org: &str,
        agent: &str,
    ) -> Result<Option<AgentDefinition>, ApiError> {
        let directory = self.directory_shard()?;
        self.call(
            directory,
            &format!("/shard/orgs/{org}/catalog/agents/{agent}"),
            None,
        )
        .await
    }

    /// The host's harness `harness`, as the org's catalog carries it.
    pub async fn catalog_harness(
        &self,
        org: &str,
        harness: &str,
    ) -> Result<Option<serde_json::Value>, ApiError> {
        let directory = self.directory_shard()?;
        self.call(
            directory,
            &format!("/shard/orgs/{org}/catalog/harnesses/{harness}"),
            None,
        )
        .await
    }

    pub async fn agent_revision(
        &self,
        org: &str,
        agent: &str,
    ) -> Result<AgentDefinition, ApiError> {
        let directory = self.directory_shard()?;
        let found: Option<AgentDefinition> = self
            .call(
                directory,
                &format!("/shard/orgs/{org}/agents/{agent}"),
                None,
            )
            .await?;
        found.ok_or((
            StatusCode::NOT_FOUND,
            format!("org {org} has no agent {agent}"),
        ))
    }
}

pub(crate) fn leader_only(node: &Node) -> Result<(), ApiError> {
    if node.is_leader() {
        Ok(())
    } else {
        Err((StatusCode::SERVICE_UNAVAILABLE, "not the leader".into()))
    }
}

async fn shard_position(
    State(node): State<Arc<Node>>,
    Path(org): Path<String>,
) -> Result<Json<ConfigPosition>, ApiError> {
    leader_only(&node)?;
    let state = node.shared.state.read();
    Ok(Json(
        state
            .orgs
            .orgs
            .get(&org)
            .map(|c| ConfigPosition {
                epoch: c.epoch,
                applied_version: c.applied_version,
            })
            .unwrap_or_default(),
    ))
}

async fn shard_agent(
    State(node): State<Arc<Node>>,
    Path((org, agent)): Path<(String, String)>,
) -> Result<Json<Option<AgentDefinition>>, ApiError> {
    leader_only(&node)?;
    let state = node.shared.state.read();
    Ok(Json(
        state
            .orgs
            .orgs
            .get(&org)
            .and_then(|c| c.agents.get(&agent))
            .cloned(),
    ))
}

/// The org's agent whose card names the host's agent `agent` (parity gap
/// 9): the agent on its own harness.
async fn shard_catalog_agent(
    State(node): State<Arc<Node>>,
    Path((org, agent)): Path<(String, String)>,
) -> Result<Json<Option<AgentDefinition>>, ApiError> {
    leader_only(&node)?;
    let state = node.shared.state.read();
    Ok(Json(state.orgs.orgs.get(&org).and_then(|c| {
        c.agents
            .values()
            .find(|a| a.card.as_ref().is_some_and(|card| card.agent_id == agent))
            .cloned()
    })))
}

/// The host's harness `harness` as a card of one of the org's agents
/// carries it, inheritance resolved.
async fn shard_catalog_harness(
    State(node): State<Arc<Node>>,
    Path((org, harness)): Path<(String, String)>,
) -> Result<Json<Option<serde_json::Value>>, ApiError> {
    leader_only(&node)?;
    let state = node.shared.state.read();
    Ok(Json(state.orgs.orgs.get(&org).and_then(|c| {
        c.agents
            .values()
            .filter_map(|a| a.card.as_ref())
            .find(|card| card.harness_id == harness)
            .map(|card| card.harness.clone())
    })))
}

/// A bounded local applied snapshot, not the directory's desired policy.
/// Poll each replica when qualifying propagation; this read never finalizes,
/// proposes or waits for a leader's read index. The enclosing node listener
/// applies its existing private fleet-token check to every /shard route.
async fn shard_taps(
    State(node): State<Arc<Node>>,
    Path(org): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    if org.len() > 1024 {
        return Err((
            StatusCode::BAD_REQUEST,
            "organization id exceeds diagnostic bound".into(),
        ));
    }
    let state = node.shared.state.read();
    let types = applied_tap_types(&state, &org)?;
    Ok(Json(
        serde_json::json!({"shard":node.cfg.shard,"node":node.cfg.node_id,
        "applied":state.last_applied.map_or(0,|id|id.index),"types":types}),
    ))
}

fn applied_tap_types(state: &crate::state::ShardState, org: &str) -> Result<Vec<String>, ApiError> {
    let types = state
        .orgs
        .taps
        .get(org)
        .map(Vec::as_slice)
        .unwrap_or_default();
    // THREAT[TM-DOS-064]: do not clone arbitrary authenticated config payloads.
    // Refusal changes no policy and emits no incomplete readiness snapshot.
    if types.len() > 256
        || types
            .iter()
            .try_fold(0usize, |bytes, name| bytes.checked_add(name.len()))
            .is_none_or(|bytes| bytes > 64 * 1024)
    {
        return Err((
            StatusCode::PAYLOAD_TOO_LARGE,
            "applied tap snapshot exceeds diagnostic bounds".into(),
        ));
    }
    Ok(types.to_vec())
}

#[cfg(test)]
mod applied_tap_tests {
    use super::*;

    #[test]
    fn desired_policy_does_not_masquerade_as_applied_taps_or_leak_other_orgs() {
        let mut state = crate::state::ShardState::default();
        let mut config = crate::control::OrgConfig::default();
        config.policy.events = vec!["turn.completed".into()];
        state.orgs.orgs.insert("org-a".into(), config);
        state
            .orgs
            .taps
            .insert("org-b".into(), vec!["tool.completed".into()]);
        assert!(applied_tap_types(&state, "org-a").unwrap().is_empty());
        state
            .orgs
            .taps
            .insert("org-a".into(), vec!["turn.completed".into()]);
        assert_eq!(
            applied_tap_types(&state, "org-a").unwrap(),
            vec!["turn.completed"]
        );
        assert!(applied_tap_types(&state, "missing").unwrap().is_empty());
    }

    #[test]
    fn oversized_applied_policies_are_refused_without_a_partial_snapshot() {
        let mut state = crate::state::ShardState::default();
        for types in [vec!["x".to_owned(); 257], vec!["x".repeat(64 * 1024 + 1)]] {
            state.orgs.taps.insert("org-a".into(), types);
            assert_eq!(
                applied_tap_types(&state, "org-a").unwrap_err().0,
                StatusCode::PAYLOAD_TOO_LARGE
            );
        }
    }
}

/// `org`'s whole config without its data key (an export).
async fn shard_full(
    State(node): State<Arc<Node>>,
    Path(org): Path<String>,
) -> Result<Json<Option<crate::control::OrgConfig>>, ApiError> {
    leader_only(&node)?;
    let state = node.shared.state.read();
    Ok(Json(state.orgs.orgs.get(&org).cloned().map(|mut c| {
        c.data_key = None;
        c
    })))
}

async fn shard_command(
    State(node): State<Arc<Node>>,
    Path((org, command)): Path<(String, String)>,
) -> Result<Json<Option<CommandStatus>>, ApiError> {
    leader_only(&node)?;
    let state = node.shared.state.read();
    Ok(Json(
        state
            .orgs
            .orgs
            .get(&org)
            .and_then(|c| c.command(&command))
            .cloned(),
    ))
}

async fn shard_diff(
    State(node): State<Arc<Node>>,
    Path(org): Path<String>,
    Json(known): Json<ConfigKnown>,
) -> Result<Json<ConfigDiff>, ApiError> {
    leader_only(&node)?;
    let state = node.shared.state.read();
    Ok(Json(
        state
            .orgs
            .orgs
            .get(&org)
            .map(|c| c.diff(&known))
            .unwrap_or_default(),
    ))
}

/// A sealed secret and the org's wrapped data key: what an executor needs
/// to unseal it in memory.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SecretForExecutor {
    pub secret: SealedSecret,
    pub data_key: crate::control::WrappedKey,
}

impl SecretForExecutor {
    /// Open the secret in memory with the data plane's key.
    pub fn open(
        &self,
        org: &str,
        dp_key: &everruns_contracts::dataplane_seal::Key,
    ) -> Result<Vec<u8>, everruns_contracts::dataplane_seal::SealError> {
        use everruns_contracts::dataplane_seal::{SealError, unseal, unwrap_data_key};
        if self.secret.data_key_id != self.data_key.data_key_id {
            return Err(SealError(format!(
                "the secret is sealed under {}, the org's key is {}",
                self.secret.data_key_id, self.data_key.data_key_id
            )));
        }
        let key = unwrap_data_key(
            dp_key,
            org,
            &self.data_key.data_key_id,
            &self.data_key.wrapped,
        )?;
        unseal(&key, org, &self.secret)
    }
}

async fn shard_secret(
    State(node): State<Arc<Node>>,
    Path((org, secret)): Path<(String, String)>,
) -> Result<Json<Option<SecretForExecutor>>, ApiError> {
    leader_only(&node)?;
    let state = node.shared.state.read();
    Ok(Json(state.orgs.orgs.get(&org).and_then(|c| {
        Some(SecretForExecutor {
            secret: c.secrets.get(&secret)?.clone(),
            data_key: c.data_key.clone()?,
        })
    })))
}

/// `org`'s data key, wrapped under the data plane's key: what an executor
/// seals and opens the org's session secrets with (`session_secrets.rs`).
async fn shard_data_key(
    State(node): State<Arc<Node>>,
    Path(org): Path<String>,
) -> Result<Json<Option<crate::control::WrappedKey>>, ApiError> {
    leader_only(&node)?;
    let state = node.shared.state.read();
    Ok(Json(
        state.orgs.orgs.get(&org).and_then(|c| c.data_key.clone()),
    ))
}

/// `org`'s connection, for the executor that runs a turn needing it (its
/// token stays sealed: the executor opens it with `secrets`).
async fn shard_connection(
    State(node): State<Arc<Node>>,
    Path((org, connection)): Path<(String, String)>,
) -> Result<Json<Option<everruns_contracts::dataplane::Connection>>, ApiError> {
    leader_only(&node)?;
    let state = node.shared.state.read();
    Ok(Json(
        state
            .orgs
            .orgs
            .get(&org)
            .and_then(|c| c.connections.get(&connection).cloned()),
    ))
}

/// The tenants that may not start turns; shard leaders and executors poll
/// it (see `tenants.rs`).
async fn shard_tenants(
    State(node): State<Arc<Node>>,
) -> Result<Json<crate::tenants::Tenants>, ApiError> {
    leader_only(&node)?;
    let state = node.shared.state.read();
    Ok(Json(crate::tenants::Tenants {
        stopped: state.orgs.stopped(),
        taps: state.orgs.policy_taps(),
        limits: state.orgs.turn_limits(),
    }))
}

/// Whole typed runtime policy; never decoded from a connection identifier.
async fn shard_runtime_policy(
    State(node): State<Arc<Node>>,
    Path(org): Path<String>,
) -> Result<Json<Option<everruns_contracts::runtime::runtime_policy::RuntimePolicy>>, ApiError> {
    leader_only(&node)?;
    Ok(Json(
        node.shared
            .state
            .read()
            .orgs
            .orgs
            .get(&org)
            .and_then(|config| config.runtime_policy.clone()),
    ))
}
