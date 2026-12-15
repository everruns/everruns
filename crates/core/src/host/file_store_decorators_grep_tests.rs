#![allow(clippy::unwrap_used, clippy::expect_used)]
use super::*;

struct RecordingGrep {
    session: SessionId,
    options: GrepOptions,
}

#[async_trait]
impl SessionFileSystem for RecordingGrep {
    fn is_mount_resolver(&self) -> bool {
        false
    }
    async fn read_file(&self, _: SessionId, _: &str) -> Result<Option<SessionFile>> {
        unreachable!()
    }
    async fn write_file(&self, _: SessionId, _: &str, _: &str, _: &str) -> Result<SessionFile> {
        unreachable!()
    }
    async fn delete_file(&self, _: SessionId, _: &str, _: bool) -> Result<bool> {
        unreachable!()
    }
    async fn list_directory(&self, _: SessionId, _: &str) -> Result<Vec<FileInfo>> {
        unreachable!()
    }
    async fn stat_file(&self, _: SessionId, _: &str) -> Result<Option<FileStat>> {
        unreachable!()
    }
    async fn grep_files(&self, _: SessionId, _: &str, _: Option<&str>) -> Result<Vec<GrepMatch>> {
        panic!("options must not fall back to legacy grep")
    }
    async fn create_directory(&self, _: SessionId, _: &str) -> Result<FileInfo> {
        unreachable!()
    }
    async fn grep_files_with_options(
        &self,
        session: SessionId,
        pattern: &str,
        options: &GrepOptions,
    ) -> Result<GrepSearchResult> {
        assert_eq!(session, self.session);
        assert_eq!(options, &self.options);
        if pattern == "refuse" {
            return Err(AgentLoopError::tool("inner refusal unchanged"));
        }
        assert_eq!(pattern, "sentinel|error");
        Ok(sentinel_result())
    }
}

fn sentinel_result() -> GrepSearchResult {
    GrepSearchResult {
        matches: vec![GrepMatch {
            path: "/.git/config".into(),
            line_number: 7,
            line: "sentinel".into(),
        }],
        blocks: Vec::new(),
        total_matches: 23,
        returned_matches: 1,
        bytes_returned: 79,
        bytes_total: 91,
        next_offset: Some(4),
        byte_truncated: true,
    }
}

#[tokio::test]
async fn write_blocklist_forwards_every_grep_option_result_and_error_unchanged() {
    let session = SessionId::from_seed(783);
    let options = GrepOptions {
        path_pattern: Some("/.git/**".into()),
        before_context: 2,
        after_context: 3,
        offset: 3,
        limit: 4,
        max_bytes: 1234,
    };
    let store = WriteBlocklistFileStore::new(Arc::new(RecordingGrep {
        session,
        options: options.clone(),
    }));
    let actual = store
        .grep_files_with_options(session, "sentinel|error", &options)
        .await
        .unwrap();
    assert_eq!(
        serde_json::to_value(actual).unwrap(),
        serde_json::to_value(sentinel_result()).unwrap()
    );
    let error = store
        .grep_files_with_options(session, "refuse", &options)
        .await
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        AgentLoopError::tool("inner refusal unchanged").to_string()
    );
}
