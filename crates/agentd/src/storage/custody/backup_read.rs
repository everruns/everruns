//! An offline captured catalogue selects recovery inputs without acquiring or
//! rebinding copied actor/collector locks. This is not permission to activate a
//! second writer. The original owner must be fenced before any later activation.
use super::catalog::{BackupReceipt, Visibility};
mod history;
use everruns::sqlite::{self, params};
use sha2::{Digest, Sha256};
use std::{
    fs::{File, Metadata, OpenOptions},
    io::Read,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

pub(super) struct Captured {
    db: Mutex<sqlite::Connection>,
    file: File,
    path: PathBuf,
    stamp: (u64, u64, u64, i64, i64),
    root: PathBuf,
}
fn stamp(m: &Metadata) -> (u64, u64, u64, i64, i64) {
    (m.dev(), m.ino(), m.len(), m.mtime(), m.mtime_nsec())
}
fn private(path: &Path, directory: bool, cap: u64) -> anyhow::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(
            libc::O_NOFOLLOW
                | libc::O_NONBLOCK
                | libc::O_CLOEXEC
                | if directory { libc::O_DIRECTORY } else { 0 },
        )
        .open(path)?;
    let m = file.metadata()?;
    // SAFETY: geteuid takes no arguments or pointers.
    let uid = unsafe { libc::geteuid() };
    anyhow::ensure!(
        m.uid() == uid
            && m.mode() & 0o077 == 0
            && if directory {
                m.is_dir()
            } else {
                m.is_file() && m.len() <= cap
            },
        "backup input needs a bounded owned private nonsymlink path"
    );
    Ok(file)
}

/// Immutable metadata selected by the captured publication transaction. A raw
/// file copied beside this catalogue is not an import/activation receipt.
#[derive(Clone)]
pub(super) struct SelectedMetadata {
    pub sha256: [u8; 32],
    pub bytes: u64,
    pub stored: Option<i64>,
}

/// Read-only recovery capability. Opening a backup never opens live native
/// metadata or renews epochs, seeds caches, resolves intents, or starts a Node.
pub struct NativeBackupReader {
    captured: Arc<Captured>,
    raw: crate::store::Store,
    view: crate::store::Store,
    pub receipt: BackupReceipt,
}
impl NativeBackupReader {
    pub fn open(root: &Path, capture: &Path) -> anyhow::Result<Self> {
        private(root, true, 0)?;
        let directory = private(capture, true, 0)?;
        // macOS temp parents include /var -> /private/var. Resolve those
        // already-qualified parents before SQLite's stricter NOFOLLOW open;
        // do not canonicalize away a symlink at the input directory itself.
        let capture = capture.canonicalize()?;
        let named = std::fs::symlink_metadata(&capture)?;
        let held = directory.metadata()?;
        anyhow::ensure!(
            named.is_dir() && (named.dev(), named.ino()) == (held.dev(), held.ino()),
            "backup capture directory changed while resolving parents"
        );
        let mut receipt_file = private(&capture.join("capture.json"), false, 4096)?;
        let mut text = Vec::new();
        receipt_file.by_ref().take(4097).read_to_end(&mut text)?;
        anyhow::ensure!(text.len() <= 4096, "backup receipt grew outside bound");
        let receipt: BackupReceipt = serde_json::from_slice(&text)?;
        anyhow::ensure!(
            receipt.version == 1
                && receipt.catalog_bytes > 0
                && receipt.catalog_bytes <= 1 << 30
                && receipt.epoch > 0,
            "unsupported backup catalogue receipt"
        );
        let mut marker = private(&root.join(".native-store-id"), false, 16)?;
        anyhow::ensure!(
            marker.metadata()?.len() == 16,
            "backup root marker length differs"
        );
        let mut id = [0; 16];
        marker.read_exact(&mut id)?;
        anyhow::ensure!(
            hex::encode(id) == receipt.logical_store,
            "backup root belongs to another logical store"
        );
        let path = capture.join("catalog.db");
        let mut file = private(&path, false, receipt.catalog_bytes)?;
        let expected = stamp(&file.metadata()?);
        anyhow::ensure!(
            expected.2 == receipt.catalog_bytes,
            "backup catalogue length differs"
        );
        let mut hash = Sha256::new();
        let mut buffer = [0; 64 << 10];
        let mut read = 0u64;
        loop {
            let n = file.read(&mut buffer)?;
            if n == 0 {
                break;
            }
            read = read
                .checked_add(n as u64)
                .filter(|n| *n <= receipt.catalog_bytes)
                .ok_or_else(|| anyhow::anyhow!("backup catalogue grew outside bound"))?;
            hash.update(&buffer[..n]);
        }
        anyhow::ensure!(
            hex::encode(hash.finalize()) == receipt.catalog_sha256,
            "backup catalogue integrity differs"
        );
        // A consistent SQLite backup is standalone. Do not replay a foreign
        // WAL/journal into it or silently open a missing database with CREATE.
        for suffix in ["-wal", "-journal", "-shm"] {
            anyhow::ensure!(
                !path
                    .with_file_name(format!("catalog.db{suffix}"))
                    .try_exists()?,
                "backup catalogue has an unqualified sidecar"
            );
        }
        let db = sqlite::open_posix_read_only(&path)?;
        db.execute_batch("PRAGMA query_only=ON; PRAGMA trusted_schema=OFF;")?;
        let (version, store, epoch): (i64, Vec<u8>, i64) =
            db.query_row("SELECT version,store,epoch FROM metadata", [], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })?;
        anyhow::ensure!(
            version == 1 && hex::encode(store) == receipt.logical_store && epoch == receipt.epoch,
            "backup catalogue identity differs"
        );
        let recovering: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM streams WHERE frozen IS NOT NULL) OR EXISTS(SELECT 1 FROM rebuild_plans)",
            [], |r| r.get(0))?;
        anyhow::ensure!(!recovering, "backup has an unfinished native recovery");
        let captured = Arc::new(Captured {
            db: Mutex::new(db),
            file,
            path,
            stamp: expected,
            root: root.canonicalize()?,
        });
        captured.check()?;
        let raw = crate::store::Store::native_local(root)?;
        let view = super::backend::captured(&raw, captured.clone());
        Ok(Self {
            captured,
            raw,
            view,
            receipt,
        })
    }
    #[cfg(test)]
    pub(super) fn selected_metadata(
        &self,
    ) -> anyhow::Result<std::collections::BTreeMap<String, SelectedMetadata>> {
        self.captured.check()?;
        let db = self
            .captured
            .db
            .lock()
            .map_err(|_| anyhow::anyhow!("backup catalogue lock poisoned"))?;
        let mut query=db.prepare("SELECT name,sha256,bytes,stored FROM pins WHERE live=1 UNION ALL SELECT name,sha256,bytes,NULL FROM indirect WHERE live=1")?;
        let mut rows = query.query([])?;
        let mut selected = std::collections::BTreeMap::new();
        let mut bytes = 0u64;
        while let Some(row) = rows.next()? {
            anyhow::ensure!(
                selected.len() < 40_000,
                "backup metadata selection exceeds bound"
            );
            let name: String = row.get(0)?;
            let sha: Vec<u8> = row.get(1)?;
            let len: i64 = row.get(2)?;
            let stored = row.get(3)?;
            let len = u64::try_from(len)?;
            anyhow::ensure!(
                name.len() <= 4096 && len <= 8 << 20,
                "backup metadata descriptor exceeds bound"
            );
            bytes = bytes
                .checked_add(len)
                .filter(|n| *n <= 128 << 20)
                .ok_or_else(|| anyhow::anyhow!("backup metadata total exceeds bound"))?;
            let receipt = SelectedMetadata {
                sha256: sha
                    .try_into()
                    .map_err(|_| anyhow::anyhow!("backup metadata digest malformed"))?,
                bytes: len,
                stored,
            };
            anyhow::ensure!(
                selected.insert(name, receipt).is_none(),
                "backup metadata selection overlaps families"
            );
        }
        self.captured.check()?;
        Ok(selected)
    }
    pub fn view(&self) -> crate::store::Store {
        self.view.clone()
    }

    /// The independent tip is from the captured publication transaction, not
    /// object listing. It detects a missing final file without guessing from age.
    pub async fn restore_prefix(&self, shard: u32) -> anyhow::Result<crate::restore::Restored> {
        let (expected, log) = self.captured.tip(shard)?;
        let restored = crate::restore::state_at_known_tip(&self.view, shard, expected).await?;
        self.captured.check()?;
        anyhow::ensure!(
            restored.state.last_applied == Some(log),
            "backup primary log boundary differs"
        );
        Ok(restored)
    }
}
impl Captured {
    pub(super) fn feed_archive_seal(&self, name: &str) -> anyhow::Result<Option<(u64, [u8; 32])>> {
        self.query(|db| {
            Visibility {
                db,
                private_name: ".custody",
                frozen_scope: None,
            }
            .feed_archive_seal(name)
        })
    }
    pub(super) fn legacy_header(&self, name: &str) -> anyhow::Result<Option<[u8; 32]>> {
        self.query(|db| super::catalog::legacy_history::expected_header(db, name))
    }

    fn check(&self) -> anyhow::Result<()> {
        let named = std::fs::symlink_metadata(&self.path)?;
        anyhow::ensure!(
            named.is_file()
                && stamp(&named) == self.stamp
                && stamp(&self.file.metadata()?) == self.stamp,
            "backup catalogue changed"
        );
        Ok(())
    }
    fn query<T>(
        &self,
        f: impl FnOnce(&sqlite::QueryConnection) -> anyhow::Result<T>,
    ) -> anyhow::Result<T> {
        self.check()?;
        let db = self
            .db
            .lock()
            .map_err(|_| anyhow::anyhow!("backup reader poisoned"))?;
        let result = f(&db)?;
        self.check()?;
        Ok(result)
    }
    pub(super) fn readable(&self, name: &str, scope: Option<[u8; 12]>) -> anyhow::Result<bool> {
        self.query(|db| {
            Visibility {
                db,
                private_name: ".custody",
                frozen_scope: scope,
            }
            .readable(name)
        })
    }
    pub(super) fn public_prefix(&self, name: &str) -> anyhow::Result<bool> {
        self.query(|db| {
            Visibility {
                db,
                private_name: ".custody",
                frozen_scope: None,
            }
            .public_prefix(name)
        })
    }
    fn tip(&self, shard: u32) -> anyhow::Result<(crate::restore::ShippedTip, crate::types::LogId)> {
        self.query(|db| {
            let incarnation: i64 = db.query_row(
                "SELECT incarnation FROM streams WHERE shard=?1 AND initialized=1",
                params![shard],
                |r| r.get(0),
            )?;
            let incarnation = u64::try_from(incarnation)?;
            let mut scope = [0; 12];
            scope[..4].copy_from_slice(&shard.to_le_bytes());
            scope[4..].copy_from_slice(&incarnation.to_le_bytes());
            let witness = super::catalog::captured_primary_witness(db, scope)?
                .ok_or_else(|| anyhow::anyhow!("backup lacks a shipped primary witness"))?;
            Ok((
                crate::restore::ShippedTip {
                    incarnation,
                    last_index: witness.log.index,
                },
                witness.log,
            ))
        })
    }
}

impl NativeBackupReader {
    /// Offline qualification, not a public writer/host activation API. A real
    /// restored data root has no live coordinator: backup capture is standalone.
    /// Any interruption leaves the ordinary profile refused by its pending file.
    pub(super) fn stage_catalogue(&self, root: &Path) -> anyhow::Result<super::catalog::Catalog> {
        use std::io::Write;
        self.captured.check()?;
        let target = private(root, true, 0)?;
        let donor = private(&self.captured.root, true, 0)?;
        anyhow::ensure!(
            (target.metadata()?.dev(), target.metadata()?.ino())
                != (donor.metadata()?.dev(), donor.metadata()?.ino()),
            "cold staging preserves its donor namespace"
        );
        let expected: Vec<u8> = self
            .captured
            .query(|db| Ok(db.query_row("SELECT store FROM metadata", [], |r| r.get(0))?))?;
        let mut marker = private(&root.join(".native-store-id"), false, 16)?;
        let mut actual = [0; 16];
        anyhow::ensure!(
            marker.metadata()?.len() == 16,
            "cold target marker length differs"
        );
        marker.read_exact(&mut actual)?;
        anyhow::ensure!(
            expected == actual,
            "cold target belongs to another logical store"
        );
        anyhow::ensure!(
            !root.join(".custody").try_exists()?,
            "cold staging never replaces an existing coordinator"
        );
        let mut pending = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(root.join(".native-preparation-pending"))?;
        pending.write_all(b"captured-native-domain-staging-v1\n")?;
        pending.sync_all()?;
        File::open(root)?.sync_all()?;
        let catalog = super::catalog::Catalog::create(&root.join(".custody"))?;
        self.captured.query(|db| {
            // A read-only source connection produces a standalone SQLite
            // backup. Keep every table/row, not only the newest replay image.
            db.backup(c"main", root.join(".custody/catalog.db"), None::<fn(_)>)?;
            Ok(())
        })?;
        File::open(root.join(".custody/catalog.db"))?.sync_all()?;
        self.captured.check()?;
        let mut input = self.captured.file.try_clone()?;
        use std::io::{Seek, SeekFrom};
        input.seek(SeekFrom::Start(0))?;
        let mut digest = Sha256::new();
        let mut bytes = [0; 64 << 10];
        let mut remaining = self.captured.stamp.2;
        while remaining > 0 {
            let limit = usize::try_from(remaining.min(bytes.len() as u64))?;
            input.read_exact(&mut bytes[..limit])?;
            digest.update(&bytes[..limit]);
            remaining -= limit as u64;
        }
        self.captured.check()?;
        let catalog = catalog.captured_domain(digest.finalize().into())?;
        // No unlink of the pending marker, no writer getter or Node start.
        File::open(root.join(".custody"))?.sync_all()?;
        File::open(root)?.sync_all()?;
        Ok(catalog)
    }
}

#[cfg(test)]
mod tests;
