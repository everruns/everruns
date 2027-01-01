//! Supported stock-container adapter over the qualified quiesced transfer.
//! This does not start a Node, run an executor, change protocol or erase data.
use super::legacy_migration::StagedLegacy;
use super::*;
use crate::storage::custody::legacy_source::LegacySource;
use std::os::unix::fs::DirBuilderExt;

#[derive(serde::Serialize)]
pub struct StockMigrationReceipt {
    pub operation: uuid::Uuid,
    pub incarnation: u64,
    pub protocol: u32,
    pub last_index: u64,
    pub archive_every_secs: u64,
    pub configuration_complete: bool,
    pub application_ready: bool,
    pub native_write_observed: bool,
}
impl NativePrimary {
    /// The caller must first stop the prepared stock process. The actual
    /// process lease and sealed checkpoint, not a flag or a timeout, prove it.
    /// Resume is only the exact journalled, still-unstarted cache handoff.
    pub async fn migrate_stock(
        data: &Path,
        operation: uuid::Uuid,
        archive_every_secs: u64,
        max_body_bytes: u64,
        max_cache_bytes: u64,
        resume: bool,
    ) -> anyhow::Result<StockMigrationReceipt> {
        anyhow::ensure!(
            !operation.is_nil()
                && (1..=1u64 << 30).contains(&max_body_bytes)
                && (1..=8u64 << 30).contains(&max_cache_bytes),
            "stock migration operation or measured bounds are invalid"
        );
        let period = std::time::Duration::from_secs(archive_every_secs);
        super::super::ArchiveCadence::spaced(period)?;
        anyhow::ensure!(
            period < crate::restore_points::restore_window(),
            "stock archive cadence must remain inside the unchanged restore window"
        );
        let named = std::fs::symlink_metadata(data)?;
        anyhow::ensure!(
            named.is_dir() && !named.file_type().is_symlink(),
            "stock data root must be a real directory"
        );
        let data = data.canonicalize()?;
        let store = data.join("store");
        let target = store.join(format!(".native-v2-{operation}"));
        let journal = store.join(".native-cache-handoff-v1.json").try_exists()?;
        let pending = target.join(".native-preparation-pending").try_exists()?;
        let selected = store.join(".native-profile-v1.json").try_exists()?;
        anyhow::ensure!(
            !selected || (resume && journal && pending),
            "stock already selects a profile; verify it instead of repeating migration"
        );
        anyhow::ensure!(
            !journal || resume,
            "owned cache handoff requires explicit resume"
        );
        if !journal {
            for (n, entry) in std::fs::read_dir(&store)?.enumerate() {
                anyhow::ensure!(n < 1024, "stock source directory budget exceeded");
                anyhow::ensure!(
                    !entry?
                        .file_name()
                        .as_encoded_bytes()
                        .starts_with(b".native-v2-"),
                    "partial native preparation needs its owned checkpoint; do not overwrite it"
                );
            }
        }
        let prefix = format!(".migration-inspection-{operation}-");
        let agentd = data.join("agentd");
        let mut attempts = 0;
        for (n, entry) in std::fs::read_dir(&agentd)?.enumerate() {
            anyhow::ensure!(n < 4096, "stock cache directory budget exceeded");
            attempts += usize::from(
                entry?
                    .file_name()
                    .as_encoded_bytes()
                    .starts_with(prefix.as_bytes()),
            );
        }
        anyhow::ensure!(
            attempts < 2,
            "stock inspection attempt budget exhausted; preserve and inspect the existing preparation"
        );
        let inspection = agentd.join(format!("{prefix}{}", uuid::Uuid::new_v4()));
        std::fs::DirBuilder::new().mode(0o700).create(&inspection)?;
        let source = if journal {
            LegacySource::inspect_preserved(&data, &inspection, max_cache_bytes, operation).await?
        } else {
            LegacySource::inspect(&data, &inspection, max_cache_bytes).await?
        };
        let incarnation = source.incarnation();
        let protocol = source.protocol();
        let last_index = source.committed().index;
        let uri = format!(
            "native-v2+{}?archive_every_secs={archive_every_secs}",
            url::Url::from_directory_path(&target)
                .map_err(|_| anyhow::anyhow!("stock target URI is invalid"))?
        );
        let seeded = if journal {
            StagedLegacy::resume_seeded(source, &uri, &data, operation).await?
        } else {
            let stage = StagedLegacy::prepare(source, &uri, max_body_bytes).await?;
            let cache = agentd.join(format!(".native-node-{operation}"));
            std::fs::DirBuilder::new().mode(0o700).create(&cache)?;
            stage.seed(&cache).await?
        };
        seeded.map_cache(&data, operation, false)?;
        let selected_uri = format!(
            "native-v2+file:///data/store/.native-v2-{operation}?archive_every_secs={archive_every_secs}"
        );
        let primary = seeded.finish_stock(&data, operation, &selected_uri)?;
        let status = primary.status(0).await?;
        anyhow::ensure!(
            status.initialized && !status.paused && status.incarnation == incarnation,
            "stock native selection did not retain its stopped source generation"
        );
        Ok(StockMigrationReceipt {
            operation,
            incarnation,
            protocol,
            last_index,
            archive_every_secs,
            configuration_complete: true,
            application_ready: false,
            native_write_observed: false,
        })
    }
}
