//! Directories on the way down to a mount.
//!
//! A mount below a directory has no entry in the backend that owns the
//! directory: `/memory` lives in the workspace, `/memory/user` in its own
//! store. MountFs lists and stats those directories itself, as the server's
//! file service does, so `ls /memory` (and the memory builtin, which finds its
//! stores that way) sees every mounted store.

use super::{MountFs, ResolvedMount, join_backend_path, mount_suffix, normalize_virtual};
use crate::runtime::session_file::{FileInfo, FileStat};
use crate::runtime::typed_id::SessionId;

impl MountFs {
    /// The child of `dir` on the way to each additional mount strictly below it
    /// (`/memory` → `/memory/user`; `/` → `/memory`). The primary workspace
    /// mounts are the backend itself, so they are not listed twice.
    fn mounts_below(&self, dir: &str) -> Vec<String> {
        let base = if dir == "/" { "" } else { dir };
        let mut out: Vec<String> = Vec::new();
        for mount in &self.mounts {
            if mount.primary_workspace || mount.mount_point == dir {
                continue;
            }
            let Some(rest) = mount_suffix(dir, &mount.mount_point) else {
                continue;
            };
            let segment = rest.trim_start_matches('/').split('/').next().unwrap_or("");
            if segment.is_empty() {
                continue;
            }
            let child = format!("{base}/{segment}");
            if !out.contains(&child) {
                out.push(child);
            }
        }
        out
    }

    /// Add the mounts below `path` that its backend's listing left out.
    pub(super) fn add_mount_ancestors(
        &self,
        session_id: SessionId,
        path: &str,
        resolved: &ResolvedMount,
        entries: &mut Vec<FileInfo>,
    ) {
        let now = chrono::Utc::now();
        for child in self.mounts_below(&normalize_virtual(path, &self.cwd())) {
            let rest = mount_suffix(&resolved.mount_point, &child).unwrap_or_else(|| child.clone());
            let child_path =
                resolved.to_virtual_output_path(&join_backend_path(&resolved.backend_root, &rest));
            if entries
                .iter()
                .any(|e| e.path.trim_end_matches('/') == child_path)
            {
                continue;
            }
            // The mount itself is as writable as its store says; a directory on
            // the way down to one has nothing of its own to write.
            let is_readonly = !self.mounts.iter().any(|m| m.mount_point == child);
            entries.push(FileInfo {
                id: uuid::Uuid::nil(),
                session_id: session_id.uuid(),
                name: FileInfo::name_from_path(&child_path),
                path: child_path,
                is_directory: true,
                is_readonly,
                size_bytes: 0,
                created_at: now,
                updated_at: now,
            });
        }
    }

    /// A directory stat for `path` when its backend has none but a mount lies
    /// below it (`/memory` above `/memory/user`).
    pub(super) fn mount_ancestor_stat(
        &self,
        path: &str,
        resolved: &ResolvedMount,
    ) -> Option<FileStat> {
        if self
            .mounts_below(&normalize_virtual(path, &self.cwd()))
            .is_empty()
        {
            return None;
        }
        let now = chrono::Utc::now();
        let path = resolved.to_virtual_output_path(&resolved.backend_path);
        Some(FileStat {
            name: FileInfo::name_from_path(&path),
            path,
            is_directory: true,
            is_readonly: true,
            size_bytes: 0,
            created_at: now,
            updated_at: now,
        })
    }
}
