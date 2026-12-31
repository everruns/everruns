//! A session-scoped MCP file mount; roots and server identities are declared
//! by a controller, with the ordinary egress/session-token boundary.
use async_trait::async_trait;
use everruns_contracts::error::{AgentLoopError, Result};
use everruns_contracts::runtime::mcp_extensions::files_method;
use everruns_contracts::runtime::memory::{
    MemoryCardProjection, MemoryStoreKey, MemoryStoreSummary,
};
use everruns_contracts::typed_id::SessionId;
use everruns_core::session_file::{FileInfo, FileStat, GrepMatch, SessionFile};
use everruns_core::session_files::SessionFileSystem;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
/// One Memory mount of one session, in the control plane.
pub(crate) struct McpFiles {
    /// The control plane's files server, with a session token.
    server: crate::mcp::ControllerServer,
    session: SessionId,
    /// Where it hangs (`/memory/user`).
    mount: String,
    /// Knowledge: every change is refused here, before any call.
    read_only: bool,
    grep: bool,
    card: tokio::sync::Mutex<Option<(String, MemoryStoreSummary)>>,
}

impl McpFiles {
    pub(crate) fn new(
        server: crate::mcp::ControllerServer,
        session: SessionId,
        mount: String,
        read_only: bool,
    ) -> Self {
        Self {
            server,
            session,
            mount,
            read_only,
            grep: false,
            card: Default::default(),
        }
    }
    pub(crate) fn with_grep(mut self) -> Self {
        self.grep = true;
        self
    }

    /// The control plane's path for `path` inside this mount.
    fn outer(&self, path: &str) -> String {
        let path = path.trim_end_matches('/');
        if path.is_empty() {
            self.mount.clone()
        } else if path.starts_with('/') {
            format!("{}{path}", self.mount)
        } else {
            format!("{}/{path}", self.mount)
        }
    }

    /// `path` from the control plane, as this mount's own.
    fn inner(&self, path: &mut String) {
        if *path == self.mount {
            *path = "/".into();
        } else if let Some(rest) = path
            .strip_prefix(&self.mount)
            .filter(|rest| rest.starts_with('/'))
        {
            *path = rest.to_owned();
        }
    }

    /// Run `op` on `path` with `args`; the answer as `T`.
    async fn call<T: DeserializeOwned>(
        &self,
        session: SessionId,
        op: &str,
        path: &str,
        args: Value,
    ) -> Result<T> {
        if session != self.session {
            return Err(AgentLoopError::tool(
                "a session's tools reach only its own mounted files",
            ));
        }
        if self.read_only && !matches!(op, "read" | "list" | "stat" | "grep") {
            return Err(AgentLoopError::tool(format!("{} is read only", self.mount)));
        }
        let mut params = json!({ "path": self.outer(path) });
        if let (Some(params), Value::Object(args)) = (params.as_object_mut(), args) {
            params.extend(args);
        }
        let answer = self
            .server
            .client
            .files(&self.server.connection, &files_method(op), params)
            .await
            .map_err(|error| AgentLoopError::tool(error.to_string()))?;
        serde_json::from_value(answer).map_err(|error| AgentLoopError::store(error.to_string()))
    }

    fn file(&self, mut file: SessionFile) -> SessionFile {
        self.inner(&mut file.path);
        file
    }

    fn info(&self, mut info: FileInfo) -> FileInfo {
        self.inner(&mut info.path);
        info
    }
}

#[async_trait]
impl SessionFileSystem for McpFiles {
    fn is_mount_resolver(&self) -> bool {
        false
    }

    async fn read_file(&self, session: SessionId, path: &str) -> Result<Option<SessionFile>> {
        let file: Option<SessionFile> = self.call(session, "read", path, json!({})).await?;
        Ok(file.map(|file| self.file(file)))
    }

    async fn create_file_if_absent(
        &self,
        session: SessionId,
        path: &str,
        content: &str,
    ) -> Result<bool> {
        self.call(
            session,
            "create_if_absent",
            path,
            json!({ "content": content }),
        )
        .await
    }

    async fn write_file(
        &self,
        session: SessionId,
        path: &str,
        content: &str,
        encoding: &str,
    ) -> Result<SessionFile> {
        let file: SessionFile = self
            .call(
                session,
                "write",
                path,
                json!({ "content": content, "encoding": encoding }),
            )
            .await?;
        Ok(self.file(file))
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
        let file: Option<SessionFile> = self
            .call(
                session,
                "write_if_matches",
                path,
                json!({
                    "expected_content": expected_content,
                    "expected_encoding": expected_encoding,
                    "content": content,
                    "encoding": encoding,
                }),
            )
            .await?;
        Ok(file.map(|file| self.file(file)))
    }

    async fn delete_file(&self, session: SessionId, path: &str, recursive: bool) -> Result<bool> {
        self.call(session, "delete", path, json!({ "recursive": recursive }))
            .await
    }

    async fn list_directory(&self, session: SessionId, path: &str) -> Result<Vec<FileInfo>> {
        let entries: Vec<FileInfo> = self.call(session, "list", path, json!({})).await?;
        Ok(entries.into_iter().map(|info| self.info(info)).collect())
    }

    async fn memory_card_store(
        &self,
        session: SessionId,
        path: &str,
    ) -> Result<Option<MemoryStoreSummary>> {
        let Some(key) = self
            .mount
            .strip_prefix("/memory/")
            .and_then(|name| MemoryStoreKey::parse(name).ok())
        else {
            return Ok(None);
        };
        if path != "/" || key.mount_path() != self.mount {
            return Ok(None);
        }
        if session != self.session {
            return Err(AgentLoopError::tool(
                "a session's tools reach only its own mounted files",
            ));
        }
        // Only a fresh, authenticated controller response can reuse the
        // projection. A refused or failed call clears it, including when
        // a speaker or session binding has changed.
        let mut cached = self.card.lock().await;
        let revision = cached.as_ref().map(|(revision, _)| revision.clone());
        let result = self
            .server
            .client
            .files(
                &self.server.connection,
                &files_method("memory_card"),
                json!({"path": self.mount, "revision": revision}),
            )
            .await;
        let value = match result {
            Ok(value) => value,
            Err(error) => {
                *cached = None;
                if error.chain().any(|cause| {
                    cause
                        .downcast_ref::<everruns_core::mcp::http::McpRpcError>()
                        .is_some_and(|rpc| rpc.code == -32601)
                }) {
                    // Mixed-version deployment: an old controller uses the portable path.
                    return Ok(None);
                }
                return Err(AgentLoopError::tool(error.to_string()));
            }
        };
        let projection: MemoryCardProjection = match serde_json::from_value(value) {
            Ok(projection) => projection,
            Err(error) => {
                *cached = None;
                return Err(AgentLoopError::store(error.to_string()));
            }
        };
        if let Some(summary) = projection.summary {
            if summary.store == key {
                *cached = Some((projection.revision, summary.clone()));
                return Ok(Some(summary));
            }
        } else if let Some((revision, summary)) = cached.as_ref()
            && *revision == projection.revision
            && summary.store == key
        {
            return Ok(Some(summary.clone()));
        }
        *cached = None;
        Err(AgentLoopError::store("invalid memory card projection"))
    }

    async fn stat_file(&self, session: SessionId, path: &str) -> Result<Option<FileStat>> {
        let stat: Option<FileStat> = self.call(session, "stat", path, json!({})).await?;
        Ok(stat.map(|mut stat| {
            self.inner(&mut stat.path);
            stat
        }))
    }

    async fn grep_files(
        &self,
        session: SessionId,
        pattern: &str,
        path_pattern: Option<&str>,
    ) -> Result<Vec<GrepMatch>> {
        if !self.grep {
            return Ok(Vec::new());
        }
        let mut matches: Vec<GrepMatch> = self
            .call(
                session,
                "grep",
                "/",
                json!({"pattern":pattern,"path_pattern":path_pattern}),
            )
            .await?;
        for matched in &mut matches {
            self.inner(&mut matched.path);
        }
        Ok(matches)
    }

    async fn create_directory(&self, session: SessionId, path: &str) -> Result<FileInfo> {
        let info: FileInfo = self.call(session, "mkdir", path, json!({})).await?;
        Ok(self.info(info))
    }
}
