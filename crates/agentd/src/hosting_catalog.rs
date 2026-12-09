use super::*;
use everruns_contracts::runtime::capability_catalog::CapabilityCatalog;
impl RaftHosting {
    pub(crate) fn set_capability_registry(
        &self,
        registry: Arc<everruns_core::capabilities::CapabilityRegistry>,
    ) {
        let _ = self.inner.capabilities.set(registry);
    }
    pub(super) fn capability_registry(
        &self,
    ) -> Arc<everruns_core::capabilities::CapabilityRegistry> {
        self.inner
            .capabilities
            .get()
            .cloned()
            .unwrap_or_else(crate::host::portable_registry)
    }
    pub(crate) fn set_capability_catalog(&self, catalog: Arc<CapabilityCatalog>) {
        let _ = self.inner.catalog.set(catalog);
    }
    pub(super) fn catalog_definition(&self, definition: Arc<Value>) -> Result<Arc<Value>> {
        self.inner
            .catalog
            .get()
            .map(|catalog| catalog.project(&definition))
            .transpose()
            .map_err(AgentLoopError::config)
            .map(|projected| projected.map(Arc::new).unwrap_or(definition))
    }
}

impl RaftHosting {
    pub(crate) fn external_tasks(&self) -> crate::tasks::ShardTasks {
        crate::tasks::ShardTasks::new(Port(self.inner.clone()))
    }
}
