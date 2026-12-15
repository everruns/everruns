//! The files a session's capabilities bring, on the data plane (data plane
//! v2 parity, Phase B): the `platform` capability's product documentation
//! at `/workspace/docs`, a declarative capability's files, Daytona's and
//! data knowledge's notes. A v1 worker's session has them from its create
//! (`session_files::apply_capability_mounts` in the server); a shard's had
//! none, so an agent told to read `/workspace/docs` found nothing.
//!
//! Decisions:
//! - A virtual tree (the product docs, hundreds of files) is mounted
//!   read-only from the shard's memory at each activation, never copied:
//!   the tree is built once per process and shared by every session, as the
//!   server's `VirtualMountRegistry` serves it on v1.
//! - Inline files and directories are starter files: written into the
//!   session's workspace with the create, only where absent, read-only when
//!   the capability says so, as v1 copies them. Small, and a writable one
//!   is the session's to change.
//! - Resolved from the session's own definition with the shard's capability
//!   registry and each capability's configuration, so a declarative
//!   capability's files come from its definition.
//! - A subagent's child gets the docs (its definition is its parent's agent)
//!   but no inline files: the control plane's create seeds those, and a child
//!   is created on the shard.

use std::sync::Arc;

use everruns_core::capability_types::{MountPoint, MountSource, VirtualFileTree};
use everruns_core::host::HostBackends;
use everruns_core::host::virtual_files::TreeFiles;
use everruns_core::session_file::InitialFile;
use everruns_core::session_files::SessionFileSystem;
use serde_json::Value;

/// The mounts `definition`'s capabilities (and their dependencies) bring.
fn mounts(
    definition: &Value,
    registry: &everruns_core::capabilities::CapabilityRegistry,
) -> Vec<MountPoint> {
    let Ok(package) = crate::host::package(definition) else {
        return Vec::new();
    };
    let Ok(resolved) = everruns_core::capabilities::resolve_capability_configs(
        &package.manifest().capabilities,
        registry,
    ) else {
        return Vec::new();
    };
    let mut mounts = Vec::new();
    for config in &resolved {
        let Some(capability) = registry.get(config.capability_id()) else {
            continue;
        };
        if !capability.status().is_active() {
            continue;
        }
        mounts.extend(capability.mounts());
    }
    mounts
}

/// `definition`'s virtual trees, by where they hang. Resolved once per
/// shared definition (`state::definitions`), not at every activation.
fn trees(
    definition: &Arc<Value>,
    registry: &Arc<everruns_core::capabilities::CapabilityRegistry>,
) -> Arc<Vec<(String, Arc<VirtualFileTree>)>> {
    type Cache = std::collections::HashMap<
        (usize, usize),
        (
            std::sync::Weak<Value>,
            std::sync::Weak<everruns_core::capabilities::CapabilityRegistry>,
            Arc<Vec<(String, Arc<VirtualFileTree>)>>,
        ),
    >;
    static CACHE: parking_lot::Mutex<Option<Cache>> = parking_lot::Mutex::new(None);
    let at = (
        Arc::as_ptr(definition) as usize,
        Arc::as_ptr(registry) as usize,
    );
    if let Some((held, catalog, trees)) = CACHE.lock().as_ref().and_then(|cache| cache.get(&at))
        && held
            .upgrade()
            .is_some_and(|held| Arc::ptr_eq(&held, definition))
        && catalog
            .upgrade()
            .is_some_and(|held| Arc::ptr_eq(&held, registry))
    {
        return trees.clone();
    }
    let trees: Arc<Vec<_>> = Arc::new(
        mounts(definition, registry)
            .into_iter()
            .filter_map(|mount| match mount.source {
                MountSource::Virtual { tree } => Some((normalized(&mount.path), tree)),
                _ => None,
            })
            .collect(),
    );
    let mut cache = CACHE.lock();
    let cache = cache.get_or_insert_with(Default::default);
    if cache.len() > 1024 {
        cache.retain(|_, (held, catalog, _)| held.strong_count() > 0 && catalog.strong_count() > 0);
    }
    cache.insert(
        at,
        (
            Arc::downgrade(definition),
            Arc::downgrade(registry),
            trees.clone(),
        ),
    );
    trees
}

/// `backends` with `definition`'s read-only virtual trees mounted.
pub(crate) fn attach(
    mut backends: HostBackends,
    definition: &Arc<Value>,
    registry: &Arc<everruns_core::capabilities::CapabilityRegistry>,
) -> HostBackends {
    for (root, tree) in trees(definition, registry).iter() {
        let root = root.clone();
        let tree = tree.clone();
        let files: Arc<dyn SessionFileSystem> = Arc::new(TreeFiles::new(tree));
        // Both spellings a tool uses: `/docs` and `/workspace/docs` (the
        // workspace view of the same backend would otherwise win by its
        // longer prefix).
        backends
            .file_mounts
            .push((format!("/workspace{root}"), files.clone(), root.clone()));
        backends.file_mounts.push((root.clone(), files, root));
    }
    backends
}

/// `definition`'s inline capability files, as starter files.
pub(crate) fn starter_files(
    definition: &Value,
    registry: &everruns_core::capabilities::CapabilityRegistry,
) -> Vec<InitialFile> {
    let mut files = Vec::new();
    for mount in mounts(definition, registry) {
        let readonly = mount.is_readonly();
        flatten(
            &normalized(&mount.path),
            &mount.source,
            readonly,
            &mut files,
        );
    }
    files
}

fn flatten(path: &str, source: &MountSource, readonly: bool, files: &mut Vec<InitialFile>) {
    match source {
        MountSource::InlineFile { content, encoding } => files.push(InitialFile {
            path: path.to_owned(),
            content: content.clone(),
            encoding: encoding.clone(),
            is_readonly: readonly,
        }),
        MountSource::InlineDirectory { entries } => {
            let mut names: Vec<&String> = entries.keys().collect();
            names.sort();
            for name in names {
                let child = format!("{}/{}", path.trim_end_matches('/'), name);
                flatten(&child, &entries[name].source, readonly, files);
            }
        }
        MountSource::Virtual { .. } => {}
    }
}

/// `/docs` for `docs`, `/docs/` or `/workspace/docs`.
fn normalized(path: &str) -> String {
    let path = path.trim_end_matches('/');
    let path = path.strip_prefix("/workspace").unwrap_or(path);
    if path.starts_with('/') {
        path.to_owned()
    } else {
        format!("/{path}")
    }
}

#[cfg(test)]
#[path = "capability_files_tests.rs"]
mod tests;
