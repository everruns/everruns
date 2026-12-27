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
    let report = runtime_readiness(
        protocol,
        node.cfg.executors == crate::node::ExecutorMode::InNode,
        &node.dispatch,
        term,
    );
    Ok(Json(report))
}

fn runtime_readiness(
    protocol: u32,
    in_node: bool,
    dispatch: &crate::dispatch::Dispatch,
    term: u64,
) -> serde_json::Value {
    // A fresh shard can serve turns while the protocol upgrade timer runs.
    // Only advertise injected runtime support after the voter fence advances.
    let executor_ready = in_node || dispatch.runtime_executor_ready(term);
    serde_json::json!({
        "executor_ready": executor_ready,
        "injected_runtime": protocol >= 5 && executor_ready,
    })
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
        let report = |protocol, local, term| runtime_readiness(protocol, local, &dispatch, term);
        assert_eq!(report(4, true, 1)["injected_runtime"], false);
        assert_eq!(report(5, false, 1)["executor_ready"], false);
        assert_eq!(report(5, false, 1)["injected_runtime"], false);
        dispatch.observe_runtime_executor(1, 10, true, 64, false);
        assert_eq!(report(1, false, 1)["executor_ready"], true);
        assert_eq!(report(1, false, 1)["injected_runtime"], false);
        assert_eq!(report(5, false, 1)["injected_runtime"], true);
        assert_eq!(report(5, false, 2)["executor_ready"], false);
        assert_eq!(report(5, false, 2)["injected_runtime"], false);
        assert_eq!(report(5, true, 2)["injected_runtime"], true);
    }
}
