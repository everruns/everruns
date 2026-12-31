use super::*;

// ============================================================================
// EVE-339 — Reading-tool truncation envelope conformance
// ============================================================================

#[tokio::test]
async fn test_read_file_truncation_envelope_when_not_truncated() {
    let store = Arc::new(MockFileStore::default());
    store.add_text_file("/notes.txt", "hello world");
    let context = make_context(store);

    let result = ReadFileTool
        .execute_with_context(json!({"path": "/workspace/notes.txt"}), &context)
        .await;
    let value = expect_success(result);

    self::truncation_info::assert_conforms("read_file", &value);
    assert_eq!(value["truncation"]["truncated"], false);
}

#[tokio::test]
async fn test_read_file_truncation_envelope_with_resume() {
    let store = Arc::new(MockFileStore::default());
    let content = (1..=2500)
        .map(|i| format!("line {}", i))
        .collect::<Vec<_>>()
        .join("\n");
    store.add_text_file("/huge.txt", &content);
    let context = make_context(store);

    let result = ReadFileTool
        .execute_with_context(json!({"path": "/workspace/huge.txt"}), &context)
        .await;
    let value = expect_success(result);

    self::truncation_info::assert_conforms("read_file", &value);
    assert_eq!(value["truncation"]["truncated"], true);
    assert_eq!(value["truncation"]["reason"], "line_cap");
    assert_eq!(value["truncation"]["next_offset"], 2000);
    assert!(
        value["truncation"]["resume_hint"]
            .as_str()
            .unwrap()
            .contains("offset=2000")
    );
}

#[tokio::test]
async fn test_read_file_resume_roundtrip_reaches_end() {
    let store = Arc::new(MockFileStore::default());
    let content = (1..=2500)
        .map(|i| format!("line {}", i))
        .collect::<Vec<_>>()
        .join("\n");
    store.add_text_file("/huge.txt", &content);
    let context = make_context(store);

    // First page
    let first = expect_success(
        ReadFileTool
            .execute_with_context(json!({"path": "/workspace/huge.txt"}), &context)
            .await,
    );
    let next_offset = first["truncation"]["next_offset"].as_u64().unwrap();

    // Resume from next_offset
    let second = expect_success(
        ReadFileTool
            .execute_with_context(
                json!({"path": "/workspace/huge.txt", "offset": next_offset, "limit": 1000}),
                &context,
            )
            .await,
    );

    // After resuming we cover the remaining 500 lines and the envelope
    // reports `truncated: false` on the final chunk.
    assert_eq!(second["truncation"]["truncated"], false);
    let shown = &second["lines_shown"];
    assert_eq!(shown["start"], 2001);
    assert_eq!(shown["end"], 2500);
}

#[tokio::test]
async fn test_list_directory_emits_truncation_envelope() {
    let store = Arc::new(MockFileStore::default());
    store.add_text_file("/a.txt", "a");
    store.add_text_file("/b.txt", "b");
    let context = make_context(store);

    let result = ListDirectoryTool
        .execute_with_context(json!({"path": "/workspace"}), &context)
        .await;
    let value = expect_success(result);

    self::truncation_info::assert_conforms("list_directory", &value);
    assert_eq!(value["truncation"]["truncated"], false);
}

#[tokio::test]
async fn test_list_directory_applies_item_window() {
    let store = Arc::new(MockFileStore::default());
    store.add_text_file("/a.txt", "a");
    store.add_text_file("/b.txt", "b");
    store.add_text_file("/c.txt", "c");
    let context = make_context(store);

    let result = ListDirectoryTool
        .execute_with_context(json!({"path": "/workspace", "limit": 2}), &context)
        .await;
    let value = expect_success(result);

    self::truncation_info::assert_conforms("list_directory", &value);
    assert_eq!(value["count"], 2);
    assert_eq!(value["total_count"], 3);
    assert_eq!(value["truncation"]["truncated"], true);
    assert_eq!(value["truncation"]["reason"], "item_cap");
    assert_eq!(value["truncation"]["next_offset"], 2);
}

#[tokio::test]
async fn test_grep_files_emits_truncation_envelope() {
    let store = Arc::new(MockFileStore::default());
    store.add_text_file("/notes.txt", "hello world");
    let context = make_context(store);

    let result = GrepFilesTool
        .execute_with_context(json!({"pattern": "hello"}), &context)
        .await;
    let value = expect_success(result);

    self::truncation_info::assert_conforms("grep_files", &value);
    assert_eq!(value["truncation"]["truncated"], false);
}

#[tokio::test]
async fn test_grep_files_applies_match_window() {
    let store = Arc::new(MockFileStore::default());
    store.add_text_file("/notes.txt", "hello one\nhello two\nhello three");
    let context = make_context(store);

    let result = GrepFilesTool
        .execute_with_context(json!({"pattern": "hello", "limit": 2}), &context)
        .await;
    let value = expect_success(result);

    self::truncation_info::assert_conforms("grep_files", &value);
    assert_eq!(value["match_count"], 2);
    assert_eq!(value["total_matches"], 3);
    assert_eq!(value["truncation"]["truncated"], true);
    assert_eq!(value["truncation"]["reason"], "line_cap");
    assert_eq!(value["truncation"]["next_offset"], 2);
}

#[tokio::test]
async fn test_grep_files_returns_merged_numbered_context() {
    let store = Arc::new(MockFileStore::default());
    store.add_text_file("/notes.txt", "before\nmatch one\nbetween\nmatch two\nafter");
    let context = make_context(store);

    let value = expect_success(
        GrepFilesTool
            .execute_with_context(
                json!({"pattern": "match", "before_context": 1, "after_context": 1}),
                &context,
            )
            .await,
    );

    assert!(value.get("matches").is_none());
    assert_eq!(value["blocks"].as_array().unwrap().len(), 1);
    assert_eq!(value["blocks"][0]["start_line"], 1);
    assert_eq!(value["blocks"][0]["end_line"], 5);
    assert_eq!(value["blocks"][0]["match_line_numbers"], json!([2, 4]));
    assert_eq!(value["blocks"][0]["lines"].as_array().unwrap().len(), 5);
}

#[tokio::test]
async fn test_grep_files_rejects_invalid_context_values() {
    let context = make_context(Arc::new(MockFileStore::default()));
    for arguments in [
        json!({"pattern": "x", "before_context": -1}),
        json!({"pattern": "x", "after_context": 21}),
        json!({"pattern": "x", "before_context": 1.5}),
    ] {
        let result = GrepFilesTool
            .execute_with_context(arguments, &context)
            .await;
        assert!(matches!(result, ToolExecutionResult::ToolError(_)));
    }
}

#[tokio::test]
async fn test_grep_files_enforces_total_byte_budget() {
    let store = Arc::new(MockFileStore::default());
    store.add_text_file("/large.txt", &format!("match {}", "x".repeat(70_000)));
    let context = make_context(store);
    let value = expect_success(
        GrepFilesTool
            .execute_with_context(json!({"pattern": "match"}), &context)
            .await,
    );

    assert!(value["matches"][0]["line"].as_str().unwrap().len() <= self::GREP_MAX_RETURN_BYTES);
    assert_eq!(value["truncation"]["truncated"], true);
    assert_eq!(value["truncation"]["reason"], "size_cap");
    assert!(value["truncation"]["bytes_total"].as_u64().unwrap() > 64 * 1024);
}

#[tokio::test]
async fn test_write_file_returns_content_hash() {
    let store = Arc::new(MockFileStore::default());
    let context = make_context(store.clone());

    let result = WriteFileTool
        .execute_with_context(
            json!({"path": "/workspace/new.txt", "content": "hello world"}),
            &context,
        )
        .await;
    let value = expect_success(result);

    assert_eq!(value["path"], "/workspace/new.txt");
    assert_eq!(value["size_bytes"], 11);
    assert_eq!(
        value["content_hash"].as_str().unwrap(),
        file_content_hash("hello world", "text").unwrap()
    );
    assert_eq!(store.content("/new.txt").unwrap(), "hello world");
}

async fn write(context: &ToolContext, arguments: Value) -> ToolExecutionResult {
    WriteFileTool.execute_with_context(arguments, context).await
}

fn refusal(result: ToolExecutionResult) -> String {
    match result {
        ToolExecutionResult::ToolError(message) => message,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

#[tokio::test]
async fn write_file_refuses_to_replace_unseen_content() {
    let store = Arc::new(MockFileStore::default());
    store.add_text_file("/notes.txt", "someone's notes");
    let context = make_context(store.clone());
    let path = "/workspace/notes.txt";

    let message = refusal(write(&context, json!({"path": path, "content": "mine"})).await);
    assert!(message.contains("already exists"), "{message}");
    assert!(message.contains("expected_hash"), "{message}");
    assert_eq!(store.content("/notes.txt").unwrap(), "someone's notes");

    let stale = file_content_hash("an older version", "text").unwrap();
    let message = refusal(
        write(
            &context,
            json!({"path": path, "content": "mine", "expected_hash": stale}),
        )
        .await,
    );
    assert!(message.contains("changed since"), "{message}");
    assert_eq!(store.content("/notes.txt").unwrap(), "someone's notes");

    let hash = read_hash(&context, path).await;
    let value = expect_success(
        write(
            &context,
            json!({"path": path, "content": "mine", "expected_hash": hash}),
        )
        .await,
    );
    assert_eq!(value["created"], false);
    assert_eq!(store.content("/notes.txt").unwrap(), "mine");
}

#[tokio::test]
async fn write_file_result_hash_allows_the_next_replacement() {
    let store = Arc::new(MockFileStore::default());
    let context = make_context(store.clone());
    let path = "/workspace/report.md";

    let first = expect_success(write(&context, json!({"path": path, "content": "one"})).await);
    assert_eq!(first["created"], true);
    // A retried call repeats the same write and still succeeds.
    expect_success(write(&context, json!({"path": path, "content": "one"})).await);
    expect_success(
        write(
            &context,
            json!({"path": path, "content": "two", "expected_hash": first["content_hash"]}),
        )
        .await,
    );
    assert_eq!(store.content("/report.md").unwrap(), "two");
}

#[tokio::test]
async fn write_file_keeps_a_change_that_lands_mid_write() {
    let store = Arc::new(MockFileStore::default());
    store.add_text_file("/notes.txt", "before");
    let context = make_context(store.clone());
    let hash = read_hash(&context, "/workspace/notes.txt").await;
    store.inject_conditional_write_change("/notes.txt", StoredFile::text("someone else's"));

    let message = refusal(
        write(
            &context,
            json!({"path": "/workspace/notes.txt", "content": "mine", "expected_hash": hash}),
        )
        .await,
    );
    assert!(message.contains("changed while"), "{message}");
    assert_eq!(store.content("/notes.txt").unwrap(), "someone else's");
}

#[tokio::test]
async fn write_file_fills_empty_files_and_reports_missing_and_readonly_ones() {
    let store = Arc::new(MockFileStore::default());
    store.add_text_file("/empty.txt", "");
    store.add_readonly_text_file("/locked.txt", "locked");
    store.add_directory("/dir");
    let context = make_context(store.clone());

    expect_success(
        write(
            &context,
            json!({"path": "/workspace/empty.txt", "content": "x"}),
        )
        .await,
    );
    let hash = file_content_hash("gone", "text").unwrap();
    let message = refusal(
        write(
            &context,
            json!({"path": "/workspace/gone.txt", "content": "x", "expected_hash": hash}),
        )
        .await,
    );
    assert!(message.contains("no longer exists"), "{message}");
    for path in ["/workspace/locked.txt", "/workspace/dir"] {
        let message = refusal(write(&context, json!({"path": path, "content": "x"})).await);
        assert!(!message.contains("expected_hash"), "{message}");
    }
    assert_eq!(store.content("/locked.txt").unwrap(), "locked");
}

#[tokio::test]
async fn test_edit_file_single_replace_success() {
    let store = Arc::new(MockFileStore::default());
    store.add_text_file("/notes.txt", "alpha\nbeta\ngamma\n");
    let context = make_context(store.clone());
    let expected_hash = read_hash(&context, "/workspace/notes.txt").await;

    let result = EditFileTool
        .execute_with_context(
            json!({
                "path": "/workspace/notes.txt",
                "expected_hash": expected_hash,
                "old_text": "beta",
                "new_text": "delta"
            }),
            &context,
        )
        .await;
    let value = expect_success(result);

    assert_eq!(
        store.content("/notes.txt").unwrap(),
        "alpha\ndelta\ngamma\n"
    );
    assert_eq!(value["applied_edits"], 1);
    assert_eq!(value["first_changed_line"], 2);
    assert!(value["diff"].as_str().unwrap().contains("-beta"));
    assert!(value["diff"].as_str().unwrap().contains("+delta"));
    assert_ne!(
        value["content_hash"].as_str().unwrap(),
        value["previous_content_hash"].as_str().unwrap()
    );
}

#[tokio::test]
async fn test_edit_file_allows_delete_replacement() {
    let store = Arc::new(MockFileStore::default());
    store.add_text_file("/delete.txt", "keep\nremove me\nkeep\n");
    let context = make_context(store.clone());
    let expected_hash = read_hash(&context, "/workspace/delete.txt").await;

    let result = EditFileTool
        .execute_with_context(
            json!({
                "path": "/workspace/delete.txt",
                "expected_hash": expected_hash,
                "old_text": "remove me\n",
                "new_text": ""
            }),
            &context,
        )
        .await;

    expect_success(result);
    assert_eq!(store.content("/delete.txt").unwrap(), "keep\nkeep\n");
}

#[tokio::test]
async fn test_edit_file_preserves_bom_and_crlf() {
    let store = Arc::new(MockFileStore::default());
    store.add_text_file("/windows.txt", "\u{feff}alpha\r\nbeta\r\n");
    let context = make_context(store.clone());
    let expected_hash = read_hash(&context, "/workspace/windows.txt").await;

    let result = EditFileTool
        .execute_with_context(
            json!({
                "path": "/workspace/windows.txt",
                "expected_hash": expected_hash,
                "old_text": "beta\n",
                "new_text": "gamma\n"
            }),
            &context,
        )
        .await;

    expect_success(result);
    assert_eq!(
        store.content("/windows.txt").unwrap(),
        "\u{feff}alpha\r\ngamma\r\n"
    );
}

#[tokio::test]
async fn test_edit_file_preserves_cr_line_endings() {
    let store = Arc::new(MockFileStore::default());
    store.add_text_file("/classic-mac.txt", "alpha\rbeta\r");
    let context = make_context(store.clone());
    let expected_hash = read_hash(&context, "/workspace/classic-mac.txt").await;

    let result = EditFileTool
        .execute_with_context(
            json!({
                "path": "/workspace/classic-mac.txt",
                "expected_hash": expected_hash,
                "old_text": "beta\n",
                "new_text": "gamma\n"
            }),
            &context,
        )
        .await;

    expect_success(result);
    assert_eq!(store.content("/classic-mac.txt").unwrap(), "alpha\rgamma\r");
}

#[tokio::test]
async fn test_edit_file_rebases_exact_edits_over_unrelated_stale_change() {
    let store = Arc::new(MockFileStore::default());
    store.add_text_file("/stale.txt", "title\nold value\nfooter\n");
    let context = make_context(store.clone());
    let stale_hash = read_hash(&context, "/workspace/stale.txt").await;
    store.add_text_file("/stale.txt", "new title\nold value\nfooter\n");

    let result = EditFileTool
        .execute_with_context(
            json!({
                "path": "/workspace/stale.txt",
                "expected_hash": stale_hash,
                "edits": [
                    {"old_text": "old value", "new_text": "new value"},
                    {"old_text": "footer", "new_text": "new footer"}
                ]
            }),
            &context,
        )
        .await;

    let value = expect_success(result);
    assert_eq!(
        store.content("/stale.txt").unwrap(),
        "new title\nnew value\nnew footer\n"
    );
    assert_eq!(value["applied_edits"], 2);
    assert_eq!(value["rebased"], true);
    assert_ne!(value["previous_content_hash"], stale_hash);
}

#[tokio::test]
async fn test_edit_file_rejects_stale_target_conflict_without_changes() {
    let store = Arc::new(MockFileStore::default());
    store.add_text_file("/stale-conflict.txt", "title\nold value\n");
    let context = make_context(store.clone());
    let stale_hash = read_hash(&context, "/workspace/stale-conflict.txt").await;
    store.add_text_file("/stale-conflict.txt", "title\nother writer value\n");

    let result = EditFileTool
        .execute_with_context(
            json!({
                "path": "/workspace/stale-conflict.txt",
                "expected_hash": stale_hash,
                "edits": [
                    {"old_text": "title", "new_text": "new title"},
                    {"old_text": "old value", "new_text": "new value"}
                ]
            }),
            &context,
        )
        .await;

    assert!(expect_tool_error(result).contains("Could not find an exact match"));
    assert_eq!(
        store.content("/stale-conflict.txt").unwrap(),
        "title\nother writer value\n"
    );
}

#[tokio::test]
async fn test_edit_file_rejects_stale_ambiguity_without_changes() {
    let store = Arc::new(MockFileStore::default());
    store.add_text_file("/stale-ambiguous.txt", "header\nunique target\n");
    let context = make_context(store.clone());
    let stale_hash = read_hash(&context, "/workspace/stale-ambiguous.txt").await;
    store.add_text_file(
        "/stale-ambiguous.txt",
        "header\nunique target\nunique target\n",
    );

    let result = EditFileTool
        .execute_with_context(
            json!({
                "path": "/workspace/stale-ambiguous.txt",
                "expected_hash": stale_hash,
                "edits": [{"old_text": "unique target", "new_text": "replacement"}]
            }),
            &context,
        )
        .await;

    assert!(expect_tool_error(result).contains("matched multiple locations"));
    assert_eq!(
        store.content("/stale-ambiguous.txt").unwrap(),
        "header\nunique target\nunique target\n"
    );
}

#[tokio::test]
async fn test_edit_file_rejects_binary_file() {
    let store = Arc::new(MockFileStore::default());
    store.add_base64_file("/image.png", "aGVsbG8=");
    let context = make_context(store.clone());
    let expected_hash = read_hash(&context, "/workspace/image.png").await;

    let result = EditFileTool
        .execute_with_context(
            json!({
                "path": "/workspace/image.png",
                "expected_hash": expected_hash,
                "old_text": "hello",
                "new_text": "goodbye"
            }),
            &context,
        )
        .await;

    assert!(expect_tool_error(result).contains("only supports text files"));
}

#[tokio::test]
async fn test_read_file_detects_image_from_content_without_extension() {
    use base64::Engine as _;

    let store = Arc::new(MockFileStore::default());
    let png = b"\x89PNG\r\n\x1a\nimage data";
    let encoded = base64::engine::general_purpose::STANDARD.encode(png);
    store.add_base64_file("/diagram", &encoded);
    let context = make_context(store);

    let result = ReadFileTool
        .execute_with_context(json!({"path": "/workspace/diagram"}), &context)
        .await;

    match result {
        ToolExecutionResult::SuccessWithImages { result, images } => {
            assert_eq!(result["media_type"], "image/png");
            assert_eq!(images.len(), 1);
            assert_eq!(images[0].media_type, "image/png");
            assert_eq!(images[0].base64, encoded);
        }
        other => panic!("Expected image success, got {other:?}"),
    }
}

#[tokio::test]
async fn test_read_file_returns_pdf_as_native_document() {
    use base64::Engine as _;

    let store = Arc::new(MockFileStore::default());
    let encoded = base64::engine::general_purpose::STANDARD.encode(b"%PDF-1.7\n%body");
    store.add_base64_file("/attachments/a1/report.pdf", &encoded);
    let context = make_context(store);

    let result = ReadFileTool
        .execute_with_context(json!({"path": "/attachments/a1/report.pdf"}), &context)
        .await;

    match result {
        ToolExecutionResult::SuccessWithImages { result, images } => {
            assert_eq!(result["media_type"], "application/pdf");
            assert_eq!(images.len(), 1);
            assert!(images[0].is_document());
            assert_eq!(images[0].base64, encoded);
        }
        other => panic!("Expected document success, got {other:?}"),
    }
}

#[tokio::test]
async fn test_read_file_non_image_binary_omits_base64_content() {
    let store = Arc::new(MockFileStore::default());
    store.add_base64_file("/archive.png", "UEsDBAoAAAAAAA==");
    let context = make_context(store);

    let result = ReadFileTool
        .execute_with_context(json!({"path": "/workspace/archive.png"}), &context)
        .await;
    let value = expect_success(result);

    assert_eq!(value["content_type"], "binary");
    assert_eq!(value["encoding"], "base64");
    assert_eq!(value["truncation"]["truncated"], false);
    assert_eq!(value["truncation"]["bytes_returned"], 0);
    assert!(value.get("content").is_none());
    assert!(value.get("content_hash").is_some());
}

#[tokio::test]
async fn test_edit_file_rejects_directory() {
    let store = Arc::new(MockFileStore::default());
    store.add_directory("/docs");
    let context = make_context(store);

    let result = EditFileTool
        .execute_with_context(
            json!({
                "path": "/workspace/docs",
                "expected_hash": "sha256:anything",
                "old_text": "hello",
                "new_text": "goodbye"
            }),
            &context,
        )
        .await;

    assert!(expect_tool_error(result).contains("is a directory"));
}

#[tokio::test]
async fn test_edit_file_rejects_missing_match() {
    let store = Arc::new(MockFileStore::default());
    store.add_text_file("/missing.txt", "hello");
    let context = make_context(store.clone());
    let expected_hash = read_hash(&context, "/workspace/missing.txt").await;

    let result = EditFileTool
        .execute_with_context(
            json!({
                "path": "/workspace/missing.txt",
                "expected_hash": expected_hash,
                "old_text": "absent",
                "new_text": "present"
            }),
            &context,
        )
        .await;

    assert!(expect_tool_error(result).contains("Could not find an exact match"));
}

#[tokio::test]
async fn test_edit_file_rejects_ambiguous_match() {
    let store = Arc::new(MockFileStore::default());
    store.add_text_file("/ambiguous.txt", "hello\nhello\n");
    let context = make_context(store.clone());
    let expected_hash = read_hash(&context, "/workspace/ambiguous.txt").await;

    let result = EditFileTool
        .execute_with_context(
            json!({
                "path": "/workspace/ambiguous.txt",
                "expected_hash": expected_hash,
                "old_text": "hello",
                "new_text": "goodbye"
            }),
            &context,
        )
        .await;

    assert!(expect_tool_error(result).contains("matched multiple locations"));
}

#[tokio::test]
async fn test_edit_file_rejects_overlapping_batch_edits() {
    let store = Arc::new(MockFileStore::default());
    store.add_text_file("/overlap.txt", "abcdef");
    let context = make_context(store.clone());
    let expected_hash = read_hash(&context, "/workspace/overlap.txt").await;

    let result = EditFileTool
        .execute_with_context(
            json!({
                "path": "/workspace/overlap.txt",
                "expected_hash": expected_hash,
                "edits": [
                    {"old_text": "abcd", "new_text": "WXYZ"},
                    {"old_text": "cdef", "new_text": "1234"}
                ]
            }),
            &context,
        )
        .await;

    assert!(expect_tool_error(result).contains("Edits overlap"));
}

#[tokio::test]
async fn test_edit_file_rejects_missing_expected_hash() {
    let store = Arc::new(MockFileStore::default());
    store.add_text_file("/hashless.txt", "hello");
    let context = make_context(store);

    let result = EditFileTool
        .execute_with_context(
            json!({
                "path": "/workspace/hashless.txt",
                "old_text": "hello",
                "new_text": "goodbye"
            }),
            &context,
        )
        .await;

    assert!(expect_tool_error(result).contains("Missing required parameter: expected_hash"));
}

#[tokio::test]
async fn test_edit_file_rejects_readonly_target() {
    let store = Arc::new(MockFileStore::default());
    store.add_readonly_text_file("/readonly.txt", "hello");
    let context = make_context(store.clone());
    let expected_hash = read_hash(&context, "/workspace/readonly.txt").await;

    let result = EditFileTool
        .execute_with_context(
            json!({
                "path": "/workspace/readonly.txt",
                "expected_hash": expected_hash,
                "old_text": "hello",
                "new_text": "goodbye"
            }),
            &context,
        )
        .await;

    assert!(expect_tool_error(result).contains("readonly"));
}

#[tokio::test]
async fn test_edit_file_detects_concurrent_change_during_write() {
    let store = Arc::new(MockFileStore::default());
    store.add_text_file("/race.txt", "hello");
    store.inject_conditional_write_change("/race.txt", StoredFile::text("hola"));
    let context = make_context(store.clone());
    let expected_hash = read_hash(&context, "/workspace/race.txt").await;

    let result = EditFileTool
        .execute_with_context(
            json!({
                "path": "/workspace/race.txt",
                "expected_hash": expected_hash,
                "old_text": "hello",
                "new_text": "goodbye"
            }),
            &context,
        )
        .await;

    assert!(expect_tool_error(result).contains("changed since the last read"));
    assert_eq!(store.content("/race.txt").unwrap(), "hola");
}

#[tokio::test]
async fn test_edit_file_truncates_large_diffs() {
    let store = Arc::new(MockFileStore::default());
    let original = format!("{}\n", "a".repeat(MAX_EDIT_DIFF_CHARS + 2000));
    let replacement = format!("{}\n", "b".repeat(MAX_EDIT_DIFF_CHARS + 2000));
    store.add_text_file("/large.txt", &original);
    let context = make_context(store.clone());
    let expected_hash = read_hash(&context, "/workspace/large.txt").await;

    let result = EditFileTool
        .execute_with_context(
            json!({
                "path": "/workspace/large.txt",
                "expected_hash": expected_hash,
                "old_text": original,
                "new_text": replacement
            }),
            &context,
        )
        .await;
    let value = expect_success(result);

    assert_eq!(value["diff_truncated"], true);
    assert!(
        value["diff"]
            .as_str()
            .unwrap()
            .contains("diff truncated after")
    );
}

// EVE-249: Content-type detection tests
#[test]
fn test_content_type_log_files() {
    assert_eq!(content_type_from_extension("/app.log"), ContentType::Log);
    assert_eq!(content_type_from_extension("/build.out"), ContentType::Log);
    assert_eq!(content_type_from_extension("/debug.LOG"), ContentType::Log);
}

#[test]
fn test_content_type_csv_files() {
    assert_eq!(content_type_from_extension("/data.csv"), ContentType::Csv);
    assert_eq!(content_type_from_extension("/export.tsv"), ContentType::Csv);
    assert_eq!(content_type_from_extension("/data.CSV"), ContentType::Csv);
}

#[test]
fn test_content_type_binary_files() {
    assert_eq!(
        content_type_from_extension("/app.wasm"),
        ContentType::Binary
    );
    assert_eq!(content_type_from_extension("/lib.so"), ContentType::Binary);
    assert_eq!(
        content_type_from_extension("/archive.zip"),
        ContentType::Binary
    );
    assert_eq!(
        content_type_from_extension("/font.woff2"),
        ContentType::Binary
    );
}

#[test]
fn test_content_type_minified_files() {
    assert_eq!(
        content_type_from_extension("/bundle.min.js"),
        ContentType::Minified
    );
    assert_eq!(
        content_type_from_extension("/styles.min.css"),
        ContentType::Minified
    );
}

#[test]
fn test_content_type_text_files() {
    assert_eq!(content_type_from_extension("/main.rs"), ContentType::Text);
    assert_eq!(content_type_from_extension("/index.ts"), ContentType::Text);
    assert_eq!(content_type_from_extension("/README.md"), ContentType::Text);
    assert_eq!(
        content_type_from_extension("/config.json"),
        ContentType::Text
    );
}

#[test]
fn test_content_type_minified_before_generic_js() {
    // .min.js should be Minified, not Text
    assert_eq!(
        content_type_from_extension("/bundle.min.js"),
        ContentType::Minified
    );
    // Plain .js should be Text
    assert_eq!(content_type_from_extension("/app.js"), ContentType::Text);
}

#[test]
fn test_effective_read_defaults_explicit_wins() {
    // When user provides both offset and limit, don't override
    let (_, mode) = effective_read_defaults("/app.log", true, true);
    assert_eq!(mode, ReadMode::FromOffset);
}

#[test]
fn test_effective_read_defaults_log_tail() {
    let (limit, mode) = effective_read_defaults("/app.log", false, false);
    assert_eq!(limit, 500);
    assert_eq!(mode, ReadMode::FromEnd);
}

#[test]
fn test_effective_read_defaults_csv() {
    let (limit, mode) = effective_read_defaults("/data.csv", false, false);
    assert_eq!(limit, 100);
    assert_eq!(mode, ReadMode::FromOffset);
}

#[test]
fn test_effective_read_defaults_binary() {
    let (_, mode) = effective_read_defaults("/app.wasm", false, false);
    assert_eq!(mode, ReadMode::MetadataOnly);
}

#[test]
fn host_backed_tool_schemas_contain_no_workspace_guidance() {
    let presentation = FilePathPresentation::from_file_store(Some(
        &MockFileStore::with_display_root("/repo") as &dyn SessionFileSystem,
    ));
    for (tool_name, schema) in filesystem_tool_schemas_with_presentation(&presentation) {
        assert!(
            !schema_contains_workspace(&schema),
            "tool '{tool_name}' schema must not advertise /workspace for host-backed roots"
        );
        if tool_name == "list_directory" {
            assert_eq!(schema["properties"]["path"]["default"], "/repo");
        }
    }
}

#[test]
fn vfs_tool_schemas_advertise_workspace_identity() {
    let presentation = FilePathPresentation::vfs();
    let schemas = filesystem_tool_schemas_with_presentation(&presentation);
    let path_tools = [
        "read_file",
        "read_many_files",
        "write_file",
        "edit_file",
        "list_directory",
    ];
    for tool_name in path_tools {
        let schema = schemas
            .iter()
            .find(|(name, _)| name == tool_name)
            .map(|(_, schema)| schema)
            .expect("schema present");
        assert!(
            schema_contains_workspace(schema),
            "tool '{tool_name}' schema should mention /workspace for VFS sessions"
        );
    }
    assert_eq!(
        schemas
            .iter()
            .find(|(name, _)| name == "list_directory")
            .unwrap()
            .1["properties"]["path"]["default"],
        "/workspace"
    );
}

#[tokio::test]
async fn assembled_prompt_uses_host_root_without_workspace_guidance() {
    use self::capabilities::{CapabilityRegistry, collect_capabilities_with_configs};
    use everruns_contracts::CapabilityRef as AgentCapabilityConfig;

    let store = Arc::new(MockFileStore::with_display_root("/repo"));
    let ctx = SystemPromptContext {
        file_store: Some(store),
        ..SystemPromptContext::without_file_store(SessionId::new())
    };
    let mut registry = CapabilityRegistry::new();
    registry.register(FileSystemCapability);
    let collected = collect_capabilities_with_configs(
        &[AgentCapabilityConfig::new(
            SESSION_FILE_SYSTEM_CAPABILITY_ID,
        )],
        &registry,
        &ctx,
    )
    .await;

    let prompt = collected.system_prompt_prefix().expect("system prompt");
    assert!(prompt.contains("Workspace root: `/repo`"));
    assert!(!prompt.contains("/workspace"));
}

#[tokio::test]
async fn list_directory_without_path_uses_workspace_display_root() {
    // File tools run behind MountFs; the mounted primary presents the stable
    // host-agnostic /workspace root rather than the backend's host path.
    let store = Arc::new(MockFileStore::with_display_root("/repo"));
    store.add_text_file("/notes.txt", "hello");
    let context = make_context(store);

    let result = ListDirectoryTool
        .execute_with_context(json!({}), &context)
        .await;
    let value = expect_success(result);

    assert_eq!(value["path"], "/workspace");
}
