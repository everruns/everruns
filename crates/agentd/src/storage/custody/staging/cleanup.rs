use super::{Outcome, Scan};
use crate::storage::{
    archive_write::STAGING_LEASE,
    custody::{catalog::Gate, objects::LocalObjects},
};
use crate::store::Store;
use object_store::ObjectStoreExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::{
    fs::{File, OpenOptions},
    path::PathBuf,
};

pub(super) struct Cleanup<'a> {
    pub gate: &'a Gate,
    pub store: &'a Store,
    pub objects: LocalObjects,
    pub root: File,
    pub path: PathBuf,
    pub device: u64,
}

fn identity(meta: &std::fs::Metadata) -> [u8; 16] {
    let mut value = [0; 16];
    value[..8].copy_from_slice(&meta.dev().to_le_bytes());
    value[8..].copy_from_slice(&meta.ino().to_le_bytes());
    value
}

impl Cleanup<'_> {
    pub(super) fn one(
        &self,
        name: &str,
        expected: Option<[u8; 16]>,
        scan: &mut Scan,
    ) -> anyhow::Result<Outcome> {
        anyhow::ensure!(super::valid_name(name), "invalid archive staging name");
        let path = self.path.join(name);
        let directory = match std::fs::symlink_metadata(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return if let Some(expected) = expected {
                    self.gate.forget_archive_retirement(name, expected)?;
                    Ok(Outcome::Finished {
                        directory: false,
                        bytes: 0,
                    })
                } else {
                    Ok(Outcome::Absent)
                };
            }
            other => other?,
        };
        let stamp = identity(&directory);
        if !directory.is_dir()
            || directory.dev() != self.device
            || directory.mode() & 0o077 != 0
            || expected.is_some_and(|old| old != stamp)
        {
            return Ok(Outcome::Unknown);
        }
        // The durable tombstone authorizes an interrupted final unlink even
        // after its marker is gone. A merely empty legacy directory does not.
        let marker = match std::fs::symlink_metadata(path.join(STAGING_LEASE)) {
            Ok(meta) if meta.is_file() && meta.len() == 0 && meta.mode() & 0o077 == 0 => Some(meta),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && expected.is_some() => None,
            _ => return Ok(Outcome::Unknown),
        };
        let _lease = if let Some(marker) = marker {
            let lease = match OpenOptions::new()
                .read(true)
                .write(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
                .open(path.join(STAGING_LEASE))
            {
                Ok(file) => file,
                Err(_) => return Ok(Outcome::Unknown),
            };
            let meta = lease.metadata()?;
            if !meta.is_file() || meta.len() != 0 || identity(&meta) != identity(&marker) {
                return Ok(Outcome::Unknown);
            }
            match lease.try_lock() {
                Ok(()) => {}
                Err(std::fs::TryLockError::WouldBlock) => return Ok(Outcome::Active),
                Err(std::fs::TryLockError::Error(e)) => return Err(e.into()),
            }
            Some(lease)
        } else {
            None
        };
        let children = std::fs::read_dir(&path)?
            .take(3)
            .collect::<Result<Vec<_>, _>>()?;
        if children.len() > 2
            || children.iter().any(|child| {
                !matches!(
                    child.file_name().to_str(),
                    Some("snapshot") | Some(STAGING_LEASE)
                )
            })
        {
            return Ok(Outcome::Unknown);
        }
        let mut pending = Vec::new();
        let runtime = tokio::runtime::Handle::current();
        for child in children {
            let meta = std::fs::symlink_metadata(child.path())?;
            if !meta.is_file() || meta.mode() & 0o077 != 0 {
                return Ok(Outcome::Unknown);
            }
            if child.file_name() == STAGING_LEASE
                && _lease.as_ref().is_none_or(|lease| {
                    lease
                        .metadata()
                        .map(|held| identity(&held) != identity(&meta))
                        .unwrap_or(true)
                })
            {
                return Ok(Outcome::Unknown);
            }
            let key = format!("{name}/{}", child.file_name().to_string_lossy());
            let listed = runtime.block_on(self.store.inner.head(&self.store.key(&key)))?;
            pending.push((
                key.clone(),
                listed.size,
                self.objects.candidate(&key, &listed)?,
            ));
        }
        if identity(&std::fs::symlink_metadata(&path)?) != stamp {
            return Ok(Outcome::Unknown);
        }
        if !self.gate.remember_archive_retirement(name, stamp)? {
            return Ok(Outcome::Unknown);
        }
        pending.sort_by_key(|(key, _, _)| !key.ends_with("/snapshot"));
        let mut removed = 0;
        for (key, bytes, version) in pending {
            anyhow::ensure!(
                self.objects.unlink(self.gate, &key, version)?,
                "unselected staging unexpectedly protected"
            );
            removed += bytes;
        }
        #[cfg(test)]
        if scan.crash_after_unlink {
            scan.crash_after_unlink = false;
            anyhow::bail!("injected archive staging interruption after leaf unlink");
        }
        #[cfg(not(test))]
        let _ = scan;
        std::fs::remove_dir(&path)?;
        self.root.sync_all()?;
        #[cfg(test)]
        if scan.crash_after_directory {
            scan.crash_after_directory = false;
            anyhow::bail!("injected archive staging interruption after directory unlink");
        }
        self.gate.forget_archive_retirement(name, stamp)?;
        Ok(Outcome::Finished {
            directory: true,
            bytes: removed,
        })
    }
}
