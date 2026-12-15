//! Read-only virtual trees shared by local mounts and injected file servers.
use crate::capability_types::VirtualFileTree;
use crate::session_file::{FileInfo, FileStat, GrepMatch, SessionFile};
use crate::session_files::SessionFileSystem;
use async_trait::async_trait;
use everruns_contracts::error::{AgentLoopError, Result};
use everruns_contracts::typed_id::SessionId;
use std::sync::Arc;
const GREP_FILE_MAX: usize = 512 * 1024;
const PATTERN_MAX: usize = 1000;
/// A shared, read-only tree of files, keyed by its full paths (`/docs/...`).
pub struct TreeFiles {
    tree: Arc<VirtualFileTree>,
}

fn epoch() -> chrono::DateTime<chrono::Utc> {
    chrono::DateTime::UNIX_EPOCH
}

fn read_only(path: &str) -> AgentLoopError {
    AgentLoopError::tool(format!("{path} is read-only"))
}

impl TreeFiles {
    pub fn new(tree: Arc<VirtualFileTree>) -> Self {
        Self { tree }
    }

    fn key(path: &str) -> String {
        let path = path.trim_end_matches('/');
        if path.is_empty() {
            "/".into()
        } else {
            path.to_owned()
        }
    }

    fn info(&self, session: SessionId, path: &str, is_directory: bool, size: usize) -> FileInfo {
        FileInfo {
            id: uuid::Uuid::new_v5(&uuid::Uuid::NAMESPACE_URL, path.as_bytes()),
            session_id: session.uuid(),
            path: path.to_owned(),
            name: FileInfo::name_from_path(path),
            is_directory,
            is_readonly: true,
            size_bytes: size as i64,
            created_at: epoch(),
            updated_at: epoch(),
        }
    }
}

#[async_trait]
impl SessionFileSystem for TreeFiles {
    fn is_mount_resolver(&self) -> bool {
        false
    }

    async fn read_file(&self, session: SessionId, path: &str) -> Result<Option<SessionFile>> {
        let key = Self::key(path);
        Ok(self.tree.get(&key).map(|file| SessionFile {
            id: uuid::Uuid::new_v5(&uuid::Uuid::NAMESPACE_URL, key.as_bytes()),
            session_id: session.uuid(),
            name: FileInfo::name_from_path(&key),
            content: (!file.is_directory)
                .then(|| String::from_utf8_lossy(&file.content).into_owned()),
            encoding: "text".into(),
            is_directory: file.is_directory,
            is_readonly: true,
            size_bytes: file.content.len() as i64,
            created_at: epoch(),
            updated_at: epoch(),
            path: key,
        }))
    }

    async fn create_file_if_absent(&self, _: SessionId, path: &str, _: &str) -> Result<bool> {
        Err(read_only(path))
    }

    async fn write_file(&self, _: SessionId, path: &str, _: &str, _: &str) -> Result<SessionFile> {
        Err(read_only(path))
    }

    async fn write_file_if_content_matches(
        &self,
        _: SessionId,
        path: &str,
        _: &str,
        _: &str,
        _: &str,
        _: &str,
    ) -> Result<Option<SessionFile>> {
        Err(read_only(path))
    }

    async fn delete_file(&self, _: SessionId, path: &str, _: bool) -> Result<bool> {
        Err(read_only(path))
    }

    async fn list_directory(&self, session: SessionId, path: &str) -> Result<Vec<FileInfo>> {
        let mut entries: Vec<FileInfo> = self
            .tree
            .list_directory(&Self::key(path))
            .into_iter()
            .map(|(path, file)| self.info(session, &path, file.is_directory, file.content.len()))
            .collect();
        entries.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(entries)
    }

    async fn stat_file(&self, _: SessionId, path: &str) -> Result<Option<FileStat>> {
        let key = Self::key(path);
        Ok(self.tree.get(&key).map(|file| FileStat {
            name: FileInfo::name_from_path(&key),
            is_directory: file.is_directory,
            is_readonly: true,
            size_bytes: file.content.len() as i64,
            created_at: epoch(),
            updated_at: epoch(),
            path: key,
        }))
    }

    async fn grep_files(
        &self,
        _: SessionId,
        pattern: &str,
        path_pattern: Option<&str>,
    ) -> Result<Vec<GrepMatch>> {
        if pattern.len() > PATTERN_MAX || path_pattern.is_some_and(|p| p.len() > PATTERN_MAX) {
            return Err(AgentLoopError::tool(format!(
                "Pattern too long (max {PATTERN_MAX} characters)"
            )));
        }
        let regex = regex::Regex::new(pattern)
            .map_err(|error| AgentLoopError::tool(format!("Invalid regex pattern: {error}")))?;
        let matcher = path_pattern
            .map(crate::session_path::GrepPathPattern::new)
            .transpose()?;
        let mut files: Vec<(&str, &[u8])> = self
            .tree
            .all_files()
            .filter(|(path, file)| {
                file.content.len() <= GREP_FILE_MAX
                    && matcher.as_ref().is_none_or(|m| m.is_match(path))
            })
            .map(|(path, file)| (path, file.content.as_slice()))
            .collect();
        files.sort_by_key(|(path, _)| *path);
        let mut matches = Vec::new();
        for (path, content) in files {
            let Ok(text) = std::str::from_utf8(content) else {
                continue;
            };
            for (index, line) in text.lines().enumerate() {
                if regex.is_match(line) {
                    matches.push(GrepMatch {
                        path: path.to_owned(),
                        line_number: index + 1,
                        line: line.to_owned(),
                    });
                }
            }
        }
        Ok(matches)
    }

    async fn create_directory(&self, _: SessionId, path: &str) -> Result<FileInfo> {
        Err(read_only(path))
    }
}
