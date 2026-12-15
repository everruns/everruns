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

/// Runtime declaration support is a fleet ratchet, not this HTTP process's
/// version. Protocol5 proves the voter fence; fresh same-term executor
/// observations prove that a supporting host is available for future work.
pub(super) async fn runtime_capabilities(
    State(node): State<Arc<Node>>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    if !node.is_leader() {
        return Err((StatusCode::MISDIRECTED_REQUEST, "not the leader".into()));
    }
    let protocol = node.shared.state.read().active_protocol_version();
    let term = node.raft.metrics().borrow().current_term;
    let ready = runtime_ready(
        protocol,
        node.cfg.executors == crate::node::ExecutorMode::InNode,
        &node.dispatch,
        term,
    );
    Ok(Json(serde_json::json!({"injected_runtime":ready})))
}

fn runtime_ready(
    protocol: u32,
    in_node: bool,
    dispatch: &crate::dispatch::Dispatch,
    term: u64,
) -> bool {
    protocol >= 5 && (in_node || dispatch.runtime_executor_ready(term))
}
pub(super) fn routes() -> axum::Router<Arc<Node>> {
    axum::Router::new()
        .route("/shard/protocol/finalize", axum::routing::post(finalize))
        .route(
            "/shard/runtime-capabilities",
            axum::routing::get(runtime_capabilities),
        )
}

#[cfg(test)]
mod readiness_tests {
    use super::*;
    #[test]
    fn protocol_four_or_an_unobserved_external_pool_cannot_publish_runtime_five() {
        let dispatch = crate::dispatch::Dispatch::default();
        assert!(!runtime_ready(4, true, &dispatch, 1));
        assert!(!runtime_ready(5, false, &dispatch, 1));
        dispatch.observe_runtime_executor(1, 10, true, 64, false);
        assert!(runtime_ready(5, false, &dispatch, 1));
        assert!(!runtime_ready(5, false, &dispatch, 2));
        assert!(runtime_ready(5, true, &dispatch, 2));
    }
}
