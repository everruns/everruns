//! Neutral session filesystem contract and execution-scoping adapter.

use crate::runtime::error::Result;
use crate::runtime::session_file::{
    FileInfo, FileStat, GrepMatch, GrepOptions, GrepSearchResult, InitialFile, SessionFile,
};
use crate::runtime::typed_id::{SessionId, WorkspaceId};
use async_trait::async_trait;
use std::sync::Arc;

/// Trait for session filesystem operations
///
/// This trait abstracts the session filesystem contract for tools and hosts.
/// Implementations can:
/// - Store files in a database (production)
/// - Use an in-memory filesystem for testing
/// - Project files onto real disk or object storage
#[async_trait]
pub trait SessionFileSystem: Send + Sync {
    /// Atomically move a directory tree to an absent destination in the same
    /// filesystem. Preserve file identities and content; reject roots, protected
    /// descendants, mount crossings and moves into the source tree. Backends
    /// without this guarantee fail closed rather than copy and delete.
    async fn rename_directory(&self, _session: SessionId, _from: &str, _to: &str) -> Result<()> {
        Err(crate::runtime::error::AgentLoopError::config(
            "filesystem does not support atomic directory rename",
        ))
    }

    /// Explicit writable Memory authorization for background consolidation.
    /// Ordinary workspace files never qualify merely by their pathname.
    /// Authorization includes the source session's visibility: a private
    /// source must not be promoted to a broader destination.
    async fn dreaming_scope(
        &self,
        _session_id: SessionId,
        _mount: &str,
    ) -> Result<Option<crate::runtime::dreaming::DreamMemoryScope>> {
        Ok(None)
    }

    /// Human-facing root path for this filesystem.
    ///
    /// `/workspace` is the stable agent namespace and the default. Direct
    /// host-backed stores may override this for host-side integrations, while
    /// [`MountFs`](crate::runtime::mount_fs::MountFs) restores the agent-facing root.
    fn display_root(&self) -> String {
        crate::runtime::session_path::WORKSPACE_PREFIX.to_string()
    }

    /// Convert a canonical session path into a human-facing path.
    ///
    /// The default renders the `/workspace` alias. Direct host-backed stores may
    /// override it, while [`MountFs`](crate::runtime::mount_fs::MountFs) presents primary
    /// workspace paths through the stable agent-facing namespace.
    fn display_path(&self, path: &str) -> String {
        crate::runtime::session_path::to_display_path(path)
    }

    /// Resolve an input path (any accepted spelling, relative or absolute) to an
    /// absolute path within this filesystem's namespace. Relative inputs resolve
    /// against the filesystem's current directory.
    ///
    /// This is how a shell seeds its working directory: [`MountFs`] returns a
    /// path in its stable agent-facing namespace, so the shell and file tools
    /// share the same identity. The default is the flat VFS session form.
    /// Security decorators may authorize the returned path, so providers that
    /// accept additional aliases must use the same contained mapping here and
    /// in their I/O methods. An alias must never resolve to one workspace path
    /// here and a different storage object during the subsequent operation.
    ///
    /// [`MountFs`]: crate::runtime::mount_fs::MountFs
    fn resolve_path(&self, input: &str) -> String {
        crate::runtime::session_path::to_session_path(input)
    }

    /// Whether this store is already a mount-based resolver
    /// ([`MountFs`](crate::runtime::mount_fs::MountFs)).
    ///
    /// Used to avoid re-wrapping nested mount tables when building tool context.
    fn is_mount_resolver(&self) -> bool;

    /// Whether a host-owned mount is authorized by the calling session rather
    /// than the workspace. Workspace scoping must preserve that identity.
    fn session_scoped_path(&self, _path: &str) -> bool {
        false
    }

    /// The directory on this machine's disk that `path` names, when the store
    /// is backed by one.
    ///
    /// Deliberately not [`display_root`](Self::display_root): that is a
    /// presentation choice, and an embedder may show `/workspace` for a store
    /// that is really a host directory, or the host directory for one that is
    /// not. A capability that spawns real processes cannot work from a
    /// presentation. It needs the path the kernel will use, and it has to be
    /// able to tell that there is none rather than guess, which is what `None`
    /// says here for every virtual store.
    ///
    /// The path is not promised to exist; it is promised to be where this
    /// store's bytes live.
    fn host_path(&self, _path: &str) -> Option<std::path::PathBuf> {
        None
    }

    /// Read a file by path
    async fn read_file(&self, session_id: SessionId, path: &str) -> Result<Option<SessionFile>>;

    /// Atomically create a file without replacing any existing content.
    async fn create_file_if_absent(
        &self,
        _session: SessionId,
        _path: &str,
        _content: &str,
    ) -> Result<bool> {
        Err(crate::runtime::error::AgentLoopError::config(format!(
            "filesystem {} does not support atomic artifact creation",
            std::any::type_name::<Self>()
        )))
    }

    /// Write/create a file
    async fn write_file(
        &self,
        session_id: SessionId,
        path: &str,
        content: &str,
        encoding: &str,
    ) -> Result<SessionFile>;

    /// Write many text files, each replacing what is at its path, and report
    /// one result per file in the order given. Unlike [`write_file`] it does
    /// not read the files back.
    ///
    /// Decision (Bashkit reviewer, 2026-12-11): a pull request checkout
    /// wrote 4,300 files one call each, and each call was its own durable
    /// commit plus a read back; on data plane v2 that took about two minutes
    /// per checkout. Stores whose writes are commits override this to commit
    /// a batch at once; decorators override it to apply their rules per file
    /// and pass the rest on as a batch. The default writes one at a time, so
    /// a decorator that does not override it still applies its rules.
    ///
    /// [`write_file`]: SessionFileSystem::write_file
    async fn write_files(
        &self,
        session_id: SessionId,
        files: Vec<(String, String)>,
    ) -> Vec<Result<()>> {
        write_each(self, session_id, files).await
    }

    /// Write a file only if its current content snapshot still matches.
    ///
    /// Implementations backed by transactional storage should override this
    /// with an atomic compare-and-set update.
    async fn write_file_if_content_matches(
        &self,
        session_id: SessionId,
        path: &str,
        expected_content: &str,
        expected_encoding: &str,
        content: &str,
        encoding: &str,
    ) -> Result<Option<SessionFile>> {
        let Some(existing) = self.read_file(session_id, path).await? else {
            return Ok(None);
        };

        if existing.is_directory {
            return Ok(None);
        }

        let current_content = existing.content.unwrap_or_default();
        if current_content != expected_content || existing.encoding != expected_encoding {
            return Ok(None);
        }

        self.write_file(session_id, path, content, encoding)
            .await
            .map(Some)
    }

    /// Delete a file or directory
    async fn delete_file(&self, session_id: SessionId, path: &str, recursive: bool)
    -> Result<bool>;

    /// List files in a directory
    async fn list_directory(&self, session_id: SessionId, path: &str) -> Result<Vec<FileInfo>>;

    /// Every file and directory below `path`, at any depth, in one call.
    /// Each entry's `path` is relative to `path`, without a leading slash
    /// (`src/lib.rs`), so mount layers need not translate it.
    ///
    /// `Ok(None)` means the backend has no cheaper way than walking
    /// `list_directory`; callers then walk. Remote stores implement it so a
    /// shell `find` over thousands of files is one round trip, not one per
    /// directory.
    async fn list_tree(
        &self,
        _session_id: SessionId,
        _path: &str,
    ) -> Result<Option<Vec<FileInfo>>> {
        Ok(None)
    }

    /// Optional efficient projection of one Memory mount. None means the
    /// backend does not support it. Errors must not reuse a previous card.
    async fn memory_card_store(
        &self,
        _session_id: SessionId,
        _path: &str,
    ) -> Result<Option<crate::runtime::memory::MemoryStoreSummary>> {
        Ok(None)
    }

    /// Get file metadata
    async fn stat_file(&self, session_id: SessionId, path: &str) -> Result<Option<FileStat>>;

    /// Search file contents with Rust regex syntax, optionally filtering canonical paths by glob.
    ///
    /// Implementations compile the content pattern once before scanning and
    /// return an error for invalid regex. Basename-only globs match at any
    /// depth. Non-glob path filters retain legacy substring matching.
    async fn grep_files(
        &self,
        session_id: SessionId,
        pattern: &str,
        path_pattern: Option<&str>,
    ) -> Result<Vec<GrepMatch>>;

    /// Search with match pagination and bounded before/after context.
    ///
    /// Backends should override this to collect context during their content
    /// scan. The default preserves compatibility for third-party stores that
    /// only implement the original zero-context method.
    async fn grep_files_with_options(
        &self,
        session_id: SessionId,
        pattern: &str,
        options: &GrepOptions,
    ) -> Result<GrepSearchResult> {
        if options.before_context != 0 || options.after_context != 0 {
            return Err(crate::runtime::error::AgentLoopError::tool(
                "this file store does not support grep context",
            ));
        }
        let all = self
            .grep_files(session_id, pattern, options.path_pattern.as_deref())
            .await?;
        Ok(crate::runtime::session_file::bound_grep_matches(
            all, options,
        ))
    }

    /// Create a directory
    async fn create_directory(&self, session_id: SessionId, path: &str) -> Result<FileInfo>;

    /// Seed a starter file into a session workspace.
    async fn seed_initial_file(&self, session_id: SessionId, file: &InitialFile) -> Result<()> {
        if file.is_readonly {
            return Err(crate::runtime::error::AgentLoopError::store(
                "read-only initial files require a SessionFileSystem-specific seed implementation",
            ));
        }
        self.write_file(session_id, &file.path, &file.content, &file.encoding)
            .await?;
        Ok(())
    }
}

/// [`SessionFileSystem::write_files`] one file at a time, through `store`'s
/// own `write_file`.
pub async fn write_each<S: SessionFileSystem + ?Sized>(
    store: &S,
    session_id: SessionId,
    files: Vec<(String, String)>,
) -> Vec<Result<()>> {
    let mut results = Vec::with_capacity(files.len());
    for (path, content) in files {
        let written = store.write_file(session_id, &path, &content, "text").await;
        results.push(written.map(|_| ()));
    }
    results
}

/// Tool-context extension: the session filesystem the runtime itself uses to
/// persist artifacts it owns (delegated-run records under `/.agent-runs`,
/// structured task results under `/.tasks`), as opposed to the model-facing
/// [`ToolContext::file_store`](crate::runtime::ToolContext::file_store).
///
/// A host that restricts the model-facing store with a workspace policy
/// installs this so runtime-written records do not depend on the model's
/// permissions. Read it through
/// [`ToolContext::runtime_artifact_file_store`](crate::runtime::ToolContext::runtime_artifact_file_store),
/// which falls back to `file_store` when no host installed one.
pub struct RuntimeArtifactFileSystem(pub Arc<dyn SessionFileSystem>);

// Kept beside the extension type so `tool_context.rs` stays under its
// focused-contract size guard.
impl crate::runtime::ToolContext {
    /// Filesystem for artifacts the runtime writes on the session's behalf,
    /// at paths the runtime chooses (`/.agent-runs/{run_id}`,
    /// `/.tasks/{task_id}`).
    ///
    /// Uses the host's [`RuntimeArtifactFileSystem`]
    /// when installed, re-keyed to the attached workspace and mount-resolved the
    /// same way the engine prepares `file_store` for tool execution; otherwise
    /// `file_store`. Never pass a model-chosen path to this store.
    pub fn runtime_artifact_file_store(&self) -> Option<Arc<dyn SessionFileSystem>> {
        match self
            .extensions
            .get::<crate::runtime::session_files::RuntimeArtifactFileSystem>()
        {
            Some(artifacts) => Some(crate::runtime::mount_fs::scoped_prompt_file_store(
                artifacts.0.clone(),
                self.workspace_id,
            )),
            None => self.file_store.clone(),
        }
    }
}

/// A [`SessionFileSystem`] decorator that pins every operation to a fixed
/// workspace key, preserving the per-call session for host-authorized mounts.
///
/// Used to re-key file I/O for a session attached to a shared workspace (where
/// `workspace.id != session.id`): wrap the session's file store once with the
/// session's `workspace_id`, and all downstream capability/tool access then
/// addresses the attached workspace rather than the session's own keyspace. For
/// the default 1:1 session the key equals the session id, so the wrapper is a
/// transparent pass-through.
pub struct WorkspaceScopedFileSystem {
    inner: Arc<dyn SessionFileSystem>,
    key: SessionId,
}

impl WorkspaceScopedFileSystem {
    /// Wrap `inner`, pinning all operations to `workspace_id`'s key.
    pub fn wrap(
        inner: Arc<dyn SessionFileSystem>,
        workspace_id: WorkspaceId,
    ) -> Arc<dyn SessionFileSystem> {
        Arc::new(Self {
            inner,
            key: SessionId::from_uuid(workspace_id.uuid()),
        })
    }
    // THREAT[TM-FS-022]: workspace sharing does not share session-owned mounts.
    fn scope(&self, session: SessionId, path: &str) -> SessionId {
        if self.inner.session_scoped_path(path) {
            session
        } else {
            self.key
        }
    }
}

#[async_trait]
impl SessionFileSystem for WorkspaceScopedFileSystem {
    async fn rename_directory(&self, session: SessionId, from: &str, to: &str) -> Result<()> {
        let scope = self.scope(session, from);
        if self.inner.session_scoped_path(from) != self.inner.session_scoped_path(to)
            || scope != self.scope(session, to)
        {
            return Err(crate::runtime::error::AgentLoopError::config(
                "directory rename cannot cross session scopes",
            ));
        }
        self.inner.rename_directory(scope, from, to).await
    }
    async fn dreaming_scope(
        &self,
        _: SessionId,
        mount: &str,
    ) -> Result<Option<crate::runtime::dreaming::DreamMemoryScope>> {
        self.inner.dreaming_scope(self.key, mount).await
    }
    async fn create_file_if_absent(
        &self,
        session_id: SessionId,
        path: &str,
        content: &str,
    ) -> Result<bool> {
        self.inner
            .create_file_if_absent(self.scope(session_id, path), path, content)
            .await
    }

    async fn read_file(&self, session_id: SessionId, path: &str) -> Result<Option<SessionFile>> {
        self.inner
            .read_file(self.scope(session_id, path), path)
            .await
    }
    async fn write_file(
        &self,
        session_id: SessionId,
        path: &str,
        content: &str,
        encoding: &str,
    ) -> Result<SessionFile> {
        self.inner
            .write_file(self.scope(session_id, path), path, content, encoding)
            .await
    }
    async fn write_files(
        &self,
        session_id: SessionId,
        files: Vec<(String, String)>,
    ) -> Vec<Result<()>> {
        // One scope for the whole batch, or file by file.
        let Some((first, _)) = files.first() else {
            return Vec::new();
        };
        let scope = self.scope(session_id, first);
        if files
            .iter()
            .all(|(path, _)| self.scope(session_id, path) == scope)
        {
            return self.inner.write_files(scope, files).await;
        }
        write_each(self, session_id, files).await
    }
    async fn write_file_if_content_matches(
        &self,
        session_id: SessionId,
        path: &str,
        expected_content: &str,
        expected_encoding: &str,
        content: &str,
        encoding: &str,
    ) -> Result<Option<SessionFile>> {
        self.inner
            .write_file_if_content_matches(
                self.scope(session_id, path),
                path,
                expected_content,
                expected_encoding,
                content,
                encoding,
            )
            .await
    }
    async fn delete_file(
        &self,
        session_id: SessionId,
        path: &str,
        recursive: bool,
    ) -> Result<bool> {
        self.inner
            .delete_file(self.scope(session_id, path), path, recursive)
            .await
    }
    async fn list_directory(&self, session_id: SessionId, path: &str) -> Result<Vec<FileInfo>> {
        self.inner
            .list_directory(self.scope(session_id, path), path)
            .await
    }
    async fn list_tree(&self, session_id: SessionId, path: &str) -> Result<Option<Vec<FileInfo>>> {
        self.inner
            .list_tree(self.scope(session_id, path), path)
            .await
    }
    async fn memory_card_store(
        &self,
        session_id: SessionId,
        path: &str,
    ) -> Result<Option<crate::runtime::memory::MemoryStoreSummary>> {
        self.inner
            .memory_card_store(self.scope(session_id, path), path)
            .await
    }
    async fn stat_file(&self, session_id: SessionId, path: &str) -> Result<Option<FileStat>> {
        self.inner
            .stat_file(self.scope(session_id, path), path)
            .await
    }
    async fn grep_files(
        &self,
        session_id: SessionId,
        pattern: &str,
        path_pattern: Option<&str>,
    ) -> Result<Vec<GrepMatch>> {
        self.inner
            .grep_files(
                self.scope(session_id, path_pattern.unwrap_or("")),
                pattern,
                path_pattern,
            )
            .await
    }
    async fn grep_files_with_options(
        &self,
        session_id: SessionId,
        pattern: &str,
        options: &GrepOptions,
    ) -> Result<GrepSearchResult> {
        self.inner
            .grep_files_with_options(
                self.scope(session_id, options.path_pattern.as_deref().unwrap_or("")),
                pattern,
                options,
            )
            .await
    }
    async fn create_directory(&self, session_id: SessionId, path: &str) -> Result<FileInfo> {
        self.inner
            .create_directory(self.scope(session_id, path), path)
            .await
    }
    async fn seed_initial_file(&self, _session_id: SessionId, file: &InitialFile) -> Result<()> {
        self.inner.seed_initial_file(self.key, file).await
    }

    fn display_root(&self) -> String {
        self.inner.display_root()
    }

    fn display_path(&self, path: &str) -> String {
        self.inner.display_path(path)
    }

    fn resolve_path(&self, input: &str) -> String {
        self.inner.resolve_path(input)
    }

    fn is_mount_resolver(&self) -> bool {
        self.inner.is_mount_resolver()
    }

    fn session_scoped_path(&self, path: &str) -> bool {
        self.inner.session_scoped_path(path)
    }

    fn host_path(&self, path: &str) -> Option<std::path::PathBuf> {
        self.inner.host_path(path)
    }
}

#[async_trait]
impl<T: SessionFileSystem + ?Sized> SessionFileSystem for std::sync::Arc<T> {
    async fn rename_directory(&self, session: SessionId, from: &str, to: &str) -> Result<()> {
        (**self).rename_directory(session, from, to).await
    }
    async fn dreaming_scope(
        &self,
        session: SessionId,
        mount: &str,
    ) -> Result<Option<crate::runtime::dreaming::DreamMemoryScope>> {
        (**self).dreaming_scope(session, mount).await
    }
    async fn create_file_if_absent(
        &self,
        session: SessionId,
        path: &str,
        content: &str,
    ) -> Result<bool> {
        (**self).create_file_if_absent(session, path, content).await
    }

    fn display_root(&self) -> String {
        (**self).display_root()
    }

    fn display_path(&self, path: &str) -> String {
        (**self).display_path(path)
    }

    fn resolve_path(&self, input: &str) -> String {
        (**self).resolve_path(input)
    }

    fn is_mount_resolver(&self) -> bool {
        (**self).is_mount_resolver()
    }

    fn session_scoped_path(&self, path: &str) -> bool {
        (**self).session_scoped_path(path)
    }

    fn host_path(&self, path: &str) -> Option<std::path::PathBuf> {
        (**self).host_path(path)
    }

    async fn read_file(&self, session_id: SessionId, path: &str) -> Result<Option<SessionFile>> {
        (**self).read_file(session_id, path).await
    }

    async fn write_file(
        &self,
        session_id: SessionId,
        path: &str,
        content: &str,
        encoding: &str,
    ) -> Result<SessionFile> {
        (**self)
            .write_file(session_id, path, content, encoding)
            .await
    }

    async fn write_files(
        &self,
        session_id: SessionId,
        files: Vec<(String, String)>,
    ) -> Vec<Result<()>> {
        (**self).write_files(session_id, files).await
    }

    async fn write_file_if_content_matches(
        &self,
        session_id: SessionId,
        path: &str,
        expected_content: &str,
        expected_encoding: &str,
        content: &str,
        encoding: &str,
    ) -> Result<Option<SessionFile>> {
        (**self)
            .write_file_if_content_matches(
                session_id,
                path,
                expected_content,
                expected_encoding,
                content,
                encoding,
            )
            .await
    }

    async fn delete_file(
        &self,
        session_id: SessionId,
        path: &str,
        recursive: bool,
    ) -> Result<bool> {
        (**self).delete_file(session_id, path, recursive).await
    }

    async fn list_directory(&self, session_id: SessionId, path: &str) -> Result<Vec<FileInfo>> {
        (**self).list_directory(session_id, path).await
    }

    async fn list_tree(&self, session_id: SessionId, path: &str) -> Result<Option<Vec<FileInfo>>> {
        (**self).list_tree(session_id, path).await
    }

    async fn memory_card_store(
        &self,
        session_id: SessionId,
        path: &str,
    ) -> Result<Option<crate::runtime::memory::MemoryStoreSummary>> {
        (**self).memory_card_store(session_id, path).await
    }
    async fn stat_file(&self, session_id: SessionId, path: &str) -> Result<Option<FileStat>> {
        (**self).stat_file(session_id, path).await
    }

    async fn grep_files(
        &self,
        session_id: SessionId,
        pattern: &str,
        path_pattern: Option<&str>,
    ) -> Result<Vec<GrepMatch>> {
        (**self).grep_files(session_id, pattern, path_pattern).await
    }

    async fn grep_files_with_options(
        &self,
        session_id: SessionId,
        pattern: &str,
        options: &GrepOptions,
    ) -> Result<GrepSearchResult> {
        (**self)
            .grep_files_with_options(session_id, pattern, options)
            .await
    }

    async fn create_directory(&self, session_id: SessionId, path: &str) -> Result<FileInfo> {
        (**self).create_directory(session_id, path).await
    }

    async fn seed_initial_file(&self, session_id: SessionId, file: &InitialFile) -> Result<()> {
        (**self).seed_initial_file(session_id, file).await
    }
}
