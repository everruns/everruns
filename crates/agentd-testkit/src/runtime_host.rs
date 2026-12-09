//! Explicit operator composition for integration fixtures; never a native fallback.
use everruns_agentd::{Host, StandardHost};
use everruns_contracts::runtime::capability_catalog::CapabilityCatalog;
use std::sync::Arc;
struct Composed {
    inner: StandardHost,
    catalog: Arc<CapabilityCatalog>,
}
impl Host for Composed {
    fn capability_registry(&self) -> Arc<everruns_core::capabilities::CapabilityRegistry> {
        self.inner.capability_registry()
    }
    fn capability_catalog(&self) -> Option<Arc<CapabilityCatalog>> {
        Some(self.catalog.clone())
    }
    fn agent(&self, definition: &serde_json::Value) -> Result<everruns::Agent, String> {
        self.inner.agent(definition)
    }
    fn agent_with(
        &self,
        definition: &serde_json::Value,
        orgs: Option<&everruns_agentd::host::OrgServices>,
    ) -> Result<everruns::Agent, String> {
        self.inner.agent_with(definition, orgs)
    }
    fn tools(&self) -> Vec<serde_json::Value> {
        self.inner.tools()
    }
    fn register_drivers(&self, drivers: &mut everruns::hosting::services::DriverRegistry) {
        self.inner.register_drivers(drivers)
    }
}
pub fn host_with_catalog(catalog: CapabilityCatalog) -> Arc<dyn Host> {
    catalog.validate().expect("valid operator test catalog");
    Arc::new(Composed {
        inner: super::host(),
        catalog: Arc::new(catalog),
    })
}
