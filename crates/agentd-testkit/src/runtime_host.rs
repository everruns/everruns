//! Explicit operator composition for integration fixtures; never a native fallback.
#[path = "runtime_host_detached.rs"]
mod detached;
use everruns_agentd::{Host, StandardHost};
use everruns_contracts::runtime::capability_catalog::CapabilityCatalog;
use std::sync::Arc;
struct Composed {
    inner: StandardHost,
    catalog: Arc<CapabilityCatalog>,
}
impl Host for Composed {
    fn lease_cleanup(&self) -> Option<Arc<dyn everruns_agentd::host::LeasedResourceCleanup>> {
        self.inner.lease_cleanup()
    }
    fn decision_model_executor(
        &self,
    ) -> Option<Arc<dyn everruns_contracts::runtime::connection_services::DecisionModelExecutor>>
    {
        self.inner.decision_model_executor()
    }

    fn capability_registry(&self) -> Arc<everruns_core::capabilities::CapabilityRegistry> {
        self.inner.capability_registry()
    }
    fn capability_catalog(&self) -> Option<Arc<CapabilityCatalog>> {
        Some(self.catalog.clone())
    }
    fn agent(&self, definition: &serde_json::Value) -> Result<everruns::Agent, String> {
        self.agent_with(definition, None)
    }
    fn agent_with(
        &self,
        definition: &serde_json::Value,
        orgs: Option<&everruns_agentd::host::OrgServices>,
    ) -> Result<everruns::Agent, String> {
        self.inner
            .agent_with(&detached::definition(definition), orgs)
    }
    fn tools(&self) -> Vec<serde_json::Value> {
        self.inner.tools()
    }
    fn register_drivers(&self, drivers: &mut everruns::hosting::services::DriverRegistry) {
        self.inner.register_drivers(drivers);
        // Managed CP providers resolve by driver type, not the local model
        // aliases. Preserve that credential path while driving actual tools.
        drivers.register_or_replace(
            everruns_contracts::driver_registry::DriverId::LlmSim,
            |_| Box::new(super::FilesSim),
        );
    }
}
/// # Panics
/// Panics if the supplied operator fixture catalog is invalid.
#[allow(clippy::expect_used)]
pub fn host_with_catalog(catalog: CapabilityCatalog) -> Arc<dyn Host> {
    catalog.validate().expect("valid operator test catalog");
    let inner = super::host();
    let mut registry = (*inner.capability_registry()).clone();
    detached::register(&mut registry).expect("detached proof provider");
    Arc::new(Composed {
        inner: inner.with_capability_registry(Arc::new(registry)),
        catalog: Arc::new(catalog),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fixture_catalog_preserves_composed_product_services() {
        let host = host_with_catalog(
            serde_json::from_value(serde_json::json!({"version":1})).expect("catalog"),
        );
        assert!(host.lease_cleanup().is_some());
        assert!(host.decision_model_executor().is_some());
    }
}
