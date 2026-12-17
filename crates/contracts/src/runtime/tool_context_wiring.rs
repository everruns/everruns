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
