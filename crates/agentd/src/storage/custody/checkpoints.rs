//! The real checkpoint encoder/archiver adapter. Private until the complete
//! Node/store generation transition and sparse-cadence matrix qualify.
use super::{
    catalog::Catalog,
    snapshot::{self, Captured},
};
use crate::{sm::Meta, state::ShardState, store::Store};
use std::{path::Path, sync::Arc};

#[derive(Clone)]
pub(crate) struct Checkpoints(Arc<Inner>);
struct Inner {
    catalog: Catalog,
    store: Store,
    latest: parking_lot::Mutex<Option<Arc<Captured>>>,
    refresh: std::sync::atomic::AtomicBool,
}
impl Checkpoints {
    pub(super) fn new(catalog: Catalog, store: Store) -> anyhow::Result<Self> {
        anyhow::ensure!(
            catalog.owner().is_some(),
            "checkpoint custody requires a live native owner"
        );
        catalog.require_store(&store)?;
        anyhow::ensure!(
            store.archive_encoding == crate::storage::archive_write::ArchiveEncoding::Zstd,
            "native checkpoint archiving requires an explicit compressed writer"
        );
        Ok(Self(Arc::new(Inner {
            catalog,
            store,
            latest: Default::default(),
            refresh: Default::default(),
        })))
    }

    /// Called on the ordinary snapshot builder's existing blocking worker.
    /// Gate protects the small context lookup, never the full serialization.
    pub(crate) fn write(
        &self,
        shard: u32,
        directory: &Path,
        meta: &Meta,
        state: &ShardState,
    ) -> anyhow::Result<()> {
        let gate = self.0.catalog.gate()?;
        let context = snapshot::prepare(&gate, shard, state, 65_536, 4096, 64 << 20)?;
        drop(gate);
        let captured = context.write(directory, meta)?;
        *self.0.latest.lock() = Some(Arc::new(captured));
        self.0
            .refresh
            .store(false, std::sync::atomic::Ordering::Release);
        Ok(())
    }

    pub(crate) fn image(&self, meta: &Meta) -> anyhow::Result<Arc<Captured>> {
        self.0
            .latest
            .lock()
            .as_ref()
            .filter(|image| image.meta == *meta)
            .cloned()
            .ok_or_else(|| {
                anyhow::anyhow!("native snapshot has no matching encoded custody witness")
            })
    }

    pub(crate) fn boundary(&self, meta: &Meta) -> anyhow::Result<(u64, i64)> {
        let image = self.image(meta)?;
        Ok((
            u64::from_le_bytes(image.binding.2[4..].try_into()?),
            image.clock_ms,
        ))
    }

    pub(crate) fn request_refresh(&self, meta: &Meta) {
        if meta.last_log_id.is_some() {
            self.0
                .refresh
                .store(true, std::sync::atomic::Ordering::Release);
        }
    }
    pub(crate) fn needs_refresh(&self) -> bool {
        self.0.refresh.load(std::sync::atomic::Ordering::Acquire)
    }

    pub(crate) async fn covered(&self, index: u64) -> anyhow::Result<bool> {
        let gate = self.0.catalog.acquire().await?;
        tokio::task::spawn_blocking(move || gate.covers_base(index)).await?
    }

    pub(crate) async fn publish(&self, image: Arc<Captured>) -> anyhow::Result<()> {
        super::publication::snapshot(&self.0.catalog, &self.0.store, image).await?;
        Ok(())
    }
}
