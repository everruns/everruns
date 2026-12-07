//! Protocol finalization on a shard's authenticated internal API.

use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use serde::Deserialize;

use crate::node::Node;

#[derive(Deserialize)]
pub(super) struct ProtocolVersion {
    version: u32,
}

pub(super) async fn finalize(
    State(node): State<Arc<Node>>,
    Json(body): Json<ProtocolVersion>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    if !node.is_leader() {
        return Err((StatusCode::MISDIRECTED_REQUEST, "not the leader".into()));
    }
    node.finalize_protocol(body.version)
        .await
        .map_err(|error| (StatusCode::CONFLICT, error.to_string()))?;
    Ok(Json(
        serde_json::json!({ "active_protocol_version": body.version }),
    ))
}
