//! Import existing immutable pin/index/feed proofs into an unregistered target.
//! The caller owns quiescence and keeps the namespace unpublished. Merely
//! finding a file never makes it a completed native dependency closure.
use super::backup_read::SelectedMetadata;
use super::{catalog::Catalog, metadata, objects::LocalObjects, pins};
use crate::{event_custody::native::Data, store::Store};
use futures::TryStreamExt;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

#[derive(Default, Debug)]
pub(super) struct Imported {
    pub pins: usize,
    pub indexes: usize,
    pub manifests: usize,
    pub metadata_bytes: usize,
}
async fn names(store: &Store, family: &str, remaining: &mut usize) -> anyhow::Result<Vec<String>> {
    let prefix = store.key(family);
    let mut input = store.inner.list(Some(&prefix));
    let mut result = Vec::new();
    while let Some(item) = input.try_next().await? {
        anyhow::ensure!(
            *remaining > 0,
            "legacy metadata file count exceeds migration bound"
        );
        *remaining -= 1;
        let name = super::relative(store, &item.location)?;
        anyhow::ensure!(
            name.starts_with(&format!("{family}/")),
            "legacy metadata family differs"
        );
        result.push(name);
    }
    result.sort();
    Ok(result)
}
fn read(
    local: &LocalObjects,
    name: &str,
    per_file: u64,
    stats: &mut Imported,
    selected: Option<&BTreeMap<String, SelectedMetadata>>,
) -> anyhow::Result<Vec<u8>> {
    let bytes = local.read_small(name, per_file)?;
    stats.metadata_bytes = stats
        .metadata_bytes
        .checked_add(bytes.len())
        .filter(|n| *n <= 128 << 20)
        .ok_or_else(|| anyhow::anyhow!("legacy metadata byte budget exceeded"))?;
    if let Some(selection) = selected {
        let expected = selection
            .get(name)
            .ok_or_else(|| anyhow::anyhow!("metadata file is absent from captured selection"))?;
        anyhow::ensure!(
            expected.bytes == bytes.len() as u64
                && expected.sha256 == <[u8; 32]>::from(Sha256::digest(&bytes)),
            "copied metadata differs from selected backup receipt"
        );
    }
    Ok(bytes)
}

pub(super) async fn import(catalog: &Catalog, store: &Store) -> anyhow::Result<Imported> {
    import_selected(catalog, store, None).await
}

pub(super) async fn import_selected(
    catalog: &Catalog,
    store: &Store,
    selected: Option<&BTreeMap<String, SelectedMetadata>>,
) -> anyhow::Result<Imported> {
    let mode = catalog.import_mode().await?;
    let result = import_inner(catalog, store, selected).await;
    let finish = mode.finish().await;
    match result {
        Ok(stats) => {
            finish?;
            Ok(stats)
        }
        Err(error) => {
            finish?;
            Err(error)
        }
    }
}

async fn import_inner(
    catalog: &Catalog,
    store: &Store,
    selected: Option<&BTreeMap<String, SelectedMetadata>>,
) -> anyhow::Result<Imported> {
    catalog.require_import_target()?;
    let local = LocalObjects::open(store)?;
    let mut remaining = 40_000;
    let mut stats = Imported::default();
    for family in ["packs-pinned", "history-custody", "feed-custody"] {
        for name in names(store, family, &mut remaining).await? {
            if selected.is_some_and(|s| !s.contains_key(&name)) {
                continue;
            }
            let bytes = read(&local, &name, pins::MAX_BYTES as u64, &mut stats, selected)?;
            if let Some(stored) = selected.and_then(|s| s.get(&name)).and_then(|s| s.stored) {
                use object_store::ObjectStoreExt;
                anyhow::ensure!(
                    store
                        .inner
                        .head(&store.key(&name))
                        .await?
                        .last_modified
                        .timestamp_millis()
                        == stored,
                    "copied pin retention age differs from captured receipt"
                );
            }
            // Existing bytes are verified by the normal immutable publisher;
            // its original mtime, not migration time, remains the age witness.
            pins::put_with_mode(catalog, store, name, bytes, false).await?;
            stats.pins += 1;
        }
    }
    let mut indexes = Vec::new();
    for name in names(store, "event-custody-index", &mut remaining).await? {
        if selected.is_some_and(|s| !s.contains_key(&name)) {
            continue;
        }
        let bytes = read(
            &local,
            &name,
            crate::event_custody::MAX_MANIFEST_BYTES as u64,
            &mut stats,
            selected,
        )?;
        let descriptor = crate::event_custody::native::descriptor(&name, &bytes)?;
        let Data::Index { from, to, .. } = descriptor.data else {
            anyhow::bail!("legacy index family has a different descriptor");
        };
        // Each predecessor/jump ends before from. Numeric bounds establish a
        // bounded topological order; the typed publisher rechecks every edge.
        indexes.push((from, to, name));
    }
    indexes.sort();
    for (_, _, name) in indexes {
        if selected.is_some_and(|s| !s.contains_key(&name)) {
            continue;
        }
        let bytes = read(
            &local,
            &name,
            crate::event_custody::MAX_MANIFEST_BYTES as u64,
            &mut stats,
            selected,
        )?;
        metadata::put(catalog, store, name, bytes).await?;
        stats.indexes += 1;
    }
    for name in names(store, "event-custody", &mut remaining).await? {
        if selected.is_some_and(|s| !s.contains_key(&name)) {
            continue;
        }
        let bytes = read(
            &local,
            &name,
            crate::event_custody::MAX_MANIFEST_BYTES as u64,
            &mut stats,
            selected,
        )?;
        let descriptor = crate::event_custody::native::descriptor(&name, &bytes)?;
        let Data::Feed {
            shard, incarnation, ..
        } = descriptor.data
        else {
            anyhow::bail!("legacy feed family has a different descriptor");
        };
        metadata::put(
            &catalog.clone().scoped(shard, incarnation),
            store,
            name,
            bytes,
        )
        .await?;
        stats.manifests += 1;
    }
    catalog.require_import_target()?;
    if let Some(selection) = selected {
        anyhow::ensure!(
            stats.pins + stats.indexes + stats.manifests == selection.len(),
            "copied metadata is missing a selected backup dependency"
        );
    }
    Ok(stats)
}

#[cfg(test)]
mod tests;
