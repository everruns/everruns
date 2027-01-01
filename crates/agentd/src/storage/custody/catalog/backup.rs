//! Consistent catalogue capture while the caller owns collector exclusion.
//! The capture alone is not a complete backup or a copied-domain activation.
use super::*;
use sha2::{Digest, Sha256};
use std::io::Read;

#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Receipt {
    pub version: u8,
    pub logical_store: String,
    pub epoch: i64,
    pub catalog_sha256: String,
    pub catalog_bytes: u64,
    pub created_ms: i64,
    /// Bind an outer host guard to the same open-file-description lock domain.
    /// Informational on an offline copy; never authority to rebind a writer.
    pub collector_lock: String,
}
impl Catalog {
    pub(in crate::storage::custody) async fn capture_backup(
        &self,
        lease: &super::super::backup_guard::Lease,
        destination: &Path,
        max_bytes: u64,
    ) -> anyhow::Result<Receipt> {
        use std::os::unix::fs::MetadataExt;
        lease.require_backup(&self.directory)?;
        anyhow::ensure!(
            max_bytes > 0 && max_bytes <= 1 << 30,
            "native backup catalogue bound invalid"
        );
        let meta = std::fs::symlink_metadata(destination)?;
        // SAFETY: geteuid has no pointer or caller preconditions.
        let uid = unsafe { libc::geteuid() };
        anyhow::ensure!(
            meta.is_dir()
                && !meta.file_type().is_symlink()
                && meta.uid() == uid
                && meta.mode() & 0o077 == 0
                && std::fs::read_dir(destination)?.next().is_none(),
            "backup capture needs an owned private empty directory"
        );
        let gate = self.acquire().await?;
        let destination = destination.to_path_buf();
        let worker_lease = lease.clone();
        let receipt = tokio::task::spawn_blocking(move || {
            worker_lease.require_backup(&gate.directory)?;
            let (store, epoch) = gate.identity()?;
            let recovering: bool = gate.db.query_row(
                "SELECT EXISTS(SELECT 1 FROM streams WHERE frozen IS NOT NULL) OR EXISTS(SELECT 1 FROM rebuild_plans)",
                [], |r| r.get(0),
            )?;
            anyhow::ensure!(!recovering, "backup capture refuses an unfinished native recovery");
            let pages: i64 = gate.db.query_row("PRAGMA page_count", [], |r| r.get(0))?;
            let size: i64 = gate.db.query_row("PRAGMA page_size", [], |r| r.get(0))?;
            anyhow::ensure!(
                pages
                    .checked_mul(size)
                    .is_some_and(|n| u64::try_from(n).is_ok_and(|n| n <= max_bytes)),
                "native backup catalogue exceeds bound"
            );
            let target = destination.join("catalog.db");
            OpenOptions::new()
                .create_new(true)
                .write(true)
                .mode(0o600)
                .open(&target)?
                .sync_all()?;
            // The source is the already-qualified POSIX connection, not a new
            // connection inheriting another embedded host's global VFS.
            gate.db.backup(c"main", &target, None::<fn(_)>)?;
            let mut file = File::open(&target)?;
            let bytes = file.metadata()?.len();
            anyhow::ensure!(
                bytes <= max_bytes,
                "native backup catalogue grew outside bound"
            );
            let mut sha = Sha256::new();
            let mut buffer = [0; 64 << 10];
            loop {
                let n = file.read(&mut buffer)?;
                if n == 0 {
                    break;
                }
                sha.update(&buffer[..n]);
            }
            file.sync_all()?;
            let receipt = Receipt {
                version: 1,
                logical_store: hex::encode(store),
                epoch,
                catalog_sha256: hex::encode(sha.finalize()),
                catalog_bytes: bytes,
                created_ms: crate::node::now_ms(),
                collector_lock: hex::encode(worker_lease.stamp()?),
            };
            let mut out = OpenOptions::new()
                .create_new(true)
                .write(true)
                .mode(0o600)
                .open(destination.join("capture.json"))?;
            use std::io::Write;
            out.write_all(&serde_json::to_vec(&receipt)?)?;
            out.sync_all()?;
            File::open(&destination)?.sync_all()?;
            worker_lease.require_backup(&gate.directory)?;
            Ok::<_, anyhow::Error>(receipt)
        })
        .await??;
        lease.require_backup(&self.directory)?;
        Ok(receipt)
    }
}

impl Gate {
    pub(super) fn backup_stamp(&self) -> anyhow::Result<Option<[u8; 16]>> {
        let exists:bool=self.db.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='backup_contract')",[],|r|r.get(0))?;
        if !exists {
            return Ok(None);
        }
        let stamp: Option<Vec<u8>> = self
            .db
            .query_row(
                "SELECT stamp FROM backup_contract WHERE version=1",
                [],
                |r| r.get(0),
            )
            .optional()?;
        stamp
            .map(|stamp| {
                stamp
                    .try_into()
                    .map_err(|_| anyhow::anyhow!("native backup contract stamp invalid"))
            })
            .transpose()
    }
}
