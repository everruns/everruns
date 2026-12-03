//! What a tool context carries, by name: diagnostics for the v2 parity
//! verifier (`verifiers/v2-parity`, point W1), kept apart from the contract.

use super::*;

impl ToolContextService {
    /// Every service, in declaration order.
    pub const ALL: &'static [ToolContextService] = &[
        Self::SessionFileSystem,
        Self::SessionStorageStore,
        Self::ImageArtifactStore,
        Self::ProviderCredentialStore,
        Self::UtilityLlmService,
        Self::DecisionsService,
        Self::McpInvoker,
        Self::EgressService,
        Self::MessageRetriever,
        Self::SessionStore,
        Self::AgentStore,
        Self::ConnectionResolver,
        Self::ScheduleStore,
        Self::SubagentSessionDelegate,
        Self::LeasedResourceStore,
        Self::SessionResourceRegistry,
        Self::SessionTaskRegistry,
        Self::EventEmitter,
        Self::CapabilityRegistry,
        Self::ToolRegistry,
        Self::OrgId,
        Self::BudgetChecker,
        Self::SessionCreationAuthority,
        Self::SubagentSpawnStore,
        Self::ReasoningEffortHandle,
    ];
}

impl ToolContextServices {
    /// What tools built from these services receive, by name ([`wiring`]).
    pub fn installed(&self) -> Vec<String> {
        wiring(|service| self.provides(service), &self.extensions)
    }
}

impl ToolContext {
    /// Whether this context carries `service`.
    pub fn provides(&self, service: ToolContextService) -> bool {
        match service {
            ToolContextService::SessionFileSystem => self.file_store.is_some(),
            ToolContextService::SessionStorageStore => self.storage_store.is_some(),
            ToolContextService::ImageArtifactStore => self.image_store.is_some(),
            ToolContextService::ProviderCredentialStore => self.provider_credential_store.is_some(),
            ToolContextService::UtilityLlmService => self.utility_llm_service.is_some(),
            ToolContextService::DecisionsService => self.decisions.is_some(),
            ToolContextService::McpInvoker => self.mcp_invoker.is_some(),
            ToolContextService::EgressService => self.egress_service.is_some(),
            ToolContextService::MessageRetriever => self.message_retriever.is_some(),
            ToolContextService::SessionStore => self.session_store.is_some(),
            ToolContextService::AgentStore => self.agent_store.is_some(),
            ToolContextService::ConnectionResolver => self.connection_resolver.is_some(),
            ToolContextService::ScheduleStore => self.schedule_store.is_some(),
            ToolContextService::SubagentSessionDelegate => self.subagent_delegate.is_some(),
            ToolContextService::LeasedResourceStore => self.leased_resource_store.is_some(),
            ToolContextService::SessionResourceRegistry => self.session_resource_registry.is_some(),
            ToolContextService::SessionTaskRegistry => self.session_task_registry.is_some(),
            ToolContextService::EventEmitter => self.event_emitter.is_some(),
            ToolContextService::CapabilityRegistry => self.capability_registry.is_some(),
            ToolContextService::ToolRegistry => self.tool_registry.is_some(),
            ToolContextService::OrgId => self.org_id.is_some(),
            ToolContextService::BudgetChecker => self.budget_checker.is_some(),
            ToolContextService::SessionCreationAuthority => {
                self.session_creation_authority.is_some()
            }
            ToolContextService::SubagentSpawnStore => self.subagent_spawn_store.is_some(),
            ToolContextService::ReasoningEffortHandle => self.reasoning_effort_handle.is_some(),
        }
    }

    /// What this context carries, by name ([`ToolContextServices::installed`]).
    pub fn installed(&self) -> Vec<String> {
        wiring(|service| self.provides(service), &self.extensions)
    }
}

/// The names of what a tool context carries: `service:<name>` for each
/// [`ToolContextService`] provided and `extension:<type>` for each extension,
/// sorted.
///
/// Diagnostics, not a contract: the v2 parity verifier (`verifiers/v2-parity`,
/// point W1) compares what the v1 worker and agentd hand a turn's tools per
/// capability, because a service one plane forgets to install shows up only
/// when a tool needs it in production.
pub(super) fn wiring(
    provides: impl Fn(ToolContextService) -> bool,
    extensions: &ToolContextExtensions,
) -> Vec<String> {
    let mut names: Vec<String> = ToolContextService::ALL
        .iter()
        .filter(|service| provides(**service))
        .map(|service| format!("service:{}", service.name()))
        .chain(
            extensions
                .type_names()
                .into_iter()
                .map(|name| format!("extension:{name}")),
        )
        .collect();
    names.sort();
    names
}

/// `a::b::Name<c::D>` -> `Name`: the type's own name, stable across module moves.
pub(super) fn short_type_name(full: &'static str) -> &'static str {
    let outer = full.split('<').next().unwrap_or(full);
    outer.rsplit("::").next().unwrap_or(outer)
}

#[cfg(test)]
mod wiring_tests {
    use super::*;

    struct Probe;

    #[test]
    fn installed_names_services_and_extension_types_without_paths() {
        let mut services = ToolContextServices {
            org_id: Some(crate::runtime::typed_id::OrgId::from_seed(1)),
            ..Default::default()
        };
        services.extensions.insert(Arc::new(Probe));
        assert_eq!(
            services.installed(),
            vec!["extension:Probe".to_owned(), "service:OrgId".to_owned()]
        );
        assert_eq!(ToolContextService::ALL.len(), 25);
    }
}
