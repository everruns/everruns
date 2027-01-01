//! Quiesced initial transfer, selected only by the explicit stock migration
//! command after source, retained-history and cache/profile gates.
use super::*;
use crate::storage::custody::{
    legacy_source::{LegacyProof, LegacySource},
    migration_clone, migration_metadata, migration_stage,
};
use openraft::storage::RaftLogStorage;
use std::{io::Write, os::unix::fs::OpenOptionsExt};
#[cfg(test)]
mod actual;
mod resume;
mod stock;

pub(in crate::storage::custody) struct StagedLegacy {
    source: LegacyProof,
    primary: NativePrimary,
    copy: crate::restore_points::SnapshotCopy,
    pending: File,
    pending_path: PathBuf,
}
impl StagedLegacy {
    pub(in crate::storage::custody) async fn prepare(
        source: LegacySource,
        uri: &str,
        max_body: u64,
    ) -> anyhow::Result<Self> {
        source.check()?;
        let source_root = source.primary().local_root()?.canonicalize()?;
        // A failed first attempt is not input for a second namespace. In
        // particular, recursively COW-copying its catalogue/pending files would
        // conceal an unresolved operation. Refuse before allocating anything;
        // only the exact owned resume path may inspect an earlier candidate.
        for (index, entry) in std::fs::read_dir(&source_root)?.enumerate() {
            anyhow::ensure!(index < 1024, "legacy source root entry budget exceeded");
            anyhow::ensure!(
                !entry?
                    .file_name()
                    .as_encoded_bytes()
                    .starts_with(b".native-v2-"),
                "existing native candidate requires inspection or exact owned resume"
            );
        }
        source.verify_archived_boundary().await?;
        anyhow::ensure!(
            uri.starts_with("native-v2+"),
            "legacy migration requires qualified backup contract"
        );
        let mut primary = NativePrimary::initialize_empty(uri)?;
        primary.catalog = primary.catalog.scoped(0, source.state().state.incarnation);
        let root = primary.raw.local_root()?;
        let pending_path = root.join(".native-preparation-pending");
        let mut pending = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&pending_path)?;
        pending.write_all(b"legacy-migration-v1\n")?;
        pending.sync_all()?;
        File::open(&root)?.sync_all()?;
        primary.catalog.import_legacy_reservations(&source)?;
        let mut skip = vec!["shards".to_owned()];
        if root.starts_with(&source_root) {
            anyhow::ensure!(
                root.parent() == Some(source_root.as_path()),
                "native target must be a direct source child"
            );
            let leaf = root
                .file_name()
                .and_then(|n| n.to_str())
                .ok_or_else(|| anyhow::anyhow!("native child name invalid"))?;
            let suffix = leaf
                .strip_prefix(".native-v2-")
                .ok_or_else(|| anyhow::anyhow!("native child needs a canonical migration name"))?;
            uuid::Uuid::parse_str(suffix)?;
            skip.push(leaf.to_owned());
        }
        let owner = source.clone_quiescence();
        let destination = root.clone();
        tokio::task::spawn_blocking(move || {
            owner.check()?;
            let skip: Vec<_> = skip.iter().map(String::as_str).collect();
            migration_clone::cow_tree_into(&source_root, &destination, &skip, 200_000, 200 << 30)?;
            owner.check()
        })
        .await??;
        super::super::migration_history::clone(&source, &primary.raw).await?;
        migration_metadata::import(&primary.catalog, &primary.raw).await?;
        let copy = migration_stage::stage_initial_base(
            &primary.catalog,
            &primary.raw,
            &source.state().state,
            uuid::Uuid::new_v4(),
            max_body,
        )
        .await?;
        source.check()?;
        // Drop the decoded current state before observing retained history.
        let source = source.into_proof();
        super::super::migration_history::qualify(
            &source,
            &primary.catalog,
            &primary.raw,
            &copy,
            max_body,
        )
        .await?;
        Ok(Self {
            source,
            primary,
            copy,
            pending,
            pending_path,
        })
    }
    pub(in crate::storage::custody) async fn seed(
        self,
        cache: &Path,
    ) -> anyhow::Result<SeededLegacy> {
        self.source.check()?;
        let minimum = super::super::filesystem::free_bytes(&File::open(cache)?)?;
        let (meta, mut body) = self
            .primary
            .raw
            .stage_snapshot_in(&self.copy, cache)
            .await?;
        anyhow::ensure!(
            meta.last_log_id == Some(self.source.committed())
                && meta.last_membership == *self.source.membership(),
            "migration seed differs from sealed source membership/boundary"
        );
        let need = body
            .metadata()?
            .len()
            .checked_mul(2)
            .and_then(|n| n.checked_add(1 << 30))
            .ok_or_else(|| anyhow::anyhow!("migration cache capacity overflow"))?;
        anyhow::ensure!(minimum >= need, "migration cache headroom insufficient");
        self.primary
            .catalog
            .install_legacy_stream(&self.source, &self.primary.raw, &self.copy)?;
        let actor = self.primary.catalog.actor(1).await?;
        let local = super::super::node::local(cache, actor.token().local_identity())?;
        crate::sm::write_snapshot_stream(&cache.join("snapshots"), &meta, &mut body)?;
        let mut wal = crate::wal::Wal::open(cache.join("wal"))?;
        let term = self
            .source
            .committed()
            .leader_id
            .term
            .checked_add(1)
            .ok_or_else(|| anyhow::anyhow!("migration election term exhausted"))?;
        wal.save_vote(&crate::types::Vote::new(term, 1)).await?;
        drop(wal);
        File::open(cache)?.sync_all()?;
        self.source.check()?;
        let meta = std::fs::symlink_metadata(cache)?;
        Ok(SeededLegacy {
            stage: self,
            local,
            actor,
            cache_identity: (meta.dev(), meta.ino()),
        })
    }
}
pub(in crate::storage::custody) struct SeededLegacy {
    stage: StagedLegacy,
    local: File,
    actor: super::super::CustodyOwner,
    cache_identity: (u64, u64),
}
impl SeededLegacy {
    pub(in crate::storage::custody) fn map_cache(
        &self,
        data: &Path,
        operation: uuid::Uuid,
        interrupt: bool,
    ) -> anyhow::Result<()> {
        let owner = self.stage.source.clone_quiescence();
        owner.require_data(data)?;
        let journal = if data
            .join("store/.native-cache-handoff-v1.json")
            .try_exists()?
        {
            super::super::migration_journal::Journal::reopen(data, &owner)?
        } else {
            let meta = std::fs::symlink_metadata(data.join("agentd/node"))?;
            anyhow::ensure!(
                (meta.dev(), meta.ino()) == self.stage.source.cache_identity(),
                "original cache differs from source proof"
            );
            super::super::migration_journal::Journal::create(data, &owner, operation)?
        };
        journal.require_bindings(
            operation,
            self.stage.source.cache_identity(),
            self.cache_identity,
        )?;
        journal.swap(&owner, interrupt)
    }
    // Qualification completion only. A production command must also durably
    // bind the host's effective profile/config before releasing source exclusion.
    pub(in crate::storage::custody) fn finish(self, cache: &Path) -> anyhow::Result<NativePrimary> {
        self.stage.source.check()?;
        self.actor.check_owned()?;
        self.stage
            .primary
            .catalog
            .require_store(&self.stage.primary.raw)?;
        let meta = std::fs::symlink_metadata(cache)?;
        anyhow::ensure!(
            meta.is_dir()
                && !meta.file_type().is_symlink()
                && (meta.dev(), meta.ino()) == self.cache_identity,
            "mapped native cache differs from verified seed"
        );
        let held = self.stage.pending.metadata()?;
        let named = std::fs::symlink_metadata(&self.stage.pending_path)?;
        anyhow::ensure!(
            (held.dev(), held.ino()) == (named.dev(), named.ino()),
            "migration pending marker changed"
        );
        std::fs::remove_file(&self.stage.pending_path)?;
        File::open(self.stage.primary.raw.local_root()?)?.sync_all()?;
        drop(self.local);
        drop(self.actor);
        Ok(self.stage.primary)
    }
}
