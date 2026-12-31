//! Exact-inode cache handoff under the existing stock process lease. Every
//! crash layout is either a known next step or refused; nothing is overwritten
//! or deleted. Active profile publication is a separate verified capability.
use super::legacy_source::StockQuiescence;
use std::{
    fs::File,
    os::{
        fd::AsRawFd,
        unix::fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Identity {
    dev: u64,
    ino: u64,
}
fn identity(path: &Path) -> anyhow::Result<Identity> {
    let m = std::fs::symlink_metadata(path)?;
    anyhow::ensure!(
        m.is_dir() && !m.file_type().is_symlink(),
        "migration cache is not a real directory"
    );
    Ok(Identity {
        dev: m.dev(),
        ino: m.ino(),
    })
}
fn found(path: &Path) -> anyhow::Result<Option<Identity>> {
    match identity(path) {
        Ok(id) => Ok(Some(id)),
        Err(e)
            if e.downcast_ref::<std::io::Error>()
                .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound) =>
        {
            Ok(None)
        }
        Err(e) => Err(e),
    }
}
#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    version: u8,
    operation: uuid::Uuid,
    original: Identity,
    next: Identity,
}
pub(super) struct Journal {
    record: Record,
    path: PathBuf,
    data: PathBuf,
}
impl Journal {
    /// Locate both immutable directory identities after any known swap cut.
    /// No path supplied by the caller is adopted as an original or next cache.
    pub(super) fn locations(
        &self,
        owner: &StockQuiescence,
        operation: uuid::Uuid,
    ) -> anyhow::Result<(PathBuf, PathBuf)> {
        owner.require_data(&self.data)?;
        anyhow::ensure!(
            self.record.operation == operation,
            "cache operation differs from durable handoff"
        );
        let parent = self.data.join("agentd");
        let node = parent.join("node");
        let previous = parent.join(format!("legacy-node-{operation}"));
        let next = parent.join(format!(".native-node-{operation}"));
        let layout = (found(&node)?, found(&previous)?, found(&next)?);
        if layout == (Some(self.record.original), None, Some(self.record.next)) {
            Ok((node, next))
        } else if layout == (None, Some(self.record.original), Some(self.record.next)) {
            Ok((previous, next))
        } else if layout == (Some(self.record.next), Some(self.record.original), None) {
            Ok((previous, node))
        } else {
            anyhow::bail!("cache handoff layout is unknown; preserve every directory")
        }
    }
    pub(super) fn require_bindings(
        &self,
        operation: uuid::Uuid,
        original: (u64, u64),
        next: (u64, u64),
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.record.operation == operation
                && self.record.original
                    == Identity {
                        dev: original.0,
                        ino: original.1
                    }
                && self.record.next
                    == Identity {
                        dev: next.0,
                        ino: next.1
                    },
            "cache journal differs from verified source/seed"
        );
        Ok(())
    }
    pub(super) fn create(
        data: &Path,
        owner: &StockQuiescence,
        operation: uuid::Uuid,
    ) -> anyhow::Result<Self> {
        owner.require_data(data)?;
        let record = Record {
            version: 1,
            operation,
            original: identity(&data.join("agentd/node"))?,
            next: identity(&data.join(format!("agentd/.native-node-{operation}")))?,
        };
        anyhow::ensure!(
            record.original.dev == record.next.dev && record.original != record.next,
            "migration caches must be independent on the same volume"
        );
        let path = data.join("store/.native-cache-handoff-v1.json");
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)?;
        use std::io::Write;
        file.write_all(&serde_json::to_vec(&record)?)?;
        file.sync_all()?;
        File::open(data.join("store"))?.sync_all()?;
        Ok(Self {
            record,
            path,
            data: data.to_path_buf(),
        })
    }
    pub(super) fn reopen(data: &Path, owner: &StockQuiescence) -> anyhow::Result<Self> {
        owner.require_data(data)?;
        let path = data.join("store/.native-cache-handoff-v1.json");
        let file = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(&path)?;
        let m = file.metadata()?;
        // SAFETY: geteuid takes no pointers or caller preconditions.
        let uid = unsafe { libc::geteuid() };
        anyhow::ensure!(
            m.is_file() && m.uid() == uid && m.mode() & 0o077 == 0 && m.len() <= 4096,
            "migration handoff journal invalid"
        );
        let record: Record = serde_json::from_reader(file)?;
        anyhow::ensure!(
            record.version == 1
                && record.original.dev == record.next.dev
                && record.original != record.next,
            "migration handoff identity invalid"
        );
        Ok(Self {
            record,
            path,
            data: data.to_path_buf(),
        })
    }
    pub(super) fn swap(
        &self,
        owner: &StockQuiescence,
        interrupt_after_first: bool,
    ) -> anyhow::Result<()> {
        owner.require_data(&self.data)?;
        // Re-read before each operation: an unknown/replaced journal is not
        // authority to move directories even inside an owned process domain.
        let current = Self::reopen(&self.data, owner)?;
        anyhow::ensure!(
            current.record.operation == self.record.operation
                && current.record.original == self.record.original
                && current.record.next == self.record.next
                && current.path == self.path,
            "migration journal changed"
        );
        let parent = self.data.join("agentd");
        let parent_fd = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(&parent)?;
        let old_name = format!("legacy-node-{}", self.record.operation);
        let next_name = format!(".native-node-{}", self.record.operation);
        let node = parent.join("node");
        let previous = parent.join(&old_name);
        let next = parent.join(&next_name);
        let layout = (found(&node)?, found(&previous)?, found(&next)?);
        if layout == (Some(self.record.original), None, Some(self.record.next)) {
            rename(&parent_fd, "node", &old_name)?;
            parent_fd.sync_all()?;
            if interrupt_after_first {
                anyhow::bail!("interrupted after preserving original cache")
            }
        } else {
            anyhow::ensure!(
                layout == (None, Some(self.record.original), Some(self.record.next))
                    || layout == (Some(self.record.next), Some(self.record.original), None),
                "migration cache layout is unknown; preserve all inputs"
            );
        }
        owner.require_data(&self.data)?;
        if found(&node)?.is_none() {
            anyhow::ensure!(
                found(&previous)? == Some(self.record.original)
                    && found(&next)? == Some(self.record.next),
                "migration cache identity changed"
            );
            rename(&parent_fd, &next_name, "node")?;
            parent_fd.sync_all()?;
        }
        anyhow::ensure!(
            found(&node)? == Some(self.record.next)
                && found(&previous)? == Some(self.record.original)
                && found(&next)?.is_none(),
            "migration cache swap incomplete"
        );
        owner.require_data(&self.data)?;
        Ok(())
    }
}
fn rename(parent: &File, from: &str, to: &str) -> anyhow::Result<()> {
    let from = std::ffi::CString::new(from)?;
    let to = std::ffi::CString::new(to)?;
    // SAFETY: held owned directory, fixed one-component names. Both platforms
    // atomically refuse replacement, including an unexpectedly empty directory.
    #[cfg(target_os = "linux")]
    let result = unsafe {
        libc::renameat2(
            parent.as_raw_fd(),
            from.as_ptr(),
            parent.as_raw_fd(),
            to.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    #[cfg(target_os = "macos")]
    let result = unsafe {
        libc::renameatx_np(
            parent.as_raw_fd(),
            from.as_ptr(),
            parent.as_raw_fd(),
            to.as_ptr(),
            libc::RENAME_EXCL,
        )
    };
    if result != 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    fn setup() -> (tempfile::TempDir, StockQuiescence, uuid::Uuid) {
        let data = tempfile::tempdir().unwrap();
        std::fs::write(data.path().join("everruns.lock"), b"").unwrap();
        for dir in ["agentd", "agentd/node", "store"] {
            std::fs::create_dir(data.path().join(dir)).unwrap()
        }
        let operation = uuid::Uuid::new_v4();
        std::fs::create_dir(data.path().join(format!("agentd/.native-node-{operation}"))).unwrap();
        std::fs::write(
            data.path().join("agentd/node/original"),
            b"rollback fixture",
        )
        .unwrap();
        std::fs::write(
            data.path()
                .join(format!("agentd/.native-node-{operation}/new")),
            b"new fixture",
        )
        .unwrap();
        let owner = StockQuiescence::acquire(data.path()).unwrap();
        (data, owner, operation)
    }
    #[test]
    fn interrupted_swap_reopens_from_exact_inodes_and_preserves_both_caches() {
        let (data, owner, operation) = setup();
        let journal = Journal::create(data.path(), &owner, operation).unwrap();
        assert!(journal.swap(&owner, true).is_err());
        drop(journal);
        drop(owner);
        let owner = StockQuiescence::acquire(data.path()).unwrap();
        let journal = Journal::reopen(data.path(), &owner).unwrap();
        journal.swap(&owner, false).unwrap();
        journal.swap(&owner, false).unwrap();
        assert_eq!(
            std::fs::read(data.path().join("agentd/node/new")).unwrap(),
            b"new fixture"
        );
        assert_eq!(
            std::fs::read(
                data.path()
                    .join(format!("agentd/legacy-node-{operation}/original"))
            )
            .unwrap(),
            b"rollback fixture"
        );
    }
    #[test]
    fn unexpected_even_empty_destination_and_foreign_journal_are_never_overwritten() {
        let (data, owner, operation) = setup();
        let journal = Journal::create(data.path(), &owner, operation).unwrap();
        let previous = data.path().join(format!("agentd/legacy-node-{operation}"));
        std::fs::create_dir(&previous).unwrap();
        assert!(journal.swap(&owner, false).is_err());
        assert!(data.path().join("agentd/node/original").exists());
        std::fs::set_permissions(&journal.path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(journal.swap(&owner, false).is_err());
    }
}
