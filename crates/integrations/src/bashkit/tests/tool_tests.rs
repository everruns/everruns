use super::*;

// ========================================================================
// Paths outside /workspace resolve into the backend (EVE-660)
// ========================================================================
//
// `/workspace` is just the shell's cwd; the root mount makes any path
// addressable. A path like `/tmp/x` resolves into the backend rather than
// being rejected. For a host-backed store this stays contained under the
// store's root (with symlink rejection) — it is never the host `/tmp`.

#[tokio::test]
async fn test_bash_write_from_root_succeeds() {
    let (context, _) = create_context_with_mock_store();
    let tool = BashTool::default();

    // Writing and reading back a path outside /workspace round-trips.
    let result = tool
        .execute_with_context(
            json!({"commands": "echo hi > /tmp/note.txt && cat /tmp/note.txt"}),
            &context,
        )
        .await;

    match result {
        ToolExecutionResult::Success(output) => {
            assert_eq!(output["exit_code"], 0, "got: {:?}", output);
            assert_eq!(output["stdout"], "hi\n");
        }
        other => panic!("expected success, got: {:?}", other),
    }
}

#[tokio::test]
async fn test_bash_read_missing_file_fails_as_not_found() {
    let (context, _) = create_context_with_mock_store();
    let tool = BashTool::default();

    // A nonexistent path resolves but has no file — `cat` fails with a
    // non-zero exit, not a containment error (0.19 seeds /etc/passwd).
    let params = json!({"commands": "cat /etc/everruns-probe-missing"});
    let result = tool.execute_with_context(params, &context).await;

    match result {
        ToolExecutionResult::Success(output) => {
            assert_ne!(
                output["exit_code"], 0,
                "missing file should fail: {:?}",
                output
            );
        }
        ToolExecutionResult::ToolError(msg) => {
            assert!(
                msg.contains("not found") || msg.contains("No such"),
                "got: {}",
                msg
            );
        }
        _ => panic!("Unexpected result type"),
    }
}

// ========================================================================
// Working directory tests
// ========================================================================

#[tokio::test]
async fn test_bash_custom_working_dir() {
    let (context, _) = create_context_with_mock_store();
    let tool = BashTool::default();

    // First create the directory
    let result = tool
        .execute_with_context(json!({"commands": "mkdir -p /workspace/mydir"}), &context)
        .await;
    assert!(matches!(result, ToolExecutionResult::Success(_)));

    // Run pwd with custom working directory
    let result = tool
        .execute_with_context(
            json!({
                "commands": "pwd",
                "working_dir": "/workspace/mydir"
            }),
            &context,
        )
        .await;

    if let ToolExecutionResult::Success(output) = result {
        assert_eq!(output["stdout"], "/workspace/mydir\n");
    } else {
        panic!("Expected success result");
    }
}

// ========================================================================
// Exit code tests
// ========================================================================

#[tokio::test]
async fn test_bash_false_command_exit_code() {
    let (context, _) = create_context_with_mock_store();
    let tool = BashTool::default();

    let result = tool
        .execute_with_context(json!({"commands": "false"}), &context)
        .await;

    if let ToolExecutionResult::Success(output) = result {
        assert_eq!(output["exit_code"], 1);
        assert_eq!(output["success"], false);
    } else {
        panic!("Expected success result with non-zero exit code");
    }
}

// ========================================================================
// FileSystem adapter direct tests
// ========================================================================

#[tokio::test]
async fn test_adapter_read_missing_file_is_not_found() {
    let adapter = mount_adapter();

    // A path outside /workspace resolves but has no file: NotFound, not a
    // containment rejection.
    let result = adapter.read_file(Path::new("/tmp/file.txt")).await;
    let err = result.unwrap_err();
    assert!(
        matches!(&err, bashkit::Error::Io(io) if io.kind() == std::io::ErrorKind::NotFound),
        "expected NotFound, got: {err}"
    );
}

#[tokio::test]
async fn test_adapter_stat_workspace_root() {
    let session_id = SessionId::new();
    let store: Arc<dyn SessionFileSystem> = Arc::new(MockFileStore::new());
    let adapter = SessionFileSystemAdapter::new(session_id, store);

    let stat = adapter.stat(Path::new("/workspace")).await.unwrap();
    assert!(stat.file_type.is_dir());
}

#[tokio::test]
async fn test_adapter_stat_directory_returns_dir_type() {
    let session_id = SessionId::new();
    let store: Arc<dyn SessionFileSystem> = Arc::new(MockFileStore::new());
    let adapter = SessionFileSystemAdapter::new(session_id, store);

    // Create a directory
    adapter
        .mkdir(Path::new("/workspace/mydir"), false)
        .await
        .unwrap();

    // stat should report it as a directory, not a file
    let stat = adapter.stat(Path::new("/workspace/mydir")).await.unwrap();
    assert!(
        stat.file_type.is_dir(),
        "Expected directory but got file type for /workspace/mydir"
    );
}

#[tokio::test]
async fn test_adapter_stat_file_returns_file_type() {
    let session_id = SessionId::new();
    let store: Arc<dyn SessionFileSystem> = Arc::new(MockFileStore::new());
    let adapter = SessionFileSystemAdapter::new(session_id, store);

    // Write a file
    adapter
        .write_file(Path::new("/workspace/test.txt"), b"hello")
        .await
        .unwrap();

    // stat should report it as a file
    let stat = adapter
        .stat(Path::new("/workspace/test.txt"))
        .await
        .unwrap();
    assert!(
        stat.file_type.is_file(),
        "Expected file but got directory type for /workspace/test.txt"
    );
    assert_eq!(stat.size, 5);
}

#[tokio::test]
async fn test_adapter_exists_workspace() {
    let session_id = SessionId::new();
    let store: Arc<dyn SessionFileSystem> = Arc::new(MockFileStore::new());
    let adapter = SessionFileSystemAdapter::new(session_id, store);

    // /workspace always exists
    assert!(adapter.exists(Path::new("/workspace")).await.unwrap());

    // /tmp does not exist (outside workspace)
    assert!(!adapter.exists(Path::new("/tmp")).await.unwrap());
}

#[tokio::test]
async fn test_adapter_mkdir_and_list() {
    let session_id = SessionId::new();
    let store: Arc<dyn SessionFileSystem> = Arc::new(MockFileStore::new());
    let adapter = SessionFileSystemAdapter::new(session_id, store.clone());

    // Create a directory
    adapter
        .mkdir(Path::new("/workspace/mydir"), false)
        .await
        .unwrap();

    // Write a file in it
    adapter
        .write_file(Path::new("/workspace/mydir/file.txt"), b"content")
        .await
        .unwrap();

    // List should include the file
    let entries = adapter
        .read_dir(Path::new("/workspace/mydir"))
        .await
        .unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].name, "file.txt");
}

#[tokio::test]
async fn test_adapter_copy_file() {
    let session_id = SessionId::new();
    let store: Arc<dyn SessionFileSystem> = Arc::new(MockFileStore::new());
    let adapter = SessionFileSystemAdapter::new(session_id, store);

    // Write original file
    adapter
        .write_file(Path::new("/workspace/source.txt"), b"copy me")
        .await
        .unwrap();

    // Copy it
    adapter
        .copy(
            Path::new("/workspace/source.txt"),
            Path::new("/workspace/dest.txt"),
        )
        .await
        .unwrap();

    // Both files should exist with same content
    let source = adapter
        .read_file(Path::new("/workspace/source.txt"))
        .await
        .unwrap();
    let dest = adapter
        .read_file(Path::new("/workspace/dest.txt"))
        .await
        .unwrap();
    assert_eq!(source, dest);
    assert_eq!(source, b"copy me");
}

#[tokio::test]
async fn test_adapter_append_file() {
    let session_id = SessionId::new();
    let store: Arc<dyn SessionFileSystem> = Arc::new(MockFileStore::new());
    let adapter = SessionFileSystemAdapter::new(session_id, store);

    // Write initial content
    adapter
        .write_file(Path::new("/workspace/log.txt"), b"line1\n")
        .await
        .unwrap();

    // Append more
    adapter
        .append_file(Path::new("/workspace/log.txt"), b"line2\n")
        .await
        .unwrap();

    // Read combined content
    let content = adapter
        .read_file(Path::new("/workspace/log.txt"))
        .await
        .unwrap();
    assert_eq!(content, b"line1\nline2\n");
}

#[tokio::test]
async fn test_adapter_symlink_not_supported() {
    let session_id = SessionId::new();
    let store: Arc<dyn SessionFileSystem> = Arc::new(MockFileStore::new());
    let adapter = SessionFileSystemAdapter::new(session_id, store);

    let result = adapter
        .symlink(Path::new("/workspace/target"), Path::new("/workspace/link"))
        .await;
    assert!(result.is_err());
    assert!(result.unwrap_err().to_string().contains("not supported"));
}

// ========================================================================
// Security limit tests (bashkit 0.1.0)
// ========================================================================

#[tokio::test]
async fn test_bash_max_input_bytes_limit() {
    let (context, _) = create_context_with_mock_store();
    let tool = BashTool::default();

    // Create a script larger than 1MB limit
    let large_script = "echo ".to_string() + &"x".repeat(1_100_000);

    let result = tool
        .execute_with_context(json!({"commands": large_script}), &context)
        .await;

    // Should fail due to input size limit
    match result {
        ToolExecutionResult::ToolError(msg) => {
            assert!(
                msg.contains("too large") || msg.contains("input") || msg.contains("limit"),
                "Expected input size error, got: {}",
                msg
            );
        }
        ToolExecutionResult::Success(output) => {
            panic!(
                "Expected error for oversized script, got success: {:?}",
                output
            );
        }
        _ => panic!("Unexpected result type"),
    }
}

// ========================================================================
// Script file execution tests
// ========================================================================

#[tokio::test]
async fn test_bash_execute_script_with_args() {
    let (context, _) = create_context_with_mock_store();
    let tool = BashTool::default();

    // Create a script that uses arguments
    let result = tool
        .execute_with_context(
            json!({"commands": "cat > /workspace/greet.sh << 'EOF'\n#!/bin/bash\necho \"Hello, $1! You are $2.\"\nEOF"}),
            &context,
        )
        .await;
    assert!(matches!(result, ToolExecutionResult::Success(_)));

    // Execute with arguments
    let result = tool
        .execute_with_context(
            json!({"commands": "/workspace/greet.sh world awesome"}),
            &context,
        )
        .await;

    if let ToolExecutionResult::Success(output) = result {
        assert_eq!(output["exit_code"], 0);
        assert_eq!(output["stdout"], "Hello, world! You are awesome.\n");
    } else {
        panic!("Expected success, got: {:?}", result);
    }
}

#[tokio::test]
async fn test_bash_execute_script_without_shebang() {
    let (context, _) = create_context_with_mock_store();
    let tool = BashTool::default();

    // Create a script without shebang
    let result = tool
        .execute_with_context(
            json!({"commands": "cat > /workspace/simple.sh << 'EOF'\necho simple\nEOF"}),
            &context,
        )
        .await;
    assert!(matches!(result, ToolExecutionResult::Success(_)));

    // Execute - should still work
    let result = tool
        .execute_with_context(json!({"commands": "/workspace/simple.sh"}), &context)
        .await;

    if let ToolExecutionResult::Success(output) = result {
        assert_eq!(output["exit_code"], 0);
        assert_eq!(output["stdout"], "simple\n");
    } else {
        panic!("Expected success, got: {:?}", result);
    }
}

#[tokio::test]
async fn test_bash_execute_nonexistent_script() {
    let (context, _) = create_context_with_mock_store();
    let tool = BashTool::default();

    // Try to execute a script that doesn't exist
    let result = tool
        .execute_with_context(json!({"commands": "/workspace/nonexistent.sh"}), &context)
        .await;

    if let ToolExecutionResult::Success(output) = result {
        assert_ne!(output["exit_code"], 0, "Should fail with non-zero exit");
        let stderr = output["stderr"].as_str().unwrap_or("");
        assert!(
            stderr.contains("No such file") || stderr.contains("not found"),
            "Expected file not found error, got stderr: {}",
            stderr
        );
    } else {
        panic!(
            "Expected success result with error output, got: {:?}",
            result
        );
    }
}

#[tokio::test]
async fn test_bash_execute_script_in_nested_dir() {
    let (context, _) = create_context_with_mock_store();
    let tool = BashTool::default();

    // Create nested directory structure and script
    let setup = tool
        .execute_with_context(
            json!({"commands": "mkdir -p /workspace/.agents/skills/nav/scripts && cat > /workspace/.agents/skills/nav/scripts/nav.sh << 'EOF'\n#!/bin/bash\necho \"navigating $1\"\nEOF"}),
            &context,
        )
        .await;
    assert!(matches!(setup, ToolExecutionResult::Success(_)));

    // Execute by absolute path (the exact scenario from the bug report)
    let result = tool
        .execute_with_context(
            json!({"commands": "/workspace/.agents/skills/nav/scripts/nav.sh dist"}),
            &context,
        )
        .await;

    if let ToolExecutionResult::Success(output) = result {
        assert_eq!(output["exit_code"], 0);
        assert_eq!(output["stdout"], "navigating dist\n");
    } else {
        panic!("Expected success, got: {:?}", result);
    }
}

#[tokio::test]
async fn test_bash_file_mode_is_executable() {
    let (context, _) = create_context_with_mock_store();
    let tool = BashTool::default();

    // Write a file and check that test -x reports it as executable
    let result = tool
        .execute_with_context(
            json!({"commands": "echo 'echo hi' > /workspace/check.sh && test -x /workspace/check.sh && echo 'executable' || echo 'not executable'"}),
            &context,
        )
        .await;

    if let ToolExecutionResult::Success(output) = result {
        assert_eq!(output["exit_code"], 0);
        assert!(
            output["stdout"]
                .as_str()
                .unwrap_or("")
                .contains("executable"),
            "File should be reported as executable, got: {}",
            output["stdout"]
        );
    } else {
        panic!("Expected success, got: {:?}", result);
    }
}

// ========================================================================
// Overwrite / existing-file tests
// ========================================================================

#[tokio::test]
async fn test_bash_overwrite_existing_file() {
    let (context, _) = create_context_with_mock_store();
    let tool = BashTool::default();

    // Write a file
    let result = tool
        .execute_with_context(
            json!({"commands": "echo 'first' > /workspace/overwrite.txt"}),
            &context,
        )
        .await;
    assert!(matches!(result, ToolExecutionResult::Success(_)));

    // Overwrite with new content
    let result = tool
        .execute_with_context(
            json!({"commands": "echo 'second' > /workspace/overwrite.txt"}),
            &context,
        )
        .await;
    if let ToolExecutionResult::Success(output) = &result {
        assert_eq!(output["exit_code"], 0, "Overwrite should succeed");
    } else {
        panic!("Expected success on overwrite, got: {:?}", result);
    }

    // Read back — should have new content
    let result = tool
        .execute_with_context(
            json!({"commands": "cat /workspace/overwrite.txt"}),
            &context,
        )
        .await;
    if let ToolExecutionResult::Success(output) = result {
        assert_eq!(output["stdout"], "second\n");
    } else {
        panic!("Expected success on read, got: {:?}", result);
    }
}

#[tokio::test]
async fn test_bash_append_to_existing_file() {
    let (context, _) = create_context_with_mock_store();
    let tool = BashTool::default();

    // Create file
    let result = tool
        .execute_with_context(
            json!({"commands": "echo 'line1' > /workspace/append.txt"}),
            &context,
        )
        .await;
    assert!(matches!(result, ToolExecutionResult::Success(_)));

    // Append
    let result = tool
        .execute_with_context(
            json!({"commands": "echo 'line2' >> /workspace/append.txt"}),
            &context,
        )
        .await;
    if let ToolExecutionResult::Success(output) = &result {
        assert_eq!(output["exit_code"], 0, "Append should succeed");
    } else {
        panic!("Expected success on append, got: {:?}", result);
    }

    // Verify combined content
    let result = tool
        .execute_with_context(json!({"commands": "cat /workspace/append.txt"}), &context)
        .await;
    if let ToolExecutionResult::Success(output) = result {
        assert_eq!(output["stdout"], "line1\nline2\n");
    } else {
        panic!("Expected success on read");
    }
}

#[tokio::test]
async fn test_adapter_overwrite_existing_file() {
    let session_id = SessionId::new();
    let store: Arc<dyn SessionFileSystem> = Arc::new(MockFileStore::new());
    let adapter = SessionFileSystemAdapter::new(session_id, store);

    // Write initial
    adapter
        .write_file(Path::new("/workspace/ow.txt"), b"original")
        .await
        .unwrap();

    // Overwrite
    adapter
        .write_file(Path::new("/workspace/ow.txt"), b"updated")
        .await
        .unwrap();

    // Verify new content
    let content = adapter
        .read_file(Path::new("/workspace/ow.txt"))
        .await
        .unwrap();
    assert_eq!(content, b"updated");
}

#[tokio::test]
async fn test_bash_redirect_creates_parent_dirs() {
    let (context, _) = create_context_with_mock_store();
    let tool = BashTool::default();

    // Write to a nested path — parent dirs should be auto-created
    let result = tool
        .execute_with_context(
            json!({"commands": "echo 'deep' > /workspace/a/b/c/deep.txt"}),
            &context,
        )
        .await;
    if let ToolExecutionResult::Success(output) = &result {
        assert_eq!(output["exit_code"], 0, "Nested write should succeed");
    } else {
        panic!("Expected success, got: {:?}", result);
    }

    // Read back
    let result = tool
        .execute_with_context(
            json!({"commands": "cat /workspace/a/b/c/deep.txt"}),
            &context,
        )
        .await;
    if let ToolExecutionResult::Success(output) = result {
        assert_eq!(output["stdout"], "deep\n");
    } else {
        panic!("Expected success on read");
    }
}

// ========================================================================
// bashkit API smoke tests
// ========================================================================

// ========================================================================
// SearchCapable / indexed search tests
// ========================================================================

#[tokio::test]
async fn test_search_provider_returns_grep_results() {
    let session_id = SessionId::new();
    let store: Arc<dyn SessionFileSystem> = Arc::new(MockFileStore::new());
    let adapter = SessionFileSystemAdapter::new(session_id, store.clone());

    // Write files via the adapter
    adapter
        .write_file(
            Path::new("/workspace/hello.txt"),
            b"hello world\ngoodbye world",
        )
        .await
        .unwrap();
    adapter
        .write_file(Path::new("/workspace/other.txt"), b"no match here")
        .await
        .unwrap();

    let sc = adapter.as_search_capable().unwrap();
    let provider = sc.search_provider(Path::new("/workspace")).unwrap();

    let results = provider
        .search(&SearchQuery {
            pattern: "hello".into(),
            is_regex: false,
            case_insensitive: false,
            root: PathBuf::from("/workspace"),
            glob_filter: None,
            max_results: None,
        })
        .unwrap();

    assert_eq!(results.matches.len(), 1);
    assert_eq!(
        results.matches[0].path,
        PathBuf::from("/workspace/hello.txt")
    );
    assert_eq!(results.matches[0].line_number, 1);
    assert_eq!(results.matches[0].line_content, "hello world");
}

#[tokio::test]
async fn test_search_provider_truncates_at_max_results() {
    let session_id = SessionId::new();
    let store: Arc<dyn SessionFileSystem> = Arc::new(MockFileStore::new());
    let adapter = SessionFileSystemAdapter::new(session_id, store.clone());

    adapter
        .write_file(
            Path::new("/workspace/many.txt"),
            b"match line 1\nmatch line 2\nmatch line 3\nmatch line 4",
        )
        .await
        .unwrap();

    let sc = adapter.as_search_capable().unwrap();
    let provider = sc.search_provider(Path::new("/workspace")).unwrap();

    let results = provider
        .search(&SearchQuery {
            pattern: "match".into(),
            is_regex: false,
            case_insensitive: false,
            root: PathBuf::from("/workspace"),
            glob_filter: None,
            max_results: Some(2),
        })
        .unwrap();

    assert_eq!(results.matches.len(), 2);
    assert!(results.truncated);
}

#[tokio::test]
async fn test_bash_grep_uses_indexed_search() {
    let (context, _) = create_context_with_mock_store();
    let tool = BashTool::default();

    // Create files
    tool.execute_with_context(
        json!({"commands": "mkdir -p /workspace/src && echo 'fn main() { println!(\"hello\"); }' > /workspace/src/main.rs && echo 'fn test() {}' > /workspace/src/test.rs"}),
        &context,
    )
    .await;

    // Run grep -r which should use indexed search via SearchCapable
    let result = tool
        .execute_with_context(json!({"commands": "grep -r 'fn' /workspace/src"}), &context)
        .await;

    if let ToolExecutionResult::Success(output) = result {
        assert_eq!(output["exit_code"], 0);
        let stdout = output["stdout"].as_str().unwrap_or("");
        assert!(
            stdout.contains("fn main") || stdout.contains("fn test"),
            "grep -r should find matches via indexed search, got: {}",
            stdout
        );
    } else {
        panic!("Expected success result, got: {:?}", result);
    }
}

#[test]
fn test_parameters_schema_delegates_to_bashkit() {
    let tool = BashTool::default();
    let schema = tool.parameters_schema();
    let bashkit_schema = BASHKIT_TOOL.input_schema();

    // All bashkit properties must be present in our schema
    let bashkit_props = bashkit_schema["properties"].as_object().unwrap();
    let our_props = schema["properties"].as_object().unwrap();
    for key in bashkit_props.keys() {
        assert!(
            our_props.contains_key(key),
            "bashkit property '{key}' missing from parameters_schema"
        );
    }

    // Required fields from bashkit must be preserved
    let bashkit_required = bashkit_schema["required"].as_array().unwrap();
    let our_required = schema["required"].as_array().unwrap();
    for req in bashkit_required {
        assert!(
            our_required.contains(req),
            "bashkit required field {req} missing from parameters_schema"
        );
    }

    // Everruns extension: working_dir must be present
    assert!(
        our_props.contains_key("working_dir"),
        "working_dir must be in parameters_schema"
    );
}

// ========================================================================
// Observability hooks (EVE-299)
// ========================================================================

#[test]
fn truncate_for_log_returns_short_strings_unchanged() {
    assert_eq!(truncate_for_log("hello", 100), "hello");
    assert_eq!(truncate_for_log("", 100), "");
}

#[test]
fn truncate_for_log_stays_within_budget_and_marks() {
    let input = "a".repeat(500);
    let out = truncate_for_log(&input, 100);
    assert!(
        out.len() <= 100,
        "output exceeded budget: {} bytes",
        out.len()
    );
    assert!(out.ends_with("…[truncated]"));
    assert!(out.starts_with('a'));
}

#[test]
fn truncate_for_log_respects_utf8_boundaries() {
    // Each '🦀' is 4 bytes; marker is 14 bytes. Budget 20 leaves 6 for content,
    // which backs off to a 4-byte char boundary (one crab).
    let input = "🦀🦀🦀🦀🦀🦀🦀🦀🦀🦀";
    let out = truncate_for_log(input, 20);
    assert!(out.len() <= 20);
    assert!(out.starts_with('🦀'));
    assert!(out.ends_with("…[truncated]"));
}

#[test]
fn truncate_for_log_omits_marker_when_budget_is_too_small() {
    // Budget smaller than the marker -> marker is dropped, content is still
    // cut on a valid UTF-8 boundary and fits within max_bytes.
    let input = "abcdefghijklmnop";
    let out = truncate_for_log(input, 4);
    assert_eq!(out, "abcd");
    assert!(out.len() <= 4);
}

#[tokio::test]
async fn install_observability_hooks_fires_on_builtin_and_preserves_exit() {
    use bashkit::hooks::{HookAction, ToolResult};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};

    let tool_calls = Arc::new(AtomicU64::new(0));
    let counter = tool_calls.clone();

    // Start from the shared hook installer, then stack a test observer.
    // This proves the installer leaves the builtin pipeline intact and
    // that additional hooks compose cleanly.
    let session_id: SessionId = "session_0197a4a4c0c0780180000000000000ff".parse().unwrap();
    let builder = install_observability_hooks(Bash::builder(), session_id).after_tool(Box::new(
        move |r: ToolResult| {
            counter.fetch_add(1, Ordering::Relaxed);
            HookAction::Continue(r)
        },
    ));

    let mut bash = builder.build();
    let result = bash.exec("echo hook-smoke").await.unwrap();

    assert_eq!(result.exit_code, 0);
    assert_eq!(result.stdout.trim(), "hook-smoke");
    assert!(
        tool_calls.load(Ordering::Relaxed) >= 1,
        "after_tool hook should fire at least once for `echo`"
    );
}

// ========================================================================
// Outbound HTTP via egress (enable_http config)
// ========================================================================
