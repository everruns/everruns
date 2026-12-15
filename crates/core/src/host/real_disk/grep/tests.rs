#![allow(clippy::unwrap_used, clippy::expect_used)]
use super::*;
use crate::session_file::GREP_MAX_RETURN_BYTES;
use tempfile::TempDir;

fn budget() -> ScanBudget {
    ScanBudget::new(CancellationToken::new())
}
fn run(root: &Path, options: &GrepOptions, budget: &mut ScanBudget) -> Result<GrepSearchResult> {
    scan(root, &Regex::new("needle").unwrap(), None, options, budget)
}

#[tokio::test]
async fn incremental_pages_and_bytes_equal_reference_builder() {
    let root = TempDir::new().unwrap();
    std::fs::create_dir(root.path().join("a")).unwrap();
    let files: Vec<_> = [
        ("a.txt", "first\nneedle λ\nneedle δ\nlast"),
        ("a/child.txt", "before\nneedle child\nafter"),
        ("z.txt", "needle final"),
    ]
    .into_iter()
    .map(|(path, text)| {
        std::fs::write(root.path().join(path), text).unwrap();
        (format!("/{path}"), text.to_owned())
    })
    .collect();
    let store = RealDiskFileStore::new(root.path()).unwrap();
    for context in [0, 1, 20] {
        for offset in [0, 1, 3, 4, usize::MAX] {
            for limit in [0, 1, usize::MAX] {
                for max_bytes in [0, 40, 90, 180, GREP_MAX_RETURN_BYTES] {
                    let options = GrepOptions {
                        before_context: context,
                        after_context: context,
                        offset,
                        limit,
                        max_bytes,
                        path_pattern: None,
                    };
                    let expected = build_grep_search_result(
                        files.clone(),
                        &Regex::new("needle").unwrap(),
                        &options,
                    );
                    let actual = store
                        .grep_files_with_options(SessionId::new(), "needle", &options)
                        .await
                        .unwrap();
                    assert_eq!(
                        serde_json::to_value(actual).unwrap(),
                        serde_json::to_value(expected).unwrap(),
                        "{options:?}"
                    );
                }
            }
        }
    }
}

#[tokio::test]
async fn match_and_response_bounds_are_independent_of_requested_limit() {
    let root = TempDir::new().unwrap();
    let store = RealDiskFileStore::new(root.path()).unwrap();
    std::fs::write(
        root.path().join("many.txt"),
        "needle\n".repeat(MAX_FILE_MATCHES + 1),
    )
    .unwrap();
    let error = store
        .grep_files_with_options(
            SessionId::new(),
            "needle",
            &GrepOptions {
                limit: 1,
                ..Default::default()
            },
        )
        .await
        .unwrap_err();
    assert!(error.to_string().contains("file exceeds match budget"));
    std::fs::write(
        root.path().join("many.txt"),
        "needle\n".repeat(MAX_FILE_MATCHES),
    )
    .unwrap();
    let exact = store
        .grep_files_with_options(
            SessionId::new(),
            "needle",
            &GrepOptions {
                limit: 0,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(exact.total_matches, MAX_FILE_MATCHES);
    assert_eq!(exact.returned_matches, 0);
    std::fs::write(
        root.path().join("many.txt"),
        format!("needle{}", "λ".repeat(100_000)),
    )
    .unwrap();
    let result = store
        .grep_files_with_options(SessionId::new(), "needle", &GrepOptions::default())
        .await
        .unwrap();
    assert!(result.byte_truncated);
    assert_eq!(result.total_matches, 1);
    assert_eq!(result.returned_matches, 1);
    assert!(result.bytes_returned <= GREP_MAX_RETURN_BYTES);
    assert!(result.bytes_total > result.bytes_returned);
    let complete = store
        .grep_files_with_options(
            SessionId::new(),
            "needle",
            &GrepOptions {
                max_bytes: usize::MAX,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert!(!complete.byte_truncated);
    assert_eq!(complete.bytes_returned, complete.bytes_total);
    assert_eq!(complete.matches[0].line.len(), 200_006);
    let error = store
        .grep_files(SessionId::new(), "needle", None)
        .await
        .unwrap_err();
    assert!(matches!(&error, AgentLoopError::Refused(_)));
    assert!(error.to_string().contains("response budget"));
}

#[test]
fn work_budgets_refuse_incomplete_counts_and_allow_the_boundary() {
    let root = TempDir::new().unwrap();
    std::fs::write(root.path().join("file.txt"), "needle").unwrap();
    let mut scan_budget = budget();
    scan_budget.bytes = MAX_SCAN_BYTES - 6;
    assert_eq!(
        run(root.path(), &GrepOptions::default(), &mut scan_budget)
            .unwrap()
            .total_matches,
        1
    );
    let mut scan_budget = budget();
    scan_budget.bytes = MAX_SCAN_BYTES - 5;
    assert!(
        run(root.path(), &GrepOptions::default(), &mut scan_budget)
            .unwrap_err()
            .to_string()
            .contains("input bytes budget")
    );
    let mut scan_budget = budget();
    scan_budget.entries = MAX_WALK_ENTRIES;
    assert!(
        run(root.path(), &GrepOptions::default(), &mut scan_budget)
            .unwrap_err()
            .to_string()
            .contains("walk entries budget")
    );
    let mut scan_budget = budget();
    scan_budget.path_bytes = MAX_PATH_BYTES;
    assert!(
        run(root.path(), &GrepOptions::default(), &mut scan_budget)
            .unwrap_err()
            .to_string()
            .contains("candidate paths budget")
    );
    let mut scan_budget = budget();
    scan_budget.deadline = Instant::now();
    assert!(
        run(root.path(), &GrepOptions::default(), &mut scan_budget)
            .unwrap_err()
            .to_string()
            .contains("time budget")
    );
    let mut scan_budget = budget();
    scan_budget.cancel.cancel();
    assert!(
        run(root.path(), &GrepOptions::default(), &mut scan_budget)
            .unwrap_err()
            .to_string()
            .contains("cancelled")
    );
}

#[test]
fn file_reads_are_bounded_even_when_a_file_grows_after_metadata() {
    // Model the reader after a successful small-file stat, followed by growth.
    // The same bounded read path is used for regular files after metadata.
    let mut scan_budget = budget();
    let reader = std::io::Cursor::new(vec![b'x'; MAX_FILE_BYTES * 2]);
    assert!(read_contents(reader, &mut scan_budget).unwrap().is_none());
    assert_eq!(scan_budget.bytes, MAX_FILE_BYTES + 1);
    let reader = std::io::Cursor::new(vec![b'x'; MAX_FILE_BYTES]);
    assert_eq!(
        read_contents(reader, &mut budget()).unwrap().unwrap().len(),
        MAX_FILE_BYTES
    );
}

#[tokio::test]
async fn filters_binary_ignore_and_symlink_rules_survive_incremental_scan() {
    let root = TempDir::new().unwrap();
    std::fs::create_dir_all(root.path().join(".git/info")).unwrap();
    std::fs::write(root.path().join(".git/info/exclude"), "info-ignored.txt\n").unwrap();
    std::fs::write(root.path().join(".git/secret.txt"), "needle git").unwrap();
    std::fs::write(root.path().join(".gitignore"), "ignored.txt\n").unwrap();
    std::fs::write(root.path().join(".ignore"), "also-ignored.txt\n").unwrap();
    for name in [
        "visible.txt",
        ".hidden.txt",
        "ignored.txt",
        "also-ignored.txt",
        "info-ignored.txt",
    ] {
        std::fs::write(root.path().join(name), "needle").unwrap();
    }
    std::fs::write(root.path().join("binary.txt"), b"needle\0").unwrap();
    std::fs::write(root.path().join("invalid.txt"), b"needle\xff").unwrap();
    std::fs::write(
        root.path().join("large.txt"),
        vec![b'x'; MAX_FILE_BYTES + 1],
    )
    .unwrap();
    let outside = TempDir::new().unwrap();
    std::fs::write(outside.path().join("secret.txt"), "needle secret").unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(outside.path(), root.path().join("linked")).unwrap();
        std::os::unix::fs::symlink(
            outside.path().join("secret.txt"),
            root.path().join("link.txt"),
        )
        .unwrap();
        use std::os::unix::ffi::OsStringExt;
        std::fs::write(
            root.path()
                .join(std::ffi::OsString::from_vec(b"bad\xff.txt".to_vec())),
            "needle",
        )
        .unwrap();
    }
    let store = RealDiskFileStore::new(root.path()).unwrap();
    let result = store
        .grep_files_with_options(
            SessionId::new(),
            "needle",
            &GrepOptions {
                path_pattern: Some("/workspace/*.txt".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(
        result
            .matches
            .iter()
            .map(|m| m.path.as_str())
            .collect::<Vec<_>>(),
        ["/.git/secret.txt", "/.hidden.txt", "/visible.txt"]
    );
    // Hidden Git metadata follows the configured ignore files, just like the
    // previous walker; hidden(false) does not exclude .git by itself.
    std::fs::write(root.path().join(".ignore"), ".git/\nalso-ignored.txt\n").unwrap();
    let excluded = store
        .grep_files_with_options(
            SessionId::new(),
            "needle",
            &GrepOptions {
                path_pattern: Some("/workspace/*.txt".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(
        excluded
            .matches
            .iter()
            .map(|hit| hit.path.as_str())
            .collect::<Vec<_>>(),
        ["/.hidden.txt", "/visible.txt"]
    );
    assert!(
        store
            .grep_files_with_options(
                SessionId::new(),
                "needle",
                &GrepOptions {
                    path_pattern: Some("../secret.txt".into()),
                    ..Default::default()
                }
            )
            .await
            .is_err()
    );
    #[cfg(unix)]
    {
        // A candidate replaced after discovery is checked again at read time.
        std::fs::remove_file(root.path().join("visible.txt")).unwrap();
        std::os::unix::fs::symlink(
            outside.path().join("secret.txt"),
            root.path().join("visible.txt"),
        )
        .unwrap();
        assert!(
            read_file(root.path(), "visible.txt", &mut budget())
                .unwrap()
                .is_none()
        );
    }
}

#[test]
fn dropping_the_actual_search_future_cancels_its_blocking_worker() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .max_blocking_threads(1)
        .enable_all()
        .build()
        .unwrap();
    let (started, wait_started) = std::sync::mpsc::channel();
    let (release, wait_release) = std::sync::mpsc::channel();
    let blocker = runtime.spawn_blocking(move || {
        started.send(()).unwrap();
        let _ = wait_release.recv();
    });
    wait_started.recv().unwrap();
    let root = TempDir::new().unwrap();
    let cancel = CancellationToken::new();
    runtime.block_on(async {
        // Keep the scan queued so it cannot finish before we drop its future.
        let mut future = Box::pin(search(
            root.path().to_owned(),
            Regex::new("needle").unwrap(),
            None,
            GrepOptions::default(),
            cancel.clone(),
        ));
        assert!(futures::poll!(future.as_mut()).is_pending());
        drop(future);
        assert!(cancel.is_cancelled());
        release.send(()).unwrap();
        blocker.await.unwrap();
    });
}

#[tokio::test]
async fn unbounded_mount_requests_refuse_memory_overflow_instead_of_losing_totals() {
    let root = TempDir::new().unwrap();
    for index in 0..24 {
        let name = format!("{index:02}-{}.txt", "p".repeat(180));
        std::fs::write(root.path().join(name), "needle\n".repeat(1_000)).unwrap();
    }
    let store = Arc::new(RealDiskFileStore::new(root.path()).unwrap());
    let bounded = store
        .grep_files_with_options(SessionId::new(), "needle", &GrepOptions::default())
        .await
        .unwrap();
    assert_eq!(bounded.total_matches, 24_000);
    assert!(bounded.byte_truncated);
    assert!(bounded.bytes_returned <= GREP_MAX_RETURN_BYTES);
    let options = GrepOptions {
        max_bytes: usize::MAX,
        ..Default::default()
    };
    assert!(
        store
            .grep_files_with_options(SessionId::new(), "needle", &options)
            .await
            .unwrap_err()
            .to_string()
            .contains("result exceeds memory budget")
    );
    let mounts = MountFs::new(store).with_mount(
        "/extra",
        Arc::new(crate::host::InMemorySessionFileStore::new()),
        "/",
    );
    let error = mounts
        .grep_files_with_options(
            SessionId::new(),
            "needle",
            &GrepOptions {
                limit: 1,
                ..Default::default()
            },
        )
        .await
        .unwrap_err();
    assert!(error.to_string().contains("result exceeds memory budget"));
}
