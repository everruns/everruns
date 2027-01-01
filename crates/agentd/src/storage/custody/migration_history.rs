//! Off-path preparation under the stopped source's actual process lease.
//! No new retention/cadence policy, inferred generation or admission receipt.
use super::{
    catalog::{Catalog, legacy_history::Archive},
    legacy_source::LegacyProof,
};
use crate::storage::replay_manifest::retained::{ReadBudget, ReplayBudget, observe_applied};
use crate::{restore::ShippedTip, restore_points::SnapshotCopy, store::Store};
use std::{
    fs::{File, OpenOptions},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
};

pub(super) async fn clone(source: &LegacyProof, raw: &Store) -> anyhow::Result<()> {
    source.check()?;
    let original = source.primary().local_root()?;
    let target = raw.local_root()?;
    let incarnation = source.incarnation();
    let owner = source.clone_quiescence();
    tokio::task::spawn_blocking(move || {
        use std::os::unix::fs::MetadataExt;
        owner.check()?;
        let device = std::fs::symlink_metadata(&original)?.dev();
        // Clone only the selected generation's source families. Older opaque
        // WAL stays in the preserved parent/backup path, not as unmanaged
        // permanent objects inside the native namespace.
        for relative in [
            "shards/0/snapshots".to_owned(),
            "shards/0/packrefs".to_owned(),
            format!("shards/0/log/i{incarnation}"),
        ] {
            let mut ancestor = original.clone();
            for field in relative.split('/') {
                ancestor.push(field);
                let meta = match std::fs::symlink_metadata(&ancestor) {
                    Ok(meta) => meta,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => break,
                    Err(e) => return Err(e.into()),
                };
                anyhow::ensure!(
                    meta.is_dir() && !meta.file_type().is_symlink() && meta.dev() == device,
                    "legacy history family crosses its owned volume"
                );
            }
            let from = original.join(&relative);
            if !from.try_exists()? {
                continue;
            }
            let into = target.join(&relative);
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(&into)?;
            super::migration_clone::cow_tree_into(&from, &into, &[], 200_000, 200 << 30)?;
        }
        owner.check()
    })
    .await??;
    source.check()
}

pub(super) async fn qualify(
    source: &LegacyProof,
    catalog: &Catalog,
    raw: &Store,
    head: &SnapshotCopy,
    max_body: u64,
) -> anyhow::Result<()> {
    source.check()?;
    let mut copies = source.primary().snapshot_copies(0).await?;
    anyhow::ensure!(
        !copies.is_empty()
            && copies.len() <= 512
            && copies.iter().all(|c| c.inc == source.incarnation()),
        "legacy history needs a separately witnessed lineage for every retained generation"
    );
    copies.sort_by_key(|c| c.index);
    // Unknown nonempty generations cannot silently lose WAL-only roots.
    let log = source.primary().local_root()?.join("shards/0/log");
    if log.is_dir() {
        for (n, entry) in std::fs::read_dir(&log)?.enumerate() {
            anyhow::ensure!(n < 2048, "legacy history generation budget exceeded");
            let entry = entry?;
            let metadata = std::fs::symlink_metadata(entry.path())?;
            anyhow::ensure!(
                metadata.is_dir() && !metadata.file_type().is_symlink(),
                "legacy history log namespace differs"
            );
            if entry.file_name() != format!("i{}", source.incarnation()).as_str()
                && std::fs::read_dir(entry.path())?.next().is_some()
            {
                let cutoff = crate::node::now_ms().saturating_sub(i64::try_from(
                    crate::restore_points::restore_window().as_millis(),
                )?);
                // For every advertised point, the existing selector already
                // chooses this retained current-generation pre-window base.
                // Do not fabricate a closed-tip witness for older opaque
                // WAL outside that interval. Preserve it in the unchanged
                // legacy parent and in both unchanged backup paths.
                anyhow::ensure!(
                    copies[0].clock_ms <= cutoff,
                    "legacy WAL-only generation overlaps the advertised restore window without a closing witness"
                );
            }
        }
    }
    let observed = observe_applied(
        source.primary(),
        0,
        &copies[0],
        ShippedTip {
            incarnation: source.incarnation(),
            last_index: source.committed().index,
        },
        ReadBudget {
            replay: ReplayBudget {
                entries: 2_000_000,
                references: 2_000_000,
                commands: 8_000_000,
                encoded_bytes: 8 << 30,
                assembly_bytes: 128 << 20,
                pages: 131_072,
            },
            ranges: 65_536,
            rows: 2_000_000,
            wal_bytes: 4 << 30,
            snapshot_bytes: max_body,
            workspace_bytes: 2 << 30,
            workspace_objects: 65_536,
            workspace_object_bytes: 64 << 20,
        },
    )
    .await?;
    let original_root = source.primary().local_root()?;
    let target_root = raw.local_root()?;
    let mut archives = Vec::with_capacity(copies.len());
    for mut copy in copies {
        let name = super::relative(source.primary(), &copy.key)?;
        let original = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(original_root.join(&name))?;
        let cloned = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(target_root.join(&name))?;
        let previous = super::migration_history_header::probe(&original, max_body)?;
        let seal = super::migration_history_header::probe(&cloned, max_body)?;
        anyhow::ensure!(
            previous.header_sha == seal.header_sha,
            "legacy archive clone header differs"
        );
        copy.key = raw.key(&name);
        archives.push(Archive { copy, seal });
    }
    source.check()?;
    catalog.import_legacy_history(source, raw, head, observed, archives)?;
    File::open(target_root)?.sync_all()?;
    source.check()
}
