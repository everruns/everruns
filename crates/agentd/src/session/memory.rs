//! A session's Memory on the data plane (data plane v2 parity, Phase B:
//! Console Chat and every agent with Memory): `/memory/agent`,
//! `/memory/user`, `/memory/shared`, `/team` and `/room`, mounted over the
//! session's workspace.
//!
//! Decisions:
//! - Memory stays in the control plane: it is shared across sessions,
//!   people and agents of the org, so no one session's shard can own it.
//!   The control plane serves it as files ([`MEMORY_FILES`], an injected
//!   files server speaking `io.everruns/files`): each operation is one MCP
//!   request there with a session token naming the session and its org,
//!   served only inside the session's own mounts, resolved from its record
//!   (`data_plane::memory` in the server).
//! - A session mounts only what the control plane sent with its create
//!   ([`crate::platform::Platform::memory`]), so a session without Memory
//!   never calls. A subagent's child gets its parent's mounts; the control
//!   plane resolves them against the child's own record.
//! - Ordinary reads remain uncached. A Memory Card uses one conditional
//!   read per mount; only a fresh authorized matching revision reuses it.
//! - No content search: the control plane's file service searches a whole
//!   workspace, not one mount. A shell's `grep` reads the files instead.
//! - A session whose create brought no files server (a standalone shard)
//!   has no Memory.
//! - Knowledge's roots ([`KNOWLEDGE_MOUNTS`]) come the same way, from the
//!   same server, read-only: a session whose capabilities include Knowledge
//!   gets them with its create. They are plain file mounts, at both
//!   spellings (`/knowledge`, `/workspace/knowledge`), not Memory: nothing
//!   dreams over them.

use std::sync::Arc;

use everruns_contracts::runtime::capabilities::injected::MEMORY_FILES;
use everruns_contracts::typed_id::SessionId;
use everruns_core::host::HostBackends;
use everruns_core::session_files::SessionFileSystem;

use crate::providers::OrgMaterial;

/// A session's Memory as its control plane gives it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SessionMemory {
    /// The mounts it has ([`MOUNTS`]).
    pub mounts: Vec<String>,
    /// The control plane's files server they live on
    /// ([`crate::platform::Platform::servers`]).
    pub server: Option<String>,
}

impl SessionMemory {
    /// This Memory on its linked control plane's files server, at the
    /// well-known address, when there is one; else on the create's.
    pub fn on_linked(
        self,
        material: Option<&std::sync::Weak<dyn crate::providers::OrgMaterial>>,
        session: everruns_contracts::typed_id::SessionId,
    ) -> Self {
        let server = crate::platform::controller_url(material, session, MEMORY_FILES);
        Self {
            server: server.or(self.server),
            ..self
        }
    }

    /// A session's Memory, from its platform record.
    pub fn of(platform: &crate::platform::Platform) -> Self {
        Self {
            mounts: platform.memory.clone(),
            server: platform
                .servers
                .get(everruns_contracts::runtime::capabilities::injected::MEMORY_FILES)
                .cloned(),
        }
    }
}

/// The Memory mount points a control plane may give a session.
pub const MOUNTS: &[&str] = &[
    "/memory/agent",
    "/memory/user",
    "/memory/shared",
    "/shared",
    "/room",
    "/application/memory",
];

/// Knowledge's read-only roots (`data_plane::memory` in the server).
pub const KNOWLEDGE_MOUNTS: &[&str] = &["/knowledge", "/knowledge-text"];

/// Whether the control plane may give a session `mount`: one of [`MOUNTS`]
/// or [`KNOWLEDGE_MOUNTS`],
/// or a memory store (`/memory/org`, `/memory/team`, `/memory/parent`, a
/// named memory) from the session's Memory capability.
pub fn allowed_mount(mount: &str) -> bool {
    MOUNTS.contains(&mount)
        || KNOWLEDGE_MOUNTS.contains(&mount)
        || mount.strip_prefix("/memory/").is_some_and(|label| {
            everruns_contracts::runtime::memory::MemoryStoreKey::parse(label).is_ok()
        })
}

/// `backends` with the mounts of `session`'s Memory, served by its files
/// server. None (no control plane): no Memory.
pub(crate) fn attach(
    mut backends: HostBackends,
    material: Option<&std::sync::Weak<dyn OrgMaterial>>,
    session: SessionId,
    memory: &SessionMemory,
) -> HostBackends {
    if memory.mounts.is_empty() {
        return backends;
    }
    let Some(server) = memory.server.as_deref().and_then(|url| {
        crate::mcp::ControllerServer::for_session(material, session, MEMORY_FILES, url)
    }) else {
        return backends;
    };
    for mount in memory.mounts.iter().filter(|m| allowed_mount(m)) {
        let read_only = KNOWLEDGE_MOUNTS.contains(&mount.as_str());
        let backend: Arc<dyn SessionFileSystem> =
            Arc::new(crate::capabilities::mcp_files::McpFiles::new(
                server.clone(),
                session,
                mount.clone(),
                read_only,
            ));
        if read_only {
            backends
                .file_mounts
                .push((format!("/workspace{mount}"), backend.clone(), "/".into()));
            backends
                .file_mounts
                .push((mount.clone(), backend, "/".into()));
            continue;
        }
        backends.memory_mounts.push((
            mount.clone(),
            backend,
            everruns_core::dreaming::DreamMemoryScope {
                key: format!("{session}:{mount}"),
                private: mount == "/memory/user",
            },
        ));
    }
    backends
}

#[cfg(test)]
mod tests;
