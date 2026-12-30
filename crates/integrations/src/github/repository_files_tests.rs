//! A small GitHub (branches, trees, commits, refs) over HTTP, and the session's
//! in-memory files.

use std::sync::Mutex;

use async_trait::async_trait;
use base64::Engine;
use everruns_contracts::error::Result as ContractResult;
use everruns_contracts::runtime::McpResolvedCredential;
use everruns_contracts::runtime::connection_services::UserConnectionResolver;
use everruns_contracts::runtime::mcp_server::McpServerActsAs;
use everruns_contracts::runtime::{GitHubAccess, tools::Tool};
use everruns_contracts::typed_id::SessionId;
use everruns_core::host::{InMemorySessionFileStore, InMemorySessionStorageStore};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate, matchers::any};

use super::super::repositories::repo_tools;
use super::*;

const TOKEN: &str = "ghu_personstoken789";
const FIRST: &str = "1111111111111111111111111111111111111111";

#[derive(Default)]
struct Resolver(Mutex<Vec<GitHubAccess>>);

#[async_trait]
impl UserConnectionResolver for Resolver {
    async fn get_connection_token(&self, _: SessionId, _: &str) -> ContractResult<Option<String>> {
        panic!("repository tools resolve through get_github_token");
    }

    async fn get_github_token(
        &self,
        _: SessionId,
        access: &GitHubAccess,
    ) -> ContractResult<Option<McpResolvedCredential>> {
        self.0.lock().unwrap().push(access.clone());
        Ok(Some(McpResolvedCredential {
            token: TOKEN.to_string(),
            acted_as: access.acts_as,
            // What a person's own sign-in looks like.
            github_installation_scope: None,
        }))
    }
}

type Tree = BTreeMap<String, (String, Vec<u8>)>;

#[derive(Default)]
struct State {
    commits: BTreeMap<String, Tree>,
    trees: BTreeMap<String, Tree>,
    blobs: BTreeMap<String, Vec<u8>>,
    branches: BTreeMap<String, String>,
    messages: Vec<String>,
    forced: bool,
}

#[derive(Clone, Default)]
struct GitHub(Arc<Mutex<State>>);

impl Respond for GitHub {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        assert_eq!(
            request.headers["authorization"].to_str().unwrap(),
            format!("Bearer {TOKEN}")
        );
        let mut state = self.0.lock().unwrap();
        let path = request.url.path();
        let Some(rest) = path.strip_prefix("/repos/acme/app") else {
            return ResponseTemplate::new(404).set_body_json(json!({"message": "Not Found"}));
        };
        let ok = |body: Value| ResponseTemplate::new(200).set_body_json(body);
        let body = || serde_json::from_slice::<Value>(&request.body).unwrap();
        let text = |value: &Value| value.as_str().unwrap().to_string();
        let method = request.method.as_str();
        if rest.is_empty() {
            return ok(json!({"full_name": "acme/app", "default_branch": "main"}));
        }
        if let Some(sha) = rest.strip_prefix("/tarball/") {
            let files = &state.commits[sha];
            let files: Vec<(&str, &[u8])> = files
                .iter()
                .map(|(path, (_, content))| (path.as_str(), content.as_slice()))
                .collect();
            return ResponseTemplate::new(200).set_body_bytes(checkout_files::test_archive(&files));
        }
        let rest = rest.strip_prefix("/git/").expect(path);
        if let Some(branch) = rest.strip_prefix("ref/heads/") {
            return match state.branches.get(branch) {
                Some(sha) => ok(json!({"object": {"sha": sha}})),
                None => ResponseTemplate::new(404).set_body_json(json!({"message": "Not Found"})),
            };
        }
        if let Some(sha) = rest.strip_prefix("trees/") {
            let tree: Vec<Value> = state.commits[sha]
                .iter()
                .map(|(path, (mode, content))| {
                    json!({"path": path, "mode": mode, "type": "blob",
                           "sha": blob_id(content), "size": content.len()})
                })
                .collect();
            return ok(json!({"tree": tree, "truncated": false}));
        }
        if let Some(sha) = rest.strip_prefix("commits/") {
            assert!(state.commits.contains_key(sha));
            return ok(json!({"tree": {"sha": format!("tree-of-{sha}")}}));
        }
        match (method, rest) {
            ("POST", "blobs") => {
                let content = base64::engine::general_purpose::STANDARD
                    .decode(text(&body()["content"]))
                    .unwrap();
                let sha = blob_id(&content);
                state.blobs.insert(sha.clone(), content);
                ok(json!({"sha": sha}))
            }
            ("POST", "trees") => {
                let body = body();
                let base = text(&body["base_tree"]);
                let mut tree = state.commits[base.strip_prefix("tree-of-").unwrap()].clone();
                for entry in body["tree"].as_array().unwrap() {
                    let path = text(&entry["path"]);
                    if let Some(content) = entry["content"].as_str() {
                        tree.insert(path, (text(&entry["mode"]), content.into()));
                    } else if let Some(sha) = entry["sha"].as_str() {
                        tree.insert(path, (text(&entry["mode"]), state.blobs[sha].clone()));
                    } else {
                        tree.remove(&path).expect("deletes a file that is there");
                    }
                }
                let sha = format!("tree{}", state.trees.len());
                state.trees.insert(sha.clone(), tree);
                ok(json!({"sha": sha}))
            }
            ("POST", "commits") => {
                let body = body();
                let tree = state.trees[body["tree"].as_str().unwrap()].clone();
                state.messages.push(text(&body["message"]));
                let sha = format!("{:040}", state.commits.len() + 1);
                state.commits.insert(sha.clone(), tree);
                ok(json!({"sha": sha}))
            }
            ("POST", "refs") => {
                let body = body();
                let branch = text(&body["ref"]).replace("refs/heads/", "");
                if state.branches.contains_key(&branch) {
                    return ResponseTemplate::new(422)
                        .set_body_json(json!({"message": "Reference already exists"}));
                }
                state.branches.insert(branch, text(&body["sha"]));
                ok(json!({}))
            }
            ("PATCH", rest) => {
                let body = body();
                state.forced |= body["force"] == json!(true);
                let branch = rest.strip_prefix("refs/heads/").unwrap().to_string();
                state.branches.insert(branch, text(&body["sha"]));
                ok(json!({"object": {"sha": body["sha"]}}))
            }
            other => panic!("unexpected {other:?}"),
        }
    }
}

struct Setup {
    github: GitHub,
    server: MockServer,
    resolver: Arc<Resolver>,
    files: Arc<InMemorySessionFileStore>,
    context: ToolContext,
    session: SessionId,
}

impl Setup {
    async fn new() -> Self {
        let github = GitHub::default();
        {
            let mut state = github.0.lock().unwrap();
            let file = |mode: &str, content: &[u8]| (mode.to_string(), content.to_vec());
            state.commits.insert(
                FIRST.into(),
                Tree::from([
                    ("AGENTS.md".into(), file("100644", b"# rules\n")),
                    ("logo.png".into(), file("100644", b"\x89PNG\0")),
                    ("run.sh".into(), file("100755", b"echo one\n")),
                    ("src/lib.rs".into(), file("100644", b"pub fn x() {}\n")),
                    ("src/old.rs".into(), file("100644", b"// old\n")),
                    (
                        ".github/workflows/ci.yml".into(),
                        file("100644", b"on: push\n"),
                    ),
                ]),
            );
            state.branches.insert("main".into(), FIRST.into());
        }
        let server = MockServer::start().await;
        Mock::given(any())
            .respond_with(github.clone())
            .mount(&server)
            .await;
        let session = SessionId::new();
        let files = Arc::new(InMemorySessionFileStore::default());
        let resolver = Arc::new(Resolver::default());
        let context = ToolContext::with_file_store(session, files.clone())
            .with_storage_store_arc(Arc::new(InMemorySessionStorageStore::default()))
            .with_connection_resolver(resolver.clone());
        Self {
            github,
            server,
            resolver,
            files,
            context,
            session,
        }
    }

    async fn call(&self, config: &Value, tool: &str, arguments: Value) -> Result<Value, String> {
        let config = RepositoriesConfig::parse(config).unwrap();
        let tool: Box<dyn Tool> = repo_tools(&config, &self.server.uri())
            .into_iter()
            .find(|candidate| candidate.name() == tool)
            .expect("tool");
        match tool.execute_with_context(arguments, &self.context).await {
            ToolExecutionResult::Success(value) => {
                assert!(!value.to_string().contains(TOKEN));
                Ok(value)
            }
            ToolExecutionResult::ToolError(message) => Err(message),
            other => panic!("{other:?}"),
        }
    }

    async fn write(&self, path: &str, content: &str) {
        self.files
            .write_file(
                self.session,
                &format!("/workspace/app/{path}"),
                content,
                "text",
            )
            .await
            .unwrap();
    }

    fn tools(&self, config: &Value) -> Vec<String> {
        let config = RepositoriesConfig::parse(config).unwrap();
        let tools = repo_tools(&config, &self.server.uri());
        tools.iter().map(|tool| tool.name().to_string()).collect()
    }

    fn work_branch(&self) -> String {
        RepositoriesConfig::default().work_branch(self.session)
    }

    fn branch(&self, name: &str) -> Option<Tree> {
        let state = self.github.0.lock().unwrap();
        Some(state.commits[state.branches.get(name)?].clone())
    }
}

/// The writable `acme/other` does not exist on this GitHub.
fn person(access: &str) -> Value {
    json!({
        "acts_as": "person",
        "repositories": [
            {"repo": "acme/app", "access": access},
            {"repo": "acme/other", "access": "write"},
        ],
        "add_repositories": "off",
    })
}

#[tokio::test]
async fn a_persons_repository_is_copied_edited_and_pushed_without_a_sandbox() {
    let setup = Setup::new().await;
    let work = setup.work_branch();
    let config = person("write");
    let status = setup.call(&config, "repo_status", json!({})).await.unwrap();
    assert_eq!(status["repositories"], json!([]), "copies nothing unasked");
    assert_eq!(status["not_copied_yet"][0]["repo"], "acme/app");
    assert!(setup.resolver.0.lock().unwrap().is_empty());

    let app = json!({"repo": "acme/app"});
    let repo = setup.call(&config, "repo_sync", app).await.unwrap();
    assert_eq!(repo["path"], "/workspace/app", "{repo}");
    assert_eq!(repo["base_branch"], "main");
    assert_eq!(repo["changed_files"], 0);
    assert_eq!(repo["agents_md"], "# rules\n");
    assert_eq!(repo["skipped"]["binary"], 1);
    assert!(
        setup
            .call(
                &config,
                "repo_push",
                json!({"repo": "acme/app", "message": "none"})
            )
            .await
            .unwrap_err()
            .contains("Nothing changed")
    );

    setup.write("run.sh", "echo two\n").await;
    setup.write("src/new.rs", "// new\n").await;
    setup
        .files
        .delete_file(setup.session, "/workspace/app/src/old.rs", false)
        .await
        .unwrap();
    let status = setup.call(&config, "repo_status", json!({})).await.unwrap();
    assert_eq!(
        status["repositories"][0]["changed"],
        json!(["run.sh", "src/new.rs"]),
        "same-size edits count too: {status}"
    );

    let error = setup
        .call(&config, "repo_push", json!({"repo": "acme/app"}))
        .await
        .unwrap_err();
    assert!(error.contains("`message` is required"), "{error}");
    let push = json!({"repo": "acme/app", "message": "fix: two", "deleted": ["src/old.rs"]});
    let pushed = setup.call(&config, "repo_push", push).await.unwrap();
    assert_eq!(pushed["branch"], json!(work));
    assert_eq!(pushed["files_pushed"], 2);

    let pushed_tree = setup.branch(&work).unwrap();
    assert_eq!(
        pushed_tree["run.sh"],
        ("100755".to_string(), b"echo two\n".to_vec()),
        "still executable"
    );
    assert!(pushed_tree.contains_key("src/new.rs"));
    assert!(!pushed_tree.contains_key("src/old.rs"));
    assert_eq!(
        pushed_tree["logo.png"].1, b"\x89PNG\0",
        "never here, still there"
    );
    let main = setup.branch("main").unwrap();
    assert_eq!(
        main["run.sh"].1, b"echo one\n",
        "the base branch did not move"
    );

    // A second push goes on top of the first, and nothing is forced.
    setup.write("src/lib.rs", "pub fn y() {}\n").await;
    let push = json!({"repo": "acme/app", "message": "fix: y"});
    let pushed = setup.call(&config, "repo_push", push).await.unwrap();
    assert_eq!(pushed["files_pushed"], 1);
    let pushed_tree = setup.branch(&work).unwrap();
    assert_eq!(pushed_tree["src/lib.rs"].1, b"pub fn y() {}\n");
    assert_eq!(pushed_tree["run.sh"].1, b"echo two\n");
    assert!(!setup.github.0.lock().unwrap().forced);

    for access in setup.resolver.0.lock().unwrap().iter() {
        assert_eq!(access.acts_as, McpServerActsAs::User);
        assert_eq!(access.repositories.len(), 1);
    }
}

#[tokio::test]
async fn read_access_workflows_and_other_repositories_are_refused() {
    let setup = Setup::new().await;
    let work = setup.work_branch();
    let config = person("read");
    let app = json!({"repo": "acme/app"});
    setup.call(&config, "repo_sync", app).await.unwrap();
    setup.write("src/lib.rs", "pub fn z() {}\n").await;
    let push = json!({"repo": "acme/app", "message": "no"});
    let error = setup
        .call(&config, "repo_push", push.clone())
        .await
        .unwrap_err();
    assert!(error.contains("read-only"), "{error}");
    assert!(!setup.tools(&config).contains(&"repo_add".to_string()));

    let config = person("write");
    setup.write(".github/workflows/ci.yml", "on: pull\n").await;
    let error = setup.call(&config, "repo_push", push).await.unwrap_err();
    assert!(error.contains("is a workflow"), "{error}");
    assert!(setup.branch(&work).is_none());
}

#[tokio::test]
async fn new_commits_come_in_only_when_nothing_changed_here() {
    let setup = Setup::new().await;
    let config = person("write");
    let app = json!({"repo": "acme/app"});
    setup.call(&config, "repo_sync", app).await.unwrap();
    {
        let mut state = setup.github.0.lock().unwrap();
        let mut tree = state.commits[FIRST].clone();
        tree.insert(
            "src/lib.rs".into(),
            ("100644".into(), b"pub fn upstream() {}\n".to_vec()),
        );
        let sha = "2".repeat(40);
        state.commits.insert(sha.clone(), tree);
        state.branches.insert("main".into(), sha);
    }
    setup.write("run.sh", "echo mine\n").await;
    let sync = json!({"repo": "acme/app"});
    let error = setup
        .call(&config, "repo_sync", sync.clone())
        .await
        .unwrap_err();
    assert!(error.contains("1 changed files"), "{error}");

    setup.write("run.sh", "echo one\n").await;
    let synced = setup.call(&config, "repo_sync", sync).await.unwrap();
    assert_eq!(synced["head_sha"], "2".repeat(40));
    let lib = setup
        .files
        .read_file(setup.session, "/workspace/app/src/lib.rs")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(lib.content.as_deref(), Some("pub fn upstream() {}\n"));
}

#[tokio::test]
async fn someone_elses_work_branch_is_never_overwritten() {
    let setup = Setup::new().await;
    let work = setup.work_branch();
    let config = person("write");
    let app = json!({"repo": "acme/app"});
    setup.call(&config, "repo_sync", app).await.unwrap();
    setup
        .github
        .0
        .lock()
        .unwrap()
        .branches
        .insert(work.clone(), FIRST.into());
    setup.write("run.sh", "echo mine\n").await;
    let push = json!({"repo": "acme/app", "message": "mine"});
    let error = setup.call(&config, "repo_push", push).await.unwrap_err();
    assert!(error.contains("Nothing was overwritten"), "{error}");
    assert_eq!(setup.branch(&work).unwrap()["run.sh"].1, b"echo one\n");
}

#[test]
fn blob_ids_are_gits() {
    assert_eq!(
        blob_id(b"hello\n"),
        "ce013625030ba8dba906f756967f9e9ca394464a"
    );
}
