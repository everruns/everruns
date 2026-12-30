//! Actual local append boundary, not an after-the-fact receipt. Default WALs
//! do not enable it; complete activation/selection qualification is separate.
use super::catalog::Catalog;

#[derive(Clone)]
pub(crate) struct AppendCustody {
    catalog: Catalog,
}
impl AppendCustody {
    pub(super) fn new(catalog: Catalog) -> Self {
        Self { catalog }
    }
    pub(crate) fn validate(&self, entries: &[crate::types::Entry]) -> std::io::Result<()> {
        self.catalog
            .gate()
            .and_then(|gate| gate.bind_entries(entries))
            .map_err(std::io::Error::other)
    }

    /// A checkpoint is local durability, not proof that primary recovery can
    /// bridge it. Wait outside the WAL I/O mutex and the store Gate so shipping
    /// can catch up. Cancellation leaves the original local log intact.
    pub(crate) async fn wait_primary(&self, through: crate::types::LogId) -> std::io::Result<()> {
        loop {
            let gate = self
                .catalog
                .acquire()
                .await
                .map_err(std::io::Error::other)?;
            let ready = tokio::task::spawn_blocking(move || gate.durable_through(through))
                .await
                .map_err(std::io::Error::other)?
                .map_err(std::io::Error::other)?;
            if ready {
                return Ok(());
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
    }
}
