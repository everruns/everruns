//! Offline acceptance tests for the local Framework thread boundary.
#![allow(deprecated)]
use super::*;
use crate::{
    Agent, LlmSimConfig, LocalConfig, LocalGitWorkspace, Model, SimToolCall, SimTurn, Workspace,
    WorkspaceBackend, WorkspaceError, WorkspaceHead, WorkspacePolicy,
};
use serde_json::json;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

struct GitThreadWorkspaces {
    workspace: Workspace,
    backend: Arc<dyn WorkspaceBackend>,
    calls: AtomicUsize,
    ids: Mutex<Vec<SessionId>>,
    shared: bool,
}

#[async_trait]
impl ThreadWorkspaceProvider for GitThreadWorkspaces {
    fn backend(&self) -> Arc<dyn WorkspaceBackend> {
        self.backend.clone()
    }
    async fn create(
        &self,
        request: ThreadWorkspaceRequest,
    ) -> std::result::Result<WorkspaceHead, WorkspaceError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.ids.lock().unwrap().push(request.session_id);
        let mut head = self.workspace.head(request.session_id.to_string());
        if self.shared {
            head = head.shared();
        }
        let head = head.create().await?;
        head.file_system()
            .write_file(request.session_id, "/seed.txt", &request.title, "text")
            .await
            .map_err(|e| WorkspaceError::Provider(e.to_string()))?;
        Ok(head)
    }
}

async fn git_provider(root: &Path, shared: bool) -> Arc<GitThreadWorkspaces> {
    let repo = root.join("repo");
    let initialize = !repo.exists();
    std::fs::create_dir_all(&repo).unwrap();
    for args in [
        vec!["init", "-q"],
        vec![
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.test",
            "commit",
            "--allow-empty",
            "-qm",
            "initial",
        ],
    ] {
        if !initialize {
            continue;
        }
        let output = std::process::Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let backend = Arc::new(LocalGitWorkspace::new(root.join("heads")).unwrap());
    Arc::new(GitThreadWorkspaces {
        workspace: Workspace::open(backend.clone(), repo.to_string_lossy())
            .await
            .unwrap(),
        backend,
        ids: Mutex::new(Vec::new()),
        calls: AtomicUsize::new(0),
        shared,
    })
}

fn writer(finish: bool) -> Model {
    let mut turns = vec![SimTurn::ToolCalls(vec![SimToolCall {
        name: "write_file".into(),
        arguments: json!({"path":"/workspace/result.txt", "content":"from file tool"}),
        id: Some("file".into()),
    }])];
    #[cfg(feature = "bashkit")]
    turns.push(SimTurn::ToolCalls(vec![SimToolCall {
        name: "bash".into(),
        arguments: json!({"commands":"cat seed.txt > command.txt"}),
        id: Some("command".into()),
    }]));
    if finish {
        turns.push(SimTurn::ToolCalls(vec![SimToolCall {
            name: "finish".into(),
            arguments: json!({"summary":"Wrote the file."}),
            id: Some("finish".into()),
        }]));
    }
    turns.push(SimTurn::Assistant("done".into()));
    Model::simulated_with_config(LlmSimConfig::scripted(turns))
}

fn agent(root: &Path, provider: Option<Arc<GitThreadWorkspaces>>, model: Model) -> Agent {
    let mut builder = Agent::builder()
        .instructions("Work.")
        .model(model)
        .local(LocalConfig::new(root.join("runtime")))
        .workspace_policy(WorkspacePolicy::read_write());
    #[cfg(feature = "bashkit")]
    {
        builder = builder.capability(crate::BashkitShell::new());
    }
    if let Some(provider) = provider {
        builder = builder.thread_workspaces(provider);
    }
    builder.build().unwrap()
}

async fn runner(engine: &Engine, agent: &Agent) -> EngineSessionRunner {
    let backends = engine
        .backends_for(agent)
        .await
        .map_err(crate::agent::BackendInitError::into_agent_loop)
        .unwrap();
    let hub = Arc::new(EngineHub::default());
    hub.register(engine);
    EngineSessionRunner::new(
        hub,
        backends.host.session_store.clone(),
        backends.host.session_task_registry.clone().unwrap(),
        backends.cutover.clone(),
    )
}

async fn child(
    runner: &EngineSessionRunner,
    parent: &Session,
    title: &str,
) -> Result<ExecutionSession> {
    runner
        .create_session(
            HarnessId::new(),
            None,
            Some(title),
            None,
            Some(parent.session_id()),
        )
        .await
}

#[tokio::test]
async fn concurrent_siblings_use_separate_roots_and_reopen_exact_heads() {
    let root = tempfile::tempdir().unwrap();
    let provider = git_provider(root.path(), false).await;
    let configured = agent(root.path(), Some(provider.clone()), writer(false));
    let engine = Engine::new();
    let parent = engine.create(configured.clone());
    parent.start().await.unwrap();
    let runner = runner(&engine, &configured).await;
    let (left, right) = tokio::join!(
        child(&runner, &parent, "left"),
        child(&runner, &parent, "right")
    );
    let left = engine.resume(left.unwrap().id).await.unwrap();
    let right = engine.resume(right.unwrap().id).await.unwrap();
    let (l, r) = tokio::join!(left.run("write"), right.run("write"));
    assert!(l.unwrap().success);
    assert!(r.unwrap().success);
    let left_head = left.workspace_head().unwrap();
    let right_head = right.workspace_head().unwrap();
    let lroot = left_head.file_system().host_path("/").unwrap();
    let rroot = right_head.file_system().host_path("/").unwrap();
    assert_ne!(lroot, rroot);
    assert_eq!(
        std::fs::read_to_string(lroot.join("seed.txt")).unwrap(),
        "left"
    );
    assert_eq!(
        std::fs::read_to_string(rroot.join("seed.txt")).unwrap(),
        "right"
    );
    for path in [&lroot, &rroot] {
        assert_eq!(
            std::fs::read_to_string(path.join("result.txt")).unwrap(),
            "from file tool"
        );
    }
    #[cfg(feature = "bashkit")]
    {
        assert_eq!(
            std::fs::read_to_string(lroot.join("command.txt")).unwrap(),
            "left"
        );
        assert_eq!(
            std::fs::read_to_string(rroot.join("command.txt")).unwrap(),
            "right"
        );
        assert!(!root.path().join("runtime/workspace/command.txt").exists());
    }
    assert!(!root.path().join("runtime/workspace/result.txt").exists());
    let id = left.session_id();
    let binding = left_head.binding().clone();
    drop((left, right, parent, runner, engine, configured));

    let reopened_provider = git_provider(root.path(), false).await;
    let restarted = Engine::new();
    // Rebuild trusted behavior and reinstall the provider; provisioning must
    // never run a second time for an existing session.
    let resumed_model = Model::simulated_with_config(LlmSimConfig::scripted(vec![
        SimTurn::ToolCalls(vec![SimToolCall {
            name: "write_file".into(),
            arguments: json!({"path":"/workspace/resumed.txt", "content":"after restart"}),
            id: Some("resumed-write".into()),
        }]),
        SimTurn::Assistant("resumed".into()),
    ]));
    let configured = agent(root.path(), Some(reopened_provider.clone()), resumed_model);
    restarted.attach(id, configured).await.unwrap();
    let reopened = restarted.resume(id).await.unwrap();
    assert_eq!(reopened.workspace_head().unwrap().binding(), &binding);
    assert_eq!(
        reopened
            .workspace_head()
            .unwrap()
            .file_system()
            .host_path("/")
            .unwrap(),
        lroot
    );
    assert!(reopened.run("write after restart").await.unwrap().success);
    assert_eq!(
        std::fs::read_to_string(lroot.join("resumed.txt")).unwrap(),
        "after restart"
    );
    assert!(!root.path().join("runtime/workspace/resumed.txt").exists());
    assert_eq!(reopened_provider.calls.load(Ordering::SeqCst), 0);

    // An unavailable root cannot be replaced by the parent's default tree.
    std::fs::rename(&lroot, lroot.with_extension("unavailable")).unwrap();
    assert!(
        restarted.resume(id).await.is_err(),
        "a live handle must not bypass workspace validation on resume"
    );
    drop((reopened, restarted));
    let restarted = Engine::new();
    restarted
        .attach(
            id,
            agent(root.path(), Some(reopened_provider.clone()), writer(false)),
        )
        .await
        .unwrap();
    assert!(restarted.resume(id).await.is_err());
    assert!(!lroot.exists());
    assert_eq!(reopened_provider.calls.load(Ordering::SeqCst), 0);

    let missing_backend = Engine::new();
    missing_backend
        .attach(id, agent(root.path(), None, writer(false)))
        .await
        .unwrap();
    assert!(missing_backend.resume(id).await.is_err());

    let connection = crate::sqlite::open(root.path().join("runtime/local.db")).unwrap();
    connection.execute(
        "UPDATE framework_session_environments SET binding_json = 'invalid' WHERE session_id = ?1",
        [id.to_string()],
    ).unwrap();
    let corrupt = Engine::new();
    corrupt
        .attach(
            id,
            agent(root.path(), Some(reopened_provider.clone()), writer(false)),
        )
        .await
        .unwrap();
    assert!(matches!(
        corrupt.resume(id).await,
        Err(crate::ResumeError::WorkspaceBindingCorrupt)
    ));
    assert_eq!(reopened_provider.calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn missing_binding_refuses_restart_without_reprovisioning() {
    let root = tempfile::tempdir().unwrap();
    let provider = git_provider(root.path(), false).await;
    let configured = agent(root.path(), Some(provider.clone()), writer(false));
    let engine = Engine::new();
    let parent = engine.create(configured.clone());
    parent.start().await.unwrap();
    let bound_runner = runner(&engine, &configured).await;
    let id = child(&bound_runner, &parent, "lost binding")
        .await
        .unwrap()
        .id;
    drop((bound_runner, parent, engine));

    let connection = crate::sqlite::open(root.path().join("runtime/local.db")).unwrap();
    assert_eq!(
        connection
            .execute(
                "DELETE FROM framework_session_environments WHERE session_id = ?1",
                [id.to_string()],
            )
            .unwrap(),
        1
    );
    // Losing the binding must not expose a default-root handle, including when
    // the restarting host omitted the opt-in and its backend registration.
    for configured_provider in [Some(provider.clone()), None] {
        let restarted = Engine::new();
        restarted
            .attach(id, agent(root.path(), configured_provider, writer(false)))
            .await
            .unwrap();
        assert!(matches!(
            restarted.resume(id).await,
            Err(crate::ResumeError::WorkspaceBindingCorrupt)
        ));
    }

    // Other unbound sessions in this catalog retain their legacy default.
    let legacy = agent(root.path(), None, writer(false));
    let engine = Engine::new();
    let parent = engine.create(legacy.clone());
    parent.start().await.unwrap();
    let legacy_runner = runner(&engine, &legacy).await;
    let legacy_id = child(&legacy_runner, &parent, "legacy").await.unwrap().id;
    assert!(engine.resume(legacy_id).await.is_ok());
    assert!(!root.path().join("runtime/workspace/result.txt").exists());
    assert_eq!(provider.calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn shared_heads_are_refused_before_child_exposure() {
    let root = tempfile::tempdir().unwrap();
    let provider = git_provider(root.path(), true).await;
    let configured = agent(root.path(), Some(provider.clone()), writer(false));
    let engine = Engine::new();
    let parent = engine.create(configured.clone());
    parent.start().await.unwrap();
    let runner = runner(&engine, &configured).await;
    assert!(
        child(&runner, &parent, "bad")
            .await
            .unwrap_err()
            .to_string()
            .contains("exclusive")
    );
    let id = provider.ids.lock().unwrap()[0];
    assert!(runner.sessions.get_session(id).await.unwrap().is_none());
    assert!(engine.resume(id).await.is_err());
}

#[tokio::test]
async fn no_opt_in_keeps_the_shared_default_for_existing_sessions() {
    let root = tempfile::tempdir().unwrap();
    let configured = agent(root.path(), None, writer(false));
    let engine = Engine::new();
    let parent = engine.create(configured.clone());
    parent.start().await.unwrap();
    let runner = runner(&engine, &configured).await;
    let id = child(&runner, &parent, "legacy").await.unwrap().id;
    let session = engine.resume(id).await.unwrap();
    session.start().await.unwrap();
    assert_eq!(
        session.workspace_head().unwrap().binding(),
        parent.workspace_head().unwrap().binding()
    );
    drop((session, parent, runner, engine, configured));
    let provider = git_provider(root.path(), false).await;
    let engine = Engine::new();
    engine
        .attach(
            id,
            agent(root.path(), Some(provider.clone()), writer(false)),
        )
        .await
        .unwrap();
    let session = engine.resume(id).await.unwrap();
    assert_eq!(
        session
            .workspace_head()
            .unwrap()
            .file_system()
            .host_path("/")
            .unwrap(),
        root.path().join("runtime/workspace")
    );
    assert_eq!(provider.calls.load(Ordering::SeqCst), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn start_thread_tool_runs_the_member_in_its_provisioned_root() {
    let root = tempfile::tempdir().unwrap();
    let provider = git_provider(root.path(), false).await;
    let parent_model = Model::simulated_with_config(LlmSimConfig::scripted(vec![
        SimTurn::ToolCalls(vec![SimToolCall {
            name: "start_thread".into(),
            arguments: json!({"title":"write", "brief":"write a file", "agent":"writer"}),
            id: Some("start".into()),
        }]),
        SimTurn::Assistant("started".into()),
    ]));
    let writer = Agent::builder()
        .name("writer")
        .workspace_policy(WorkspacePolicy::read_write())
        .instructions("Write.")
        .model(writer(true));
    #[cfg(feature = "bashkit")]
    let writer = writer.capability(crate::BashkitShell::new());
    let writer = writer.build().unwrap();
    let configured = Agent::builder()
        .instructions("Delegate.")
        .model(parent_model)
        .local(LocalConfig::new(root.path().join("runtime")))
        .workspace_policy(WorkspacePolicy::read_write())
        .thread_workspaces(provider.clone())
        .threads_with(writer)
        .build()
        .unwrap();
    let engine = Engine::new();
    let parent = engine.create(configured);
    assert!(parent.run("start").await.unwrap().success);
    let id = tokio::time::timeout(std::time::Duration::from_secs(15), async {
        loop {
            if let Some(thread) = list(&parent).await.unwrap().first()
                && thread.status == ThreadStatus::ReadyForReview
            {
                let child = engine.resume(thread.id).await.unwrap();
                if child.workspace_head().is_some_and(|head| {
                    head.file_system()
                        .host_path("/")
                        .unwrap()
                        .join("result.txt")
                        .exists()
                }) {
                    break thread.id;
                }
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("thread completed its file write");
    let child = engine.resume(id).await.unwrap();
    assert_ne!(
        child.workspace_head().unwrap().binding(),
        parent.workspace_head().unwrap().binding()
    );
    assert!(!root.path().join("runtime/workspace/result.txt").exists());
    assert_eq!(provider.calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn inherited_member_backend_reopens_after_restart_and_refuses_a_conflicting_instance() {
    let root = tempfile::tempdir().unwrap();
    let provider = git_provider(root.path(), false).await;
    let configured = Agent::builder()
        .instructions("Delegate.")
        .model(Model::simulated_with_config(LlmSimConfig::scripted(vec![
            SimTurn::ToolCalls(vec![SimToolCall {
                name: "start_thread".into(),
                arguments: json!({"title":"member","brief":"write a file","agent":"writer"}),
                id: None,
            }]),
            SimTurn::Assistant("started".into()),
        ])))
        .local(LocalConfig::new(root.path().join("runtime")))
        .workspace_policy(WorkspacePolicy::read_write())
        .thread_workspaces(provider.clone())
        .threads_with(
            Agent::builder()
                .name("writer")
                .instructions("Write.")
                .workspace_policy(WorkspacePolicy::read_write())
                .model(Model::simulated_with_config(LlmSimConfig::scripted(vec![
 SimTurn::ToolCalls(vec![SimToolCall{name:"write_file".into(),arguments:json!({"path":"/workspace/result.txt","content":"initial member workspace"}),id:None}]),
 SimTurn::ToolCalls(vec![SimToolCall{name:"finish".into(),arguments:json!({"summary":"done"}),id:None}]),
 SimTurn::Assistant("done".into())])))
                .build()
                .unwrap(),
        )
        .build()
        .unwrap();
    let engine = Engine::new();
    let parent = engine.create(configured.clone());
    parent.run("start").await.unwrap();
    let id = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            if let Some(thread) = list(&parent).await.unwrap().first()
                && thread.status == ThreadStatus::ReadyForReview
            {
                break thread.id;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let child = engine.resume(id).await.unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            if child
                .events_after(0)
                .await
                .unwrap()
                .iter()
                .any(|event| event.event_type() == "turn.completed")
            {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let binding = child.workspace_head().unwrap().binding().clone();
    let member_id = crate::agent::member_agent_id("writer");
    drop((child, parent, engine, configured, provider));

    let provider = git_provider(root.path(), false).await;
    let configured=Agent::builder().instructions("Delegate.").model(Model::simulated("done"))
        .local(LocalConfig::new(root.path().join("runtime")))
        .thread_workspaces(provider.clone())
        .threads_with(Agent::builder().name("writer").instructions("Write after restart.").workspace_policy(WorkspacePolicy::read_write())
            .model(Model::simulated_with_config(LlmSimConfig::scripted(vec![
                SimTurn::ToolCalls(vec![SimToolCall{name:"write_file".into(),arguments:json!({"path":"/workspace/after-restart.txt","content":"same member workspace"}),id:None}]),
                SimTurn::Assistant("done".into()),
            ]))).build().unwrap()).build().unwrap();
    let member = configured.member_on_host(member_id).unwrap();
    let restarted = Engine::new();
    restarted.attach(id, member).await.unwrap();
    let child = restarted.resume(id).await.unwrap();
    assert_eq!(child.workspace_head().unwrap().binding(), &binding);
    assert!(child.run("write again").await.unwrap().success);
    assert_eq!(
        std::fs::read_to_string(
            child
                .workspace_head()
                .unwrap()
                .file_system()
                .host_path("/")
                .unwrap()
                .join("after-restart.txt")
        )
        .unwrap(),
        "same member workspace"
    );
    assert_eq!(
        provider.calls.load(Ordering::SeqCst),
        0,
        "resume cannot provision a replacement member head"
    );

    // A trusted worker may already have registered the same provider ID with
    // another instance. Inheritance must not silently replace that backend.
    let member = Agent::builder()
        .name("writer")
        .instructions("Write.")
        .model(Model::simulated("unused"))
        .build()
        .unwrap();
    let configured = Agent::builder()
        .instructions("Delegate.")
        .model(Model::simulated("unused"))
        .local(LocalConfig::new(root.path().join("runtime")))
        .thread_workspaces(provider.clone())
        .threads_with(member)
        .build()
        .unwrap();
    let conflicting = configured.member_on_host(member_id).unwrap();
    let wrong = Arc::new(LocalGitWorkspace::new(root.path().join("wrong-heads")).unwrap());
    assert_eq!(wrong.id(), provider.backend.id());
    assert!(conflicting.state.remember_backend(wrong));
    let refused = Engine::new();
    refused.attach(id, conflicting).await.unwrap();
    assert!(matches!(
        refused.resume(id).await,
        Err(crate::ResumeError::WorkspaceMismatch)
    ));
    assert_eq!(provider.calls.load(Ordering::SeqCst), 0);
}
