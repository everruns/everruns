//! Durable per-intent transitions. Preparing metadata is not admission; only
//! dispatching roots protect data. A failed retry cannot erase prior uncertainty.
use std::fs::{File, OpenOptions};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use everruns::sqlite::{self, OptionalExtension, params};
use uuid::Uuid;

mod actor_slots;
mod actors;
mod anchors;
mod physical_domain;
pub(crate) use actors::{CustodyOwner, CustodyToken};
mod backup;
mod bases;
use anchors::Anchors;
pub use backup::Receipt as BackupReceipt;
mod batches;
mod coverage;
pub(in crate::storage::custody) use coverage::primary_witness as captured_primary_witness;
mod dispatch_leases;
pub(in crate::storage::custody) use dispatch_leases::ActiveDispatch;
mod fences;
mod frames;
mod freezing;
pub(super) use freezing::Frozen;
use freezing::RecoveryOwner;
pub(super) use rebuild::{PreparedRebuild, SeededRebuild};
pub(in crate::storage::custody) use rebuild::{
    verify_unstarted_legacy_cache, verify_unstarted_rebuild_cache,
};
mod closed;
pub(in crate::storage::custody) use closed::captured_witness as captured_closed_witness;
mod import_mode;
mod indirect;
mod objects;
mod pins;
mod profile;
mod profile_version;
mod rebuild;
mod recovery_plan;
mod reservations;
mod scratch;
mod selection;
mod sources;
mod staging;
mod streams;
mod visibility;
pub(super) use sources::WalPublication;
pub(in crate::storage::custody) use visibility::Visibility;

#[derive(Clone)]
pub(super) struct Catalog {
    directory: PathBuf,
    binding: Option<([u8; 16], i64)>,
    anchors: Option<Anchors>,
    waiters: std::sync::Arc<tokio::sync::Semaphore>,
    scope: Option<[u8; 12]>,
    archive_scan: std::sync::Arc<std::sync::Mutex<super::staging::Scan>>,
    owner: Option<CustodyOwner>,
    frozen: Option<RecoveryOwner>,
}

/// Process-shared gate, retained across durable queued registration and the
/// actual local Raft enqueue. Never unlink or replace the gate inode.
pub(super) struct Gate {
    directory: PathBuf,
    // Close SQLite (including any rollback/checkpoint) before releasing gate.
    db: sqlite::Connection,
    _lock: File,
    binding: Option<([u8; 16], i64)>,
    anchors: Anchors,
    _permit: Option<tokio::sync::OwnedSemaphorePermit>,
    scope: Option<[u8; 12]>,
    pub(in crate::storage::custody) archive_scan:
        std::sync::Arc<std::sync::Mutex<super::staging::Scan>>,
    owner: Option<CustodyOwner>,
    frozen: Option<RecoveryOwner>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i64)]
pub enum Phase {
    /// Encoded metadata only; no command admission.
    Prepared = 0,
    /// Admission may have executed. Never infer failure from age.
    Queued = 1,
    /// New frame assignments blocked; barrier/prefix still needs proof.
    Fencing = 2,
    /// Admission root retired after a verified fence, not a domain failure.
    Retired = 3,
    /// Every frame has exact primary WAL custody, not a domain success.
    Complete = 4,
}

pub(super) struct Intent {
    pub id: Uuid,
    pub source: [u8; 32],
}

impl Catalog {
    pub(in crate::storage::custody) fn collection_lease(
        &self,
    ) -> anyhow::Result<Option<super::backup_guard::Lease>> {
        let gate = self.gate()?;
        let Some(expected) = gate.backup_stamp()? else {
            return Ok(None);
        };
        let lease = super::backup_guard::Lease::open(&self.directory, false)?
            .ok_or_else(|| anyhow::anyhow!("recorded native backup lease missing"))?;
        anyhow::ensure!(
            lease.stamp()? == expected,
            "recorded native backup lease replaced"
        );
        Ok(Some(lease))
    }
    pub(in crate::storage::custody) fn backup_lease(
        &self,
    ) -> anyhow::Result<super::backup_guard::Lease> {
        let gate = self.gate()?;
        let expected = gate
            .backup_stamp()?
            .ok_or_else(|| anyhow::anyhow!("native metadata has no qualified backup contract"))?;
        let lease = super::backup_guard::Lease::open(&self.directory, true)?
            .ok_or_else(|| anyhow::anyhow!("native backup lease absent"))?;
        anyhow::ensure!(
            lease.stamp()? == expected,
            "recorded native backup lease replaced"
        );
        Ok(lease)
    }

    /// A catalogue from another native root cannot authorize this Store. This
    /// is an inode/device check, not lexical path equality or an S3 inference.
    pub(in crate::storage::custody) fn require_store(
        &self,
        store: &crate::store::Store,
    ) -> anyhow::Result<()> {
        require_store_root(&self.directory, store)?;
        self.gate()?.identity()?;
        Ok(())
    }

    /// Called only by explicit generation preparation, never default Store::open.
    pub(super) fn create(directory: &Path) -> anyhow::Result<Self> {
        super::filesystem::require_native(&File::open(
            directory
                .parent()
                .ok_or_else(|| anyhow::anyhow!("custody parent absent"))?,
        )?)?;
        // A partially prepared generation must not be mistaken for an active
        // one. Never repair or replace an existing directory during opening.
        std::fs::DirBuilder::new().mode(0o700).create(directory)?;
        for name in ["dispatch", "actors", super::scratch::DIRECTORY] {
            std::fs::DirBuilder::new()
                .mode(0o700)
                .create(directory.join(name))?;
        }
        let mut catalog = Self {
            directory: directory.to_owned(),
            binding: None,
            anchors: None,
            waiters: std::sync::Arc::new(tokio::sync::Semaphore::new(1)),
            scope: None,
            archive_scan: Default::default(),
            owner: None,
            frozen: None,
        };
        for name in ["gate", "catalog.db", super::backup_guard::NAME] {
            OpenOptions::new()
                .create_new(true)
                .read(true)
                .write(true)
                .mode(0o600)
                .open(directory.join(name))?
                .sync_all()?;
        }
        catalog.anchors = Some(Anchors::capture(directory)?);
        let mut gate = catalog.lock(false)?;
        let tx = gate
            .db
            .transaction_with_behavior(sqlite::TransactionBehavior::Immediate)?;
        tx.execute_batch(
            "CREATE TABLE metadata(
                 version INTEGER NOT NULL CHECK(version=1),
                 store BLOB NOT NULL CHECK(length(store)=16),
                 epoch INTEGER NOT NULL CHECK(epoch>0));
             CREATE TABLE IF NOT EXISTS intents(
                 id BLOB PRIMARY KEY CHECK(length(id)=16),
                 source BLOB NOT NULL CHECK(length(source)=32),
                 phase INTEGER NOT NULL CHECK(phase BETWEEN 0 AND 4),
                 prepared_at INTEGER NOT NULL,
                 touched_at INTEGER NOT NULL,
                 store BLOB NOT NULL CHECK(length(store)=16),
                 epoch INTEGER NOT NULL CHECK(epoch>0),
                 scope BLOB CHECK(scope IS NULL OR length(scope)=12),
                 frame_count INTEGER NOT NULL DEFAULT 0 CHECK(frame_count BETWEEN 0 AND 65536),
                 next_frame INTEGER NOT NULL DEFAULT 0 CHECK(next_frame BETWEEN 0 AND frame_count),
                 frame_at INTEGER NOT NULL DEFAULT 0);
             CREATE TABLE IF NOT EXISTS dependencies(
                 intent BLOB NOT NULL REFERENCES intents(id) ON DELETE CASCADE,
                 object TEXT NOT NULL,
                 PRIMARY KEY(intent,object));
             CREATE INDEX IF NOT EXISTS dependency_object ON dependencies(object,intent);
             CREATE TABLE IF NOT EXISTS frames(
                 intent BLOB NOT NULL REFERENCES intents(id) ON DELETE CASCADE,
                 seq INTEGER NOT NULL CHECK(seq BETWEEN 0 AND 65535),
                 sha256 BLOB NOT NULL CHECK(length(sha256)=32),
                 bytes INTEGER NOT NULL CHECK(bytes BETWEEN 1 AND 1048576),
                 assigned BLOB CHECK(assigned IS NULL OR length(assigned)=24),
                 PRIMARY KEY(intent,seq));",
        )?;
        tx.execute_batch("CREATE TABLE backup_contract(version INTEGER PRIMARY KEY CHECK(version=1),stamp BLOB NOT NULL CHECK(length(stamp)=16));")?;
        sources::schema(&tx)?;
        fences::schema(&tx)?;
        bases::schema(&tx)?;
        coverage::schema(&tx)?;
        pins::schema(&tx)?;
        staging::schema(&tx)?;
        streams::schema(&tx)?;
        recovery_plan::schema(&tx)?;
        closed::schema(&tx)?;
        actor_slots::schema(&tx)?;
        indirect::schema(&tx)?;
        let store = *Uuid::new_v4().as_bytes();
        tx.execute("INSERT INTO metadata VALUES(1,?1,1)", params![&store])?;
        tx.commit()?;
        catalog.binding = Some((store, 1));
        File::open(directory)?.sync_all()?;
        File::open(
            directory
                .parent()
                .ok_or_else(|| anyhow::anyhow!("custody parent absent"))?,
        )?
        .sync_all()?;
        Ok(catalog)
    }

    pub(super) fn open(directory: &Path) -> anyhow::Result<Self> {
        let mut catalog = Self {
            directory: directory.to_owned(),
            binding: None,
            anchors: Some(Anchors::capture(directory)?),
            waiters: std::sync::Arc::new(tokio::sync::Semaphore::new(1)),
            scope: None,
            archive_scan: Default::default(),
            owner: None,
            frozen: None,
        };
        let gate = catalog.gate()?;
        catalog.binding = Some(gate.identity()?);
        drop(gate);
        Ok(catalog)
    }

    /// A producer/append handle is pinned to the actual shard incarnation.
    /// Global collectors keep an unscoped handle and see every stream's roots.
    pub(super) fn scoped(mut self, shard: u32, incarnation: u64) -> Self {
        let mut scope = [0; 12];
        scope[..4].copy_from_slice(&shard.to_le_bytes());
        scope[4..].copy_from_slice(&incarnation.to_le_bytes());
        self.scope = Some(scope);
        self
    }

    pub(super) fn gate(&self) -> anyhow::Result<Gate> {
        self.lock(true)
    }

    /// A cancelled waiter cannot leave unbounded blocking flock tasks. The
    /// worker owns its one process-local slot until its Gate/result is dropped.
    pub(super) async fn acquire(&self) -> anyhow::Result<Gate> {
        let permit = self.waiters.clone().acquire_owned().await?;
        let catalog = self.clone();
        tokio::task::spawn_blocking(move || {
            let mut gate = catalog.gate()?;
            gate._permit = Some(permit);
            Ok::<_, anyhow::Error>(gate)
        })
        .await?
    }

    fn lock(&self, validate: bool) -> anyhow::Result<Gate> {
        let anchors = self
            .anchors
            .ok_or_else(|| anyhow::anyhow!("native custody anchors absent"))?;
        anchors.check(&self.directory)?;
        anyhow::ensure!(
            std::fs::symlink_metadata(&self.directory)?.is_dir(),
            "custody directory invalid"
        );
        anyhow::ensure!(
            std::fs::symlink_metadata(self.directory.join("dispatch"))?.is_dir(),
            "dispatch lease directory invalid"
        );
        for name in ["gate", "catalog.db"] {
            anyhow::ensure!(
                std::fs::symlink_metadata(self.directory.join(name))?.is_file(),
                "custody metadata invalid"
            );
        }
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .open(self.directory.join("gate"))?;
        super::filesystem::require_native(&lock)?;
        lock.lock()?;
        // No CREATE flag: losing metadata can never reset queued uncertainty.
        let db = sqlite::open_posix_existing(self.directory.join("catalog.db"))?;
        db.execute_batch("PRAGMA foreign_keys=ON; PRAGMA synchronous=FULL; PRAGMA fullfsync=ON; PRAGMA checkpoint_fullfsync=ON; PRAGMA trusted_schema=OFF;")?;
        if validate {
            let version: (i64, i64) =
                db.query_row("SELECT count(*),min(version) FROM metadata", [], |row| {
                    Ok((row.get(0)?, row.get(1)?))
                })?;
            anyhow::ensure!(version == (1, 1), "unsupported custody metadata");
            let _: (Vec<u8>, i64) =
                db.query_row("SELECT store,epoch FROM metadata", [], |row| {
                    Ok((row.get(0)?, row.get(1)?))
                })?;
            // Validate the state tables, not merely the version marker.
            db.prepare("SELECT i.id,i.source,i.phase,i.prepared_at,i.touched_at,i.store,i.epoch,i.scope,i.frame_count,i.next_frame,i.frame_at,d.object FROM intents i LEFT JOIN dependencies d ON d.intent=i.id LIMIT 0")?;
            db.prepare("SELECT intent,seq,sha256,bytes,assigned FROM frames LIMIT 0")?;
            sources::validate(&db)?;
            fences::validate(&db)?;
            bases::validate(&db)?;
            coverage::validate(&db)?;
            pins::validate(&db)?;
            staging::validate(&db)?;
            streams::validate(&db)?;
            recovery_plan::validate(&db)?;
            closed::validate(&db)?;
            actor_slots::validate(&db)?;
            indirect::validate(&db)?;
        }
        let gate = Gate {
            directory: self.directory.clone(),
            _lock: lock,
            db,
            binding: self.binding,
            anchors,
            _permit: None,
            scope: self.scope,
            archive_scan: self.archive_scan.clone(),
            owner: self.owner.clone(),
            frozen: self.frozen.clone(),
        };
        if validate {
            gate.identity()?;
        }
        Ok(gate)
    }
}

impl Gate {
    pub(in crate::storage::custody) fn verify_scope(
        &self,
        shard: u32,
        incarnation: u64,
    ) -> anyhow::Result<()> {
        self.identity()?;
        let mut expected = [0; 12];
        expected[..4].copy_from_slice(&shard.to_le_bytes());
        expected[4..].copy_from_slice(&incarnation.to_le_bytes());
        anyhow::ensure!(
            self.scope == Some(expected),
            "custody publication stream differs"
        );
        Ok(())
    }
    fn identity(&self) -> anyhow::Result<([u8; 16], i64)> {
        physical_domain::current(self)?;
        if let Some(owner) = &self.owner {
            owner.check_owned()?;
            anyhow::ensure!(
                self.scope
                    .is_some_and(|scope| owner.token().matches_scope(scope)),
                "native actor stream changed"
            );
        }
        self.anchors.check(&self.directory)?;
        self.require_active_stream()?;
        let (store, epoch): (Vec<u8>, i64) =
            self.db
                .query_row("SELECT store,epoch FROM metadata", [], |row| {
                    Ok((row.get(0)?, row.get(1)?))
                })?;
        anyhow::ensure!(epoch > 0, "invalid custody epoch");
        let current = (
            store
                .try_into()
                .map_err(|_| anyhow::anyhow!("invalid custody store identity"))?,
            epoch,
        );
        anyhow::ensure!(
            self.binding.is_none_or(|expected| expected == current),
            "custody store generation changed; reopen explicitly"
        );
        Ok(current)
    }

    /// Consume a bounded private manifest without building a second complete
    /// vector. Failure rolls back the entire preparation, including its refs.
    pub(super) fn prepare_with(
        &mut self,
        source: [u8; 32],
        now_ms: i64,
        max_references: usize,
        enumerate: impl FnOnce(&mut dyn FnMut(String) -> anyhow::Result<()>) -> anyhow::Result<()>,
    ) -> anyhow::Result<Intent> {
        self.require_live_writes()?;
        let identity = self.identity()?;
        let intent = Intent {
            id: Uuid::new_v4(),
            source,
        };
        let tx = self
            .db
            .transaction_with_behavior(sqlite::TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT INTO intents(id,source,phase,prepared_at,touched_at,store,epoch,scope) VALUES(?1,?2,0,?3,?3,?4,?5,?6)",
            params![intent.id.as_bytes(), &source, now_ms, &identity.0, identity.1, self.scope.as_ref().map(|scope| scope.as_slice())],
        )?;
        let mut count = 0;
        enumerate(&mut |object| {
            anyhow::ensure!(
                count < max_references && object.len() <= 1024,
                "custody reference budget exceeded"
            );
            count += 1;
            anyhow::ensure!(
                !object.is_empty() && object_store::path::Path::parse(&object)?.as_ref() == object,
                "custody object key is not canonical"
            );
            tx.execute(
                "INSERT OR IGNORE INTO dependencies VALUES(?1,?2)",
                params![intent.id.as_bytes(), object],
            )?;
            Ok(())
        })?;
        tx.commit()?;
        Ok(intent)
    }

    /// Reject later parts/dispatches before enqueueing the ordered Raft barrier.
    /// Data remains protected while that barrier or primary shipment is unknown.
    pub(super) fn fencing(&mut self, id: Uuid, now_ms: i64) -> anyhow::Result<()> {
        self.identity()?;
        let lease = self.fence_dispatch(id)?;
        let changed = self.db.execute(
            "UPDATE intents SET phase=2,touched_at=?2 WHERE id=?1 AND phase IN(1,2) AND store=(SELECT store FROM metadata) AND epoch=(SELECT epoch FROM metadata) AND scope IS ?3",
            params![id.as_bytes(), now_ms, self.scope.as_ref().map(|scope| scope.as_slice())],
        )?;
        anyhow::ensure!(changed == 1, "custody intent cannot be fenced");
        if let Some(lease) = lease {
            lease.retire()?;
        }
        Ok(())
    }

    pub(super) fn phase(&self, id: Uuid) -> anyhow::Result<Option<Phase>> {
        self.identity()?;
        self.db
            .query_row(
                "SELECT phase FROM intents WHERE id=?1 AND scope IS ?2 AND store=(SELECT store FROM metadata) AND epoch=(SELECT epoch FROM metadata)",
                params![id.as_bytes(),self.scope.as_ref().map(|s|s.as_slice())],
                |row| {
                    let phase: i64 = row.get(0)?;
                    match phase {
                        0 => Ok(Phase::Prepared),
                        1 => Ok(Phase::Queued),
                        2 => Ok(Phase::Fencing),
                        3 => Ok(Phase::Retired),
                        4 => Ok(Phase::Complete),
                        _ => Err(sqlite::Error::InvalidQuery),
                    }
                },
            )
            .optional()
            .map_err(Into::into)
    }

    /// Exact object protection, not a global pin. Prepared metadata cannot send
    /// without revalidating referents; completed roots transfer to selected WAL.
    pub(super) fn protected(&self, object: &str) -> anyhow::Result<bool> {
        self.identity()?;
        if legacy_history::protected(&self.db, object)? {
            return Ok(true);
        }
        self.db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM dependencies d JOIN intents i ON i.id=d.intent
             WHERE d.object=?1 AND i.phase IN (1,2)) OR
             EXISTS(SELECT 1 FROM dependencies d JOIN source_parents p ON p.intent=d.intent WHERE d.object=?1) OR
             EXISTS(SELECT 1 FROM base_refs WHERE object=?1) OR
             EXISTS(SELECT 1 FROM pin_refs WHERE object=?1)",
                params![object],
                |row| row.get(0),
            )
            .map_err(Into::into)
    }

    /// Safe orphan metadata reclamation: Prepared never admitted anything.
    /// If the row disappears before dispatch, actual frame admission refuses it.
    pub(super) fn expire_prepared(
        &mut self,
        before_ms: i64,
        count: usize,
    ) -> anyhow::Result<usize> {
        self.identity()?;
        anyhow::ensure!((1..=512).contains(&count), "prepared cleanup exceeds bound");
        let count = i64::try_from(count)?;
        let ids = {
            let mut query = self.db.prepare(
                "SELECT id FROM intents WHERE phase=0 AND prepared_at<?1 ORDER BY prepared_at,id LIMIT ?2",
            )?;
            query
                .query_map(params![before_ms, count], |row| row.get::<_, Vec<u8>>(0))?
                .collect::<Result<Vec<_>, _>>()?
        };
        let mut deleted = 0;
        for bytes in ids {
            let id = Uuid::from_slice(&bytes)?;
            let lease = match self.fence_dispatch(id) {
                Err(error) if error.downcast_ref::<ActiveDispatch>().is_some() => continue,
                other => other?,
            };
            // A crash between unlink and row removal leaves Prepared, which
            // cannot send without re-admission under this same Gate.
            if let Some(lease) = lease {
                lease.retire()?;
            }
            deleted += self.db.execute(
                "DELETE FROM intents WHERE id=?1 AND phase=0",
                params![id.as_bytes()],
            )?;
        }
        Ok(deleted)
    }
}

#[cfg(test)]
mod tests;

fn require_store_root(directory: &Path, store: &crate::store::Store) -> anyhow::Result<()> {
    use std::os::unix::fs::MetadataExt;
    let root = store.local_root()?;
    let expected = std::fs::metadata(
        directory
            .parent()
            .ok_or_else(|| anyhow::anyhow!("catalogue parent absent"))?,
    )?;
    let actual = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(root)?
        .metadata()?;
    let metadata = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(directory)?
        .metadata()?;
    anyhow::ensure!(
        expected.dev() == actual.dev()
            && expected.ino() == actual.ino()
            && metadata.dev() == actual.dev(),
        "catalogue belongs to another native root"
    );
    Ok(())
}

impl Gate {
    pub(in crate::storage::custody) fn require_store(
        &self,
        store: &crate::store::Store,
    ) -> anyhow::Result<()> {
        self.identity()?;
        require_store_root(&self.directory, store)
    }
}

#[cfg(test)]
mod fixtures;

pub(super) mod legacy_history;
mod legacy_migration;

mod historical_protocol;
