//! Native backup/collector exclusion: backups share a read lease; collectors
//! require exclusive ownership. An outer host backup guard can overlap the
//! capture command without any unlocked handoff. Writers continue while an external backup
//! holds a shared read lease. A collector skips, never waits behind the backup
//! with the admission Gate held. Old metadata without this file keeps baseline
//! collection but cannot claim this backup contract.
use std::{
    fs::{File, OpenOptions},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::PathBuf,
};

pub(super) const NAME: &str = "backup-gc.lock";
#[derive(Clone)]
pub(super) struct Lease {
    // A blocking worker retains the same open-file-description lease even if
    // its async caller is cancelled. No explicit unlock on an individual clone.
    file: std::sync::Arc<File>,
    path: PathBuf,
    backup: bool,
}
impl Lease {
    pub(super) fn open(directory: &std::path::Path, backup: bool) -> anyhow::Result<Option<Self>> {
        let path = directory.join(NAME);
        let file = match OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
            .open(&path)
        {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && !backup => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let meta = file.metadata()?;
        anyhow::ensure!(
            meta.is_file()
                && meta.mode() & 0o077 == 0
                && meta.len() == 0
                && meta.dev() == File::open(directory)?.metadata()?.dev(),
            "unqualified native backup lease"
        );
        let result = if backup {
            file.try_lock_shared()
        } else {
            file.try_lock()
        };
        match result {
            Ok(()) => {}
            Err(std::fs::TryLockError::WouldBlock) => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::WouldBlock,
                    "native backup/collector lease busy",
                )
                .into());
            }
            Err(std::fs::TryLockError::Error(e)) => return Err(e.into()),
        }
        let lease = Self {
            file: std::sync::Arc::new(file),
            path,
            backup,
        };
        lease.check()?;
        Ok(Some(lease))
    }
    pub(super) fn require_backup(&self, directory: &std::path::Path) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.backup && self.path == directory.join(NAME),
            "backup read lease is not in this catalogue"
        );
        self.check()
    }
    pub(super) fn stamp(&self) -> anyhow::Result<[u8; 16]> {
        let meta = self.file.metadata()?;
        let mut b = [0; 16];
        b[..8].copy_from_slice(&meta.dev().to_le_bytes());
        b[8..].copy_from_slice(&meta.ino().to_le_bytes());
        Ok(b)
    }
    pub(super) fn check(&self) -> anyhow::Result<()> {
        let held = self.file.metadata()?;
        let named = std::fs::symlink_metadata(&self.path)?;
        anyhow::ensure!(
            named.is_file() && named.dev() == held.dev() && named.ino() == held.ino(),
            "native backup lease inode changed"
        );
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    fn released(directory: &std::path::Path, backup: bool) -> Lease {
        // Other parallel tests spawn subprocesses. CLOEXEC closes a descriptor
        // at exec, not at fork: that short-lived child can still hold the same
        // open-file-description lease after our last Arc drops. Only the
        // post-release positive assertion waits; held-owner exclusion below
        // remains immediate and production still fails closed on WouldBlock.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            match Lease::open(directory, backup) {
                Ok(Some(lease)) => return lease,
                Err(error)
                    if error
                        .downcast_ref::<std::io::Error>()
                        .is_some_and(|e| e.kind() == std::io::ErrorKind::WouldBlock) =>
                {
                    assert!(
                        std::time::Instant::now() < deadline,
                        "released backup lease remained busy"
                    );
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
                _ => panic!("released backup lease is missing or invalid"),
            }
        }
    }
    #[test]
    fn backup_excludes_collection_and_release_resumes_without_persistent_pin() {
        let root = tempfile::tempdir().unwrap();
        let p = root.path().join(NAME);
        std::fs::write(&p, b"").unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600)).unwrap();
        let first = Lease::open(root.path(), false).unwrap().unwrap();
        assert!(Lease::open(root.path(), true).is_err());
        drop(first);
        let backup = released(root.path(), true);
        let outer_host_guard = Lease::open(root.path(), true).unwrap().unwrap();
        assert!(Lease::open(root.path(), false).is_err());
        drop(backup);
        assert!(Lease::open(root.path(), false).is_err());
        drop(outer_host_guard);
        drop(released(root.path(), false));
    }
    #[test]
    fn inherited_host_read_lease_survives_parent_drop_until_child_finishes() {
        use std::{
            io::{Read, Write},
            os::{fd::AsRawFd, unix::process::CommandExt},
            process::{Command, Stdio},
        };
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join(NAME);
        std::fs::write(&path, b"").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        let host = Lease::open(root.path(), true).unwrap().unwrap();
        let fd = host.file.as_raw_fd();
        let mut cmd = Command::new("/usr/bin/python3");
        cmd.env_clear()
            .arg("-I")
            .arg("-S")
            .arg("-c")
            .arg(format!(
                "import os; os.fstat({fd}); os.write(1,b'R'); os.read(0,1)"
            ))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        // SAFETY: fcntl is async-signal-safe. Only this known descriptor loses
        // CLOEXEC; the child never inherits provider credentials or a writer.
        unsafe {
            cmd.pre_exec(move || {
                let flags = libc::fcntl(fd, libc::F_GETFD);
                if flags < 0 || libc::fcntl(fd, libc::F_SETFD, flags & !libc::FD_CLOEXEC) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut child = cmd.spawn().unwrap();
        let mut ready = [0];
        child.stdout.take().unwrap().read_exact(&mut ready).unwrap();
        assert_eq!(ready, *b"R");
        drop(host);
        assert!(
            Lease::open(root.path(), false).is_err(),
            "the orphaned copier still owns exclusion"
        );
        child.stdin.take().unwrap().write_all(b"X").unwrap();
        assert!(child.wait().unwrap().success());
        drop(released(root.path(), false));
    }
    #[test]
    fn legacy_missing_lease_does_not_gain_backup_authority_and_replacement_fails() {
        let root = tempfile::tempdir().unwrap();
        assert!(Lease::open(root.path(), false).unwrap().is_none());
        assert!(Lease::open(root.path(), true).is_err());
        let path = root.path().join(NAME);
        std::fs::write(&path, b"").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        let lease = Lease::open(root.path(), true).unwrap().unwrap();
        std::fs::rename(&path, root.path().join("preserved")).unwrap();
        std::fs::write(&path, b"").unwrap();
        assert!(lease.check().is_err());
    }
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn cancelled_waiter_keeps_exclusion_until_blocking_worker_finishes() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join(NAME);
        std::fs::write(&path, b"").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        let lease = Lease::open(root.path(), true).unwrap().unwrap();
        let worker_lease = lease.clone();
        let (entered, ready) = tokio::sync::oneshot::channel();
        let (release, wait) = std::sync::mpsc::channel();
        let worker = tokio::task::spawn_blocking(move || {
            worker_lease.check().unwrap();
            entered.send(()).unwrap();
            wait.recv().unwrap();
            worker_lease.check().unwrap();
        });
        ready.await.unwrap();
        let waiter = tokio::spawn(worker);
        waiter.abort();
        drop(lease);
        assert!(Lease::open(root.path(), false).is_err());
        release.send(()).unwrap();
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            if let Ok(Some(lease)) = Lease::open(root.path(), false) {
                drop(lease);
                break;
            }
            assert!(tokio::time::Instant::now() < deadline);
            tokio::task::yield_now().await;
        }
    }
}

#[cfg(test)]
mod capture_tests {
    use super::super::{catalog::Catalog, collector};
    use crate::store::Store;
    use everruns_contracts::typed_id::{MessageId, SessionId, TurnId};
    use everruns_core::events::{Event, EventContext, SessionActivatedData};
    use std::{os::unix::fs::PermissionsExt, time::Duration};
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn capture_is_consistent_writers_continue_and_real_orphan_collection_resumes() {
        let root = tempfile::tempdir().unwrap();
        let store =
            Store::open(url::Url::from_directory_path(root.path()).unwrap().as_str()).unwrap();
        let catalog = Catalog::create(&root.path().join(".custody")).unwrap();
        catalog.initialize_profile(2).unwrap();
        let mut pack = crate::packs::PackBuilder::new(crate::packs::PackId::new(0, 0, 1));
        let mut event = Event::new(
            SessionId::new(),
            EventContext::default(),
            SessionActivatedData {
                turn_id: TurnId::new(),
                input_message_id: MessageId::new(),
            },
        );
        event.sequence = Some(1);
        let seg = pack.add(&[event], 0).unwrap();
        store.put_pack(pack).await.unwrap();
        let orphan = store.pack_key(seg.pack.unwrap());
        let output = tempfile::tempdir().unwrap();
        std::fs::set_permissions(output.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let lease = catalog.backup_lease().unwrap();
        let receipt = catalog
            .capture_backup(&lease, output.path(), 1 << 20)
            .await
            .unwrap();
        assert!(receipt.catalog_bytes > 0);
        assert_eq!(receipt.catalog_sha256.len(), 64);
        {
            let mut gate = catalog.gate().unwrap();
            gate.fixture_prepare([4; 32], [], 10, 10).unwrap();
        }
        let copy = everruns::sqlite::open_posix_existing(output.path().join("catalog.db")).unwrap();
        assert_eq!(
            copy.query_row("SELECT count(*) FROM intents", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            0,
            "capture is immutable while live writers progress"
        );
        let now = crate::node::now_ms() + 9 * 86400000;
        let blocked = collector::packs(&catalog, &store, Duration::from_secs(7 * 86400), now)
            .await
            .unwrap();
        assert_eq!(blocked.deleted, 0);
        use object_store::ObjectStoreExt;
        assert!(store.inner.head(&orphan).await.is_ok());
        drop(lease);
        let collected = collector::packs(&catalog, &store, Duration::from_secs(7 * 86400), now)
            .await
            .unwrap();
        assert_eq!(collected.deleted, 1);
        assert!(store.inner.head(&orphan).await.is_err());
    }
}
