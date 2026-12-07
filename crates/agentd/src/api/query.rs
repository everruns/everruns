//! Linearizable metadata reads without appending Raft log entries.

use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;

use crate::node::Node;
use crate::state::{Command, Response};

pub(super) async fn query(
    State(node): State<Arc<Node>>,
    Json(command): Json<Command>,
) -> Result<Json<Response>, (StatusCode, String)> {
    // THREAT[TM-AUTH-043]: the shared listener authenticates /shard/*;
    // additionally accept only read-only commands on this new route.
    if !matches!(command, Command::Tenant { .. } | Command::Locate { .. }) {
        return Err((StatusCode::BAD_REQUEST, "not a read-only command".into()));
    }
    crate::api_files::read_barrier(&node)
        .await
        .map_err(|error| (StatusCode::SERVICE_UNAVAILABLE, error.to_string()))?;
    let state = node.shared.state.read();
    Ok(Json(match command {
        Command::Tenant { session } => state.tenant_response(session),
        Command::Locate { session } => state.locate_response(session),
        _ => unreachable!("validated read-only command"),
    }))
}
