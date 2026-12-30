//! Kernel locks describe live sends, not durable outcomes. Queued uncertainty
//! survives their loss; a real committed/primary barrier is still required.
use super::*;
use crate::state::Command;
use std::os::unix::fs::MetadataExt;

#[derive(Debug)]
pub(in crate::storage::custody) struct ActiveDispatch;
impl std::fmt::Display for ActiveDispatch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("active owned dispatch; fencing deferred")
    }
}
impl std::error::Error for ActiveDispatch {}

pub(in crate::storage::custody) struct DispatchLeases(Vec<Lease>);
pub(super) struct Lease {
    file: File,
    path: PathBuf,
}

impl Lease {
    fn open(directory: &Path, id: Uuid, create: bool) -> anyhow::Result<Option<Self>> {
        let path = directory.join("dispatch").join(id.to_string());
        let file = match OpenOptions::new()
            .read(true)
            .write(true)
            .create(create)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
            .open(&path)
        {
            Err(error) if !create && error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(None);
            }
            other => other?,
        };
        let meta = file.metadata()?;
        anyhow::ensure!(
            meta.is_file() && meta.len() == 0,
            "dispatch lease is not a regular empty file"
        );
        Ok(Some(Self { file, path }))
    }
    pub(super) fn retire(self) -> anyhow::Result<()> {
        // Caller owns the global metadata Gate and an exclusive inode lock.
        // Never replace/unlink an active shared lease and split its lock domain.
        let expected = self.file.metadata()?;
        let actual = std::fs::symlink_metadata(&self.path)?;
        anyhow::ensure!(
            actual.is_file() && actual.dev() == expected.dev() && actual.ino() == expected.ino(),
            "dispatch lease identity changed"
        );
        std::fs::remove_file(&self.path)?;
        Ok(())
    }
}

impl Gate {
    pub(in crate::storage::custody) fn dispatch_leases(
        &self,
        parts: &[Command],
    ) -> anyhow::Result<DispatchLeases> {
        self.require_live_writes()?;
        self.identity()?;
        anyhow::ensure!(
            !parts.is_empty() && parts.len() <= 1024,
            "dispatch lease batch exceeds bound"
        );
        let mut ids = std::collections::BTreeSet::new();
        for part in parts {
            let Command::Part { id, .. } = part else {
                anyhow::bail!("dispatch lease requires prepared frames");
            };
            ids.insert(*id);
        }
        let mut leases = Vec::with_capacity(ids.len());
        for id in ids {
            let valid:bool=self.db.query_row("SELECT EXISTS(SELECT 1 FROM intents WHERE id=?1 AND phase IN(0,1) AND scope IS ?2 AND store=(SELECT store FROM metadata) AND epoch=(SELECT epoch FROM metadata))",params![id.as_bytes(),self.scope.as_ref().map(|s|s.as_slice())],|r|r.get(0))?;
            anyhow::ensure!(valid, "dispatch intent is not open in this stream");
            let lease = Lease::open(&self.directory, id, true)?
                .ok_or_else(|| anyhow::anyhow!("dispatch lease absent"))?;
            match lease.file.try_lock_shared() {
                Ok(()) => {}
                Err(std::fs::TryLockError::WouldBlock) => return Err(ActiveDispatch.into()),
                Err(std::fs::TryLockError::Error(error)) => return Err(error.into()),
            }
            leases.push(lease);
        }
        Ok(DispatchLeases(leases))
    }

    pub(super) fn fence_dispatch(&self, id: Uuid) -> anyhow::Result<Option<Lease>> {
        let Some(lease) = Lease::open(&self.directory, id, false)? else {
            return Ok(None);
        };
        match lease.file.try_lock() {
            Ok(()) => Ok(Some(lease)),
            Err(std::fs::TryLockError::WouldBlock) => Err(ActiveDispatch.into()),
            Err(std::fs::TryLockError::Error(error)) => Err(error.into()),
        }
    }
}

impl DispatchLeases {
    /// Run under the metadata Gate after the actual Raft reply, not after the
    /// HTTP caller disconnects. A later writer can create a fresh inode only
    /// after no previous live sender retains the old one.
    pub(in crate::storage::custody) fn cleanup(self, _gate: &Gate) -> anyhow::Result<()> {
        for lease in self.0 {
            lease.file.unlock()?;
            match lease.file.try_lock() {
                Ok(()) => lease.retire()?,
                Err(std::fs::TryLockError::WouldBlock) => {}
                Err(std::fs::TryLockError::Error(error)) => return Err(error.into()),
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
