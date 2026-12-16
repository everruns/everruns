use std::sync::Arc;

use everruns_contracts::typed_id::SessionId;
use everruns_core::host::{InMemorySessionFileStore, RealDiskFileStore};
use everruns_core::session_files::SessionFileSystem;
use everruns_core::{GREP_MAX_RETURN_BYTES, GrepOptions};
use tempfile::TempDir;

async fn assert_regex_contract(store: Arc<dyn SessionFileSystem>) {
    let session = SessionId::from_seed(776);

    let error = store
        .grep_files(session, "[invalid", None)
        .await
        .expect_err("invalid regex must fail before scanning");
    assert!(
        error.to_string().contains("Invalid regex pattern"),
        "unexpected error: {error}"
    );

    for (path, content) in [
        (
            "/src/app.log",
            "Error: code 42\nall good\ntimeout after 120s",
        ),
        ("/src/worker.log", "request failed with code 7"),
        ("/docs/readme.md", "Error handling guide 99"),
    ] {
        store
            .write_file(session, path, content, "text")
            .await
            .unwrap();
    }

    let mut alternatives: Vec<_> = store
        .grep_files(session, "Error|failed|timeout", Some("src/**/*.log"))
        .await
        .unwrap()
        .into_iter()
        .map(|hit| (hit.path, hit.line_number))
        .collect();
    alternatives.sort();
    assert_eq!(
        alternatives,
        vec![
            ("/src/app.log".to_string(), 1),
            ("/src/app.log".to_string(), 3),
            ("/src/worker.log".to_string(), 1),
        ]
    );

    let mut repeated_digits: Vec<_> = store
        .grep_files(session, r"\d{2,}", None)
        .await
        .unwrap()
        .into_iter()
        .map(|hit| (hit.path, hit.line_number))
        .collect();
    repeated_digits.sort();
    assert_eq!(
        repeated_digits,
        vec![
            ("/docs/readme.md".to_string(), 1),
            ("/src/app.log".to_string(), 1),
            ("/src/app.log".to_string(), 3),
        ]
    );

    let literal = store
        .grep_files(session, "all good", Some("src/app.log"))
        .await
        .unwrap();
    assert_eq!(literal.len(), 1);
    assert_eq!(literal[0].path, "/src/app.log");
    assert_eq!(literal[0].line_number, 2);

    let contextual = store
        .grep_files_with_options(
            session,
            "Error|timeout",
            &GrepOptions {
                path_pattern: Some("src/app.log".to_string()),
                before_context: 1,
                after_context: 1,
                offset: 0,
                limit: 2,
                max_bytes: GREP_MAX_RETURN_BYTES,
            },
        )
        .await
        .unwrap();
    assert_eq!(contextual.total_matches, 2);
    assert_eq!(contextual.returned_matches, 2);
    assert_eq!(contextual.blocks.len(), 1);
    let block = &contextual.blocks[0];
    assert_eq!(block.start_line, 1);
    assert_eq!(block.end_line, 3);
    assert_eq!(block.match_line_numbers, vec![1, 3]);
    assert_eq!(
        block
            .lines
            .iter()
            .map(|line| (line.line_number, line.is_match))
            .collect::<Vec<_>>(),
        vec![(1, true), (2, false), (3, true)]
    );

    let paged = store
        .grep_files_with_options(
            session,
            "Error|failed|timeout",
            &GrepOptions {
                path_pattern: None,
                before_context: 1,
                after_context: 1,
                offset: 1,
                limit: 1,
                max_bytes: GREP_MAX_RETURN_BYTES,
            },
        )
        .await
        .unwrap();
    assert_eq!(paged.returned_matches, 1);
    assert_eq!(paged.next_offset, Some(2));
    assert_eq!(
        paged
            .blocks
            .iter()
            .flat_map(|block| &block.match_line_numbers)
            .copied()
            .collect::<Vec<_>>(),
        vec![1]
    );
}

async fn assert_grep_limits(store: Arc<dyn SessionFileSystem>) {
    let session = SessionId::from_seed(777);
    let error = store
        .grep_files(session, &"a".repeat(1_001), None)
        .await
        .expect_err("oversized regex must fail before scanning");
    assert!(error.to_string().contains("Regex pattern too long"));

    let error = store
        .grep_files(session, "needle", Some(&"a".repeat(1_001)))
        .await
        .expect_err("oversized path pattern must fail before scanning");
    assert!(error.to_string().contains("Path pattern too long"));

    store
        .write_file(session, "/large.txt", &"needle".repeat(100_000), "text")
        .await
        .unwrap();
    assert!(
        store
            .grep_files(session, "needle", None)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn in_memory_store_honors_grep_regex_contract() {
    let store = Arc::new(InMemorySessionFileStore::new());
    assert_regex_contract(store.clone()).await;
    assert_grep_limits(store).await;
}

#[tokio::test]
async fn real_disk_store_honors_grep_regex_contract() {
    let root = TempDir::new().unwrap();
    let store = Arc::new(RealDiskFileStore::new(root.path()).unwrap());
    assert_regex_contract(store.clone()).await;
    assert_grep_limits(store).await;
}

#[tokio::test]
async fn mounted_grep_preserves_alias_segment_boundaries_for_real_backends() {
    let root = TempDir::new().unwrap();
    let backends: Vec<Arc<dyn SessionFileSystem>> = vec![
        Arc::new(InMemorySessionFileStore::new()),
        Arc::new(RealDiskFileStore::new(root.path()).unwrap()),
    ];
    for backend in backends {
        let store = everruns_core::MountFs::new(backend);
        let session = SessionId::from_seed(778);
        for (path, content) in [
            ("/workspacefoo/target.txt", "before\nneedle target\nafter"),
            ("/foo/decoy.txt", "needle decoy"),
        ] {
            store
                .write_file(session, path, content, "text")
                .await
                .unwrap();
        }
        for (filter, expected) in [
            ("/workspacefoo", "/workspacefoo/target.txt"),
            ("/workspacefoo/*.txt", "/workspacefoo/target.txt"),
            ("/workspace/foo/*.txt", "/foo/decoy.txt"),
        ] {
            let flat = store
                .grep_files(session, "needle", Some(filter))
                .await
                .unwrap();
            assert_eq!(
                flat.iter().map(|hit| hit.path.as_str()).collect::<Vec<_>>(),
                [expected]
            );
            let contextual = store
                .grep_files_with_options(
                    session,
                    "needle",
                    &GrepOptions {
                        path_pattern: Some(filter.into()),
                        before_context: 1,
                        after_context: 1,
                        ..Default::default()
                    },
                )
                .await
                .unwrap();
            assert_eq!(contextual.total_matches, 1);
            assert_eq!(contextual.returned_matches, 1);
            assert_eq!(
                contextual
                    .blocks
                    .iter()
                    .map(|block| block.path.as_str())
                    .collect::<Vec<_>>(),
                [expected]
            );
            if expected == "/workspacefoo/target.txt" {
                assert_eq!(
                    contextual.blocks[0]
                        .lines
                        .iter()
                        .map(|line| (line.line.as_str(), line.is_match))
                        .collect::<Vec<_>>(),
                    [("before", false), ("needle target", true), ("after", false)]
                );
            }
        }
    }
}

#[tokio::test]
async fn decorated_real_disk_grep_crosses_old_retained_byte_limit() {
    use everruns_core::host::WriteBlocklistFileStore;

    let root = TempDir::new().unwrap();
    // 6 MiB across individually eligible files, beyond the old 5 MiB buffer.
    for index in 0..16 {
        let content = format!(
            "before\nneedle {index:02}\nafter\n{}",
            "x".repeat(384 * 1024)
        );
        std::fs::write(root.path().join(format!("{index:02}.txt")), content).unwrap();
    }
    let mounts =
        everruns_core::MountFs::new(Arc::new(RealDiskFileStore::new(root.path()).unwrap()))
            .with_mount("/extra", Arc::new(InMemorySessionFileStore::new()), "/");
    let store: Arc<dyn SessionFileSystem> =
        Arc::new(WriteBlocklistFileStore::new(Arc::new(mounts)));
    let session = SessionId::from_seed(779);
    assert_eq!(
        store
            .grep_files(session, "needle", None)
            .await
            .unwrap()
            .len(),
        16
    );
    let contextual = store
        .grep_files_with_options(
            session,
            "needle",
            &GrepOptions {
                path_pattern: Some("*.txt".into()),
                before_context: 1,
                after_context: 1,
                offset: 14,
                limit: 1,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(contextual.total_matches, 16);
    assert_eq!(contextual.returned_matches, 1);
    assert_eq!(contextual.next_offset, Some(15));
    assert_eq!(contextual.blocks[0].lines[1].line, "needle 14");
    assert_eq!(contextual.blocks[0].lines[0].line, "before");
    assert_eq!(contextual.blocks[0].lines[2].line, "after");

    // Minimal hosting profiles exclude the tool integration, but still run
    // the backend regression above through the normal decorator/mount stack.
    #[cfg(feature = "filesystem")]
    {
        use everruns_contracts::runtime::{Capability, ToolContext, ToolExecutionResult};
        use everruns_integrations::filesystem::FileSystemCapability;
        use serde_json::json;
        let context = ToolContext::with_file_store(session, store);
        let tool = FileSystemCapability
            .tools()
            .into_iter()
            .find(|tool| tool.name() == "grep")
            .unwrap();
        let result = tool
            .execute_with_context(
                json!({
                    "pattern": "needle", "glob": "*.txt", "before_context": 1,
                    "after_context": 1, "offset": 14, "limit": 1
                }),
                &context,
            )
            .await;
        let ToolExecutionResult::Success(value) = result else {
            panic!("grep failed: {result:?}");
        };
        assert_eq!(value["total_matches"], 16);
        assert_eq!(value["match_count"], 1);
        assert_eq!(value["blocks"][0]["lines"][1]["line"], "needle 14");
        assert_eq!(value["blocks"][0]["lines"][0]["line"], "before");
        assert_eq!(value["blocks"][0]["lines"][2]["line"], "after");
        assert_eq!(value["truncation"]["next_offset"], 15);
    }
}

#[cfg(feature = "filesystem")]
#[tokio::test]
async fn decorated_disk_grep_reports_resource_refusals_as_actionable_tool_errors() {
    use everruns_contracts::runtime::{Capability, ToolContext, ToolExecutionResult};
    use everruns_core::host::WriteBlocklistFileStore;
    use everruns_integrations::filesystem::FileSystemCapability;
    use serde_json::json;

    let root = TempDir::new().unwrap();
    std::fs::write(root.path().join("dense.txt"), "needle\n".repeat(10_001)).unwrap();
    let store = Arc::new(WriteBlocklistFileStore::new(Arc::new(
        RealDiskFileStore::new(root.path()).unwrap(),
    )));
    let context = ToolContext::with_file_store(SessionId::new(), store);
    let tool = FileSystemCapability
        .tools()
        .into_iter()
        .find(|tool| tool.name() == "grep")
        .unwrap();
    let result = tool
        .execute_with_context(json!({"pattern": "needle", "limit": 1}), &context)
        .await;
    let ToolExecutionResult::ToolError(message) = result else {
        panic!("expected actionable refusal: {result:?}");
    };
    assert!(message.contains("file exceeds match budget"), "{message}");
    assert!(!message.contains("Invalid regex"), "{message}");
}
