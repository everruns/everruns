//! Explicit native-local profile. A versioned URI and a newly created private
//! namespace prevent accidental adoption of a live legacy file:// prefix.
//! Cooperative local fencing is not an ACL against an old process deliberately
//! pointed at the raw path. Such a process must never receive this namespace.
use super::{
    backend,
    catalog::{Catalog, Frozen, PreparedRebuild, SeededRebuild},
    node::NodeStorage,
};
use crate::{
    Host,
    node::{Node, NodeConfig},
    store::Store,
};
use std::{
    collections::BTreeMap,
    fs::File,
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::{Path, PathBuf},
    sync::Arc,
};

/// Native local primary store, deliberately separate from legacy configuration.
#[derive(Clone)]
pub struct NativePrimary {
    raw: Store,
    catalog: Catalog,
    cadence: super::ArchiveCadence,
    writer_version: u8,
}
/// Metadata receipt, independent of serving/process readiness.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeHandoff {
    pub owner: uuid::Uuid,
    pub previous_incarnation: u64,
    pub incarnation: u64,
    pub log_index: u64,
    pub source: String,
    pub closed_ms: i64,
    pub excluded_partial_assemblies: Option<u64>,
    /// Requested historical point, retained after the rebuild intent is closed.
    pub selected_at_ms: Option<i64>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeStatus {
    pub incarnation: u64,
    pub initialized: bool,
    pub paused: bool,
    pub last_handoff: Option<NativeHandoff>,
}
/// A consistent catalogue and live collector exclusion, not a completed backup.
/// The backup process must retain this value until both data copies and their
/// content receipts are durable. Drop resumes ordinary collection.
pub struct NativeBackup {
    lease: super::backup_guard::Lease,
    pub receipt: super::catalog::BackupReceipt,
}
impl NativeBackup {
    pub fn check(&self) -> anyhow::Result<()> {
        self.lease.check()
    }
}

/// Dropping a recovery capability never unpauses a stream.
pub struct NativeRecovery {
    inner: Frozen,
    primary: NativePrimary,
}
pub struct NativePrepared {
    inner: PreparedRebuild,
    primary: NativePrimary,
}
pub struct NativeSeeded {
    inner: SeededRebuild,
    primary: NativePrimary,
}
pub struct NativeActivation {
    pub primary: NativePrimary,
    pub handoff: NativeHandoff,
    pub verified_seeds: usize,
}

fn options(uri: &str) -> anyhow::Result<(PathBuf, super::ArchiveCadence, u8)> {
    let (raw, version) = if let Some(raw) = uri.strip_prefix("native-v1+") {
        (raw, 1)
    } else if let Some(raw) = uri.strip_prefix("native-v2+") {
        (raw, 2)
    } else {
        anyhow::bail!("native profile requires versioned local file URI")
    };
    let mut parsed = url::Url::parse(raw)?;
    let mut cadence = super::ArchiveCadence::default();
    let mut seen = false;
    for (key, value) in parsed.query_pairs() {
        anyhow::ensure!(
            key == "archive_every_secs" && !seen,
            "unknown or duplicate native profile option"
        );
        seen = true;
        cadence = super::ArchiveCadence::spaced(std::time::Duration::from_secs(
            value
                .parse::<u64>()
                .map_err(|_| anyhow::anyhow!("invalid native archive interval"))?,
        ))?;
    }
    parsed.set_query(None);
    anyhow::ensure!(
        parsed.scheme() == "file"
            && parsed.username().is_empty()
            && parsed.password().is_none()
            && parsed.query().is_none()
            && parsed.fragment().is_none(),
        "native profile accepts only a plain local file URI"
    );
    let path = parsed
        .to_file_path()
        .map_err(|_| anyhow::anyhow!("native profile path is not local"))?;
    anyhow::ensure!(
        path.is_absolute() && path.file_name().is_some(),
        "native profile needs a named absolute namespace"
    );
    Ok((path, cadence, version))
}
// THREAT[TM-FS-030]: opt-in private namespace; never adopt an unknown legacy root.
fn raw(root: &Path) -> anyhow::Result<Store> {
    let meta = std::fs::symlink_metadata(root)?;
    // SAFETY: geteuid takes no pointers and has no caller preconditions.
    let uid = unsafe { libc::geteuid() };
    anyhow::ensure!(
        meta.is_dir()
            && !meta.file_type().is_symlink()
            && meta.mode() & 0o077 == 0
            && meta.uid() == uid,
        "native namespace must be an owned private nonsymlink directory"
    );
    Store::native_local(root)
}
impl NativePrimary {
    /// Storage coordination contract; independent of the active Raft protocol.
    pub fn writer_version(&self) -> u8 {
        self.writer_version
    }
    pub(crate) fn open_or_initialize(uri: &str) -> anyhow::Result<Self> {
        let (root, _, writer_version) = options(uri)?;
        match std::fs::symlink_metadata(root) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                anyhow::ensure!(
                    writer_version == 1,
                    "native-v2 must be explicitly prepared; an absent migration namespace is not an empty group"
                );
                Self::initialize_empty(uri)
            }
            Err(e) => Err(e.into()),
            Ok(_) => Self::open(uri),
        }
    }
    pub(crate) fn cadence(&self) -> super::ArchiveCadence {
        self.cadence
    }
    pub(crate) fn with_view_cache(mut self, view: &Store) -> Self {
        self.raw = self.raw.reuse_cache_from(view);
        self
    }
    #[cfg(any(test, feature = "store-faults"))]
    pub(crate) fn with_source_faults(
        mut self,
        spec: &str,
    ) -> anyhow::Result<(Self, crate::store::StoreFaults)> {
        let (raw, faults) = self.raw.with_test_faults(spec)?;
        self.raw = raw;
        Ok((self, faults))
    }
    /// Create ONLY a new private directory. Never adopt, delete, rewrite or
    /// scan a legacy namespace. Partial initialization is preserved on error.
    pub fn initialize_empty(uri: &str) -> anyhow::Result<Self> {
        let (requested, cadence, writer_version) = options(uri)?;
        let parent = requested
            .parent()
            .ok_or_else(|| anyhow::anyhow!("native namespace parent absent"))?
            .canonicalize()?;
        let root = parent.join(
            requested
                .file_name()
                .ok_or_else(|| anyhow::anyhow!("native namespace name absent"))?,
        );
        std::fs::DirBuilder::new().mode(0o700).create(&root)?;
        File::open(parent)?.sync_all()?;
        let raw = raw(&root)?;
        let catalog = Catalog::create(&root.join(".custody"))?;
        catalog.initialize_profile(writer_version)?;
        Ok(Self {
            raw,
            catalog,
            cadence,
            writer_version,
        })
    }
    /// Reopen known native metadata without creating or repairing any file.
    /// Copied/replaced native identities require a separately qualified path.
    pub fn open(uri: &str) -> anyhow::Result<Self> {
        let (root, cadence, writer_version) = options(uri)?;
        anyhow::ensure!(
            !root.join(".native-preparation-pending").try_exists()?,
            "native preparation is incomplete; inspect the owned handoff before starting writers"
        );
        let raw = raw(&root)?;
        let catalog = Catalog::open(&root.join(".custody"))?;
        catalog.require_profile(writer_version)?;
        catalog.require_store(&raw)?;
        Ok(Self {
            raw,
            catalog,
            cadence,
            writer_version,
        })
    }
    /// Capture only into a fresh private destination. No source bodies or
    /// customer identifiers are emitted. External orchestration must retain
    /// the lease, cover the actual store URI and verify copied content before
    /// calling this protection complete. This does not rebind copied actors.
    pub async fn capture_backup(
        &self,
        destination: &Path,
        max_catalog_bytes: u64,
    ) -> anyhow::Result<NativeBackup> {
        anyhow::ensure!(
            self.writer_version == 2,
            "backup capture requires native-v2 and exclusively qualified writers/collectors"
        );
        let lease = self.catalog.backup_lease()?;
        let receipt = self
            .catalog
            .capture_backup(&lease, destination, max_catalog_bytes)
            .await?;
        Ok(NativeBackup { lease, receipt })
    }

    /// Storage options belong to the profile, not the identity-only cfg.store
    /// view passed to start_node. Keep immutable read caching on the raw source.
    pub fn with_cache(mut self, bytes: usize) -> Self {
        self.raw = self.raw.with_cache(bytes);
        self
    }
    /// Managed user/executor view. No raw archive/WAL/delete escape hatch.
    pub fn view(&self) -> anyhow::Result<Store> {
        let mut view = backend::guarded(&self.raw, &self.catalog)?;
        view.native_profile = Some(Arc::new(self.clone()));
        Ok(view)
    }
    pub async fn status(&self, shard: u32) -> anyhow::Result<NativeStatus> {
        let gate = self.catalog.acquire().await?;
        tokio::task::spawn_blocking(move || gate.profile_status(shard)).await?
    }
    /// Inspect a selected primary prefix without acquiring recovery authority.
    /// A before/after witness detects concurrent movement; this is not an
    /// activation permit, a copied-domain rebind or evidence of an empty tail.
    pub async fn inspect_prefix(&self, shard: u32) -> anyhow::Result<crate::restore::Restored> {
        let append = super::AppendCustody::new(self.scope(shard).await?);
        let before = append
            .primary_witness()
            .await?
            .ok_or_else(|| anyhow::anyhow!("native primary has no qualified durable prefix"))?;
        let found = crate::restore::state_at_known_tip(
            &self.view()?,
            shard,
            crate::restore::ShippedTip {
                incarnation: self.status(shard).await?.incarnation,
                last_index: before.log.index,
            },
        )
        .await?;
        anyhow::ensure!(
            found.state.last_applied == Some(before.log)
                && append.primary_witness().await? == Some(before),
            "native primary changed during inspection"
        );
        Ok(found)
    }
    /// Storage custody only: Complete means all frames have exact primary WAL
    /// owners, not that the domain operation succeeded.
    pub async fn intent_phase(
        &self,
        shard: u32,
        id: uuid::Uuid,
    ) -> anyhow::Result<Option<super::catalog::Phase>> {
        let gate = self.scope(shard).await?.acquire().await?;
        tokio::task::spawn_blocking(move || gate.phase(id)).await?
    }
    /// Reconcile only a fully shipped exact intent. Never resend a command or
    /// infer its result from a failed retry, timeout, or age.
    pub async fn reconcile_intent(&self, shard: u32, id: uuid::Uuid) -> anyhow::Result<()> {
        let gate = self.scope(shard).await?.acquire().await?;
        tokio::task::spawn_blocking(move || gate.transfer(id, crate::node::now_ms())).await?
    }
    /// Close an ambiguous multipart admission using a real ordered barrier and
    /// its verified primary prefix. Cancellation retains uncertainty. Retrying
    /// this operation only adds a barrier; it never retries the domain command.
    pub async fn fence_intent(&self, node: &Node, id: uuid::Uuid) -> anyhow::Result<u64> {
        let incarnation = node.shared.state.read().incarnation;
        let append = node
            .wal
            .custody()
            .ok_or_else(|| anyhow::anyhow!("node is not native"))?;
        let catalog = append
            .catalog_for(&self.raw, node.cfg.shard, incarnation)
            .await?;
        let index = super::dispatch::fence(&catalog, &node.raft, id, crate::node::now_ms()).await?;
        node.shipper
            .flush(index, incarnation, || *node.shared.applied.borrow())
            .await?;
        let gate = catalog.acquire().await?;
        tokio::task::spawn_blocking(move || gate.retire_fenced(id, crate::node::now_ms()))
            .await??;
        Ok(index)
    }
    async fn scope(&self, shard: u32) -> anyhow::Result<Catalog> {
        Ok(self
            .catalog
            .clone()
            .scoped(shard, self.status(shard).await?.incarnation))
    }
    /// Starts the same Node/API as the legacy constructor using qualified
    /// storage. cfg.store must be this profile's managed view. Ordinary service
    /// loop/network startup remains the embedding caller's responsibility.
    pub async fn start_node(
        &self,
        mut cfg: NodeConfig,
        host: Arc<dyn Host>,
        cadence: super::ArchiveCadence,
    ) -> anyhow::Result<Arc<Node>> {
        anyhow::ensure!(
            cfg.store.native_custody,
            "native Node requires a managed view"
        );
        let configured = cfg.store.native_profile.clone().ok_or_else(|| {
            anyhow::anyhow!("native Node configuration must use this profile's managed view")
        })?;
        let expected = self.clone();
        // THREAT[TM-FS-030]: rooted namespaces share an empty logical prefix.
        // Bind the actual catalogue/root identities, never string equality.
        tokio::task::spawn_blocking(move || {
            configured.catalog.require_store(&expected.raw)?;
            expected.catalog.require_store(&configured.raw)
        })
        .await??;
        cfg.store = self.raw.clone();
        let storage = NodeStorage::prepare(self.scope(cfg.shard).await?, &cfg)
            .await?
            .with_archive_cadence(cadence)
            .await?;
        Node::start_guarded(cfg, host, storage).await
    }
    /// Requires ALL native owners and outstanding owned I/O to have stopped.
    /// Never interprets a timeout as proof of an aborted command.
    pub async fn pause(&self, shard: u32) -> anyhow::Result<NativeRecovery> {
        Ok(NativeRecovery {
            inner: self.scope(shard).await?.freeze().await?,
            primary: self.clone(),
        })
    }
    pub async fn resume(&self, shard: u32) -> anyhow::Result<NativeRecovery> {
        Ok(NativeRecovery {
            inner: self.scope(shard).await?.resume_frozen().await?,
            primary: self.clone(),
        })
    }
}
impl NativeRecovery {
    pub async fn restore_prefix(&self) -> anyhow::Result<crate::restore::Restored> {
        self.inner.restore_prefix(&self.primary.raw).await
    }
    pub async fn resume_archive(
        &self,
        copy: crate::restore_points::SnapshotCopy,
    ) -> anyhow::Result<()> {
        self.inner.resume_base(&self.primary.raw, copy).await
    }
    /// Only valid before arming any rebuild mutation. Failure preserves pause.
    pub async fn abort(self) -> anyhow::Result<()> {
        self.inner.abort().await
    }
    pub async fn prepare(
        self,
        members: &BTreeMap<u64, String>,
        max_body_bytes: u64,
    ) -> anyhow::Result<NativePrepared> {
        Ok(NativePrepared {
            inner: self
                .inner
                .prepare_rebuild(&self.primary.raw, members, max_body_bytes)
                .await?,
            primary: self.primary,
        })
    }
}
impl NativeRecovery {
    /// Rewind content within the current committed protocol under an owned,
    /// durable selection. Retry must specify the identical point and members.
    /// Cross-protocol points and copied-domain recovery remain separate gates.
    pub async fn prepare_at(
        self,
        members: &BTreeMap<u64, String>,
        max_body_bytes: u64,
        at_ms: i64,
    ) -> anyhow::Result<NativePrepared> {
        Ok(NativePrepared {
            inner: self
                .inner
                .prepare_rebuild_at(&self.primary.raw, members, max_body_bytes, Some(at_ms))
                .await?,
            primary: self.primary,
        })
    }
}
impl NativePrepared {
    pub async fn preview(&self) -> anyhow::Result<crate::restore::Restored> {
        self.inner.preview().await
    }
    pub async fn seed(self, directories: &BTreeMap<u64, PathBuf>) -> anyhow::Result<NativeSeeded> {
        Ok(NativeSeeded {
            inner: self.inner.seed(directories).await?,
            primary: self.primary,
        })
    }
}
impl NativeSeeded {
    /// Number of independently checked private local seeds, not live replicas.
    pub fn verified_seed_count(&self) -> usize {
        self.inner.seeded_nodes()
    }
    pub async fn preview(&self) -> anyhow::Result<crate::restore::Restored> {
        self.inner.preview().await
    }
    /// A successful metadata handoff does not claim a running/healthy fleet.
    /// After cancellation or error, inspect status; never dispatch blindly.
    pub async fn activate(self) -> anyhow::Result<NativeActivation> {
        let active = self.inner.activate().await?;
        active.catalog.require_store(&self.primary.raw)?;
        let shard = u32::from_le_bytes(active.plan.scope[..4].try_into()?);
        let status = self.primary.status(shard).await?;
        let handoff = status
            .last_handoff
            .ok_or_else(|| anyhow::anyhow!("native activation receipt absent; inspect status"))?;
        anyhow::ensure!(
            status.incarnation == active.plan.incarnation
                && handoff.owner == active.plan.owner
                && active.copy.inc == handoff.incarnation,
            "native activation superseded; inspect current status"
        );
        Ok(NativeActivation {
            primary: self.primary,
            handoff,
            verified_seeds: active.seeded,
        })
    }
}
#[cfg(test)]
mod tests;

pub(super) mod legacy_migration;

mod profile_publication;
mod stock_recovery;

mod stock_migration;
mod stock_preservation;
pub use stock_migration::StockMigrationReceipt;

mod stock_cold;
pub use stock_cold::StockRecoveryReceipt;
