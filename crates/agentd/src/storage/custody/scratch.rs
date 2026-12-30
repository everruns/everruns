//! A versioned private scratch namespace, never a recovery/data root. A
//! canonical file here is unselected by construction; its exclusive kernel
//! lease spans all body I/O, including work owned after caller cancellation.
use super::catalog::Gate;
use std::{
    ffi::CString,
    fs::{File, OpenOptions, ReadDir},
    io,
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::{MetadataExt, OpenOptionsExt},
    },
};

pub(super) const DIRECTORY: &str = "publications-v1";
pub(crate) struct Scratch {
    parent: File,
    file: File,
    name: CString,
    relative: String,
    linked: bool,
}
impl Scratch {
    pub(super) fn new(gate: &Gate) -> anyhow::Result<Self> {
        let (parent, path) = gate.scratch_directory()?;
        let name = format!("{}.tmp", uuid::Uuid::new_v4());
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
            .open(path.join(&name))?;
        file.lock()?;
        parent.sync_all()?;
        let metadata = path
            .parent()
            .and_then(|p| p.file_name())
            .and_then(|p| p.to_str())
            .ok_or_else(|| anyhow::anyhow!("invalid scratch namespace"))?;
        Ok(Self {
            parent,
            file,
            name: CString::new(name.clone())?,
            relative: format!("{metadata}/{DIRECTORY}/{name}"),
            linked: true,
        })
    }
    pub(crate) fn file(&self) -> &File {
        &self.file
    }
    pub(crate) fn relative(&self) -> &str {
        &self.relative
    }
    pub(super) fn parent(&self) -> &File {
        &self.parent
    }
    pub(super) fn name(&self) -> &CString {
        &self.name
    }
    pub(super) fn finish(mut self) -> anyhow::Result<()> {
        self.unlink()?;
        self.parent.sync_all()?;
        Ok(())
    }
    fn unlink(&mut self) -> io::Result<()> {
        if !self.linked {
            return Ok(());
        }
        let fd = unsafe {
            libc::openat(
                self.parent.as_raw_fd(),
                self.name.as_ptr(),
                libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::NotFound {
                self.linked = false;
                return Ok(());
            }
            return Err(error);
        }
        let named = unsafe { File::from_raw_fd(fd) }.metadata()?;
        let owned = self.file.metadata()?;
        if !named.is_file() || (named.dev(), named.ino()) != (owned.dev(), owned.ino()) {
            return Err(io::Error::other("scratch file replaced"));
        }
        if unsafe { libc::unlinkat(self.parent.as_raw_fd(), self.name.as_ptr(), 0) } < 0 {
            return Err(io::Error::last_os_error());
        }
        self.linked = false;
        Ok(())
    }
    #[cfg(test)]
    pub(super) fn abandon(mut self) -> String {
        self.linked = false;
        self.relative.clone()
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = self.unlink();
    }
}

#[derive(Default)]
pub(super) struct Scan {
    entries: Option<ReadDir>,
    identity: Option<(u64, u64)>,
}
#[derive(Default, Debug)]
pub(super) struct Reaped {
    pub examined: usize,
    pub active: usize,
    pub unknown: usize,
    pub removed: usize,
    pub unlinked_logical_bytes: u64,
}
impl Scan {
    pub(super) fn reap(&mut self, gate: &Gate, budget: usize) -> anyhow::Result<Reaped> {
        anyhow::ensure!(
            (1..=128).contains(&budget),
            "scratch cleanup budget exceeded"
        );
        let (parent, path) = gate.scratch_directory()?;
        let meta = parent.metadata()?;
        let identity = (meta.dev(), meta.ino());
        anyhow::ensure!(
            self.identity.is_none_or(|old| old == identity),
            "scratch namespace replaced"
        );
        self.identity = Some(identity);
        if self.entries.is_none() {
            self.entries = Some(std::fs::read_dir(&path)?)
        }
        let mut result = Reaped::default();
        for _ in 0..budget {
            let Some(entry) = self.entries.as_mut().and_then(Iterator::next) else {
                self.entries = None;
                break;
            };
            let entry = entry?;
            result.examined += 1;
            let filename = entry.file_name();
            let valid = filename
                .to_str()
                .and_then(|s| s.strip_suffix(".tmp"))
                .is_some_and(|s| uuid::Uuid::parse_str(s).is_ok_and(|id| id.to_string() == s));
            if !valid {
                result.unknown += 1;
                continue;
            }
            let name = CString::new(filename.as_encoded_bytes())?;
            let fd = unsafe {
                libc::openat(
                    parent.as_raw_fd(),
                    name.as_ptr(),
                    libc::O_RDWR | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
                )
            };
            if fd < 0 {
                result.unknown += 1;
                continue;
            }
            let file = unsafe { File::from_raw_fd(fd) };
            let before = file.metadata()?;
            if !before.is_file() || before.dev() != identity.0 || before.mode() & 0o077 != 0 {
                result.unknown += 1;
                continue;
            }
            match file.try_lock() {
                Ok(()) => {}
                Err(std::fs::TryLockError::WouldBlock) => {
                    result.active += 1;
                    continue;
                }
                Err(std::fs::TryLockError::Error(error)) => return Err(error.into()),
            }
            let after = std::fs::symlink_metadata(entry.path())?;
            if !after.is_file()
                || (
                    after.dev(),
                    after.ino(),
                    after.len(),
                    after.mtime(),
                    after.mtime_nsec(),
                    after.ctime(),
                    after.ctime_nsec(),
                ) != (
                    before.dev(),
                    before.ino(),
                    before.len(),
                    before.mtime(),
                    before.mtime_nsec(),
                    before.ctime(),
                    before.ctime_nsec(),
                )
            {
                result.unknown += 1;
                continue;
            }
            let metadata = path
                .parent()
                .and_then(|p| p.file_name())
                .and_then(|p| p.to_str())
                .ok_or_else(|| anyhow::anyhow!("invalid scratch namespace"))?;
            let relative = format!("{metadata}/{DIRECTORY}/{}", filename.to_string_lossy());
            if gate.protected(&relative)? {
                result.unknown += 1;
                continue;
            }
            if unsafe { libc::unlinkat(parent.as_raw_fd(), name.as_ptr(), 0) } < 0 {
                return Err(io::Error::last_os_error().into());
            }
            result.removed += 1;
            result.unlinked_logical_bytes =
                result.unlinked_logical_bytes.saturating_add(before.len());
        }
        if result.removed > 0 {
            parent.sync_all()?
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests;
