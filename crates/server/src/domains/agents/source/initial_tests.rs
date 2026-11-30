use super::{test_support::*, *};
use base64::{Engine, engine::general_purpose::STANDARD};
use std::collections::BTreeMap;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const PARENT: &str = "1111111111111111111111111111111111111111";
const BASE_TREE: &str = "2222222222222222222222222222222222222222";
const PUBLISHED: &str = "3333333333333333333333333333333333333333";
const FIRST: &str = "4444444444444444444444444444444444444444";

fn target() -> SourceLocation {
    SourceLocation {
        path: "agents/support".into(),
        ..location()
    }
}

async fn preview(ctx: &Ctx, id: &str, location: SourceLocation) -> Result<Value, CommandError> {
    PreviewAgentSource {
        agent_id: id.into(),
        req: location,
        github_account: None,
    }
    .run(ctx)
    .await
}

async fn connect_with(
    ctx: &Ctx,
    id: &str,
    location: SourceLocation,
    mode: SourceMode,
    preview: &Value,
) -> Result<AgentSourceStatus, CommandError> {
    ConnectAgentSource {
        agent_id: id.into(),
        req: ConnectSourceRequest {
            mode,
            location,
            github_account: None,
            commit: preview["commit"].as_str().unwrap().into(),
            agent_digest: preview["agent_digest"].as_str().unwrap().into(),
            expected_generation: None,
        },
    }
    .run(ctx)
    .await
}

/// Sync with GitHub, the way the UI does it: preview, then connect two-way.
async fn sync(
    ctx: &Ctx,
    id: &str,
    location: SourceLocation,
) -> Result<AgentSourceStatus, CommandError> {
    let reviewed = preview(ctx, id, location.clone()).await?;
    assert_eq!(reviewed["initial"], true, "{reviewed}");
    assert_eq!(reviewed["valid"], true, "{reviewed}");
    connect_with(ctx, id, location, SourceMode::TwoWay, &reviewed).await
}

async fn mount(remote: &MockServer, verb: &str, p: &str, status: u16, value: Value) {
    Mock::given(method(verb))
        .and(path(p))
        .respond_with(ResponseTemplate::new(status).set_body_json(value))
        .mount(remote)
        .await;
}

async fn repository(remote: &MockServer, branches: Value) {
    get(
        remote,
        "/repos/acme/agents",
        json!({"id":123,"full_name":"acme/agents","default_branch":"main"}),
    )
    .await;
    get(remote, "/repos/acme/agents/branches", branches).await;
}

/// The branch before the first sync, served for `reads` ref reads: one unrelated
/// file, plus agents/support when `existing`.
async fn before(remote: &MockServer, existing: bool, reads: u64) {
    Mock::given(method("GET"))
        .and(path("/repos/acme/agents/git/ref/heads/main"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"object":{"sha":PARENT}})))
        .up_to_n_times(reads)
        .with_priority(1)
        .mount(remote)
        .await;
    get(
        remote,
        &format!("/repos/acme/agents/git/commits/{PARENT}"),
        json!({"tree":{"sha":BASE_TREE}}),
    )
    .await;
    let mut root =
        vec![json!({"path":"README.md","mode":"100644","type":"blob","sha":"5".repeat(40)})];
    if existing {
        root.push(json!({"path":"agents","mode":"040000","type":"tree","sha":"6".repeat(40)}));
        get(
            remote,
            &format!("/repos/acme/agents/git/trees/{}", "7".repeat(40)),
            json!({"truncated":false,"tree":[{"path":"notes.txt","mode":"100644","type":"blob","sha":"8".repeat(40)}]}),
        )
        .await;
        get(
            remote,
            &format!("/repos/acme/agents/git/trees/{}", "6".repeat(40)),
            json!({"truncated":false,"tree":[{"path":"support","mode":"040000","type":"tree","sha":"7".repeat(40)}]}),
        )
        .await;
    }
    get(
        remote,
        &format!("/repos/acme/agents/git/trees/{BASE_TREE}"),
        json!({"truncated":false,"tree":root}),
    )
    .await;
}

/// The branch GitHub serves after publication: `files` below agents/support.
async fn after(remote: &MockServer, files: &BTreeMap<String, Vec<u8>>) {
    get(
        remote,
        "/repos/acme/agents/git/ref/heads/main",
        json!({"object":{"sha":PUBLISHED}}),
    )
    .await;
    let (root, agents, support) = ("a".repeat(40), "b".repeat(40), "c".repeat(40));
    get(
        remote,
        &format!("/repos/acme/agents/git/commits/{PUBLISHED}"),
        json!({"tree":{"sha":root}}),
    )
    .await;
    get(
        remote,
        &format!("/repos/acme/agents/git/trees/{root}"),
        json!({"truncated":false,"tree":[{"path":"agents","mode":"040000","type":"tree","sha":agents}]}),
    )
    .await;
    get(
        remote,
        &format!("/repos/acme/agents/git/trees/{agents}"),
        json!({"truncated":false,"tree":[{"path":"support","mode":"040000","type":"tree","sha":support}]}),
    )
    .await;
    let entries: Vec<_> = files
        .iter()
        .enumerate()
        .map(|(i, (p, b))| json!({"path":p,"mode":"100644","type":"blob","size":b.len(),"sha":format!("{:040x}", i + 100)}))
        .collect();
    get(
        remote,
        &format!("/repos/acme/agents/git/trees/{support}"),
        json!({"truncated":false,"tree":entries}),
    )
    .await;
    for (i, bytes) in files.values().enumerate() {
        get(
            remote,
            &format!("/repos/acme/agents/git/blobs/{:040x}", i + 100),
            json!({"encoding":"base64","content":STANDARD.encode(bytes)}),
        )
        .await;
    }
}

async fn writes(remote: &MockServer) {
    mount(
        remote,
        "POST",
        "/repos/acme/agents/git/blobs",
        201,
        json!({"sha":"d".repeat(40)}),
    )
    .await;
    mount(
        remote,
        "POST",
        "/repos/acme/agents/git/trees",
        201,
        json!({"sha":"e".repeat(40)}),
    )
    .await;
    mount(
        remote,
        "POST",
        "/repos/acme/agents/git/commits",
        201,
        json!({"sha":PUBLISHED}),
    )
    .await;
    mount(
        remote,
        "PATCH",
        "/repos/acme/agents/git/refs/heads/main",
        200,
        json!({"object":{"sha":PUBLISHED}}),
    )
    .await;
}

async fn bodies(remote: &MockServer, verb: &str, suffix: &str) -> Vec<Value> {
    remote
        .received_requests()
        .await
        .unwrap()
        .into_iter()
        .filter(|r| r.method.as_str() == verb && r.url.path().ends_with(suffix))
        .map(|r| serde_json::from_slice(&r.body).unwrap())
        .collect()
}

async fn mutations(remote: &MockServer) -> usize {
    remote
        .received_requests()
        .await
        .unwrap()
        .iter()
        .filter(|r| r.method.as_str() != "GET")
        .count()
}

async fn files(ctx: &Ctx, id: &str) -> BTreeMap<String, Vec<u8>> {
    write::local_package(ctx, id)
        .await
        .unwrap()
        .folder_entries()
        .unwrap()
}

#[tokio::test]
async fn first_sync_writes_a_new_folder_without_force_and_binds_two_way() {
    let (ctx, remote, id) = setup().await;
    let files = files(&ctx, &id).await;
    repository(&remote, json!([{"name":"main"}])).await;
    before(&remote, false, 2).await;
    writes(&remote).await;
    after(&remote, &files).await;

    let status = sync(&ctx, &id, target()).await.unwrap();
    assert_eq!(status.mode, "two_way");
    assert_eq!(status.applied_commit.as_deref(), Some(PUBLISHED));
    assert_eq!(status.path, "agents/support");

    let blobs = bodies(&remote, "POST", "/git/blobs").await;
    let mut written: Vec<_> = blobs
        .iter()
        .map(|b| STANDARD.decode(b["content"].as_str().unwrap()).unwrap())
        .collect();
    let mut expected: Vec<_> = files.values().cloned().collect();
    written.sort();
    expected.sort();
    assert_eq!(written, expected);
    let tree = &bodies(&remote, "POST", "/git/trees").await[0];
    assert_eq!(
        tree["base_tree"], BASE_TREE,
        "unrelated files stay in place"
    );
    let paths: Vec<_> = tree["tree"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["path"].as_str().unwrap().to_string())
        .collect();
    assert!(
        paths.iter().all(|p| p.starts_with("agents/support/")),
        "{paths:?}"
    );
    assert!(paths.contains(&"agents/support/agent.toml".to_string()));
    let commit = &bodies(&remote, "POST", "/git/commits").await[0];
    assert_eq!(commit["parents"], json!([PARENT]));
    let reference = &bodies(&remote, "PATCH", "/git/refs/heads/main").await[0];
    assert_eq!(reference["force"], false);

    // The written package is the shared baseline: an idle check writes nothing.
    let writes_before = mutations(&remote).await;
    SyncAgentSource {
        agent_id: id.clone(),
    }
    .run(&ctx)
    .await
    .unwrap();
    assert!(reconcile_one(&ctx).await.unwrap());
    assert_eq!(mutations(&remote).await, writes_before);
    let status = GetAgentSource { agent_id: id }
        .run(&ctx)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(status.status, "synced", "{status:?}");
}

#[tokio::test]
async fn first_sync_starts_an_empty_repository_on_its_default_branch() {
    let (ctx, remote, id) = setup().await;
    let files = files(&ctx, &id).await;
    repository(&remote, json!([])).await;
    mount(
        &remote,
        "PUT",
        "/repos/acme/agents/contents/agents/support/agent.toml",
        201,
        json!({"commit":{"sha":FIRST}}),
    )
    .await;
    get(
        &remote,
        &format!("/repos/acme/agents/git/commits/{FIRST}"),
        json!({"tree":{"sha":BASE_TREE}}),
    )
    .await;
    writes(&remote).await;
    after(&remote, &files).await;

    let status = sync(&ctx, &id, target()).await.unwrap();
    assert_eq!(status.mode, "two_way");
    assert_eq!(status.applied_commit.as_deref(), Some(PUBLISHED));

    let first = &bodies(&remote, "PUT", "/contents/agents/support/agent.toml").await[0];
    assert!(
        first.get("branch").is_none(),
        "the first commit lands on the default branch"
    );
    assert_eq!(
        STANDARD.decode(first["content"].as_str().unwrap()).unwrap(),
        files["agent.toml"]
    );
    let tree = &bodies(&remote, "POST", "/git/trees").await[0];
    assert_eq!(tree["base_tree"], BASE_TREE);
    let commit = &bodies(&remote, "POST", "/git/commits").await[0];
    assert_eq!(commit["parents"], json!([FIRST]));
}

#[tokio::test]
async fn an_existing_folder_is_read_never_written() {
    let (ctx, remote, id) = setup().await;
    repository(&remote, json!([{"name":"main"}])).await;
    before(&remote, true, 100).await;
    writes(&remote).await;
    // agents/support exists without a manifest: it is a source to read, so the
    // usual package errors apply and nothing is written.
    let err = preview(&ctx, &id, target()).await.unwrap_err();
    assert!(err.message().contains("Agent manifest"), "{err:?}");
    let fake = json!({"commit":PARENT,"agent_digest":"0".repeat(64)});
    let err = connect_with(&ctx, &id, target(), SourceMode::TwoWay, &fake)
        .await
        .unwrap_err();
    assert!(err.message().contains("Agent manifest"), "{err:?}");

    // The root of a repository with files is never fresh either.
    let err = preview(&ctx, &id, location()).await.unwrap_err();
    assert!(err.message().contains("Agent manifest"), "{err:?}");
    assert_eq!(mutations(&remote).await, 0);
    assert!(
        GetAgentSource { agent_id: id }
            .run(&ctx)
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn a_fresh_location_needs_two_way_and_the_reviewed_definition() {
    let (ctx, remote, id) = setup().await;
    repository(&remote, json!([{"name":"main"}])).await;
    before(&remote, false, 100).await;
    writes(&remote).await;
    let reviewed = preview(&ctx, &id, target()).await.unwrap();
    assert_eq!(reviewed["commit"], PARENT);
    assert_eq!(reviewed["changes"], json!([]));

    let err = connect_with(&ctx, &id, target(), SourceMode::Pull, &reviewed)
        .await
        .unwrap_err();
    assert!(err.message().contains("two-way"), "{err:?}");

    run(
        &ctx,
        "update_agent",
        json!({"id":id,"system_prompt":"Edited after the preview"}),
    )
    .await
    .unwrap();
    let err = connect_with(&ctx, &id, target(), SourceMode::TwoWay, &reviewed)
        .await
        .unwrap_err();
    assert!(err.message().contains("Preview it again"), "{err:?}");
    assert_eq!(mutations(&remote).await, 0);
}

#[tokio::test]
async fn an_empty_repository_starts_only_on_its_default_branch() {
    let (ctx, remote, id) = setup().await;
    repository(&remote, json!([])).await;
    let err = preview(
        &ctx,
        &id,
        SourceLocation {
            branch: "agents".into(),
            ..target()
        },
    )
    .await
    .unwrap_err();
    assert!(err.message().contains("default branch, main"), "{err:?}");
    let reviewed = preview(&ctx, &id, target()).await.unwrap();
    assert_eq!(reviewed["initial"], true);
    assert_eq!(reviewed["commit"], "");
    assert_eq!(mutations(&remote).await, 0);
}

#[tokio::test]
async fn browsing_an_empty_repository_says_so_instead_of_asking_for_a_retry() {
    let (ctx, remote, id) = setup().await;
    repository(&remote, json!([])).await;
    let options = GetAgentSourceOptions {
        agent_id: id,
        req: SourceOptionsRequest {
            repository: "acme/agents".into(),
            branch: None,
            path: String::new(),
            github_account: None,
        },
    }
    .run(&ctx)
    .await
    .unwrap();
    assert_eq!(options["empty"], true);
    assert_eq!(options["default_branch"], "main");
    assert_eq!(options["paths"], json!([]));

    // Reads that still reach GitHub's empty-repository answer say so plainly.
    mount(
        &remote,
        "GET",
        "/repos/acme/agents/git/ref/heads/main",
        409,
        json!({"message":"Git Repository is empty."}),
    )
    .await;
    let err = github::root(&ctx, &location(), "source-test-token")
        .await
        .unwrap_err();
    assert!(err.message().contains("repository is empty"), "{err:?}");
}
