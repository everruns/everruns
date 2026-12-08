//! Fence one-org restore before draining old-branch feed pointers.
use crate::{
    api::Lookup,
    gateway::Gateway,
    node::Node,
    state::{Command, Response, ShardId},
};
use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use everruns_contracts::typed_id::SessionId;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Token {
    incarnation: u64,
    generation: u64,
    current_branch: u64,
    expected_pending: Option<u64>,
}

pub(crate) async fn token(
    State(node): State<Arc<Node>>,
    Path(id): Path<String>,
) -> Result<Json<Lookup<Token>>, (StatusCode, String)> {
    let session: SessionId = crate::gateway::parse(&id)?;
    crate::api_files::read_barrier(&node)
        .await
        .map_err(|error| (StatusCode::SERVICE_UNAVAILABLE, error.to_string()))?;
    let state = node.shared.state.read();
    let found = if state.deleted.contains(&session) {
        Lookup::Missing
    } else if let Some(session) = state.sessions.get(&session) {
        Lookup::Here(Token {
            incarnation: state.incarnation.max(1),
            generation: session.generation,
            current_branch: session.branch,
            expected_pending: session.revert_pending,
        })
    } else if let Some(left) = state.forwarded.get(&session) {
        Lookup::Moved { shard: left.shard }
    } else {
        Lookup::Missing
    };
    Ok(Json(found))
}

pub(crate) async fn prepare(
    gateway: &Gateway,
    shard: ShardId,
    session: SessionId,
    branch: u64,
) -> anyhow::Result<()> {
    let report: crate::inspect::ShardReport = gateway
        .call(shard, "/shard/inspect", None)
        .await
        .map_err(|(_, error)| anyhow::anyhow!(error))?;
    anyhow::ensure!(
        report.active_protocol_version >= 4,
        "safe org restore requires protocol 4; finish the all-member upgrade, drain legacy feed pointers, then finalize each next version through POST /v1/shards/{shard}/protocol/finalize with {{\"version\":<next>}} before retrying restore"
    );
    let found: Lookup<Token> = gateway
        .call(
            shard,
            &format!("/shard/sessions/{session}/restore-token"),
            None,
        )
        .await
        .map_err(|(_, error)| anyhow::anyhow!(error))?;
    let Lookup::Here(token) = found else {
        return Ok(());
    };
    let response = gateway
        .propose(
            shard,
            &Command::RevertPrepare {
                session,
                branch,
                incarnation: token.incarnation,
                generation: token.generation,
                current_branch: token.current_branch,
                expected_pending: token.expected_pending,
            },
        )
        .await
        .map_err(|(_, error)| anyhow::anyhow!(error))?;
    anyhow::ensure!(
        matches!(
            response,
            Response::Ok
                | Response::Duplicate
                | Response::Frozen
                | Response::Moved { .. }
                | Response::NotFound
        ),
        "restore prepare refused: {response:?}"
    );
    Ok(())
}
