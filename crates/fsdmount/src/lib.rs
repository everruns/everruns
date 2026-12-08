//! `fsdmount`: a session's durable files as a folder in a sandbox (session
//! files redesign, 2026-12-07). The folder is served by the file service,
//! `fsd` (`crates/agentd/src/fsd.rs`), over HTTPS with a token for one
//! session.
//!
//! Decisions:
//! - Whole files. A read fetches the file once per open; a write edits the
//!   open copy and stores it whole on flush, fsync or close. That is when a
//!   write is durable, as on any network file system, and it matches the
//!   service's commits, which are per file.
//! - The listing is cached for [`TREE_TTL`] and dropped after every change
//!   this mount makes, so the shell sees its own writes at once and other
//!   writers' (a file tool, an upload) within a second.
//! - A failure the service reports becomes an errno (`ENOENT`, `EFBIG`,
//!   `EACCES`, ...); one it cannot answer becomes `EIO` after a short
//!   timeout, never a hang: builds do not run on this folder.
//! - Folders cannot be renamed (the service moves files only): `EXDEV`,
//!   which makes `mv` copy and delete instead.
//! - [`Fs`] holds the logic and knows nothing of FUSE, so tests drive it
//!   against a real service without a kernel mount; [`fuse`] adapts it.

pub mod fuse;
pub mod remote;

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub use remote::{Remote, RemoteError, TreeEntry};

/// How long a listing serves lookups before it is fetched again.
pub const TREE_TTL: Duration = Duration::from_secs(1);

/// The root folder's inode.
pub const ROOT: u64 = 1;

/// An errno.
pub type Errno = i32;

/// What a path is, as the mount reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Node {
    pub ino: u64,
    pub path: String,
    pub dir: bool,
    pub size: u64,
    pub readonly: bool,
    pub updated_ms: i64,
}

struct Tree {
    at: Instant,
    /// Path to entry; folders implied by a file's path are added.
    entries: HashMap<String, TreeEntry>,
}

struct Handle {
    path: String,
    /// The file's bytes, once read or written.
    data: Option<Vec<u8>>,
    dirty: bool,
}

#[derive(Default)]
struct State {
    tree: Option<Tree>,
    inodes: HashMap<String, u64>,
    paths: HashMap<u64, String>,
    next_ino: u64,
    handles: HashMap<u64, Handle>,
    next_fh: u64,
}

/// The mounted folder's logic over a [`Remote`].
pub struct Fs<R: Remote> {
    remote: R,
    state: Mutex<State>,
}

fn join(parent: &str, name: &str) -> String {
    if parent == "/" {
        format!("/{name}")
    } else {
        format!("{parent}/{name}")
    }
}

fn parent_of(path: &str) -> &str {
    match path.rfind('/') {
        Some(0) | None => "/",
        Some(at) => &path[..at],
    }
}

fn valid_name(name: &str) -> Result<(), Errno> {
    if name.is_empty() || name == "." || name == ".." || name.contains('/') {
        return Err(libc::EINVAL);
    }
    // The service keeps `/_` for its own routes.
    Ok(())
}

impl<R: Remote> Fs<R> {
    pub fn new(remote: R) -> Self {
        let mut state = State {
            next_ino: ROOT + 1,
            next_fh: 1,
            ..State::default()
        };
        state.inodes.insert("/".into(), ROOT);
        state.paths.insert(ROOT, "/".into());
        Self {
            remote,
            state: Mutex::new(state),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The listing, fetched again when stale.
    fn tree(&self) -> Result<std::sync::MutexGuard<'_, State>, Errno> {
        {
            let state = self.lock();
            if state
                .tree
                .as_ref()
                .is_some_and(|t| t.at.elapsed() < TREE_TTL)
            {
                return Ok(state);
            }
        }
        let listed = self.remote.tree().map_err(|e| e.errno())?;
        let mut entries = HashMap::new();
        for entry in listed {
            let mut at = parent_of(&entry.path).to_owned();
            while at != "/" {
                entries
                    .entry(at.clone())
                    .or_insert_with(|| TreeEntry::folder(&at));
                at = parent_of(&at).to_owned();
            }
            entries.insert(entry.path.clone(), entry);
        }
        let mut state = self.lock();
        state.tree = Some(Tree {
            at: Instant::now(),
            entries,
        });
        Ok(state)
    }

    fn invalidate(&self) {
        self.lock().tree = None;
    }

    fn ino(state: &mut State, path: &str) -> u64 {
        if let Some(ino) = state.inodes.get(path) {
            return *ino;
        }
        let ino = state.next_ino;
        state.next_ino += 1;
        state.inodes.insert(path.to_owned(), ino);
        state.paths.insert(ino, path.to_owned());
        ino
    }

    fn path(&self, ino: u64) -> Result<String, Errno> {
        self.lock().paths.get(&ino).cloned().ok_or(libc::ENOENT)
    }

    fn node(state: &mut State, path: &str) -> Option<Node> {
        if path == "/" {
            return Some(Node {
                ino: ROOT,
                path: "/".into(),
                dir: true,
                size: 0,
                readonly: false,
                updated_ms: std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_millis() as i64),
            });
        }
        let entry = state.tree.as_ref()?.entries.get(path)?.clone();
        // An open, changed file reports what the writer sees.
        let open = state
            .handles
            .values()
            .find(|h| h.path == path && h.dirty)
            .and_then(|h| h.data.as_ref().map(|d| d.len() as u64));
        let ino = Self::ino(state, path);
        Some(Node {
            ino,
            path: path.to_owned(),
            dir: entry.dir,
            size: open.unwrap_or(entry.size),
            readonly: entry.readonly,
            updated_ms: entry.updated_ms,
        })
    }

    /// The node at `path`.
    pub fn stat(&self, path: &str) -> Result<Node, Errno> {
        let mut state = self.tree()?;
        Self::node(&mut state, path).ok_or(libc::ENOENT)
    }

    /// The node of inode `ino`.
    pub fn getattr(&self, ino: u64) -> Result<Node, Errno> {
        let path = self.path(ino)?;
        self.stat(&path)
    }

    /// The child `name` of folder `parent`.
    pub fn lookup(&self, parent: u64, name: &str) -> Result<Node, Errno> {
        let parent = self.path(parent)?;
        self.stat(&join(&parent, name))
    }

    /// The children of folder `ino`, by name.
    pub fn readdir(&self, ino: u64) -> Result<Vec<Node>, Errno> {
        let path = self.path(ino)?;
        let mut state = self.tree()?;
        if !Self::node(&mut state, &path).is_some_and(|n| n.dir) {
            return Err(libc::ENOTDIR);
        }
        let children: Vec<String> = state
            .tree
            .as_ref()
            .map(|t| {
                t.entries
                    .keys()
                    .filter(|p| p.as_str() != path && parent_of(p) == path)
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        let mut nodes: Vec<Node> = children
            .iter()
            .filter_map(|p| Self::node(&mut state, p))
            .collect();
        nodes.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(nodes)
    }

    /// Open file `ino`; `truncate` starts it empty.
    pub fn open(&self, ino: u64, truncate: bool) -> Result<u64, Errno> {
        let node = self.getattr(ino)?;
        if node.dir {
            return Err(libc::EISDIR);
        }
        if truncate && node.readonly {
            return Err(libc::EACCES);
        }
        let mut state = self.lock();
        let fh = state.next_fh;
        state.next_fh += 1;
        state.handles.insert(
            fh,
            Handle {
                path: node.path,
                data: truncate.then(Vec::new),
                dirty: truncate,
            },
        );
        Ok(fh)
    }

    /// Create file `name` in `parent`, stored empty at once so others see
    /// it, and open it.
    pub fn create(&self, parent: u64, name: &str) -> Result<(Node, u64), Errno> {
        valid_name(name)?;
        let parent = self.path(parent)?;
        let path = join(&parent, name);
        self.remote.write(&path, &[]).map_err(|e| e.errno())?;
        self.invalidate();
        let node = self.stat(&path)?;
        let mut state = self.lock();
        let fh = state.next_fh;
        state.next_fh += 1;
        state.handles.insert(
            fh,
            Handle {
                path,
                data: Some(Vec::new()),
                dirty: false,
            },
        );
        Ok((node, fh))
    }

    /// Load the handle's bytes if it has none yet.
    fn loaded(&self, fh: u64) -> Result<(), Errno> {
        let path = {
            let state = self.lock();
            let handle = state.handles.get(&fh).ok_or(libc::EBADF)?;
            if handle.data.is_some() {
                return Ok(());
            }
            handle.path.clone()
        };
        let bytes = self.remote.read(&path).map_err(|e| e.errno())?;
        let mut state = self.lock();
        if let Some(handle) = state.handles.get_mut(&fh)
            && handle.data.is_none()
        {
            handle.data = Some(bytes);
        }
        Ok(())
    }

    pub fn read(&self, fh: u64, offset: u64, size: u32) -> Result<Vec<u8>, Errno> {
        self.loaded(fh)?;
        let state = self.lock();
        let data = state
            .handles
            .get(&fh)
            .and_then(|h| h.data.as_ref())
            .ok_or(libc::EBADF)?;
        let start = (offset as usize).min(data.len());
        let end = start.saturating_add(size as usize).min(data.len());
        Ok(data[start..end].to_vec())
    }

    pub fn write(&self, fh: u64, offset: u64, bytes: &[u8]) -> Result<u32, Errno> {
        self.loaded(fh)?;
        let mut state = self.lock();
        let handle = state.handles.get_mut(&fh).ok_or(libc::EBADF)?;
        let data = handle.data.get_or_insert_with(Vec::new);
        let end = (offset as usize)
            .checked_add(bytes.len())
            .ok_or(libc::EFBIG)?;
        if data.len() < end {
            data.resize(end, 0);
        }
        data[offset as usize..end].copy_from_slice(bytes);
        handle.dirty = true;
        Ok(bytes.len() as u32)
    }

    /// Set the open file's (or, with no handle, the stored file's) size.
    pub fn truncate(&self, ino: u64, fh: Option<u64>, size: u64) -> Result<(), Errno> {
        let fh = match fh {
            Some(fh) => fh,
            None => {
                let fh = self.open(ino, size == 0)?;
                let done = self.truncate(ino, Some(fh), size);
                let flushed = self.release(fh);
                return done.and(flushed);
            }
        };
        self.loaded(fh)?;
        let mut state = self.lock();
        let handle = state.handles.get_mut(&fh).ok_or(libc::EBADF)?;
        let data = handle.data.get_or_insert_with(Vec::new);
        data.resize(size as usize, 0);
        handle.dirty = true;
        Ok(())
    }

    /// Store the open file if it changed.
    pub fn flush(&self, fh: u64) -> Result<(), Errno> {
        let (path, data) = {
            let state = self.lock();
            let handle = state.handles.get(&fh).ok_or(libc::EBADF)?;
            if !handle.dirty {
                return Ok(());
            }
            (handle.path.clone(), handle.data.clone().unwrap_or_default())
        };
        self.remote.write(&path, &data).map_err(|e| e.errno())?;
        if let Some(handle) = self.lock().handles.get_mut(&fh) {
            handle.dirty = false;
        }
        self.invalidate();
        Ok(())
    }

    /// Close the handle, storing what changed first.
    pub fn release(&self, fh: u64) -> Result<(), Errno> {
        let flushed = self.flush(fh);
        self.lock().handles.remove(&fh);
        flushed
    }

    pub fn mkdir(&self, parent: u64, name: &str) -> Result<Node, Errno> {
        valid_name(name)?;
        let path = join(&self.path(parent)?, name);
        if self.stat(&path).is_ok() {
            return Err(libc::EEXIST);
        }
        self.remote.mkdir(&path).map_err(|e| e.errno())?;
        self.invalidate();
        self.stat(&path)
    }

    pub fn unlink(&self, parent: u64, name: &str) -> Result<(), Errno> {
        let path = join(&self.path(parent)?, name);
        let node = self.stat(&path)?;
        if node.dir {
            return Err(libc::EISDIR);
        }
        self.remote.delete(&path, false).map_err(|e| e.errno())?;
        self.invalidate();
        Ok(())
    }

    pub fn rmdir(&self, parent: u64, name: &str) -> Result<(), Errno> {
        let path = join(&self.path(parent)?, name);
        let node = self.stat(&path)?;
        if !node.dir {
            return Err(libc::ENOTDIR);
        }
        if !self.readdir(node.ino)?.is_empty() {
            return Err(libc::ENOTEMPTY);
        }
        self.remote.delete(&path, false).map_err(|e| e.errno())?;
        self.invalidate();
        Ok(())
    }

    pub fn rename(
        &self,
        parent: u64,
        name: &str,
        to_parent: u64,
        to_name: &str,
    ) -> Result<(), Errno> {
        valid_name(to_name)?;
        let from = join(&self.path(parent)?, name);
        let to = join(&self.path(to_parent)?, to_name);
        let node = self.stat(&from)?;
        if node.dir {
            return Err(libc::EXDEV);
        }
        if let Ok(target) = self.stat(&to) {
            if target.dir {
                return Err(libc::EISDIR);
            }
            // POSIX rename replaces the target.
            self.remote.delete(&to, false).map_err(|e| e.errno())?;
        }
        self.remote.rename(&from, &to).map_err(|e| e.errno())?;
        let mut state = self.lock();
        state.tree = None;
        if let Some(ino) = state.inodes.remove(&from) {
            state.inodes.insert(to.clone(), ino);
            state.paths.insert(ino, to.clone());
        }
        for handle in state.handles.values_mut() {
            if handle.path == from {
                handle.path = to.clone();
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
