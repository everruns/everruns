//! Runtime definition and query assembly configuration.
use super::*;

impl InProcessRuntimeBuilder {
    /// Bound interactive waiting for cold MCP discovery. Unset preserves blocking
    /// discovery. Expiry leaves discovery running for subsequent turns.
    #[cfg(feature = "mcp")]
    pub fn mcp_readiness_budget(mut self, budget: std::time::Duration) -> Self {
        self.mcp_discovery_cache = Some(Arc::new(
            crate::host::McpDiscoveryCache::with_readiness_budget(Some(budget)),
        ));
        self
    }

    /// Preserve discovery across short-lived runtimes belonging to one host.
    /// Cache keys include session and attachment configuration, never server name alone.
    #[cfg(feature = "mcp")]
    pub fn shared_mcp_discovery_cache(
        mut self,
        cache: Arc<crate::host::McpDiscoveryCache>,
    ) -> Self {
        self.mcp_discovery_cache = Some(cache);
        self
    }

    /// Share a live, turn-scoped reasoning-effort override with this runtime.
    ///
    /// The Reason step re-reads the handle before each model call, so a change
    /// made between calls (by the embedding host or by a tool through its
    /// `ToolContext`) applies from the next call. Each turn resets it to the
    /// [`Self::session_reasoning_effort`] selection; an empty handle defers to
    /// the effort carried by message controls.
    pub fn reasoning_effort_handle(
        mut self,
        handle: crate::tool_context::ReasoningEffortHandle,
    ) -> Self {
        self.reasoning_effort_handle = Some(handle);
        self
    }

    /// Read the session-scoped effort every turn's live handle starts from.
    pub fn session_reasoning_effort(
        mut self,
        source: crate::tool_context::ReasoningEffortHandle,
    ) -> Self {
        self.session_reasoning_effort = Some(source);
        self
    }

    /// Assemble context against query-local metadata without authoring the
    /// canonical first-session event. Pair with a read-only event log.
    pub fn for_context_query(mut self) -> Self {
        self.initialize_session = false;
        self
    }

    /// Set the auth provider used to acquire credentials for scoped MCP
    /// servers. Defaults to no credentials, suitable
    /// for unauthenticated servers or servers carrying literal auth headers.
    #[cfg(feature = "mcp")]
    pub fn mcp_auth_provider(mut self, provider: Arc<dyn crate::mcp::McpAuthProvider>) -> Self {
        self.mcp_auth_provider = Some(provider);
        self
    }

    /// Replace the platform definition used by the runtime.
    pub fn host_composition(mut self, host_composition: HostComposition) -> Self {
        self.host_composition = host_composition;
        self
    }

    /// Register an additional capability on the runtime platform.
    pub fn capability<C: Capability + 'static>(self, capability: C) -> Self {
        self.host_composition
            .register_capability_overriding(Arc::new(capability));
        self
    }

    /// Register an additional shared capability on the runtime platform.
    ///
    /// Same registration as [`Self::capability`] for a host that retains one
    /// capability value across many runtimes (for example one per session).
    pub fn shared_capability(self, capability: Arc<dyn Capability>) -> Self {
        self.host_composition
            .register_capability_overriding(capability);
        self
    }

    /// Replace the platform driver registry.
    pub fn driver_registry(mut self, driver_registry: DriverRegistry) -> Self {
        *self.host_composition.driver_registry_mut() = driver_registry;
        self
    }

    /// Register a canonical runtime provider selected by [`ModelSpec`](everruns_contracts::model_spec::ModelSpec).
    pub fn provider(mut self, provider: everruns_contracts::runtime_provider::Provider) -> Self {
        self.providers.push(provider);
        self
    }

    /// Register a provider, replacing any same-id registration, without
    /// changing the selected default model.
    ///
    /// This is useful for deterministic test/simulation adapters. Ordinary
    /// applications should prefer [`Self::provider`], which rejects duplicate
    /// identities instead of silently replacing them.
    pub fn replace_provider(
        mut self,
        provider: everruns_contracts::runtime_provider::Provider,
    ) -> Self {
        self.replacement_providers.push(provider);
        self
    }

    /// Register `provider` at build time — replacing any provider already
    /// registered under the same name — and default the runtime model to
    /// `model_id` on that provider when no other default was configured.
    ///
    /// This is the seam behind deterministic simulated runtimes: the
    /// `everruns-llmsim` crate's `.llm_sim_as_default(...)` extension builds an
    /// `llmsim` provider and routes it through here.
    pub fn provider_with_default_model(
        mut self,
        provider: everruns_contracts::runtime_provider::Provider,
        model_id: impl Into<String>,
    ) -> Self {
        self.default_provider = Some((provider, model_id.into()));
        self
    }

    /// Select the runtime's default credential-free model specification.
    pub fn default_model(mut self, model: everruns_contracts::model_spec::ModelSpec) -> Self {
        self.model_binding = Some(model.into());
        self
    }

    /// Select a credential-free model served by a provider registered on this builder.
    pub fn model_spec(mut self, model: everruns_contracts::model_spec::ModelSpec) -> Self {
        self.model_binding = Some(model.into());
        self
    }

    /// Select a credential-free model and its low-precedence request defaults.
    pub fn model_binding(mut self, binding: everruns_contracts::ModelBinding) -> Self {
        self.model_binding = Some(binding);
        self
    }
}

/// Replace bare `plugin:{name}` refs (empty config) with the hydrated version
/// (config = serialised `DeclarativeCapabilityDefinition`) so that the core
/// capability resolution path can deserialise them without a registry entry.
///
/// Only replaces entries whose config is empty / `null`; entries that already
/// carry a non-empty config are left unchanged so explicit overrides are honoured.
pub(super) fn hydrate_plugin_refs(
    capabilities: &mut [everruns_contracts::CapabilityRef],
    plugin_configs: &[everruns_contracts::CapabilityRef],
) {
    for cap in capabilities.iter_mut() {
        let cap_id = cap.capability_id();
        if !everruns_contracts::is_plugin_capability(cap_id) {
            continue;
        }
        // Only replace if the config is missing / empty so explicit overrides are honoured.
        let is_bare = cap.config_value().is_null()
            || cap
                .config_value()
                .clone()
                .as_object()
                .map(|o| o.is_empty())
                .unwrap_or(false);
        if !is_bare {
            continue;
        }
        if let Some(hydrated) = plugin_configs.iter().find(|c| c.capability_id() == cap_id) {
            cap.set_config(hydrated.config_value().clone());
        }
    }
}
