//! What the lease sweep reaches a session through (`lease_sweep.rs`).
//! Split from `hosting.rs` for size.

use super::*;

impl RaftHosting {
    pub(crate) fn set_host_services(&self, host: &dyn crate::host::Host) {
        if let Some(cleanup) = host.lease_cleanup() {
            let _ = self.inner.lease_cleanup.set(cleanup);
        }
        if let Some(executor) = host.decision_model_executor() {
            let _ = self.inner.decision_executor.set(executor);
        }
    }

    pub(crate) async fn cleanup_lease(
        &self,
        resource: &everruns_contracts::runtime::LeasedResource,
        resolver: &dyn everruns_core::UserConnectionResolver,
        storage: &dyn everruns_core::session_services::SessionStorageStore,
    ) -> anyhow::Result<String> {
        let cleanup = self
            .inner
            .lease_cleanup
            .get()
            .ok_or_else(|| anyhow::anyhow!("leased-resource cleanup is not configured"))?;
        cleanup.cleanup(resource, resolver, storage).await
    }

    /// What the lease sweep needs for `session` (`lease_sweep.rs`): its
    /// records through its shard, its connection resolver (the org's
    /// credentials, and sandbox keys when this process runs sandboxes),
    /// and its storage for the provider state a release clears.
    pub(crate) fn lease_tools(
        &self,
        session: SessionId,
    ) -> (
        crate::session_records::ShardRecords,
        Arc<dyn everruns_core::UserConnectionResolver>,
        Arc<dyn everruns_core::session_services::SessionStorageStore>,
    ) {
        let records = crate::session_records::ShardRecords::new(Port(self.inner.clone()), session);
        let resolver = match self.inner.sandboxes.get() {
            Some(sandboxes) => sandboxes.connections(session),
            None => crate::lookups::connections(
                crate::lease_sweep::no_keys(),
                self.inner.material.get(),
                session,
            ),
        };
        (records, resolver, Arc::new(self.ports(session, None)))
    }
}
