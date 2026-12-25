//! What stays of moving v1 sessions onto a data plane (the move itself was
//! removed on 2026-12-25, after every hosted org had moved and 0.55 shipped
//! the automatic move for installs): where a moved session's v1 history
//! ends, and a v1 session row's own settings as a layer.

use everruns_contracts::runtime::config_layer::AgentConfigOverlay;
use everruns_contracts::typed_id::SessionId;

use crate::storage::SessionRow;

/// The last v1 event of a session moved from v1, whose earlier events,
/// trace and cost stay in the control plane; `None` for a session that
/// started on the data plane, or one not moved yet. Reads that answer for
/// the whole session (Trace, Cost, spend) put that history first.
pub async fn v1_history_end(
    db: &crate::storage::Database,
    session: SessionId,
) -> anyhow::Result<Option<i32>> {
    Ok(db
        .dp_session_move(&session.to_string())
        .await?
        .filter(|moved| moved.state == "done")
        .and_then(|moved| moved.from_sequence)
        .filter(|last| *last > 0))
}

/// The session's own settings, as a layer over its agent.
pub(crate) fn layer(row: &SessionRow) -> Option<AgentConfigOverlay> {
    let layer = AgentConfigOverlay {
        system_prompt: row
            .system_prompt
            .clone()
            .filter(|prompt| !prompt.trim().is_empty()),
        tools: serde_json::from_value(row.tools.clone()).unwrap_or_default(),
        mcp_servers: serde_json::from_value(row.mcp_servers.clone()).unwrap_or_default(),
        network_access: row
            .network_access
            .clone()
            .and_then(|value| serde_json::from_value(value).ok()),
        max_iterations: crate::max_iterations::from_db(row.max_iterations),
        parallel_tool_calls: row.parallel_tool_calls,
        default_model_id: row.model_id,
        // Its own capabilities (a sandbox one is stripped later, the data
        // plane pins its own) and a room's explicit sends, as a new v2
        // session's layer carries them (`sessions::session_layer`): a moved
        // session lost both (v2 parity S1).
        capabilities: serde_json::from_value(row.capabilities.clone()).unwrap_or_default(),
        communication: row
            .hints
            .as_ref()
            .and_then(|hints| {
                hints.get(everruns_contracts::runtime::config_layer::COMMUNICATION_HINT)
            })
            .and_then(|value| serde_json::from_value(value.clone()).ok()),
        ..AgentConfigOverlay::default()
    };
    let empty = layer.system_prompt.is_none()
        && layer.capabilities.is_empty()
        && layer.communication.is_none()
        && layer.tools.is_empty()
        && layer.mcp_servers.is_empty()
        && layer.network_access.is_none()
        && layer.max_iterations.is_none()
        && layer.parallel_tool_calls.is_none()
        && layer.default_model_id.is_none();
    (!empty).then_some(layer)
}
