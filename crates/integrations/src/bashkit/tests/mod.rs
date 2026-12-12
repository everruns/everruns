mod listing;
mod rename;
use super::*;
use crate::bashkit::session_file::FileInfo;
use crate::bashkit::typed_id::SessionId;
use crate::bashkit::{FileStat, GrepMatch};
use everruns_contracts::runtime::session_files::SessionFileSystem;
use std::collections::HashMap;
use std::sync::Mutex;

// ========================================================================
// MockFileStore for testing
// ========================================================================

/// In-memory file store for testing
struct MockFileStore {
    files: Mutex<HashMap<(SessionId, String), (String, String)>>, // (content, encoding)
    directories: Mutex<HashMap<(SessionId, String), bool>>,
    stat_calls: AtomicUsize,
    list_calls: AtomicUsize,
    tree_calls: AtomicUsize,
}

impl MockFileStore {
    fn new() -> Self {
        Self {
            files: Mutex::new(HashMap::new()),
            directories: Mutex::new(HashMap::new()),
            stat_calls: AtomicUsize::new(0),
            list_calls: AtomicUsize::new(0),
            tree_calls: AtomicUsize::new(0),
        }
    }

    fn normalize_path(path: &str) -> String {
        let mut normalized = path.trim().to_string();
        if !normalized.starts_with('/') {
            normalized = format!("/{}", normalized);
        }
        if normalized.len() > 1 && normalized.ends_with('/') {
            normalized.pop();
        }
        normalized
    }
}

#[async_trait]
impl SessionFileSystem for MockFileStore {
    async fn rename_directory(
        &self,
        session: SessionId,
        from: &str,
        to: &str,
    ) -> everruns_contracts::error::Result<()> {
        rename::move_directory(self, session, from, to)
    }
    fn is_mount_resolver(&self) -> bool {
        false
    }

    async fn read_file(
        &self,
        session_id: SessionId,
        path: &str,
    ) -> everruns_contracts::error::Result<Option<SessionFile>> {
        let path = Self::normalize_path(path);
        let files = self.files.lock().unwrap();
        if let Some((content, encoding)) = files.get(&(session_id, path.clone())) {
            Ok(Some(SessionFile {
                id: uuid::Uuid::new_v4(),
                session_id: session_id.into(),
                path: path.clone(),
                name: path.split('/').next_back().unwrap_or("").to_string(),
                is_directory: false,
                is_readonly: false,
                content: Some(content.clone()),
                encoding: encoding.clone(),
                size_bytes: content.len() as i64,
                created_at: chrono::Utc::now(),
                updated_at: chrono::Utc::now(),
            }))
        } else {
            Ok(None)
        }
    }

    async fn write_file(
        &self,
        session_id: SessionId,
        path: &str,
        content: &str,
        encoding: &str,
    ) -> everruns_contracts::error::Result<SessionFile> {
        let path = Self::normalize_path(path);
        let mut files = self.files.lock().unwrap();
        files.insert(
            (session_id, path.clone()),
            (content.to_string(), encoding.to_string()),
        );
        Ok(SessionFile {
            id: uuid::Uuid::new_v4(),
            session_id: session_id.into(),
            path: path.clone(),
            name: path.split('/').next_back().unwrap_or("").to_string(),
            is_directory: false,
            is_readonly: false,
            content: Some(content.to_string()),
            encoding: encoding.to_string(),
            size_bytes: content.len() as i64,
            created_at: chrono::Utc::now(),
            updated_at: chrono::Utc::now(),
        })
    }

    async fn delete_file(
        &self,
        session_id: SessionId,
        path: &str,
        _recursive: bool,
    ) -> everruns_contracts::error::Result<bool> {
        let path = Self::normalize_path(path);
        let mut files = self.files.lock().unwrap();
        Ok(files.remove(&(session_id, path)).is_some())
    }

    async fn list_directory(
        &self,
        session_id: SessionId,
        path: &str,
    ) -> everruns_contracts::error::Result<Vec<FileInfo>> {
        self.list_calls.fetch_add(1, Ordering::Relaxed);
        let path = Self::normalize_path(path);
        let files = self.files.lock().unwrap();
        let dirs = self.directories.lock().unwrap();
        let mut entries = Vec::new();

        // Root directory always exists
        let is_root = path == "/";

        for ((sid, file_path), (content, _)) in files.iter() {
            if *sid != session_id {
                continue;
            }

            // Check if file is directly under this path
            let parent = if let Some(idx) = file_path.rfind('/') {
                if idx == 0 {
                    "/".to_string()
                } else {
                    file_path[..idx].to_string()
                }
            } else {
                "/".to_string()
            };

            if parent == path {
                entries.push(FileInfo {
                    id: uuid::Uuid::new_v4(),
                    session_id: session_id.into(),
                    path: file_path.clone(),
                    name: file_path.split('/').next_back().unwrap_or("").to_string(),
                    is_directory: false,
                    is_readonly: false,
                    size_bytes: content.len() as i64,
                    created_at: chrono::Utc::now(),
                    updated_at: chrono::Utc::now(),
                });
            }
        }

        // Subdirectory entries. Production lists directory rows alongside file rows,
        // so recursive walks (`find`, `grep -r`) can descend. Cover both explicitly
        // created directories and ones implied by a nested file path.
        let prefix = if is_root {
            "/".to_string()
        } else {
            format!("{path}/")
        };
        let mut child_dirs: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
        let descendant_paths = files
            .keys()
            .chain(dirs.keys())
            .filter(|(sid, _)| *sid == session_id)
            .map(|(_, p)| p);
        for candidate in descendant_paths {
            if let Some(rest) = candidate.strip_prefix(&prefix)
                && let Some(name) = rest.split('/').next()
                && rest.contains('/')
                && !name.is_empty()
            {
                child_dirs.insert(name.to_string());
            }
        }
        for name in child_dirs {
            entries.push(FileInfo {
                id: uuid::Uuid::new_v4(),
                session_id: session_id.into(),
                path: format!("{prefix}{name}"),
                name,
                is_directory: true,
                is_readonly: false,
                size_bytes: 0,
                created_at: chrono::Utc::now(),
                updated_at: chrono::Utc::now(),
            });
        }

        // Match the command transport: missing and empty directories both
        // have empty listings, so callers must use metadata for existence.
        Ok(entries)
    }

    async fn list_tree(
        &self,
        session_id: SessionId,
        path: &str,
    ) -> everruns_contracts::error::Result<Option<Vec<FileInfo>>> {
        Ok(Some(listing::mock_tree(self, session_id, path)))
    }

    async fn stat_file(
        &self,
        session_id: SessionId,
        path: &str,
    ) -> everruns_contracts::error::Result<Option<FileStat>> {
        self.stat_calls.fetch_add(1, Ordering::Relaxed);
        let path = Self::normalize_path(path);
        let files = self.files.lock().unwrap();
        if let Some((content, _)) = files.get(&(session_id, path.clone())) {
            Ok(Some(FileStat {
                path: path.clone(),
                name: path.split('/').next_back().unwrap_or("").to_string(),
                is_directory: false,
                is_readonly: false,
                size_bytes: content.len() as i64,
                created_at: chrono::Utc::now(),
                updated_at: chrono::Utc::now(),
            }))
        } else if self
            .directories
            .lock()
            .unwrap()
            .contains_key(&(session_id, path.clone()))
        {
            Ok(Some(FileStat {
                path: path.clone(),
                name: path.split('/').next_back().unwrap_or("").to_string(),
                is_directory: true,
                is_readonly: false,
                size_bytes: 0,
                created_at: chrono::Utc::now(),
                updated_at: chrono::Utc::now(),
            }))
        } else {
            Ok(None)
        }
    }

    async fn grep_files(
        &self,
        session_id: SessionId,
        pattern: &str,
        path_pattern: Option<&str>,
    ) -> everruns_contracts::error::Result<Vec<GrepMatch>> {
        let regex =
            regex::Regex::new(pattern).map_err(|e| anyhow::anyhow!("invalid pattern: {}", e))?;
        let files = self.files.lock().unwrap();
        let mut matches = Vec::new();
        for ((sid, file_path), (content, _)) in files.iter() {
            if *sid != session_id {
                continue;
            }
            if let Some(pp) = path_pattern
                && !file_path.starts_with(pp)
            {
                continue;
            }
            let decoded = SessionFile::decode_content(content, "utf-8")
                .unwrap_or_else(|_| content.as_bytes().to_vec());
            let text = String::from_utf8_lossy(&decoded);
            for (i, line) in text.lines().enumerate() {
                if regex.is_match(line) {
                    matches.push(GrepMatch {
                        path: file_path.clone(),
                        line_number: i + 1,
                        line: line.to_string(),
                    });
                }
            }
        }
        matches.sort_by(|a, b| a.path.cmp(&b.path).then(a.line_number.cmp(&b.line_number)));
        Ok(matches)
    }

    async fn create_directory(
        &self,
        session_id: SessionId,
        path: &str,
    ) -> everruns_contracts::error::Result<FileInfo> {
        let path = Self::normalize_path(path);
        let mut dirs = self.directories.lock().unwrap();
        dirs.insert((session_id, path.clone()), true);
        Ok(FileInfo {
            id: uuid::Uuid::new_v4(),
            session_id: session_id.into(),
            path: path.clone(),
            name: path.split('/').next_back().unwrap_or("").to_string(),
            is_directory: true,
            is_readonly: false,
            size_bytes: 0,
            created_at: chrono::Utc::now(),
            updated_at: chrono::Utc::now(),
        })
    }
}

// ========================================================================
// Capability metadata tests
// ========================================================================

// ========================================================================
// Path resolution (delegated to the store / MountFs)
// ========================================================================

// The adapter no longer parses paths itself (EVE-660): it hands them to the
// store, which is a `MountFs` in production. These confirm the delegation, so
// the shell shares the file tools' namespace — `/workspace` is the cwd view,
// and the root mount makes any path addressable. Resolution edge cases live
// in `mount_fs::tests`.
fn mount_adapter() -> SessionFileSystemAdapter {
    let store = crate::bashkit::mount_fs::MountFs::wrap(Arc::new(MockFileStore::new()));
    SessionFileSystemAdapter::new(SessionId::new(), store)
}

#[tokio::test]
async fn adapter_maps_workspace_alias_to_backend_root() {
    let adapter = mount_adapter();
    adapter
        .write_file(Path::new("/workspace/file.txt"), b"hi")
        .await
        .unwrap();
    // The same file is visible via the `/workspace` alias and the
    // backend-native path — one namespace.
    assert_eq!(
        adapter
            .read_file(Path::new("/workspace/file.txt"))
            .await
            .unwrap(),
        b"hi"
    );
    assert_eq!(
        adapter.read_file(Path::new("/file.txt")).await.unwrap(),
        b"hi"
    );
}

#[tokio::test]
async fn adapter_addresses_any_path_from_root() {
    // The old adapter rejected paths outside `/workspace`; with the root
    // mount they resolve into the backend instead (write anywhere from root,
    // still contained by the backend).
    let adapter = mount_adapter();
    adapter
        .write_file(Path::new("/tmp/file.txt"), b"x")
        .await
        .unwrap();
    assert_eq!(
        adapter.read_file(Path::new("/tmp/file.txt")).await.unwrap(),
        b"x"
    );
}

// ========================================================================
// Tool error handling tests
// ========================================================================

#[tokio::test]
async fn test_bash_without_context() {
    let tool = BashTool::default();
    let result = tool.execute(json!({"commands": "echo hello"})).await;

    if let ToolExecutionResult::ToolError(msg) = result {
        assert!(msg.contains("requires context"));
    } else {
        panic!("Expected tool error");
    }
}

#[tokio::test]
async fn test_bash_missing_command() {
    let tool = BashTool::default();
    let context = ToolContext::new(SessionId::new());

    let result = tool.execute_with_context(json!({}), &context).await;

    if let ToolExecutionResult::ToolError(msg) = result {
        assert!(msg.contains("Missing required parameter"));
    } else {
        panic!("Expected tool error for missing command");
    }
}

#[tokio::test]
async fn test_bash_no_file_store() {
    let tool = BashTool::default();
    let context = ToolContext::new(SessionId::new());

    let result = tool
        .execute_with_context(json!({"commands": "echo hello"}), &context)
        .await;

    if let ToolExecutionResult::ToolError(msg) = result {
        assert!(msg.contains("not available"));
    } else {
        panic!("Expected tool error for missing file store");
    }
}

// ========================================================================
// Bash execution tests with MockFileStore
// ========================================================================

pub(crate) fn create_context_with_mock_store() -> (ToolContext, SessionId) {
    let session_id = SessionId::new();
    // Wrap in MountFs exactly as production does, so the shell resolves
    // `/workspace` and the root mount through the same path it uses live.
    let store = crate::bashkit::mount_fs::MountFs::wrap(Arc::new(MockFileStore::new()));
    let mut context = ToolContext::new(session_id);
    context.file_store = Some(store);
    (context, session_id)
}

// ========================================================================
// The forwarded `everruns` builtin
// ========================================================================

/// Stands in for the `platform` capability's `execute`: a tool that accepts
/// a script and declares a CLI spelling. It records what the shell sent.
#[derive(Default)]
struct SpelledTool {
    received: Arc<std::sync::Mutex<Vec<String>>>,
    fail_with: Option<String>,
}

#[async_trait]
impl everruns_contracts::runtime::tools::Tool for SpelledTool {
    fn name(&self) -> &str {
        "execute"
    }
    fn description(&self) -> &str {
        "Run a script against the command catalog."
    }
    fn parameters_schema(&self) -> Value {
        json!({"type": "object", "properties": {"commands": {"type": "string"}}})
    }
    async fn execute(&self, _arguments: Value) -> ToolExecutionResult {
        ToolExecutionResult::ToolError("requires context".to_string())
    }
    async fn execute_with_context(
        &self,
        arguments: Value,
        _context: &ToolContext,
    ) -> ToolExecutionResult {
        let line = arguments["commands"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        self.received.lock().unwrap().push(line.clone());
        match &self.fail_with {
            Some(message) => ToolExecutionResult::ToolError(message.clone()),
            None => ToolExecutionResult::Success(Value::String(format!("ran: {line}"))),
        }
    }
    fn cli_spelling(&self) -> Option<everruns_contracts::runtime::tools::CliSpelling> {
        Some(everruns_contracts::runtime::tools::CliSpelling::new(
            "everruns", "commands",
        ))
    }
}

fn context_with_spelled_tool(
    fail_with: Option<String>,
) -> (ToolContext, Arc<std::sync::Mutex<Vec<String>>>) {
    let (mut context, _) = create_context_with_mock_store();
    // ActAtom supplies this identity: the outer call owns its nested approval report.
    context.tool_call_id = Some(format!("call_cli_{}", uuid::Uuid::new_v4().simple()));
    let received = Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut registry = everruns_contracts::runtime::tools::ToolRegistry::new();
    registry.register(SpelledTool {
        received: received.clone(),
        fail_with,
    });
    context.tool_registry = Some(Arc::new(registry));
    context.nested_tool_policy = Some(Arc::new(forwarding_policy::Policy::default()));
    (context, received)
}

/// The point: `everruns` is a command in the same shell as `cat` and `jq`,
/// so its output composes with the rest of the namespace.
#[tokio::test]
async fn everruns_is_a_builtin_when_the_session_has_the_tool() {
    let (context, received) = context_with_spelled_tool(None);
    let tool = BashTool::default();

    let result = tool
        .execute_with_context(
            json!({"commands": "everruns agents list --limit 2"}),
            &context,
        )
        .await;

    let ToolExecutionResult::Success(output) = result else {
        panic!("expected success, got {result:?}");
    };
    assert_eq!(output["exit_code"], 0);
    assert_eq!(output["stdout"], "ran: everruns agents list --limit 2\n");
    assert_eq!(
        received.lock().unwrap().as_slice(),
        ["everruns agents list --limit 2"]
    );
}

/// A harness that withholds the capability withholds the command: the
/// builtin is installed from the session's own tool registry, so the shell
/// re-spells a surface rather than widening one.
#[tokio::test]
async fn everruns_is_absent_when_the_session_lacks_the_tool() {
    let (context, _) = create_context_with_mock_store();
    let tool = BashTool::default();

    let result = tool
        .execute_with_context(json!({"commands": "everruns agents list"}), &context)
        .await;

    let ToolExecutionResult::Success(output) = result else {
        panic!("expected the shell to run and report a missing command, got {result:?}");
    };
    assert_ne!(output["exit_code"], 0);
    assert!(
        !output["stderr"]
            .as_str()
            .unwrap_or_default()
            .contains("ran:"),
        "the command must not resolve: {output:?}"
    );
}

/// Output is stdout, so it pipes. This is what the catalog's own bash
/// cannot do: there, the script and the shell are the same interpreter.
#[tokio::test]
async fn forwarded_output_composes_with_the_rest_of_the_shell() {
    let (context, _) = context_with_spelled_tool(None);
    let tool = BashTool::default();

    let result = tool
        .execute_with_context(
            json!({"commands": "everruns agents list > /workspace/out.txt; wc -l < /workspace/out.txt"}),
            &context,
        )
        .await;

    let ToolExecutionResult::Success(output) = result else {
        panic!("expected success, got {result:?}");
    };
    assert_eq!(output["exit_code"], 0);
    assert_eq!(output["stdout"].as_str().unwrap_or_default().trim(), "1");
}

/// An argument the model built from tool output can carry shell syntax. It
/// is re-quoted for the far side, so it arrives as one literal value.
#[tokio::test]
async fn a_value_carrying_shell_syntax_arrives_as_data() {
    let (context, received) = context_with_spelled_tool(None);
    let tool = BashTool::default();

    let result = tool
        .execute_with_context(
            json!({"commands": "everruns agents create --name \"a; rm -rf /\""}),
            &context,
        )
        .await;

    assert!(matches!(result, ToolExecutionResult::Success(_)));
    assert_eq!(
        received.lock().unwrap().as_slice(),
        [r#"everruns agents create --name 'a; rm -rf /'"#]
    );
}

/// Every invocation is a control-plane round trip, so a shell loop
/// amplifies one tool call into hundreds. The cap stops that and points at
/// the right shape: one invocation carrying the whole loop.
#[tokio::test]
async fn a_shell_loop_cannot_amplify_into_unbounded_round_trips() {
    let (context, received) = context_with_spelled_tool(None);
    let tool = BashTool::default();

    let result = tool
        .execute_with_context(
            json!({"commands": "for i in $(seq 1 200); do everruns agents list; done"}),
            &context,
        )
        .await;

    let ToolExecutionResult::Success(output) = result else {
        panic!("expected the shell to run, got {result:?}");
    };
    let calls = received.lock().unwrap().len();
    assert!(
        calls <= 50,
        "forwarded {calls} times, expected the cap to hold"
    );
    assert!(
        output["stderr"]
            .as_str()
            .unwrap_or_default()
            .contains("accepts a whole script"),
        "the cap must say what to do instead: {output:?}"
    );
}

mod shell_outcome;

#[tokio::test]
async fn bash_output_preserves_blank_lines_and_final_progress_in_raw_and_visible_results() {
    let (context, _) = create_context_with_mock_store();
    let tool = BashTool::default();
    for (command, stdout, stderr, total_lines, raw) in [
        ("echo hello world", "hello world\n", "", 1, "hello world\n"),
        (
            r#"printf '\n\n10%%\r100%%\r\n'; printf '\nwarning\r\n' >&2"#,
            "\n\n100%\n",
            "\nwarning\n",
            3,
            "\n\n100%\n\n--- stderr ---\n\nwarning\n",
        ),
    ] {
        let result = tool
            .execute_with_context(json!({"commands":command}), &context)
            .await
            .into_tool_result("call-output", "bash");
        assert_eq!(result.tool_call_id, "call-output");
        assert!(result.error.is_none());
        assert_eq!(
            result.result,
            Some(
                json!({"stdout":stdout,"stderr":stderr,"exit_code":0,"success":true,"truncated":false,"total_lines":total_lines})
            )
        );
        assert_eq!(result.raw_output.as_deref(), Some(raw));
    }
}

#[tokio::test]
async fn test_bash_pwd_default_workspace() {
    let (context, _) = create_context_with_mock_store();
    let tool = BashTool::default();

    let result = tool
        .execute_with_context(json!({"commands": "pwd"}), &context)
        .await;

    if let ToolExecutionResult::Success(output) = result {
        assert_eq!(output["stdout"], "/workspace\n");
        assert_eq!(output["exit_code"], 0);
    } else {
        panic!("Expected success result, got: {:?}", result);
    }
}

#[tokio::test]
async fn test_bash_env_variables() {
    let (context, _) = create_context_with_mock_store();
    let tool = BashTool::default();

    // Test HOME
    let result = tool
        .execute_with_context(json!({"commands": "echo $HOME"}), &context)
        .await;
    if let ToolExecutionResult::Success(output) = result {
        assert_eq!(output["stdout"], "/home/agent\n");
    } else {
        panic!("Expected success");
    }

    // Test WORKSPACE
    let result = tool
        .execute_with_context(json!({"commands": "echo $WORKSPACE"}), &context)
        .await;
    if let ToolExecutionResult::Success(output) = result {
        assert_eq!(output["stdout"], "/workspace\n");
    } else {
        panic!("Expected success");
    }

    // Test USER (set by bashkit from username)
    let result = tool
        .execute_with_context(json!({"commands": "echo $USER"}), &context)
        .await;
    if let ToolExecutionResult::Success(output) = result {
        assert_eq!(output["stdout"], "everruns\n");
    } else {
        panic!("Expected success");
    }
}

#[tokio::test]
async fn test_bash_lang_env_default() {
    let (context, _) = create_context_with_mock_store();
    let tool = BashTool::default();

    // Default locale (None) should set LANG to en-US
    let result = tool
        .execute_with_context(json!({"commands": "echo $LANG"}), &context)
        .await;
    if let ToolExecutionResult::Success(output) = result {
        assert_eq!(output["stdout"], "en-US\n");
    } else {
        panic!("Expected success");
    }
}

#[tokio::test]
async fn test_bash_lang_env_from_context_locale() {
    let (mut context, _) = create_context_with_mock_store();
    context.locale = Some("uk-UA".to_string());
    let tool = BashTool::default();

    let result = tool
        .execute_with_context(json!({"commands": "echo $LANG"}), &context)
        .await;
    if let ToolExecutionResult::Success(output) = result {
        assert_eq!(output["stdout"], "uk-UA\n");
    } else {
        panic!("Expected success");
    }
}

#[tokio::test]
async fn test_bash_recursive_walk_descends_into_subdirectories() {
    let (context, _guard) = create_context_with_mock_store();
    let tool = BashTool::default();

    let result = tool
        .execute_with_context(
            json!({"commands": "mkdir -p /workspace/a/b && echo needle > /workspace/a/b/c.txt \
                 && ls /workspace/a && find /workspace/a -name '*.txt'"}),
            &context,
        )
        .await;

    match result {
        ToolExecutionResult::Success(output) => {
            let stdout = output["stdout"].as_str().unwrap_or("");
            assert_eq!(output["exit_code"], 0, "stderr: {}", output["stderr"]);
            assert!(
                stdout.contains("b\n"),
                "expected subdir in ls, got {stdout:?}"
            );
            assert!(
                stdout.contains("/workspace/a/b/c.txt"),
                "expected find to descend, got {stdout:?}"
            );
        }
        other => panic!("Expected success result, got {other:?}"),
    }
}

#[tokio::test]
async fn test_adapter_reports_absent_paths_as_missing() {
    let session_id = SessionId::new();
    let store: Arc<dyn SessionFileSystem> = Arc::new(MockFileStore::new());
    let adapter = SessionFileSystemAdapter::new(session_id, store);

    // Stores answer `list_directory` for unknown paths with an empty listing, so
    // `exists`/`stat` must not read that as "an empty directory is here". When they
    // did, `touch` skipped creation (the file already "existed") and reported success.
    assert!(
        !adapter
            .exists(Path::new("/workspace/nope.txt"))
            .await
            .unwrap()
    );
    assert!(
        adapter
            .stat(Path::new("/workspace/nope.txt"))
            .await
            .is_err()
    );

    adapter
        .mkdir(Path::new("/workspace/realdir"), false)
        .await
        .unwrap();
    assert!(
        adapter
            .exists(Path::new("/workspace/realdir"))
            .await
            .unwrap()
    );
}

#[tokio::test]
async fn test_bash_touch_creates_and_updates_files() {
    let (context, _guard) = create_context_with_mock_store();
    let tool = BashTool::default();

    // `touch` writes the file and then sets its mtime; the session filesystem
    // does not track mtimes, so the second step must not fail the command.
    let result = tool
        .execute_with_context(
            json!({"commands": "touch /workspace/a.txt && touch /workspace/a.txt && ls /workspace"}),
            &context,
        )
        .await;

    match result {
        ToolExecutionResult::Success(output) => {
            assert_eq!(output["exit_code"], 0, "stderr: {}", output["stderr"]);
            assert!(
                output["stdout"].as_str().unwrap_or("").contains("a.txt"),
                "expected a.txt in listing, got {:?}",
                output["stdout"]
            );
        }
        other => panic!("Expected success result, got {other:?}"),
    }
}

mod http_tests;
mod runtime;
mod tool_tests;

mod forwarding_policy;
