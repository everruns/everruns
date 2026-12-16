//! The model and tool surface a reason step assembles, shared by the reason
//! itself and by callers that need the same surface without running one.
//!
//! Decision: resuming a turn from the log decides which unfinished calls run
//! again by looking each call's tool up in the surface a reason on this host
//! would hand its act. That surface is not the plain assembled context: the
//! reason adds the host's augmented tools (`HostToolAugmentor`) to the MCP
//! tools `load_resolved_turn_for_execution` returns, and hides `query_history`
//! when the executor does not register it. Building both from these helpers
//! keeps them from drifting apart.

use super::message_filter_only::MessageFilterOnlyCapability;
use super::*;

/// Add the host's augmented tools to the MCP tool definitions a reason
/// exposes, as every reason on this host does.
pub(super) async fn augment_reason_tools<A: RuntimeHostAdapter>(
    adapter: &A,
    phase: &PhaseServices,
    mcp_tool_definitions: &mut Vec<ToolDefinition>,
) -> everruns_contracts::error::Result<()> {
    if let Some(augmentor) = &phase.session.augmentor {
        augmentor
            .augment_reason_tools(
                phase.session_id,
                adapter.session_store(phase.org_id),
                phase.session.tasks.clone(),
                mcp_tool_definitions,
            )
            .await?;
    }
    // `list_mcp_resources` / `read_mcp_resource` join any turn with an MCP
    // server (knowledge/integrations/mcp-resources.md, D1).
    crate::add_mcp_resource_tool_definitions(mcp_tool_definitions);
    Ok(())
}

/// Capabilities the host's augmentor hides from `session_id`'s reasons.
pub(super) async fn hidden_reason_capabilities<A: RuntimeHostAdapter>(
    adapter: &A,
    phase: &PhaseServices,
) -> everruns_contracts::error::Result<Vec<&'static str>> {
    match &phase.session.augmentor {
        Some(augmentor) => {
            augmentor
                .hidden_reason_capabilities(phase.session_id, adapter.session_store(phase.org_id))
                .await
        }
        None => Ok(Vec::new()),
    }
}

/// The capability registry a reason assembles its model surface from.
///
/// When the executor does not register `query_history`, its owning
/// capability keeps only its message filter for this turn, as does every
/// capability in `hidden` (`hidden_reason_capabilities`).
pub(super) fn reason_capability_registry<A: RuntimeHostAdapter>(
    adapter: &A,
    query_history_allowed: bool,
    hidden: &[&str],
) -> CapabilityRegistry {
    let mut registry = adapter.capability_registry();
    for id in hidden {
        if let Some(capability) = registry.get(id).map(Arc::clone) {
            registry.register(MessageFilterOnlyCapability(capability));
        }
    }
    if !query_history_allowed {
        // Persisted history may contain raw text removed by earlier prompt
        // hooks. Preserve the owning capability's message filter while
        // suppressing its prompt/tool contributions for this turn. Tool
        // ownership is discovered through the neutral capability contract;
        // host does not depend on a concrete implementation or capability ID.
        let query_history_owner = registry
            .list()
            .into_iter()
            .find(|capability| {
                capability
                    .tool_definitions()
                    .iter()
                    .any(|tool| tool.name() == "query_history")
            })
            .map(Arc::clone);
        if let Some(capability) = query_history_owner {
            registry.register(MessageFilterOnlyCapability(capability));
        }
    }
    registry
}

/// The turn context a reason of `session_id` on this host would assemble
/// now, without running the reason or its prompt hooks. Its
/// `turn_agent.tools` is the tool surface that reason hands its act.
pub(crate) async fn reason_turn_context<A: RuntimeHostAdapter>(
    adapter: &A,
    org_id: i64,
    session_id: SessionId,
    input_message_id: MessageId,
) -> everruns_contracts::error::Result<AssembledTurnContext> {
    let mut turn_inputs = adapter
        .load_resolved_turn_for_execution(org_id, session_id, input_message_id)
        .await?;
    let phase = PhaseServices::resolve(adapter, org_id, session_id, turn_inputs.snapshot.agent_id);
    let executor = load_execution_capabilities(
        adapter,
        &phase,
        execution_capabilities::Surface::Model(&turn_inputs.snapshot),
    )
    .await?;
    let query_history_allowed = executor.tool_registry.get("query_history").is_some();
    augment_reason_tools(adapter, &phase, &mut turn_inputs.mcp_tool_definitions).await?;
    let hidden = hidden_reason_capabilities(adapter, &phase).await?;
    let registry = reason_capability_registry(adapter, query_history_allowed, &hidden);
    crate::host::runtime_context::assemble_turn_context_from_snapshot(
        turn_inputs.snapshot,
        adapter.message_store().as_ref(),
        adapter.provider_store(org_id).as_ref(),
        &registry,
        &adapter.driver_registry(),
        &turn_inputs.mcp_tool_definitions,
        Some(adapter.file_store(org_id)),
        phase.session.storage,
    )
    .await
}
