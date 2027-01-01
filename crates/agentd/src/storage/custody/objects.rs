//! Native local object operations under the custody gate. This is deliberately
//! not a remote/NFS contract, nor authority to collect without selected roots.
//! File descriptors and the gate stay on the same blocking worker through I/O.
use std::ffi::CString;
use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};

use super::catalog::Gate;
use crate::store::Store;
use sha2::{Digest, Sha256};

pub(super) struct LocalObjects {
    root: File,
    device: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Stamp {
    device: u64,
    inode: u64,
    bytes: u64,
    modified: (i64, i64),
    changed: (i64, i64),
}
impl Stamp {
    pub(super) fn modified_ms(self) -> anyhow::Result<i64> {
        self.modified
            .0
            .checked_mul(1000)
            .and_then(|seconds| seconds.checked_add(self.modified.1 / 1_000_000))
            .ok_or_else(|| anyhow::anyhow!("native object timestamp overflow"))
    }
    fn of(file: &File) -> std::io::Result<Self> {
        let meta = file.metadata()?;
        anyhow_io(meta.is_file(), "custody object is not a regular file")?;
        Ok(Self {
            device: meta.dev(),
            inode: meta.ino(),
            bytes: meta.len(),
            modified: (meta.mtime(), meta.mtime_nsec()),
            changed: (meta.ctime(), meta.ctime_nsec()),
        })
    }
}

fn anyhow_io(valid: bool, message: &'static str) -> std::io::Result<()> {
    if !valid {
        return Err(std::io::Error::other(message));
    }
    Ok(())
}

fn open_at(parent: &File, name: &CString, directory: bool) -> std::io::Result<File> {
    let flags = libc::O_RDONLY
        | libc::O_NOFOLLOW
        | libc::O_CLOEXEC
        | if directory {
            libc::O_DIRECTORY
        } else {
            libc::O_NONBLOCK
        };
    // The CString outlives openat; success transfers exactly one owned fd.
    let fd = unsafe { libc::openat(parent.as_raw_fd(), name.as_ptr(), flags) };
    if fd == -1 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(unsafe { File::from_raw_fd(fd) })
}

impl LocalObjects {
    /// Use the same key mapping as the actual local Store. Never infer a local
    /// path from memory/S3 keys. A relocated store explicitly opens a new root.
    pub(super) fn open(store: &Store) -> anyhow::Result<Self> {
        let path = store.local_root()?;
        let root = File::options()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(path)?;
        super::filesystem::require_native(&root)?;
        let device = root.metadata()?.dev();
        Ok(Self { root, device })
    }

    fn parent(&self, key: &str) -> anyhow::Result<(File, CString)> {
        self.parent_inner(key, false)
    }

    fn parent_inner(&self, key: &str, create: bool) -> anyhow::Result<(File, CString)> {
        let path = object_store::path::Path::parse(key)?;
        anyhow::ensure!(
            !path.is_root() && path.as_ref() == key,
            "custody key is not canonical"
        );
        // Open each component relative to an owned directory fd, rejecting
        // symlinks rather than canonicalize-then-open or following an escape.
        let mut names = key.split('/').peekable();
        let mut parent = self.root.try_clone()?;
        while let Some(name) = names.next() {
            let name = CString::new(name)?;
            if names.peek().is_none() {
                return Ok((parent, name));
            }
            // Persist the link to each descendant directory too; syncing
            // only the final parent does not persist newly created ancestors.
            parent.sync_all()?;
            parent = match open_at(&parent, &name, true) {
                Err(e) if create && e.kind() == std::io::ErrorKind::NotFound => {
                    let result = unsafe { libc::mkdirat(parent.as_raw_fd(), name.as_ptr(), 0o700) };
                    if result == -1
                        && std::io::Error::last_os_error().kind()
                            != std::io::ErrorKind::AlreadyExists
                    {
                        return Err(std::io::Error::last_os_error().into());
                    }
                    parent.sync_all()?;
                    open_at(&parent, &name, true)?
                }
                result => result?,
            };
            anyhow::ensure!(
                parent.metadata()?.dev() == self.device,
                "custody path crosses its qualified native filesystem"
            );
        }
        anyhow::bail!("custody key has no file")
    }

    pub(super) fn durable(&self, key: &str) -> anyhow::Result<Stamp> {
        let (parent, name) = self.parent(key)?;
        let file = open_at(&parent, &name, false)?;
        let before = Stamp::of(&file)?;
        anyhow::ensure!(
            before.device == self.device,
            "custody referent crosses its qualified native filesystem"
        );
        file.sync_all()?;
        parent.sync_all()?;
        anyhow::ensure!(
            before == Stamp::of(&file)?,
            "custody referent changed during sync"
        );
        Ok(before)
    }

    /// Match the candidate discovered by the real collector. An atomic
    /// replacement that changes metadata is not the marked object. The full
    /// native inode stamp is checked again immediately before unlink.
    pub(super) fn candidate(
        &self,
        key: &str,
        meta: &object_store::ObjectMeta,
    ) -> anyhow::Result<Stamp> {
        let (parent, name) = self.parent(key)?;
        let file = open_at(&parent, &name, false)?;
        let stamp = Stamp::of(&file)?;
        anyhow::ensure!(
            stamp.device == self.device,
            "custody candidate crosses its qualified native filesystem"
        );
        anyhow::ensure!(
            stamp.bytes == meta.size
                && stamp.modified
                    == (
                        meta.last_modified.timestamp(),
                        i64::from(meta.last_modified.timestamp_subsec_nanos())
                    ),
            "collector candidate changed after listing"
        );
        Ok(stamp)
    }

    /// Atomically publish an immutable, already source-bound object. The
    /// temporary file is never a selected source. The worker owns Gate until
    /// link/fsync/readback finishes even if its async caller was cancelled.
    pub(super) fn publish(
        &self,
        gate: &Gate,
        key: &str,
        payload: &object_store::PutPayload,
        expected: [u8; 32],
    ) -> anyhow::Result<Stamp> {
        gate.require_root_file(&self.root)?;
        let (parent, name) = self.parent_inner(key, true)?;
        let temp = super::scratch::Scratch::new(gate)?;
        let mut file = temp.file();
        let mut hash = Sha256::new();
        for bytes in payload.iter() {
            file.write_all(bytes)?;
            hash.update(bytes);
        }
        anyhow::ensure!(
            <[u8; 32]>::from(hash.finalize()) == expected,
            "publication payload changed"
        );
        file.sync_all()?;
        let linked = unsafe {
            libc::linkat(
                temp.parent().as_raw_fd(),
                temp.name().as_ptr(),
                parent.as_raw_fd(),
                name.as_ptr(),
                0,
            )
        };
        if linked == -1
            && std::io::Error::last_os_error().kind() != std::io::ErrorKind::AlreadyExists
        {
            return Err(std::io::Error::last_os_error().into());
        }
        parent.sync_all()?;
        let before = self.verify(key, payload.content_length() as u64, expected)?;
        temp.finish()?;
        parent.sync_all()?;
        Ok(before)
    }

    /// Bounded streaming integrity/readback for a known immutable descriptor.
    pub(super) fn verify(
        &self,
        key: &str,
        bytes: u64,
        expected: [u8; 32],
    ) -> anyhow::Result<Stamp> {
        self.verify_inner(key, bytes, expected, true)
    }

    pub(super) fn verify_read_only(
        &self,
        key: &str,
        bytes: u64,
        expected: [u8; 32],
    ) -> anyhow::Result<Stamp> {
        self.verify_inner(key, bytes, expected, false)
    }

    fn verify_inner(
        &self,
        key: &str,
        bytes: u64,
        expected: [u8; 32],
        sync: bool,
    ) -> anyhow::Result<Stamp> {
        let (parent, name) = self.parent(key)?;
        let mut actual = open_at(&parent, &name, false)?;
        let before = Stamp::of(&actual)?;
        anyhow::ensure!(
            before.device == self.device,
            "custody publication crosses its qualified native filesystem"
        );
        anyhow::ensure!(before.bytes == bytes, "existing publication length differs");
        let mut hash = Sha256::new();
        let mut buffer = [0; 64 << 10];
        let mut remaining = bytes;
        while remaining > 0 {
            let take = buffer
                .len()
                .min(usize::try_from(remaining).unwrap_or(usize::MAX));
            actual.read_exact(&mut buffer[..take])?;
            hash.update(&buffer[..take]);
            remaining -= take as u64;
        }
        anyhow::ensure!(
            <[u8; 32]>::from(hash.finalize()) == expected && before == Stamp::of(&actual)?,
            "existing publication differs"
        );
        if sync {
            actual.sync_all()?;
            parent.sync_all()?;
        }
        Ok(before)
    }

    /// Bounded native metadata read on an owned worker. Never a snapshot/body
    /// API; caller retains Gate and validates the expected descriptor identity.
    pub(super) fn read_small(&self, key: &str, limit: u64) -> anyhow::Result<Vec<u8>> {
        let (parent, name) = self.parent(key)?;
        let mut file = open_at(&parent, &name, false)?;
        let before = Stamp::of(&file)?;
        anyhow::ensure!(
            before.device == self.device && before.bytes <= limit,
            "native metadata read exceeds bound"
        );
        let mut bytes = Vec::new();
        (&mut file)
            .take(
                limit
                    .checked_add(1)
                    .ok_or_else(|| anyhow::anyhow!("metadata read bound overflow"))?,
            )
            .read_to_end(&mut bytes)?;
        anyhow::ensure!(
            u64::try_from(bytes.len())? == before.bytes && before == Stamp::of(&file)?,
            "native metadata changed during bounded read"
        );
        Ok(bytes)
    }

    /// Final conditional unlink only. The caller must ALSO establish complete
    /// selected source roots and candidate eligibility; this is no GC policy.
    /// An absent/replaced file is never mistaken for the selected candidate.
    pub(super) fn unlink(&self, gate: &Gate, key: &str, expected: Stamp) -> anyhow::Result<bool> {
        if gate.protected(key)? {
            return Ok(false);
        }
        let (parent, name) = self.parent(key)?;
        let file = open_at(&parent, &name, false)?;
        anyhow::ensure!(
            Stamp::of(&file)? == expected,
            "custody deletion candidate changed"
        );
        // Cooperating writers/deleters hold this Gate through their native
        // operation. A legacy/off-path writer must be excluded at activation;
        // a Unix lock cannot fence an old binary that ignores it.
        let result = unsafe { libc::unlinkat(parent.as_raw_fd(), name.as_ptr(), 0) };
        if result == -1 {
            return Err(std::io::Error::last_os_error().into());
        }
        parent.sync_all()?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests;
