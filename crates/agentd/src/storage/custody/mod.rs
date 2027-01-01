//! Local primary-store custody. This is not enabled by opening a legacy store.
//! The complete opt-in path must mediate admission, source selection and deletion.
//! Activated only by the explicit native-local profile; legacy stores stay unchanged.
mod catalog;
pub(crate) use catalog::{CustodyOwner, CustodyToken};
mod command;

/// Persist logical keys, never the deployment's absolute file:// prefix. A
/// copied/recovered primary store must retain the same custody identities.
fn relative(store: &crate::store::Store, key: &object_store::path::Path) -> anyhow::Result<String> {
    let root = store.key("");
    let parts = key
        .prefix_match(&root)
        .ok_or_else(|| anyhow::anyhow!("custody reference outside store"))?;
    let key = object_store::path::Path::from_iter(parts);
    anyhow::ensure!(!key.is_root(), "custody reference is a store root");
    Ok(key.to_string())
}
mod append;
mod backend;
mod collector;
mod dispatch;
mod feed_archive;
mod filesystem;
mod metadata;
mod objects;
mod pins;
mod producer;
mod publication;
pub(crate) use producer::Producer;
mod node;
pub(crate) use node::NodeStorage;
mod checkpoints;
mod snapshot;
pub(crate) use checkpoints::Checkpoints;
pub(crate) use snapshot::Captured as CapturedCheckpoint;
mod scratch;
pub(crate) use scratch::Scratch;
mod staging;
pub(crate) use append::AppendCustody;

#[cfg(test)]
mod lifecycle_tests;
#[cfg(test)]
mod purge_tests;

#[cfg(test)]
pub(crate) async fn transport_test_actors(root: &std::path::Path) -> (CustodyOwner, CustodyOwner) {
    let catalog = catalog::Catalog::create(&root.join(".custody"))
        .unwrap()
        .scoped(0, 0);
    (
        catalog.actor(1).await.unwrap(),
        catalog.actor(2).await.unwrap(),
    )
}

mod profile;
pub use catalog::BackupReceipt as NativeBackupReceipt;
pub use catalog::Phase as NativeIntentPhase;
pub use checkpoints::ArchiveCadence;
pub use profile::{
    NativeActivation, NativeBackup, NativeHandoff, NativePrepared, NativePrimary, NativeRecovery,
    NativeSeeded, NativeStatus, StockMigrationReceipt, StockRecoveryReceipt,
};

// Explicit quiesced stock migration; never selected by opening a legacy store.
mod migration_clone;

#[cfg(test)]
mod migration_seal;

mod backup_guard;
mod backup_read;
pub use backup_read::NativeBackupReader;
mod legacy_source;
mod migration_metadata;
mod migration_stage;

// Shared bounded capacity query; not a migration/activation capability.
pub(crate) fn migration_checkpoint_free(file: &std::fs::File) -> anyhow::Result<u64> {
    filesystem::free_bytes(file)
}

mod migration_journal;
#[cfg(unix)]
pub(in crate::storage) fn require_archive_filesystem(file: &std::fs::File) -> anyhow::Result<()> {
    filesystem::require_native(file)
}

mod migration_history;
mod migration_history_header;

#[cfg(test)]
pub(crate) struct TestBackupLease(backup_guard::Lease);
#[cfg(test)]
impl TestBackupLease {
    pub(crate) fn open(path: &std::path::Path, backup: bool) -> anyhow::Result<Option<Self>> {
        backup_guard::Lease::open(path, backup).map(|lease| lease.map(Self))
    }
    pub(crate) fn stamp(&self) -> anyhow::Result<[u8; 16]> {
        self.0.stamp()
    }
}
#[cfg(test)]
pub(crate) use legacy_source::tests::historical::{
    fixture as historical_stock_fixture, unstarted_fixture as historical_unstarted_stock_fixture,
};
