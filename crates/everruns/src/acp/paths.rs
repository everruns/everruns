use everruns_contracts::runtime::session_path::WORKSPACE_PREFIX;
use serde_json::Value;
use std::path::{Path, PathBuf};
/// The files a tool call is about to change, resolved against the workspace
/// root, or `None` for tools that do not edit files.
pub(super) fn edited_paths(name: &str, arguments: &Value, root: &Path) -> Option<Vec<PathBuf>> {
    let paths = match name {
        "write_file" | "edit_file" | "delete_file" => {
            vec![arguments.get("path")?.as_str()?.to_string()]
        }
        "apply_patch" => patch_paths(arguments.get("input")?.as_str()?),
        _ => return None,
    };
    // Only files inside the workspace are read for a diff: an edit aimed
    // elsewhere is the tool's business, not the client's.
    let root = normalize(root);
    let mut resolved: Vec<PathBuf> = paths
        .iter()
        .map(|path| normalize(&resolve(&root, path)))
        .filter(|path| path.starts_with(&root) && path != &root)
        .collect();
    resolved.dedup();
    (!resolved.is_empty()).then_some(resolved)
}

/// Paths named by an `apply_patch` envelope (`*** Add File:`, `*** Update
/// File:`, `*** Delete File:`, `*** Move to:`).
pub(super) fn patch_paths(patch: &str) -> Vec<String> {
    patch
        .lines()
        .filter_map(|line| {
            [
                "*** Add File:",
                "*** Update File:",
                "*** Delete File:",
                "*** Move to:",
            ]
            .iter()
            .find_map(|prefix| line.strip_prefix(prefix))
            .map(|path| path.trim().to_string())
        })
        .filter(|path| !path.is_empty())
        .collect()
}

/// `.` and `..` resolved without touching the filesystem, so a path that
/// climbs out of the workspace is seen to.
fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

/// File tools take paths relative to the workspace, often written with a
/// leading `/` (the session filesystem's root) or under `/workspace` (the name
/// the model sees for that root), or absolute host paths.
pub(super) fn resolve(root: &Path, path: &str) -> PathBuf {
    let candidate = Path::new(path);
    if !candidate.is_absolute() {
        return root.join(candidate);
    }
    if candidate.starts_with(root) {
        return candidate.to_path_buf();
    }
    if let Ok(inside) = candidate.strip_prefix(WORKSPACE_PREFIX) {
        return root.join(inside);
    }
    let relative = root.join(candidate.strip_prefix("/").unwrap_or(candidate));
    let host_parent_exists = candidate.parent().is_some_and(Path::exists);
    let workspace_parent_exists = relative.parent().is_some_and(Path::exists);
    if relative.exists() || (workspace_parent_exists && !host_parent_exists) {
        relative
    } else {
        candidate.to_path_buf()
    }
}
