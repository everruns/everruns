//! The real checkpoint encoder/archiver adapter. Private until the complete
//! Node/store generation transition and sparse-cadence matrix qualify.
use super::{
    catalog::Catalog,
    snapshot::{self, Captured},
};
use crate::{sm::Meta, state::ShardState, store::Store};
use std::{path::Path, sync::Arc, time::Duration};

/// Archive policy only; local Raft checkpoint policy is unchanged.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ArchiveCadence(Option<Duration>);
impl ArchiveCadence {
    /// Opt-in spacing. Activation still needs a measured recovery objective.
    pub fn spaced(period: Duration) -> anyhow::Result<Self> {
        anyhow::ensure!(
            period >= Duration::from_secs(15 * 60) && period <= Duration::from_secs(24 * 3600),
            "archive period must be between 15 minutes and 24 hours"
        );
        Ok(Self(Some(period)))
    }
}

#[derive(Clone)]
pub(crate) struct Checkpoints(Arc<Inner>);
struct Inner {
    catalog: Catalog,
    store: Store,
    latest: parking_lot::Mutex<Option<Arc<Captured>>>,
    refresh: std::sync::atomic::AtomicBool,
    cadence: ArchiveCadence,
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
            cadence: Default::default(),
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

    pub(super) async fn with_cadence(self, cadence: ArchiveCadence) -> anyhow::Result<Self> {
        if let Some(period) = cadence.0 {
            anyhow::ensure!(
                period < crate::restore_points::restore_window(),
                "archive period must be shorter than restore window"
            );
        }
        if cadence.0.is_some() {
            let gate = self.0.catalog.acquire().await?;
            tokio::task::spawn_blocking(move || gate.qualify_sparse_history()).await??;
        }
        Ok(Self(Arc::new(Inner {
            catalog: self.0.catalog.clone(),
            store: self.0.store.clone(),
            latest: Default::default(),
            refresh: Default::default(),
            cadence,
        })))
    }
    pub(crate) async fn publish(&self, image: Arc<Captured>) -> anyhow::Result<()> {
        self.publish_at(image, crate::node::now_ms()).await
    }
    async fn publish_at(&self, image: Arc<Captured>, now: i64) -> anyhow::Result<()> {
        let gate = self.0.catalog.acquire().await?;
        let through = image
            .meta
            .last_log_id
            .ok_or_else(|| anyhow::anyhow!("native archive has no applied boundary"))?;
        let period = self.0.cadence.0;
        let due = tokio::task::spawn_blocking(move || {
            let due = match period {
                Some(period) => gate.archive_due(period, now)?,
                None => true,
            };
            if due {
                gate.require_native_archive_prefix(through)?;
                if period.is_some() {
                    anyhow::ensure!(
                        gate.sparse_archive_prefix(through)?,
                        "sparse archive awaits continuous shipped WAL through its exact boundary"
                    );
                }
            }
            Ok::<_, anyhow::Error>(due)
        })
        .await??;
        if !due {
            return Ok(());
        }
        // Only base_live after full durable readback advances archive_due.
        // A skipped local checkpoint is neither a base nor a GC floor.
        super::publication::snapshot(&self.0.catalog, &self.0.store, image).await?;
        Ok(())
    }
    #[cfg(test)]
    pub(in crate::storage::custody) async fn publish_direct_for_test(
        &self,
        image: Arc<Captured>,
    ) -> anyhow::Result<()> {
        super::publication::snapshot(&self.0.catalog, &self.0.store, image).await?;
        Ok(())
    }
    #[cfg(test)]
    pub(in crate::storage::custody) fn coupled_for_test(&self) -> Self {
        Self(Arc::new(Inner {
            catalog: self.0.catalog.clone(),
            store: self.0.store.clone(),
            latest: Default::default(),
            refresh: Default::default(),
            cadence: Default::default(),
        }))
    }
    #[cfg(test)]
    pub(in crate::storage::custody) async fn publish_at_for_test(
        &self,
        image: Arc<Captured>,
        now: i64,
        store: Store,
    ) -> anyhow::Result<()> {
        self.0.catalog.require_store(&store)?;
        Self(Arc::new(Inner {
            catalog: self.0.catalog.clone(),
            store,
            latest: Default::default(),
            refresh: Default::default(),
            cadence: self.0.cadence,
        }))
        .publish_at(image, now)
        .await
    }
}
