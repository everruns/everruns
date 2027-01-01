//! The real pack collector with a final native conditional unlink. Root
//! lookup is indexed metadata, not replay of every historical snapshot/WAL.
//! This is not default activation: all writers/sources must first qualify.
use super::{catalog::Catalog, objects::LocalObjects};
use crate::{packs::Swept, store::Store};
use std::collections::HashSet;
use std::time::Duration;

pub(super) async fn packs(
    catalog: &Catalog,
    store: &Store,
    window: Duration,
    now: i64,
) -> anyhow::Result<Swept> {
    let _backup_guard = match catalog.collection_lease() {
        Ok(guard) => guard,
        Err(e)
            if e.downcast_ref::<std::io::Error>()
                .is_some_and(|e| e.kind() == std::io::ErrorKind::WouldBlock) =>
        {
            return Ok(Swept::default());
        }
        Err(e) => return Err(e),
    };
    let gate = catalog.acquire().await?;
    let local = store.clone();
    tokio::task::spawn_blocking(move || {
        let mut gate = gate;
        let mut scan = gate
            .archive_scan
            .lock()
            .map_err(|_| anyhow::anyhow!("archive scan poisoned"))?;
        let scratch = scan.scratch.reap(&gate, 128)?;
        if scratch.removed > 0 || scratch.unknown > 0 {
            tracing::info!(
                removed = scratch.removed,
                unqualified = scratch.unknown,
                unlinked_logical_bytes = scratch.unlinked_logical_bytes,
                "unselected publication scratch cleanup"
            );
        }
        let staging = scan.reap(&gate, &local, 128)?;
        if staging.removed > 0 || staging.unknown > 0 {
            tracing::info!(
                removed = staging.removed,
                unqualified = staging.unknown,
                unlinked_logical_bytes = staging.unlinked_logical_bytes,
                "unselected archive staging cleanup"
            );
        }
        drop(scan);
        gate.reap_pins(&local, window, now)
    })
    .await??;
    store
        .sweep_packs_using(window, now, HashSet::new(), |meta| {
            let catalog = catalog.clone();
            let store = store.clone();
            async move {
                let gate = catalog.acquire().await?;
                tokio::task::spawn_blocking(move || {
                    let key = super::relative(&store, &meta.location)?;
                    // Query again at deletion time: neither an earlier mark nor
                    // a stale list may override a later admitted/published root.
                    if gate.protected(&key)? {
                        return Ok(false);
                    }
                    let local = LocalObjects::open(&store)?;
                    let stamp = match local.candidate(&key, &meta) {
                        Err(e)
                            if e.downcast_ref::<std::io::Error>()
                                .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound) =>
                        {
                            return Ok(false);
                        }
                        result => result?,
                    };
                    local.unlink(&gate, &key, stamp)
                })
                .await?
            }
        })
        .await
}

pub(super) async fn bases(
    catalog: &Catalog,
    store: &Store,
    window: Duration,
    now: i64,
) -> anyhow::Result<crate::restore_points::Collected> {
    let _backup_guard = match catalog.collection_lease() {
        Ok(guard) => guard,
        Err(e)
            if e.downcast_ref::<std::io::Error>()
                .is_some_and(|e| e.kind() == std::io::ErrorKind::WouldBlock) =>
        {
            return Ok(crate::restore_points::Collected::default());
        }
        Err(e) => return Err(e),
    };
    let gate = catalog.acquire().await?;
    let store = store.clone();
    let runtime = tokio::runtime::Handle::current();
    tokio::task::spawn_blocking(move || {
        let mut gate = gate;
        let (_, _, scope) = gate.frame_identity()?;
        let shard = u32::from_le_bytes(scope[..4].try_into()?);
        let copies = runtime.block_on(store.snapshot_copies(shard))?;
        gate.collect_bases(&store, copies, window, now)
    })
    .await?
}
