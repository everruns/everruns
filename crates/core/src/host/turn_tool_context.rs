//! Assembling the per-turn tool context an adapter's services hang off.
//!
// Split out of `host.rs` (EVE / #3709): the file is on the size ratchet's
// debt list, and this is the part of it a capability-gated extension touches.

use crate::tool_context::ToolContextServices;
use everruns_contracts::CapabilityRef;
use everruns_contracts::typed_id::{AgentId, SessionId};
use std::sync::Arc;

use crate::ToolRegistry;
use crate::host::SessionMutatorExt;
use crate::host::runtime_host::{RuntimeHostAdapter, ToolContextRequest};
use crate::org_public_id_from_internal;

/// Resolve authorities once per phase. Never reuse a model step's permissions
/// for dispatch: session tools and budgets can change between those boundaries.
pub(super) struct PhaseServices {
    pub org_id: i64,
    pub session_id: SessionId,
    pub session: crate::host::SessionServices,
    pub policies: crate::host::TurnPolicies,
    pub effort: crate::host::ReasoningControl,
}

impl PhaseServices {
    pub fn resolve(
        adapter: &impl RuntimeHostAdapter,
        org_id: i64,
        session_id: SessionId,
        agent_id: Option<AgentId>,
    ) -> Self {
        Self {
            org_id,
            session_id,
            session: adapter.session_services(org_id),
            policies: adapter.turn_policies(org_id, agent_id),
            effort: adapter.reasoning_control(session_id),
        }
    }
}

pub(crate) struct RuntimeToolCapabilityContext {
    pub(crate) subagent_nesting_policy: crate::delegation_services::SubagentNestingPolicy,
    pub(crate) resolved_capabilities: Vec<CapabilityRef>,
}

pub(crate) fn runtime_tool_context_services<A: RuntimeHostAdapter>(
    adapter: &A,
    phase: &PhaseServices,
    tool_registry: Option<Arc<ToolRegistry>>,
    mcp_invoker: Option<Arc<dyn crate::McpToolInvoker>>,
    capability_context: RuntimeToolCapabilityContext,
) -> ToolContextServices {
    let (org_id, session_id) = (phase.org_id, phase.session_id);
    let extensions = {
        let mut extensions = adapter.tool_context_extensions(ToolContextRequest {
            org_id,
            session_id,
            resolved_capabilities: &capability_context.resolved_capabilities,
        });
        extensions.insert(Arc::new(SessionMutatorExt(adapter.session_mutator(org_id))));
        extensions
    };
    let public_org_id: everruns_contracts::typed_id::OrgId = org_public_id_from_internal(org_id)
        .parse()
        .expect("internal org id converts to valid public org id");
    // Every tenant request leaving through this turn's tools carries its org
    // and session, so the egress boundary can audit and police it per org.
    let services = adapter.tool_services(org_id, session_id);
    let egress_service = services.egress_service.map(|inner| {
        Arc::new(crate::ScopedEgressService::new(
            inner,
            crate::EgressScope {
                org_id: Some(public_org_id),
                session_id: Some(session_id),
            },
        )) as Arc<dyn crate::EgressService>
    });
    ToolContextServices {
        file_store: Some(adapter.file_store(org_id)),
        storage_store: phase.session.storage.clone(),
        image_store: services.image_artifact_store,
        provider_credential_store: services.provider_credential_store,
        utility_llm_service: services.utility_llm_service,
        decisions: services.decisions,
        mcp_invoker,
        egress_service,
        message_retriever: Some(adapter.message_store()),
        session_store: Some(adapter.session_store(org_id)),
        agent_store: Some(adapter.agent_store(org_id)),
        connection_resolver: phase.session.connections.clone(),
        schedule_store: services.schedule_store,
        subagent_delegate: services.subagent_delegate,
        extensions,
        leased_resource_store: services.leased_resource_store,
        session_resource_registry: services.session_resource_registry,
        session_task_registry: phase.session.tasks.clone(),
        event_emitter: Some(adapter.event_emitter()),
        capability_registry: Some(adapter.capability_registry()),
        tool_registry,
        org_id: Some(public_org_id),
        network_access: None,
        budget_checker: phase.policies.budget.clone(),
        session_creation_authority: services.session_creation_authority,
        subagent_spawn_store: services.subagent_spawn_store,
        subagent_nesting_policy: capability_context.subagent_nesting_policy,
        reasoning_effort_handle: phase.effort.live.clone(),
    }
}

/// What a turn's tools receive from `adapter` for a session with
/// `capabilities`, by name ([`ToolContextServices::installed`]).
///
/// Diagnostics for the v2 parity verifier (`verifiers/v2-parity`, W1), which
/// compares it with what agentd hands the same capability's tools. The tool
/// registry is always there; the MCP invoker, which a turn gets only when it
/// has MCP servers, is left out.
#[doc(hidden)]
pub fn runtime_tool_context_wiring<A: RuntimeHostAdapter>(
    adapter: &A,
    org_id: i64,
    session_id: SessionId,
    capabilities: Vec<CapabilityRef>,
) -> Vec<String> {
    runtime_tool_context_services(
        adapter,
        &PhaseServices::resolve(adapter, org_id, session_id, None),
        Some(Arc::new(ToolRegistry::new())),
        None,
        RuntimeToolCapabilityContext {
            subagent_nesting_policy: Default::default(),
            resolved_capabilities: capabilities,
        },
    )
    .installed()
}
