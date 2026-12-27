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
/// A host whose agents are projected through an operator's catalog: a local
/// file (`--capability-catalog`) or the controller's ([`fetch_from_controller`]).
pub struct CatalogHost {
    pub inner: Arc<dyn Host>,
    pub catalog: Arc<CapabilityCatalog>,
}

/// The linked controller's runtime catalog (`GET {root}/v1/injected/runtime-catalog`,
/// authenticated as this plane), bounded and validated.
///
/// Decision (2026-12-25, agentd placement cleanup): this used to live in the
/// product-only `agentd-hosted` crate. Any controller may publish a catalog,
/// so plain agentd asks for it when linked: `Ok(None)` when the controller
/// publishes none (404), an error for anything else, so a node never starts
/// with a catalog it could not read.
pub async fn fetch_from_controller(
    root: &str,
    token: &str,
) -> anyhow::Result<Option<Arc<CapabilityCatalog>>> {
    use futures::StreamExt;
    anyhow::ensure!(
        !token.is_empty(),
        "controller catalog requires a link token"
    );
    let http = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(10))
        .build()?;
    let response = http
        .get(format!(
            "{}/v1/injected/runtime-catalog",
            root.trim_end_matches('/')
        ))
        .bearer_auth(token)
        .send()
        .await?;
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    anyhow::ensure!(
        response.status().is_success(),
        "controller runtime catalog unavailable ({})",
        response.status()
    );
    anyhow::ensure!(
        response
            .content_length()
            .is_none_or(|bytes| bytes <= MAX_CATALOG_BYTES as u64),
        "controller runtime catalog exceeds byte limit"
    );
    let mut bytes = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        anyhow::ensure!(
            bytes.len().saturating_add(chunk.len()) <= MAX_CATALOG_BYTES,
            "controller runtime catalog exceeds byte limit"
        );
        bytes.extend_from_slice(&chunk);
    }
    let catalog: CapabilityCatalog = serde_json::from_slice(&bytes)
        .map_err(|_| anyhow::anyhow!("invalid controller runtime catalog"))?;
    catalog.validate().map_err(anyhow::Error::msg)?;
    Ok(Some(Arc::new(catalog)))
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

#[cfg(test)]
#[path = "capability_catalog_tests.rs"]
mod tests;
