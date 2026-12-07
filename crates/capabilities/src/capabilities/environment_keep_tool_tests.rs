#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;

use everruns_core::host::{InMemorySessionFileStore, InMemorySessionStorageStore};
use everruns_core::session_files::SessionFileSystem;

use super::super::environment_tools::EnvironmentWriteFileTool;
use super::*;

fn config() -> Value {
    json!({"provider": "core-test-session-sandbox"})
}

/// The fake provider keys files by sandbox, and every test's sandbox shares
/// one id, so each test writes under its own directory.
fn unique_dir() -> String {
    format!("t-{}", uuid::Uuid::now_v7())
}

fn sandbox_context() -> (ToolContext, Arc<InMemorySessionFileStore>) {
    let files = Arc::new(InMemorySessionFileStore::new());
    let context = ToolContext::with_stores(
        everruns_contracts::typed_id::SessionId::new(),
        files.clone(),
        Arc::new(InMemorySessionStorageStore::new()),
    );
    (context, files)
}

async fn write_sandbox(context: &ToolContext, path: &str, content: &str) {
    let result = EnvironmentWriteFileTool::new(config())
        .execute_with_context(json!({"path": path, "content": content}), context)
        .await;
    assert!(
        matches!(result, ToolExecutionResult::Success(_)),
        "{result:?}"
    );
}

async fn keep(context: &ToolContext, arguments: Value) -> ToolExecutionResult {
    EnvironmentKeepFileTool::new(config())
        .execute_with_context(arguments, context)
        .await
}

fn error_text(result: &ToolExecutionResult) -> String {
    match result {
        ToolExecutionResult::ToolError(message) => message.clone(),
        other => panic!("expected a tool error, got {other:?}"),
    }
}

#[tokio::test]
async fn a_kept_file_becomes_a_session_file_at_the_same_path() {
    let (context, files) = sandbox_context();
    let dir = unique_dir();
    write_sandbox(&context, &format!("/workspace/{dir}/report.md"), "# done").await;
    assert!(
        files
            .read_file(context.session_id, &format!("/{dir}/report.md"))
            .await
            .unwrap()
            .is_none(),
        "nothing is copied out of the sandbox on its own"
    );

    let result = keep(
        &context,
        json!({"path": format!("/workspace/{dir}/report.md")}),
    )
    .await;

    let ToolExecutionResult::Success(value) = result else {
        panic!("{result:?}");
    };
    assert_eq!(value["kept_as"], format!("/{dir}/report.md"));
    assert_eq!(value["bytes"], 6);
    let kept = files
        .read_file(context.session_id, &format!("/{dir}/report.md"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(kept.content.as_deref(), Some("# done"));
}

#[tokio::test]
async fn a_file_can_be_kept_under_another_name() {
    let (context, files) = sandbox_context();
    let dir = unique_dir();
    write_sandbox(&context, &format!("/workspace/{dir}/out.bin"), "bytes").await;

    let result = keep(
        &context,
        json!({"path": format!("/workspace/{dir}/out.bin"), "to": format!("/outputs/{dir}.bin")}),
    )
    .await;

    assert!(
        matches!(result, ToolExecutionResult::Success(_)),
        "{result:?}"
    );
    let kept = files
        .read_file(context.session_id, &format!("/outputs/{dir}.bin"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(kept.content.as_deref(), Some("bytes"));
}

#[tokio::test]
async fn a_missing_file_is_a_tool_error_and_keeps_nothing() {
    let (context, files) = sandbox_context();
    let dir = unique_dir();

    let result = keep(&context, json!({"path": format!("/workspace/{dir}/none")})).await;

    assert!(error_text(&result).contains("is not a file"), "{result:?}");
    assert!(
        files
            .read_file(context.session_id, &format!("/{dir}/none"))
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn paths_that_leave_the_tree_are_refused() {
    let (context, _) = sandbox_context();
    for (path, to) in [
        ("/workspace/../etc/passwd", None),
        ("/workspace/a.txt", Some("/x/../../y")),
        ("/workspace", None),
        ("/workspace/a//b", None),
    ] {
        let mut arguments = json!({ "path": path });
        if let Some(to) = to {
            arguments["to"] = json!(to);
        }
        let result = keep(&context, arguments).await;
        assert!(
            matches!(result, ToolExecutionResult::ToolError(_)),
            "{path} {to:?}: {result:?}"
        );
    }
}

#[test]
fn session_paths_follow_the_workspace() {
    assert_eq!(
        session_path("/workspace/a/b.txt", None).unwrap(),
        "/a/b.txt"
    );
    assert_eq!(session_path("a/b.txt", None).unwrap(), "/a/b.txt");
    assert_eq!(
        session_path("/workspace/a.txt", Some("/outputs/a.txt")).unwrap(),
        "/outputs/a.txt"
    );
    assert!(session_path("/workspace/", None).is_err());
    assert!(session_path("/workspace/./a", None).is_err());
}

#[test]
fn permits_bound_bytes_in_flight() {
    assert_eq!(permits(0), 1);
    assert_eq!(permits(1), 1);
    assert_eq!(permits(1024), 1);
    assert_eq!(permits(1025), 2);
    // The largest file fits the budget, so a keep never waits forever.
    assert!(u64::from(permits(KEEP_FILE_MAX)) * PERMIT_BYTES <= KEEP_BYTES_IN_FLIGHT);
}

/// Hard caps, no estimate: a file over the cap is refused from its size
/// alone, before any byte of it is read.
#[tokio::test]
async fn a_file_over_the_cap_is_refused_before_it_is_read() {
    let (context, files) = sandbox_context();
    let dir = unique_dir();
    let big = "x".repeat(KEEP_FILE_MAX as usize + 1);
    write_sandbox(&context, &format!("/workspace/{dir}/big"), &big).await;
    drop(big);

    let result = keep(&context, json!({"path": format!("/workspace/{dir}/big")})).await;

    let message = error_text(&result);
    assert!(message.contains("stays in the sandbox"), "{message}");
    assert!(
        files
            .read_file(context.session_id, &format!("/{dir}/big"))
            .await
            .unwrap()
            .is_none()
    );
}

#[test]
fn a_keep_is_narrated_in_both_locales() {
    use everruns_core::tool_narration::ToolNarrationPhase as Phase;
    assert_eq!(
        narrate_keep(Some("/workspace/a.pdf"), Phase::Started, false),
        "Keeping /workspace/a.pdf"
    );
    assert_eq!(
        narrate_keep(Some("/workspace/a.pdf"), Phase::Completed, false),
        "Kept /workspace/a.pdf"
    );
    assert_eq!(
        narrate_keep(None, Phase::Failed, true),
        "Не вдалося зберегти файл"
    );
}
