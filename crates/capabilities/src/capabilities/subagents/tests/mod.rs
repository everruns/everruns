use super::*;
use everruns_core::Tool;
use everruns_core::session_task::{TaskMessageDirection, TaskMessagePart, task_result_path};

// Metadata/tool-list constants covered by builtin_capabilities_satisfy_registry_invariants
// and by subagent_test.rs::test_subagent_capability_registration (features()).

use std::sync::Arc;

// spawn_store_contract_* and arc_spawn_store_delegates were removed: they
// only asserted a test-local SubagentSpawnStore mock's own hardcoded
// return values, and the Arc<dyn SubagentSpawnStore> blanket impl is
// compiler-checked trivial delegation exercised end-to-end by the spawn
// tests below.

// =========================================================================
// Background mode
// =========================================================================

use crate::capabilities::session_tasks::tests::InMemorySessionTaskRegistry;
use crate::platform_store::tests::MockPlatformStore;
use crate::{PlatformStore, PlatformStoreSubagentDelegate};
use chrono::Utc;
use everruns_core::session_file::SessionFile;
use everruns_core::session_files::SessionFileSystem;
use everruns_core::session_task::SessionTaskRegistry;
use std::collections::HashMap;
use std::sync::Mutex;

fn delegate(
    store: Arc<MockPlatformStore>,
) -> Arc<dyn everruns_core::subagent_delegation::SubagentSessionDelegate> {
    Arc::new(PlatformStoreSubagentDelegate(store))
}

/// SessionStore view over the mock platform store (depth-policy lookup).
struct MockSessionStore(Arc<MockPlatformStore>);

struct MockSessionCreationAuthority {
    root: everruns_contracts::typed_id::SessionId,
    allowed: bool,
}

#[async_trait]
impl everruns_core::delegation_services::SessionCreationAuthority for MockSessionCreationAuthority {
    async fn authorize_session_creation(
        &self,
        _session_id: everruns_contracts::typed_id::SessionId,
    ) -> everruns_contracts::error::Result<everruns_contracts::typed_id::SessionId> {
        if self.allowed {
            Ok(self.root)
        } else {
            Err(everruns_contracts::error::AgentLoopError::tool(
                "org:sessions:manage is required",
            ))
        }
    }
}

#[async_trait]
impl everruns_core::execution_loading::SessionStore for MockSessionStore {
    async fn get_session(
        &self,
        session_id: everruns_contracts::typed_id::SessionId,
    ) -> everruns_contracts::error::Result<Option<everruns_core::session::ExecutionSession>> {
        self.0.get_session_by_id(session_id).await
    }
}

fn spawn_context(
    store: &Arc<MockPlatformStore>,
    registry: Option<Arc<InMemorySessionTaskRegistry>>,
) -> ToolContext {
    spawn_context_for_session(store, registry, store.session.id)
}

fn spawn_context_for_session(
    store: &Arc<MockPlatformStore>,
    registry: Option<Arc<InMemorySessionTaskRegistry>>,
    session_id: everruns_contracts::typed_id::SessionId,
) -> ToolContext {
    let mut context = ToolContext::new(session_id);
    context.subagent_delegate = Some(delegate(store.clone()));
    context.session_store = Some(Arc::new(MockSessionStore(store.clone())));
    context.session_creation_authority = Some(Arc::new(MockSessionCreationAuthority {
        root: store.session.id,
        allowed: true,
    }));
    if let Some(registry) = registry {
        context.session_task_registry = Some(registry);
    }
    context
}

async fn spawn(context: &ToolContext, args: Value) -> ToolExecutionResult {
    let mut args = args;
    if let Some(object) = args.as_object_mut() {
        object
            .entry("target")
            .or_insert_with(|| json!({"type": "subagent"}));
    }
    SpawnSubagentAsAgentTool::default()
        .execute_with_context(args, context)
        .await
}

/// Poll the registry until the subagent task reaches `state` (the
/// background watcher settles it from a detached tokio task).
async fn wait_for_task_state(
    registry: &InMemorySessionTaskRegistry,
    session_id: everruns_contracts::typed_id::SessionId,
    task_id: &str,
    state: everruns_core::session_task::SessionTaskState,
) -> everruns_core::session_task::SessionTask {
    for _ in 0..200 {
        let task = registry
            .get(session_id, task_id)
            .await
            .expect("registry get")
            .expect("task exists");
        if task.state == state {
            return task;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    panic!("task {task_id} did not reach {state:?}");
}

#[derive(Default)]
struct MemoryFileStore {
    files: Mutex<HashMap<(uuid::Uuid, String), String>>,
}

#[async_trait]
impl SessionFileSystem for MemoryFileStore {
    fn is_mount_resolver(&self) -> bool {
        false
    }

    async fn read_file(
        &self,
        session_id: everruns_contracts::typed_id::SessionId,
        path: &str,
    ) -> everruns_contracts::error::Result<Option<SessionFile>> {
        let content = self
            .files
            .lock()
            .unwrap()
            .get(&(session_id.uuid(), path.to_string()))
            .cloned();
        Ok(content.map(|content| SessionFile {
            id: uuid::Uuid::new_v4(),
            session_id: session_id.uuid(),
            path: path.to_string(),
            name: path.rsplit('/').next().unwrap_or(path).to_string(),
            content: Some(content.clone()),
            encoding: "utf-8".to_string(),
            is_directory: false,
            is_readonly: false,
            size_bytes: content.len() as i64,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        }))
    }

    async fn write_file(
        &self,
        session_id: everruns_contracts::typed_id::SessionId,
        path: &str,
        content: &str,
        _encoding: &str,
    ) -> everruns_contracts::error::Result<SessionFile> {
        self.files
            .lock()
            .unwrap()
            .insert((session_id.uuid(), path.to_string()), content.to_string());
        Ok(SessionFile {
            id: uuid::Uuid::new_v4(),
            session_id: session_id.uuid(),
            path: path.to_string(),
            name: path.rsplit('/').next().unwrap_or(path).to_string(),
            content: Some(content.to_string()),
            encoding: "utf-8".to_string(),
            is_directory: false,
            is_readonly: false,
            size_bytes: content.len() as i64,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        })
    }

    async fn delete_file(
        &self,
        session_id: everruns_contracts::typed_id::SessionId,
        path: &str,
        _recursive: bool,
    ) -> everruns_contracts::error::Result<bool> {
        Ok(self
            .files
            .lock()
            .unwrap()
            .remove(&(session_id.uuid(), path.to_string()))
            .is_some())
    }

    async fn list_directory(
        &self,
        _session_id: everruns_contracts::typed_id::SessionId,
        _path: &str,
    ) -> everruns_contracts::error::Result<Vec<everruns_core::session_file::FileInfo>> {
        Ok(vec![])
    }

    async fn stat_file(
        &self,
        session_id: everruns_contracts::typed_id::SessionId,
        path: &str,
    ) -> everruns_contracts::error::Result<Option<everruns_core::session_file::FileStat>> {
        let content = self
            .files
            .lock()
            .unwrap()
            .get(&(session_id.uuid(), path.to_string()))
            .cloned();
        Ok(
            content.map(|content| everruns_core::session_file::FileStat {
                path: path.to_string(),
                name: path.rsplit('/').next().unwrap_or(path).to_string(),
                is_directory: false,
                is_readonly: false,
                size_bytes: content.len() as i64,
                created_at: Utc::now(),
                updated_at: Utc::now(),
            }),
        )
    }

    async fn grep_files(
        &self,
        _session_id: everruns_contracts::typed_id::SessionId,
        _pattern: &str,
        _path_pattern: Option<&str>,
    ) -> everruns_contracts::error::Result<Vec<everruns_core::session_file::GrepMatch>> {
        Ok(vec![])
    }

    async fn create_directory(
        &self,
        session_id: everruns_contracts::typed_id::SessionId,
        path: &str,
    ) -> everruns_contracts::error::Result<everruns_core::session_file::FileInfo> {
        Ok(everruns_core::session_file::FileInfo {
            id: uuid::Uuid::new_v4(),
            session_id: session_id.uuid(),
            path: path.to_string(),
            name: path.rsplit('/').next().unwrap_or(path).to_string(),
            is_directory: true,
            is_readonly: false,
            size_bytes: 0,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        })
    }
}

#[tokio::test]
async fn spawn_agent_subagent_rejects_invalid_mode() {
    let context = ToolContext::new(SessionId::new());
    let result = spawn(
        &context,
        json!({"name": "Runner", "instructions": "go", "mode": "asap"}),
    )
    .await;
    let ToolExecutionResult::ToolError(msg) = result else {
        panic!("expected ToolError, got {result:?}");
    };
    assert!(msg.contains("Invalid mode"), "got: {msg}");
}

#[tokio::test]
async fn spawn_agent_subagent_rejects_other_target_types() {
    let context = ToolContext::new(SessionId::new());
    let result = SpawnSubagentAsAgentTool::default()
        .execute_with_context(
            json!({
                "name": "Runner",
                "instructions": "go",
                "target": {"type": "external_a2a"}
            }),
            &context,
        )
        .await;
    let ToolExecutionResult::ToolError(msg) = result else {
        panic!("expected ToolError, got {result:?}");
    };
    assert!(msg.contains("subagent"), "got: {msg}");
}

#[tokio::test]
async fn spawn_agent_subagent_creates_subagent_task() {
    let store = Arc::new(MockPlatformStore::new());
    *store.wait_for_idle_status.lock().unwrap() = "completed".to_string();
    let registry = Arc::new(InMemorySessionTaskRegistry::default());
    let context = spawn_context(&store, Some(registry.clone()));

    let result = SpawnSubagentAsAgentTool::default()
        .execute_with_context(
            json!({
                "name": "Runner",
                "instructions": "go",
                "target": {"type": "subagent"},
                "mode": "foreground"
            }),
            &context,
        )
        .await;
    let ToolExecutionResult::Success(value) = result else {
        panic!("expected success, got {result:?}");
    };
    let task_id = value["task_id"].as_str().expect("task_id");
    let task = registry
        .get(context.session_id, task_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(task.kind, TASK_KIND_SUBAGENT);
    assert_eq!(task.spec["mode"], "foreground");
    assert!(task.links.child_session_id.is_some());
}

#[tokio::test]
async fn detached_spawn_creates_peer_session_task_with_goal_and_lineage() {
    let store = Arc::new(MockPlatformStore::new());
    *store.wait_for_idle_status.lock().unwrap() = "completed".to_string();
    let registry = Arc::new(InMemorySessionTaskRegistry::default());
    let context = spawn_context(&store, Some(registry.clone()));

    let result = spawn(
        &context,
        json!({
            "name": "Research Peer",
            "goal": "Investigate latency",
            "instructions": "go",
            "lifetime": "detached",
            "seed": "workspace",
            "mode": "foreground"
        }),
    )
    .await;
    let ToolExecutionResult::Success(value) = result else {
        panic!("expected success, got {result:?}");
    };
    let child_id: everruns_contracts::typed_id::SessionId = value["subagent_id"]
        .as_str()
        .expect("subagent_id")
        .parse()
        .expect("valid session id");
    let child = store
        .get_session_by_id(child_id)
        .await
        .unwrap()
        .expect("child session");
    assert_eq!(child.parent_session_id, None);
    assert_eq!(child.forked_from_session_id, Some(context.session_id));
    assert_eq!(child.title.as_deref(), Some("Research Peer"));
    assert_eq!(child.goal.as_deref(), Some("Investigate latency"));
    assert_eq!(
        store
            .created_session_budget_roots
            .lock()
            .unwrap()
            .as_slice(),
        &[Some(store.session.id)]
    );

    let task_id = value["task_id"].as_str().expect("task_id");
    let task = registry
        .get(context.session_id, task_id)
        .await
        .unwrap()
        .expect("task");
    assert_eq!(task.kind, TASK_KIND_SESSION);
    assert_eq!(task.wake_policy, TaskWakePolicy::Silent);
    assert_eq!(task.links.child_session_id, Some(child_id));
    assert_eq!(task.spec["lifetime"], "detached");
    assert_eq!(task.spec["seed"], "workspace");
}

#[tokio::test]
async fn detached_spawn_requires_session_creation_authority_before_creation() {
    let store = Arc::new(MockPlatformStore::new());
    let registry = Arc::new(InMemorySessionTaskRegistry::default());
    let mut context = spawn_context(&store, Some(registry));
    context.session_creation_authority = None;

    let result = spawn(
        &context,
        json!({"name": "Denied", "instructions": "go", "lifetime": "detached"}),
    )
    .await;
    let ToolExecutionResult::ToolError(message) = result else {
        panic!("expected authority ToolError, got {result:?}");
    };
    assert!(message.contains("session-creation authority"));
    assert!(
        store
            .created_session_budget_roots
            .lock()
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn detached_spawn_reports_permission_denial_before_creation() {
    let store = Arc::new(MockPlatformStore::new());
    let registry = Arc::new(InMemorySessionTaskRegistry::default());
    let mut context = spawn_context(&store, Some(registry));
    context.session_creation_authority = Some(Arc::new(MockSessionCreationAuthority {
        root: store.session.id,
        allowed: false,
    }));

    let result = spawn(
        &context,
        json!({"name": "Denied", "instructions": "go", "lifetime": "detached"}),
    )
    .await;
    let ToolExecutionResult::ToolError(message) = result else {
        panic!("expected permission ToolError, got {result:?}");
    };
    assert!(message.contains("not authorized"));
    assert!(message.contains("org:sessions:manage"));
    assert!(
        store
            .created_session_budget_roots
            .lock()
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn detached_spawn_bypasses_subagent_depth_guard() {
    let store = Arc::new(MockPlatformStore::new());
    let registry = Arc::new(InMemorySessionTaskRegistry::default());
    let context = spawn_context(&store, Some(registry)).with_subagent_nesting_policy(
        everruns_core::delegation_services::SubagentNestingPolicy::default()
            .with_agent_override(Some(0)),
    );

    let linked = spawn(
        &context,
        json!({"name": "Linked", "instructions": "go", "mode": "foreground"}),
    )
    .await;
    assert!(matches!(linked, ToolExecutionResult::ToolError(_)));

    let detached = spawn(
        &context,
        json!({
            "name": "Detached",
            "instructions": "go",
            "mode": "foreground",
            "lifetime": "detached"
        }),
    )
    .await;
    assert!(
        matches!(detached, ToolExecutionResult::Success(_)),
        "detached spawn should bypass linked depth guard, got {detached:?}"
    );
}

// EVE-767: detached spawns reset depth but are still capped against the
// origin root so a loop of detached spawns cannot run unbounded (TM-DOS).

fn session_task_under(
    root: everruns_contracts::typed_id::SessionId,
    kind: &str,
    state: SessionTaskState,
) -> CreateSessionTask {
    CreateSessionTask {
        session_id: root,
        id: None,
        kind: kind.to_string(),
        display_name: "t".to_string(),
        spec: json!({}),
        state,
        links: TaskLinks {
            child_session_id: Some(SessionId::new()),
            ..Default::default()
        },
        wake_policy: TaskWakePolicy::Silent,
    }
}

#[tokio::test]
async fn detached_task_counts_ignore_subagent_and_terminal_active() {
    let store = Arc::new(MockPlatformStore::new());
    let registry = Arc::new(InMemorySessionTaskRegistry::default());
    let root = store.session.id;

    registry
        .create(session_task_under(
            root,
            TASK_KIND_SESSION,
            SessionTaskState::Running,
        ))
        .await
        .unwrap();
    registry
        .create(session_task_under(
            root,
            TASK_KIND_SESSION,
            SessionTaskState::Running,
        ))
        .await
        .unwrap();
    // Terminal detached task: counts toward total, not active.
    registry
        .create(session_task_under(
            root,
            TASK_KIND_SESSION,
            SessionTaskState::Canceled,
        ))
        .await
        .unwrap();
    // Subagent task: must not count toward the detached budget at all.
    registry
        .create(session_task_under(
            root,
            TASK_KIND_SUBAGENT,
            SessionTaskState::Running,
        ))
        .await
        .unwrap();

    let counts = descendant_detached_task_counts(registry.as_ref(), root, 100, 100)
        .await
        .unwrap();
    assert_eq!(
        counts.active, 2,
        "only non-terminal session tasks are active"
    );
    assert_eq!(
        counts.total, 3,
        "terminal session task counts toward total; subagent task excluded"
    );
}

#[tokio::test]
async fn detached_spawn_rejected_at_cap_and_allowed_under_cap() {
    let store = Arc::new(MockPlatformStore::new());
    let registry = Arc::new(InMemorySessionTaskRegistry::default());
    let context = spawn_context(&store, Some(registry.clone())).with_subagent_nesting_policy(
        everruns_core::delegation_services::SubagentNestingPolicy::default()
            .with_agent_detached_task_caps_override(Some(1), Some(4)),
    );

    // Under the ceiling (0 existing): one authorized detached spawn succeeds.
    let ok = spawn(
        &context,
        json!({"name": "D0", "instructions": "go", "mode": "background", "lifetime": "detached"}),
    )
    .await;
    assert!(
        matches!(ok, ToolExecutionResult::Success(_)),
        "detached spawn under cap should succeed, got {ok:?}"
    );

    // The spawn created one active detached peer task under the root → at
    // the active cap. The next detached spawn is refused with a clear error.
    let refused = spawn(
        &context,
        json!({"name": "D1", "instructions": "go", "mode": "background", "lifetime": "detached"}),
    )
    .await;
    let ToolExecutionResult::ToolError(msg) = refused else {
        panic!("expected detached active cap ToolError, got {refused:?}");
    };
    assert!(
        msg.contains("max_active_detached_tasks is 1"),
        "cap error should name the limit, got: {msg}"
    );
}

#[tokio::test]
async fn detached_cap_does_not_affect_linked_subagent_spawn() {
    // A root already at the detached ceiling must still allow linked
    // subagent spawns — the two budgets are independent (regression guard).
    let store = Arc::new(MockPlatformStore::new());
    let registry = Arc::new(InMemorySessionTaskRegistry::default());
    let context = spawn_context(&store, Some(registry.clone())).with_subagent_nesting_policy(
        everruns_core::delegation_services::SubagentNestingPolicy::default()
            .with_agent_detached_task_caps_override(Some(1), Some(4)),
    );
    let root = store.session.id;

    // Saturate the detached active cap.
    registry
        .create(session_task_under(
            root,
            TASK_KIND_SESSION,
            SessionTaskState::Running,
        ))
        .await
        .unwrap();

    // A detached spawn is refused…
    let refused = spawn(
        &context,
        json!({"name": "D", "instructions": "go", "mode": "background", "lifetime": "detached"}),
    )
    .await;
    assert!(matches!(refused, ToolExecutionResult::ToolError(_)));

    // …but a linked subagent spawn is unaffected by the detached cap.
    let linked = spawn(
        &context,
        json!({"name": "L", "instructions": "go", "mode": "background"}),
    )
    .await;
    assert!(
        matches!(linked, ToolExecutionResult::Success(_)),
        "linked subagent spawn must not be blocked by the detached cap, got {linked:?}"
    );
}

#[tokio::test]
async fn detached_session_task_cancel_requests_peer_cancellation() {
    // EVE-766: cancel_task on a detached-session task must cooperatively
    // cancel the peer session, not just detach the tracking chip.
    let store = Arc::new(MockPlatformStore::new());
    let registry = Arc::new(InMemorySessionTaskRegistry::default());
    let context = spawn_context(&store, Some(registry.clone()));
    let child_id = SessionId::new();
    let task = registry
        .create(CreateSessionTask {
            session_id: context.session_id,
            id: None,
            kind: TASK_KIND_SESSION.to_string(),
            display_name: "Peer".to_string(),
            spec: json!({}),
            state: SessionTaskState::Running,
            links: TaskLinks {
                child_session_id: Some(child_id),
                ..Default::default()
            },
            wake_policy: TaskWakePolicy::Silent,
        })
        .await
        .unwrap();

    DetachedSessionTaskExecutor
        .cancel(&task, &context)
        .await
        .unwrap();

    // The peer session was signaled to stop via the standard send path.
    let sent = store.sent_messages.lock().unwrap().clone();
    assert_eq!(
        sent.len(),
        1,
        "exactly one cooperative-cancel message expected, got {sent:?}"
    );
    assert_eq!(sent[0].0, child_id, "cancel must target the peer session");
    assert!(
        sent[0].1.contains("Cancellation requested"),
        "cancel message should ask the peer to stop, got {:?}",
        sent[0].1
    );

    // The tracking task settles canceled and keeps its peer link.
    let updated = registry
        .get(context.session_id, &task.id)
        .await
        .unwrap()
        .expect("task should remain present");
    assert_eq!(updated.state, SessionTaskState::Canceled);
    assert_eq!(updated.links.child_session_id, Some(child_id));
    assert_eq!(
        updated.summary.as_deref(),
        Some("Peer session cancellation requested; tracking settled canceled.")
    );
}

#[tokio::test]
async fn detached_session_task_cancel_without_peer_link_still_settles() {
    // Defensive: a session-kind task with no peer link has nothing to
    // signal, but the cancel intent must still be honored.
    let store = Arc::new(MockPlatformStore::new());
    let registry = Arc::new(InMemorySessionTaskRegistry::default());
    let context = spawn_context(&store, Some(registry.clone()));
    let task = registry
        .create(CreateSessionTask {
            session_id: context.session_id,
            id: None,
            kind: TASK_KIND_SESSION.to_string(),
            display_name: "Peer".to_string(),
            spec: json!({}),
            state: SessionTaskState::Running,
            links: TaskLinks::default(),
            wake_policy: TaskWakePolicy::Silent,
        })
        .await
        .unwrap();

    DetachedSessionTaskExecutor
        .cancel(&task, &context)
        .await
        .unwrap();

    assert!(store.sent_messages.lock().unwrap().is_empty());
    let updated = registry
        .get(context.session_id, &task.id)
        .await
        .unwrap()
        .expect("task should remain present");
    assert_eq!(updated.state, SessionTaskState::Canceled);
    assert_eq!(
        updated.summary.as_deref(),
        Some("Detached session tracking canceled; no peer session link to signal.")
    );
}

#[tokio::test]
async fn detached_session_task_cancel_without_platform_store_fails_closed() {
    let registry = Arc::new(InMemorySessionTaskRegistry::default());
    let mut context = ToolContext::new(SessionId::new());
    context.session_task_registry = Some(registry.clone());
    let task = registry
        .create(CreateSessionTask {
            session_id: context.session_id,
            id: None,
            kind: TASK_KIND_SESSION.to_string(),
            display_name: "Peer".to_string(),
            spec: json!({}),
            state: SessionTaskState::Running,
            links: TaskLinks {
                child_session_id: Some(SessionId::new()),
                ..Default::default()
            },
            wake_policy: TaskWakePolicy::Silent,
        })
        .await
        .unwrap();

    let error = DetachedSessionTaskExecutor
        .cancel(&task, &context)
        .await
        .expect_err("missing platform store must prevent false cancellation");

    assert!(
        error
            .to_string()
            .contains("requires platform_store context")
    );
    let unchanged = registry
        .get(context.session_id, &task.id)
        .await
        .unwrap()
        .expect("task should remain present");
    assert_eq!(unchanged.state, SessionTaskState::Running);
    assert!(unchanged.summary.is_none());
}

#[tokio::test]
async fn spawn_agent_subagent_allows_depth_two_and_rejects_depth_three_by_default() {
    let store = Arc::new(MockPlatformStore::new());
    *store.wait_for_idle_status.lock().unwrap() = "completed".to_string();
    let registry = Arc::new(InMemorySessionTaskRegistry::default());
    let root_context = spawn_context(&store, Some(registry.clone()));

    let first = spawn(
        &root_context,
        json!({"name": "B", "instructions": "go", "mode": "background"}),
    )
    .await;
    let ToolExecutionResult::Success(first_value) = first else {
        panic!("expected first spawn success, got {first:?}");
    };
    let b_id: everruns_contracts::typed_id::SessionId = first_value["subagent_id"]
        .as_str()
        .expect("subagent_id")
        .parse()
        .expect("valid session id");

    let b_context = spawn_context_for_session(&store, Some(registry.clone()), b_id);
    let second = spawn(
        &b_context,
        json!({"name": "C", "instructions": "go", "mode": "background"}),
    )
    .await;
    let ToolExecutionResult::Success(second_value) = second else {
        panic!("expected second spawn success, got {second:?}");
    };
    let c_id: everruns_contracts::typed_id::SessionId = second_value["subagent_id"]
        .as_str()
        .expect("subagent_id")
        .parse()
        .expect("valid session id");

    let c_context = spawn_context_for_session(&store, Some(registry), c_id);
    let third = spawn(
        &c_context,
        json!({"name": "D", "instructions": "go", "mode": "background"}),
    )
    .await;
    let ToolExecutionResult::ToolError(message) = third else {
        panic!("expected depth cap ToolError, got {third:?}");
    };
    assert!(
        message.contains("max_subagent_depth is 2"),
        "got: {message}"
    );
    assert!(message.contains("depth 3"), "got: {message}");
}

#[tokio::test]
async fn spawn_agent_subagent_depth_zero_restores_hard_block() {
    let store = Arc::new(MockPlatformStore::new());
    let mut context = spawn_context(&store, None).with_subagent_nesting_policy(
        everruns_core::delegation_services::SubagentNestingPolicy::default()
            .with_agent_override(Some(0)),
    );
    context.session_task_registry = Some(Arc::new(InMemorySessionTaskRegistry::default()));

    let result = spawn(
        &context,
        json!({"name": "Blocked", "instructions": "go", "mode": "background"}),
    )
    .await;
    let ToolExecutionResult::ToolError(message) = result else {
        panic!("expected depth cap ToolError, got {result:?}");
    };
    assert!(
        message.contains("max_subagent_depth is 0"),
        "got: {message}"
    );
    assert!(message.contains("depth 1"), "got: {message}");
}

/// A store that holds only its own session, as a data-plane shard does: the
/// parent reads as missing, and only the lineage the child was created with
/// tells its depth (prod 2026-12-17: every helper's `spawn_agent` failed with
/// "parent session ... was not found").
struct OwnSessionOnly {
    inner: Arc<MockPlatformStore>,
    own: everruns_contracts::typed_id::SessionId,
    lineage: Option<Vec<everruns_contracts::typed_id::SessionId>>,
}

#[async_trait]
impl everruns_core::execution_loading::SessionStore for OwnSessionOnly {
    async fn get_session(
        &self,
        session_id: everruns_contracts::typed_id::SessionId,
    ) -> everruns_contracts::error::Result<Option<everruns_core::session::ExecutionSession>> {
        if session_id != self.own {
            return Ok(None);
        }
        self.inner.get_session_by_id(session_id).await
    }

    async fn session_lineage(
        &self,
        session_id: everruns_contracts::typed_id::SessionId,
    ) -> everruns_contracts::error::Result<Option<Vec<everruns_contracts::typed_id::SessionId>>>
    {
        Ok((session_id == self.own)
            .then(|| self.lineage.clone())
            .flatten())
    }
}

#[tokio::test]
async fn a_helper_whose_parent_is_on_another_shard_spawns_by_its_lineage() {
    let store = Arc::new(MockPlatformStore::new());
    *store.wait_for_idle_status.lock().unwrap() = "completed".to_string();
    let registry = Arc::new(InMemorySessionTaskRegistry::default());
    let root = store.session.id;
    let first = spawn(
        &spawn_context(&store, Some(registry.clone())),
        json!({"name": "B", "instructions": "go", "mode": "background"}),
    )
    .await;
    let ToolExecutionResult::Success(first_value) = first else {
        panic!("expected first spawn success, got {first:?}");
    };
    let b: everruns_contracts::typed_id::SessionId = first_value["subagent_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let helper = |lineage| {
        let mut context = spawn_context_for_session(&store, Some(registry.clone()), b);
        context.session_store = Some(Arc::new(OwnSessionOnly {
            inner: store.clone(),
            own: b,
            lineage,
        }));
        context
    };

    // Without a lineage the walk cannot read the parent and refuses.
    let unknown = spawn(
        &helper(None),
        json!({"name": "C", "instructions": "go", "mode": "background"}),
    )
    .await;
    let ToolExecutionResult::ToolError(message) = unknown else {
        panic!("expected a refusal, got {unknown:?}");
    };
    assert!(message.contains("was not found"), "got: {message}");

    // With it, the helper spawns at depth 2.
    let known = spawn(
        &helper(Some(vec![root])),
        json!({"name": "C", "instructions": "go", "mode": "background"}),
    )
    .await;
    assert!(
        matches!(known, ToolExecutionResult::Success(_)),
        "got {known:?}"
    );

    // The lineage still enforces the depth cap (default 2).
    let deep = spawn(
        &helper(Some(vec![
            everruns_contracts::typed_id::SessionId::new(),
            root,
        ])),
        json!({"name": "D", "instructions": "go", "mode": "background"}),
    )
    .await;
    let ToolExecutionResult::ToolError(message) = deep else {
        panic!("expected depth cap ToolError, got {deep:?}");
    };
    assert!(message.contains("depth 3"), "got: {message}");
}

mod spawn_tests;
