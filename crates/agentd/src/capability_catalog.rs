//! An optional operator-owned, bounded catalog composes the host without
//! compiling a product's feature names, endpoints or authorization handlers.
use crate::host::Host;
use everruns_contracts::runtime::capability_catalog::{CapabilityCatalog, MAX_CATALOG_BYTES};
use serde_json::Value;
use std::io::Read;
use std::path::Path;
use std::sync::Arc;
pub(crate) fn load(path: &Path) -> anyhow::Result<Arc<CapabilityCatalog>> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take((MAX_CATALOG_BYTES + 1) as u64)
        .read_to_end(&mut bytes)?;
    anyhow::ensure!(
        bytes.len() <= MAX_CATALOG_BYTES,
        "capability catalog exceeds its byte limit"
    );
    let catalog: CapabilityCatalog = serde_json::from_slice(&bytes)
        .map_err(|_| anyhow::anyhow!("invalid capability catalog"))?;
    catalog.validate().map_err(anyhow::Error::msg)?;
    Ok(Arc::new(catalog))
}
pub(crate) struct CatalogHost {
    pub inner: Arc<dyn Host>,
    pub catalog: Arc<CapabilityCatalog>,
}
impl Host for CatalogHost {
    fn lease_cleanup(&self) -> Option<Arc<dyn crate::host::LeasedResourceCleanup>> {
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
    fn agent(&self, definition: &Value) -> Result<everruns::Agent, String> {
        self.inner.agent(&self.catalog.project(definition)?)
    }
    fn agent_with(
        &self,
        definition: &Value,
        orgs: Option<&crate::host::OrgServices>,
    ) -> Result<everruns::Agent, String> {
        self.inner
            .agent_with(&self.catalog.project(definition)?, orgs)
    }
    fn tools(&self) -> Vec<Value> {
        self.inner.tools()
    }
    fn register_drivers(&self, drivers: &mut everruns::hosting::services::DriverRegistry) {
        self.inner.register_drivers(drivers)
    }
}
