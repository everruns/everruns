//! A session's workspace over the shard, as Engine's Environment: the
//! [`SessionFileSystem`] its file tools and shell use, reading the
//! replica (or an executor's mirror) and committing through the shard. The
//! rules a commit follows are in `files.rs`. Split from `hosting.rs` for
//! size.
//!
//! Decisions:
//! - Reads come from the session's state where this hosting reads
//!   everything else; contents over the inline limit come from the object
//!   store through the segment cache (a blob's name is its hash, so a cached
//!   copy is never stale). An executor greps a warm workspace without a
//!   round trip.
//! - Writes commit under the epoch this hosting holds for the session, so a
//!   superseded executor's writes are refused.
//! - Starter files are created only if absent. Engine seeds a definition's
//!   files at every activation; with a durable workspace that must not put
//!   back a file the agent changed (the same bug prod's first Engine
//!   session hit, step 4).

use super::*;

use std::collections::BTreeMap;

use futures::StreamExt;

use everruns::hosting::EnvironmentFactory;
use everruns::{
    Environment, Workspace, WorkspaceBackend, WorkspaceBackendId, WorkspaceBinding,
    WorkspaceCheckpoint, WorkspaceDescriptor, WorkspaceDiff, WorkspaceError,
    WorkspaceHeadDescriptor, WorkspaceHeadId, WorkspaceHeadRequest, WorkspaceHeadResource,
    WorkspaceHeadStatus,
};
use everruns_contracts::typed_id::WorkspaceId;
use everruns_core::session_file::{
    FileInfo, FileStat, GrepMatch, GrepOptions, GrepSearchResult, InitialFile, SessionFile,
};
use everruns_core::session_files::SessionFileSystem;

use crate::files::{Change, Content, Entry, INLINE_MAX};

const BACKEND_ID: &str = "everruns.shard.workspace.v1";
/// Grep limits, as Everruns' own stores apply them.
const GREP_FILE_MAX: usize = 512 * 1024;
const GREP_TOTAL_MAX: usize = 5 * 1024 * 1024;
const PATTERN_MAX: usize = 1_000;
/// Files one batch commit carries at most (`write_files`).
const BATCH_CHANGES: usize = 256;
/// Inline content one batch commit carries at most: a Raft entry stays a
/// few hundred KiB to a MiB, not the whole checkout.
const BATCH_INLINE_BYTES: usize = 1024 * 1024;
/// Blobs a batch stores at once before its commits.
const STAGE_CONCURRENCY: usize = 8;

/// The shard's workspaces as Engine Environments: one head per session,
/// named by the session.
#[derive(Clone)]
pub struct ShardFiles {
    inner: Arc<Inner>,
    /// Whether writes commit under the epoch this hosting holds. The
    /// console's file API (`api_files.rs`) writes unfenced, as the gateway:
    /// a person's upload is not an executor's write, and must not fail
    /// because this node's own executor lost the session a moment ago.
    fenced: bool,
    /// Captured for this activation, never looked up again after a newer
    /// activation may have claimed the same session.
    epoch: Option<(SessionId, u64)>,
}

impl RaftHosting {
    /// Sessions' workspaces in this hosting's shard, as Engine's definition
    /// Environment.
    pub fn files(&self) -> ShardFiles {
        ShardFiles {
            inner: self.inner.clone(),
            fenced: true,
            epoch: None,
        }
    }

    /// Sessions' workspaces as the console's file API writes them:
    /// unfenced, like any gateway write.
    pub fn workspace_api(&self) -> ShardFiles {
        ShardFiles {
            inner: self.inner.clone(),
            fenced: false,
            epoch: None,
        }
    }
}

impl ShardFiles {
    pub(super) fn for_epoch(mut self, session: SessionId, fence: u64) -> Self {
        self.epoch = Some((session, fence));
        self
    }
}

fn path_of(input: &str) -> String {
    everruns_core::session_path::to_session_path(input)
}

fn name_of(path: &str) -> String {
    FileInfo::name_from_path(path)
}

fn time(ms: i64) -> chrono::DateTime<chrono::Utc> {
    chrono::DateTime::from_timestamp_millis(ms).unwrap_or_default()
}

fn file_id(session: SessionId, path: &str) -> uuid::Uuid {
    uuid::Uuid::new_v5(&session.uuid(), path.as_bytes())
}

pub(crate) fn info(session: SessionId, path: &str, e: &Entry) -> FileInfo {
    FileInfo {
        id: file_id(session, path),
        session_id: session.uuid(),
        path: path.to_string(),
        name: name_of(path),
        is_directory: e.dir,
        is_readonly: e.readonly,
        size_bytes: e.size as i64,
        created_at: time(e.created_ms),
        updated_at: time(e.updated_ms),
    }
}

/// Why the shard refused a commit, from its reply; `None` when it applied.
fn refusal(value: &Value) -> Option<AgentLoopError> {
    let path = || value["path"].as_str().unwrap_or_default();
    Some(match value["refused"].as_str()? {
        "read_only" => AgentLoopError::tool(format!("file is read-only: {}", path())),
        "conflict" => AgentLoopError::tool(format!("file changed since it was read: {}", path())),
        "not_a_directory" => AgentLoopError::tool(format!("not a directory: {}", path())),
        "quota" => AgentLoopError::tool("the workspace is full"),
        "exists" => AgentLoopError::tool(format!("File already exists at path: {}", path())),
        "missing" => AgentLoopError::tool(format!("Source not found: {}", path())),
        _ => AgentLoopError::tool(
            value["reason"]
                .as_str()
                .unwrap_or("invalid workspace change")
                .to_string(),
        ),
    })
}

/// The path a change writes.
fn change_path(change: &Change) -> &str {
    match change {
        Change::Put { path, .. } => path,
        _ => "",
    }
}

fn root(session: SessionId) -> SessionFile {
    SessionFile {
        id: uuid::Uuid::nil(),
        session_id: session.uuid(),
        path: "/".into(),
        name: "/".into(),
        content: None,
        encoding: "text".into(),
        is_directory: true,
        is_readonly: false,
        size_bytes: 0,
        created_at: time(0),
        updated_at: time(0),
    }
}

impl Inner {
    /// [`read`](Self::read) for a reader of the workspace's entries: an
    /// unloaded list is loaded back first (`files.rs`).
    pub(crate) async fn read_files<T>(
        &self,
        session: SessionId,
        f: impl FnOnce(&SessionState) -> T,
    ) -> Result<T> {
        let shared = self.caught_up(session).await?;
        loop {
            shared.load_files(session).await.map_err(store_err)?;
            let state = shared.state.read();
            match state.sessions.get(&session) {
                // Unloaded again between the load and the lock: load again.
                Some(s) if s.files.unloaded() => continue,
                Some(s) => return Ok(f(s)),
                None => return Err(missing(&state, session)),
            }
        }
    }
}

impl ShardFiles {
    fn store(&self) -> Result<crate::store::Store> {
        match &self.inner.source {
            Source::Node(_) => Ok(self.inner.node()?.shared.store.clone()),
            Source::Remote(remote) => Ok(remote.shared.store.clone()),
        }
    }

    /// Check the current sandbox without loading the workspace or opening
    /// the provider secret. Replacing or deleting that secret revokes access.
    // THREAT[TM-FS-027]: check the live binding even for unexpired grants.
    pub(crate) async fn mount_active(
        &self,
        session: SessionId,
        access: &crate::api_files::MountAccess,
    ) -> Result<bool> {
        use everruns_contracts::session_sandbox::SESSION_SANDBOX_SECRET_NAME;
        self.inner
            .read(session, |state| {
                state.tenant == access.tenant
                    && state
                        .authority
                        .secrets
                        .get(SESSION_SANDBOX_SECRET_NAME)
                        .and_then(|stored| crate::sandbox_mount::stored_binding(stored))
                        == Some(access.binding)
            })
            .await
    }

    pub(crate) async fn entry(&self, session: SessionId, path: &str) -> Result<Option<Entry>> {
        self.inner
            .read_files(session, |s| s.files.entries.get(path).cloned())
            .await
    }

    pub(crate) async fn entries(&self, session: SessionId) -> Result<BTreeMap<String, Entry>> {
        self.inner
            .read_files(session, |s| s.files.entries.clone())
            .await
    }

    /// The session's Memory mounts (`/memory/user`, ...), as its control
    /// plane gave them with its create (`memory.rs`). The control plane
    /// serves their files; the workspace API lists only where they hang.
    pub(crate) async fn memory_mounts(&self, session: SessionId) -> Result<Vec<String>> {
        self.inner
            .read(session, |s| s.platform.memory.clone())
            .await
    }

    /// The workspace's version and entries, read together.
    pub(crate) async fn snapshot(
        &self,
        session: SessionId,
    ) -> Result<(u64, BTreeMap<String, Entry>)> {
        self.inner
            .read_files(session, |s| (s.files.version, s.files.entries.clone()))
            .await
    }

    /// The org `session`'s blobs belong to (`Store::put_blob`).
    pub(crate) async fn owner(&self, session: SessionId) -> Result<Option<String>> {
        self.inner.read(session, |s| s.tenant.clone()).await
    }

    pub(crate) async fn content(
        &self,
        session: SessionId,
        entry: &Entry,
    ) -> Result<Option<String>> {
        match &entry.content {
            Content::None => Ok(None),
            Content::Inline { data } => Ok(Some(data.clone())),
            Content::Blob { sha256 } => {
                let owner = self.owner(session).await?;
                let bytes = self
                    .store()?
                    .get_blob(owner.as_deref(), sha256)
                    .await
                    .map_err(store_err)?;
                String::from_utf8(bytes.to_vec())
                    .map(Some)
                    .map_err(|_| AgentLoopError::store("a workspace blob is not the text it was"))
            }
        }
    }

    pub(crate) async fn file(
        &self,
        session: SessionId,
        path: &str,
        e: &Entry,
    ) -> Result<SessionFile> {
        Ok(SessionFile {
            id: file_id(session, path),
            session_id: session.uuid(),
            path: path.to_string(),
            name: name_of(path),
            content: self.content(session, e).await?,
            encoding: e.encoding.clone(),
            is_directory: e.dir,
            is_readonly: e.readonly,
            size_bytes: e.size as i64,
            created_at: time(e.created_ms),
            updated_at: time(e.updated_ms),
        })
    }

    /// The content as a commit carries it: inline, or stored first.
    pub(crate) async fn stage(&self, session: SessionId, content: &str) -> Result<Content> {
        let owner = self.owner(session).await?;
        self.stage_owned(owner.as_deref(), content.to_string())
            .await
    }

    /// [`stage`](Self::stage) for content the caller gives up, with the
    /// session's owner already read: a batch reads it once.
    async fn stage_owned(&self, owner: Option<&str>, content: String) -> Result<Content> {
        if content.len() <= INLINE_MAX {
            return Ok(Content::Inline { data: content });
        }
        let sha256 = self
            .store()?
            .put_blob(owner, content.into_bytes())
            .await
            .map_err(store_err)?;
        Ok(Content::Blob { sha256 })
    }

    /// Put `files` as a few commits: each [`BATCH_CHANGES`] files or
    /// [`BATCH_INLINE_BYTES`] of inline content is one commit. A commit is
    /// all or nothing, so a refused one is tried again file by file, and
    /// each file gets its own answer.
    async fn put_batch(&self, session: SessionId, files: Vec<(String, String)>) -> Vec<Result<()>> {
        let owner = match self.owner(session).await {
            Ok(owner) => owner,
            Err(error) => {
                let message = error.to_string();
                return files
                    .iter()
                    .map(|_| Err(AgentLoopError::store(message.clone())))
                    .collect();
            }
        };
        let staged: Vec<Result<Change>> = futures::stream::iter(files)
            .map(|(path, content)| {
                let owner = owner.as_deref();
                async move {
                    let size = content.len() as u64;
                    Ok(Change::Put {
                        path: path_of(&path),
                        encoding: "text".to_string(),
                        content: self.stage_owned(owner, content).await?,
                        size,
                        readonly: false,
                        if_absent: false,
                        expected: None,
                    })
                }
            })
            .buffered(STAGE_CONCURRENCY)
            .collect()
            .await;

        let mut results: Vec<Option<Result<()>>> = Vec::with_capacity(staged.len());
        // (index into results, change) of the chunk being filled.
        let mut chunk: Vec<(usize, Change)> = Vec::new();
        let mut chunk_bytes = 0usize;
        for change in staged {
            let index = results.len();
            match change {
                Err(error) => results.push(Some(Err(error))),
                Ok(change) => {
                    results.push(None);
                    let inline = match &change {
                        Change::Put {
                            content: Content::Inline { data },
                            ..
                        } => data.len(),
                        _ => 0,
                    };
                    if !chunk.is_empty()
                        && (chunk.len() >= BATCH_CHANGES
                            || chunk_bytes + inline > BATCH_INLINE_BYTES)
                    {
                        self.commit_chunk(session, std::mem::take(&mut chunk), &mut results)
                            .await;
                        chunk_bytes = 0;
                    }
                    chunk_bytes += inline;
                    chunk.push((index, change));
                }
            }
        }
        if !chunk.is_empty() {
            self.commit_chunk(session, chunk, &mut results).await;
        }
        results
            .into_iter()
            .map(|r| r.unwrap_or_else(|| Err(AgentLoopError::store("a batch write lost a result"))))
            .collect()
    }

    /// Commit one chunk. A refused commit changed nothing and names the
    /// path it refused: that file gets the refusal and the rest are
    /// committed again, so one read-only file does not split the chunk into
    /// single commits. A failure that names no path is tried file by file.
    async fn commit_chunk(
        &self,
        session: SessionId,
        chunk: Vec<(usize, Change)>,
        results: &mut [Option<Result<()>>],
    ) {
        let mut chunk = chunk;
        while !chunk.is_empty() {
            let changes: Vec<Change> = chunk.iter().map(|(_, change)| change.clone()).collect();
            let reply = self.commit_reply(session, changes).await;
            let refused = reply.as_ref().ok().and_then(|value| {
                let error = refusal(value)?;
                let path = value["path"].as_str()?;
                let at = chunk
                    .iter()
                    .position(|(_, change)| change_path(change) == path)?;
                Some((at, error))
            });
            match (reply, refused) {
                (Ok(value), None) if refusal(&value).is_none() => {
                    for (index, _) in chunk {
                        results[index] = Some(Ok(()));
                    }
                    return;
                }
                (Ok(_), Some((at, error))) => {
                    let (index, _) = chunk.remove(at);
                    results[index] = Some(Err(error));
                }
                // The workspace is full: no file of the chunk would fit alone either.
                (Ok(value), None)
                    if matches!(value["refused"].as_str(), Some("quota" | "limit")) =>
                {
                    let message = refusal(&value).map(|e| e.to_string()).unwrap_or_default();
                    for (index, _) in chunk {
                        results[index] = Some(Err(AgentLoopError::tool(message.clone())));
                    }
                    return;
                }
                _ => {
                    for (index, change) in chunk {
                        results[index] = Some(self.commit(session, vec![change]).await.map(|_| ()));
                    }
                    return;
                }
            }
        }
    }

    /// Commit `changes` under this activation's epoch, or as an API write.
    pub(crate) async fn commit(&self, session: SessionId, changes: Vec<Change>) -> Result<Value> {
        let value = self.commit_reply(session, changes).await?;
        match refusal(&value) {
            None => Ok(value),
            Some(error) => Err(error),
        }
    }

    /// The shard's reply to a commit, refusals included: a refused commit
    /// changed nothing, and its reply names the path that was refused.
    async fn commit_reply(&self, session: SessionId, changes: Vec<Change>) -> Result<Value> {
        let fence = if self.fenced {
            Some(
                self.epoch
                    .filter(|(bound, _)| *bound == session)
                    .ok_or_else(|| {
                        actor_lease_lost(session, "workspace write without an active epoch")
                    })?
                    .1,
            )
        } else {
            None
        };
        let response = self
            .inner
            .propose(
                session,
                Command::Files {
                    session,
                    fence,
                    op_id: uuid::Uuid::new_v4().to_string(),
                    changes,
                    now_ms: now_ms(),
                },
            )
            .await?;
        match response {
            Response::Value { value } => Ok(value),
            Response::Fenced => Err(actor_lease_lost(
                session,
                "workspace write after the epoch ended",
            )),
            other => Err(refused(session, other)),
        }
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "one put's fields as the workspace port passes them; a struct for four call sites adds nothing"
    )]
    async fn put(
        &self,
        session: SessionId,
        path: &str,
        content: &str,
        encoding: &str,
        readonly: bool,
        if_absent: bool,
        expected: Option<u64>,
    ) -> Result<Value> {
        let staged = self.stage(session, content).await?;
        self.commit(
            session,
            vec![Change::Put {
                path: path.to_string(),
                encoding: encoding.to_string(),
                content: staged,
                size: content.len() as u64,
                readonly,
                if_absent,
                expected,
            }],
        )
        .await
    }

    pub(crate) async fn written(&self, session: SessionId, path: &str) -> Result<SessionFile> {
        let entry = self
            .entry(session, path)
            .await?
            .ok_or_else(|| AgentLoopError::store(format!("file not found after write: {path}")))?;
        self.file(session, path, &entry).await
    }

    /// Text files to scan, within Everruns' grep limits.
    async fn scan(
        &self,
        session: SessionId,
        path_pattern: Option<&str>,
    ) -> Result<Vec<(String, String)>> {
        if path_pattern.is_some_and(|p| p.len() > PATTERN_MAX) {
            return Err(AgentLoopError::tool(format!(
                "Path pattern too long (max {PATTERN_MAX} characters)"
            )));
        }
        let matcher = path_pattern
            .map(everruns_core::session_path::GrepPathPattern::new)
            .transpose()?;
        let mut total = 0usize;
        let mut files = Vec::new();
        for (path, entry) in self.entries(session).await? {
            if entry.dir || entry.encoding != "text" || entry.size as usize > GREP_FILE_MAX {
                continue;
            }
            if matcher.as_ref().is_some_and(|m| !m.is_match(&path)) {
                continue;
            }
            total += entry.size as usize;
            if total > GREP_TOTAL_MAX {
                return Err(AgentLoopError::tool(format!(
                    "Grep scan exceeds maximum total size of {GREP_TOTAL_MAX} bytes"
                )));
            }
            if let Some(content) = self.content(session, &entry).await? {
                files.push((path, content));
            }
        }
        Ok(files)
    }
}

fn regex_of(pattern: &str) -> Result<regex::Regex> {
    if pattern.len() > PATTERN_MAX {
        return Err(AgentLoopError::tool(format!(
            "Regex pattern too long (max {PATTERN_MAX} characters)"
        )));
    }
    regex::RegexBuilder::new(pattern)
        .size_limit(512 * 1024)
        .build()
        .map_err(|error| AgentLoopError::tool(format!("Invalid regex pattern: {error}")))
}

#[async_trait]
impl SessionFileSystem for ShardFiles {
    fn is_mount_resolver(&self) -> bool {
        false
    }

    async fn read_file(&self, session: SessionId, path: &str) -> Result<Option<SessionFile>> {
        let path = path_of(path);
        if path == "/" {
            return Ok(Some(root(session)));
        }
        match self.entry(session, &path).await? {
            Some(entry) => Ok(Some(self.file(session, &path, &entry).await?)),
            None => Ok(None),
        }
    }

    async fn create_file_if_absent(
        &self,
        session: SessionId,
        path: &str,
        content: &str,
    ) -> Result<bool> {
        let path = path_of(path);
        let reply = self
            .put(session, &path, content, "text", false, true, None)
            .await?;
        Ok(reply["results"][0]["created"] == true)
    }

    async fn write_file(
        &self,
        session: SessionId,
        path: &str,
        content: &str,
        encoding: &str,
    ) -> Result<SessionFile> {
        let path = path_of(path);
        self.put(session, &path, content, encoding, false, false, None)
            .await?;
        self.written(session, &path).await
    }

    async fn write_files(
        &self,
        session: SessionId,
        files: Vec<(String, String)>,
    ) -> Vec<Result<()>> {
        self.put_batch(session, files).await
    }

    async fn write_file_if_content_matches(
        &self,
        session: SessionId,
        path: &str,
        expected_content: &str,
        expected_encoding: &str,
        content: &str,
        encoding: &str,
    ) -> Result<Option<SessionFile>> {
        let path = path_of(path);
        let Some(entry) = self.entry(session, &path).await? else {
            return Ok(None);
        };
        if entry.dir
            || entry.encoding != expected_encoding
            || self.content(session, &entry).await?.as_deref() != Some(expected_content)
        {
            return Ok(None);
        }
        // Compare-and-set on the version read, so a write in between is a
        // conflict here rather than lost.
        match self
            .put(
                session,
                &path,
                content,
                encoding,
                false,
                false,
                Some(entry.version),
            )
            .await
        {
            Ok(_) => Ok(Some(self.written(session, &path).await?)),
            Err(error) if error.to_string().contains("changed since it was read") => Ok(None),
            Err(error) => Err(error),
        }
    }

    async fn delete_file(&self, session: SessionId, path: &str, recursive: bool) -> Result<bool> {
        let path = path_of(path);
        if path == "/" {
            return Ok(false);
        }
        let reply = self
            .commit(session, vec![Change::Delete { path, recursive }])
            .await?;
        Ok(reply["results"][0]["changed"] == true)
    }

    async fn list_directory(&self, session: SessionId, path: &str) -> Result<Vec<FileInfo>> {
        let path = path_of(path);
        let entries = self.entries(session).await?;
        if path != "/" && !entries.get(&path).is_some_and(|e| e.dir) {
            return Ok(Vec::new());
        }
        Ok(entries
            .iter()
            .filter(|(p, _)| FileInfo::parent_path(p).as_deref() == Some(path.as_str()))
            .map(|(p, e)| info(session, p, e))
            .collect())
    }

    async fn list_tree(&self, session: SessionId, path: &str) -> Result<Option<Vec<FileInfo>>> {
        let path = path_of(path);
        let prefix = if path == "/" {
            "/".to_string()
        } else {
            format!("{path}/")
        };
        let entries = self.entries(session).await?;
        Ok(Some(
            entries
                .iter()
                .filter_map(|(p, e)| {
                    let rest = p.strip_prefix(&prefix)?;
                    let mut entry = info(session, p, e);
                    entry.path = rest.to_string();
                    Some(entry)
                })
                .collect(),
        ))
    }

    async fn stat_file(&self, session: SessionId, path: &str) -> Result<Option<FileStat>> {
        let path = path_of(path);
        if path == "/" {
            let root = root(session);
            return Ok(Some(FileStat {
                path: root.path,
                name: root.name,
                is_directory: true,
                is_readonly: false,
                size_bytes: 0,
                created_at: root.created_at,
                updated_at: root.updated_at,
            }));
        }
        Ok(self.entry(session, &path).await?.map(|e| FileStat {
            path: path.clone(),
            name: name_of(&path),
            is_directory: e.dir,
            is_readonly: e.readonly,
            size_bytes: e.size as i64,
            created_at: time(e.created_ms),
            updated_at: time(e.updated_ms),
        }))
    }

    async fn grep_files(
        &self,
        session: SessionId,
        pattern: &str,
        path_pattern: Option<&str>,
    ) -> Result<Vec<GrepMatch>> {
        let regex = regex_of(pattern)?;
        let mut matches = Vec::new();
        for (path, content) in self.scan(session, path_pattern).await? {
            for (index, line) in content.lines().enumerate() {
                if regex.is_match(line) {
                    matches.push(GrepMatch {
                        path: path.clone(),
                        line_number: index + 1,
                        line: line.to_string(),
                    });
                }
            }
        }
        Ok(matches)
    }

    async fn grep_files_with_options(
        &self,
        session: SessionId,
        pattern: &str,
        options: &GrepOptions,
    ) -> Result<GrepSearchResult> {
        let regex = regex_of(pattern)?;
        let files = self.scan(session, options.path_pattern.as_deref()).await?;
        Ok(everruns_core::session_file::build_grep_search_result(
            files, &regex, options,
        ))
    }

    async fn create_directory(&self, session: SessionId, path: &str) -> Result<FileInfo> {
        let path = path_of(path);
        if path == "/" {
            let root = root(session);
            return Ok(FileInfo {
                id: root.id,
                session_id: root.session_id,
                path: root.path,
                name: root.name,
                is_directory: true,
                is_readonly: false,
                size_bytes: 0,
                created_at: root.created_at,
                updated_at: root.updated_at,
            });
        }
        self.commit(session, vec![Change::Mkdir { path: path.clone() }])
            .await?;
        let entry = self
            .entry(session, &path)
            .await?
            .ok_or_else(|| AgentLoopError::store(format!("directory not found: {path}")))?;
        Ok(info(session, &path, &entry))
    }

    async fn seed_initial_file(&self, session: SessionId, file: &InitialFile) -> Result<()> {
        let path = path_of(&file.path);
        self.put(
            session,
            &path,
            &file.content,
            &file.encoding,
            file.is_readonly,
            true,
            None,
        )
        .await
        .map(|_| ())
    }
}

#[expect(
    clippy::expect_used,
    reason = "BACKEND_ID is a constant valid backend id; the workspace test opens a head with it"
)]
fn backend_id() -> WorkspaceBackendId {
    WorkspaceBackendId::new(BACKEND_ID).expect("static backend id is valid")
}

/// A session's workspace has the session's id, and so has its one head.
///
/// Decision: Engine's file tools key a workspace's files by the workspace's
/// id, so each session is its own workspace; one shared workspace for the
/// shard would put every session's files under one key.
fn workspace_of(session: uuid::Uuid) -> WorkspaceId {
    WorkspaceId::from_uuid(session)
}

impl ShardFiles {
    fn descriptor(session: uuid::Uuid) -> WorkspaceDescriptor {
        WorkspaceDescriptor {
            id: workspace_of(session),
            name: format!("session {session}"),
            metadata: BTreeMap::new(),
        }
    }

    /// The session a binding is the workspace of.
    fn check(binding: &WorkspaceBinding) -> std::result::Result<uuid::Uuid, WorkspaceError> {
        let session = binding.head_id.uuid();
        if binding.provider_id != backend_id() || binding.workspace_id != workspace_of(session) {
            return Err(WorkspaceError::BindingMismatch);
        }
        Ok(session)
    }

    fn resource(
        &self,
        binding: WorkspaceBinding,
    ) -> std::result::Result<WorkspaceHeadResource, WorkspaceError> {
        let session = Self::check(&binding)?;
        Ok(WorkspaceHeadResource {
            workspace: Self::descriptor(session),
            head: WorkspaceHeadDescriptor {
                id: binding.head_id,
                name: session.to_string(),
                base: None,
                access: binding.access,
                metadata: BTreeMap::new(),
            },
            binding,
            file_system: Arc::new(self.clone()),
        })
    }
}

#[async_trait]
impl WorkspaceBackend for ShardFiles {
    fn id(&self) -> WorkspaceBackendId {
        backend_id()
    }

    /// `locator` is the session's uuid.
    async fn open_workspace(
        &self,
        locator: &str,
    ) -> std::result::Result<WorkspaceDescriptor, WorkspaceError> {
        let session: uuid::Uuid = locator.parse().map_err(|_| WorkspaceError::NotFound)?;
        Ok(Self::descriptor(session))
    }

    async fn open_workspace_from_binding(
        &self,
        binding: &WorkspaceBinding,
    ) -> std::result::Result<WorkspaceDescriptor, WorkspaceError> {
        Ok(Self::descriptor(Self::check(binding)?))
    }

    async fn create_head(
        &self,
        workspace: &WorkspaceDescriptor,
        request: WorkspaceHeadRequest,
    ) -> std::result::Result<WorkspaceHeadResource, WorkspaceError> {
        let session = workspace.id.uuid();
        if request.base.is_some() || request.name != session.to_string() {
            return Err(WorkspaceError::InvalidRequest(
                "a shard workspace has one head, named by its session, with no base".into(),
            ));
        }
        self.resource(WorkspaceBinding {
            provider_id: backend_id(),
            workspace_id: workspace_of(session),
            head_id: WorkspaceHeadId::from_uuid(session),
            access: request.access,
            payload: Vec::new(),
        })
    }

    async fn reopen_head(
        &self,
        binding: &WorkspaceBinding,
    ) -> std::result::Result<WorkspaceHeadResource, WorkspaceError> {
        self.resource(binding.clone())
    }

    async fn checkpoint(
        &self,
        binding: &WorkspaceBinding,
    ) -> std::result::Result<WorkspaceCheckpoint, WorkspaceError> {
        Self::check(binding)?;
        Ok(WorkspaceCheckpoint {
            revision: binding.head_id.to_string(),
            metadata: BTreeMap::new(),
        })
    }

    async fn status(
        &self,
        binding: &WorkspaceBinding,
    ) -> std::result::Result<WorkspaceHeadStatus, WorkspaceError> {
        Self::check(binding)?;
        Ok(WorkspaceHeadStatus::default())
    }

    async fn diff(
        &self,
        binding: &WorkspaceBinding,
    ) -> std::result::Result<WorkspaceDiff, WorkspaceError> {
        Self::check(binding)?;
        Ok(WorkspaceDiff::default())
    }

    async fn archive(&self, binding: &WorkspaceBinding) -> std::result::Result<(), WorkspaceError> {
        Self::check(binding)?;
        Err(WorkspaceError::InvalidRequest(
            "a shard workspace lives as long as its session".into(),
        ))
    }

    async fn destroy(&self, binding: &WorkspaceBinding) -> std::result::Result<(), WorkspaceError> {
        Self::check(binding)?;
        Err(WorkspaceError::InvalidRequest(
            "a shard workspace lives as long as its session".into(),
        ))
    }
}

#[async_trait]
impl EnvironmentFactory for ShardFiles {
    async fn open(&self, session: SessionId) -> Result<Environment> {
        self.environment(session, None).await
    }

    async fn open_for_epoch(&self, session: SessionId, fence: u64) -> Result<Environment> {
        self.environment(session, Some(fence)).await
    }
}

impl ShardFiles {
    async fn environment(&self, session: SessionId, fence: Option<u64>) -> Result<Environment> {
        let workspace_error = |error: WorkspaceError| AgentLoopError::store(error.to_string());
        let backend: Arc<dyn WorkspaceBackend> = Arc::new(match fence {
            Some(fence) => self.clone().for_epoch(session, fence),
            None => self.clone(),
        });
        let head = Workspace::open(backend, &session.uuid().to_string())
            .await
            .map_err(workspace_error)?
            .head(session.uuid().to_string())
            .create()
            .await
            .map_err(workspace_error)?;
        Environment::builder()
            .workspace(head)
            .build()
            .map_err(|error| AgentLoopError::config(error.to_string()))
    }
}
