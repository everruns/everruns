use super::*;

#[tokio::test]
async fn spawn_agent_subagent_rejects_when_active_descendant_cap_is_full() {
    let store = Arc::new(MockPlatformStore::new());
    *store.wait_for_idle_status.lock().unwrap() = "waiting_for_tool_results".to_string();
    let registry = Arc::new(InMemorySessionTaskRegistry::default());
    let context = spawn_context(&store, Some(registry)).with_subagent_nesting_policy(
        everruns_core::delegation_services::SubagentNestingPolicy::default()
            .with_agent_task_caps_override(Some(1), Some(200)),
    );

    let first = spawn(
        &context,
        json!({"name": "First", "instructions": "go", "mode": "background"}),
    )
    .await;
    assert!(
        matches!(first, ToolExecutionResult::Success(_)),
        "expected first spawn success, got {first:?}"
    );

    let second = spawn(
        &context,
        json!({"name": "Second", "instructions": "go", "mode": "background"}),
    )
    .await;
    let ToolExecutionResult::ToolError(message) = second else {
        panic!("expected active cap ToolError, got {second:?}");
    };
    assert!(
        message.contains("max_active_descendant_tasks is 1"),
        "got: {message}"
    );
    assert!(
        message.contains("2 non-terminal descendant tasks"),
        "got: {message}"
    );
}

#[tokio::test]
async fn spawn_agent_subagent_counts_grandchildren_for_active_descendant_cap() {
    let store = Arc::new(MockPlatformStore::new());
    *store.wait_for_idle_status.lock().unwrap() = "waiting_for_tool_results".to_string();
    let registry = Arc::new(InMemorySessionTaskRegistry::default());
    let policy = everruns_core::delegation_services::SubagentNestingPolicy::default()
        .with_agent_override(Some(4))
        .with_agent_task_caps_override(Some(2), Some(200));
    let root_context =
        spawn_context(&store, Some(registry.clone())).with_subagent_nesting_policy(policy);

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

    let b_context = spawn_context_for_session(&store, Some(registry.clone()), b_id)
        .with_subagent_nesting_policy(policy);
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

    let c_context = spawn_context_for_session(&store, Some(registry), c_id)
        .with_subagent_nesting_policy(policy);
    let third = spawn(
        &c_context,
        json!({"name": "D", "instructions": "go", "mode": "background"}),
    )
    .await;
    let ToolExecutionResult::ToolError(message) = third else {
        panic!("expected active cap ToolError, got {third:?}");
    };
    assert!(
        message.contains("max_active_descendant_tasks is 2"),
        "got: {message}"
    );
    assert!(message.contains("root session"), "got: {message}");
}

#[tokio::test]
async fn spawn_agent_subagent_total_descendant_cap_counts_terminal_tasks() {
    let store = Arc::new(MockPlatformStore::new());
    *store.wait_for_idle_status.lock().unwrap() = "completed".to_string();
    let registry = Arc::new(InMemorySessionTaskRegistry::default());
    let context = spawn_context(&store, Some(registry)).with_subagent_nesting_policy(
        everruns_core::delegation_services::SubagentNestingPolicy::default()
            .with_agent_task_caps_override(Some(16), Some(1)),
    );

    let first = spawn(
        &context,
        json!({"name": "First", "instructions": "go", "mode": "foreground"}),
    )
    .await;
    assert!(
        matches!(first, ToolExecutionResult::Success(_)),
        "expected first spawn success, got {first:?}"
    );

    let second = spawn(
        &context,
        json!({"name": "Second", "instructions": "go", "mode": "foreground"}),
    )
    .await;
    let ToolExecutionResult::ToolError(message) = second else {
        panic!("expected total cap ToolError, got {second:?}");
    };
    assert!(
        message.contains("max_total_descendant_tasks is 1"),
        "got: {message}"
    );
    assert!(
        message.contains("2 descendant task records"),
        "got: {message}"
    );
}

#[test]
fn subagents_config_validates_descendant_task_caps() {
    let capability = SubagentCapability;
    assert!(
        capability
            .validate_config(&json!({
                "max_active_descendant_tasks": 16,
                "max_total_descendant_tasks": 200
            }))
            .is_ok()
    );
    assert_eq!(
        capability
            .validate_config(&json!({"max_active_descendant_tasks": 1025}))
            .unwrap_err(),
        "max_active_descendant_tasks must be <= 1024"
    );
    assert_eq!(
        capability
            .validate_config(&json!({"max_total_descendant_tasks": 10001}))
            .unwrap_err(),
        "max_total_descendant_tasks must be <= 10000"
    );
}

#[tokio::test]
async fn spawn_agent_subagent_stores_result_schema_on_task() {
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
                "mode": "foreground",
                "result_schema": {
                    "type": "object",
                    "properties": {"answer": {"type": "string"}},
                    "required": ["answer"],
                    "additionalProperties": false
                }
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
    assert_eq!(task.spec["result_schema"]["required"], json!(["answer"]));
    assert_eq!(task.state, SessionTaskState::Failed);
    assert_eq!(
        task.error.as_ref().map(|e| e.kind.as_str()),
        Some("no_result")
    );
}

#[tokio::test]
async fn report_result_writes_result_file_and_updates_task() {
    let registry = Arc::new(InMemorySessionTaskRegistry::default());
    let file_store = Arc::new(MemoryFileStore::default());
    let parent_session_id = SessionId::new();
    let parent_workspace_id =
        everruns_contracts::typed_id::WorkspaceId::from_uuid(parent_session_id.uuid());
    let child_session_id = SessionId::new();
    let task = registry
        .create(CreateSessionTask {
            session_id: parent_session_id,
            id: None,
            kind: TASK_KIND_SUBAGENT.to_string(),
            display_name: "Runner".to_string(),
            spec: json!({
                "result_schema": {
                    "type": "object",
                    "properties": {"answer": {"type": "string"}},
                    "required": ["answer"],
                    "additionalProperties": false
                }
            }),
            state: SessionTaskState::Running,
            links: TaskLinks {
                child_session_id: Some(child_session_id),
                ..Default::default()
            },
            wake_policy: TaskWakePolicy::Silent,
        })
        .await
        .unwrap();

    let tool = ReportResultTool::new(
        parent_session_id,
        parent_workspace_id,
        child_session_id,
        task.id.clone(),
        task.spec["result_schema"].clone(),
    )
    .with_file_store(file_store.clone());
    let mut context = ToolContext::new(child_session_id);
    context.session_task_registry = Some(registry.clone());

    let result = tool
        .execute_with_context(json!({"answer": "done"}), &context)
        .await;
    let ToolExecutionResult::Success(value) = result else {
        panic!("expected success, got {result:?}");
    };
    assert_eq!(value["result_path"], task_result_path(&task.id));

    let task = registry
        .get(parent_session_id, &task.id)
        .await
        .unwrap()
        .unwrap();
    let result_path = task.result_path.as_deref().expect("result_path");
    let file = file_store
        .read_file(
            SessionId::from_uuid(parent_workspace_id.uuid()),
            result_path,
        )
        .await
        .unwrap()
        .expect("result file");
    assert_eq!(
        serde_json::from_str::<Value>(file.content.as_deref().unwrap()).unwrap(),
        json!({"answer": "done"})
    );
}

#[tokio::test]
async fn report_result_rejects_terminal_task_without_overwriting_result() {
    let registry = Arc::new(InMemorySessionTaskRegistry::default());
    let file_store = Arc::new(MemoryFileStore::default());
    let parent_session_id = SessionId::new();
    let parent_workspace_id =
        everruns_contracts::typed_id::WorkspaceId::from_uuid(parent_session_id.uuid());
    let child_session_id = SessionId::new();
    let task = registry
        .create(CreateSessionTask {
            session_id: parent_session_id,
            id: None,
            kind: TASK_KIND_SUBAGENT.to_string(),
            display_name: "Runner".to_string(),
            spec: json!({
                "result_schema": {
                    "type": "object",
                    "properties": {"answer": {"type": "string"}},
                    "required": ["answer"],
                    "additionalProperties": false
                }
            }),
            state: SessionTaskState::Succeeded,
            links: TaskLinks {
                child_session_id: Some(child_session_id),
                ..Default::default()
            },
            wake_policy: TaskWakePolicy::Silent,
        })
        .await
        .unwrap();
    let existing_path = task_result_path(&task.id);
    registry
        .update(
            parent_session_id,
            &task.id,
            SessionTaskUpdate {
                result_path: Some(existing_path.clone()),
                summary: Some("original".to_string()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    file_store
        .write_file(
            SessionId::from_uuid(parent_workspace_id.uuid()),
            &existing_path,
            "{\n  \"answer\": \"original\"\n}",
            "utf-8",
        )
        .await
        .unwrap();

    let tool = ReportResultTool::new(
        parent_session_id,
        parent_workspace_id,
        child_session_id,
        task.id.clone(),
        task.spec["result_schema"].clone(),
    )
    .with_file_store(file_store.clone());
    let mut context = ToolContext::new(child_session_id);
    context.session_task_registry = Some(registry.clone());

    let result = tool
        .execute_with_context(json!({"answer": "tampered"}), &context)
        .await;
    let ToolExecutionResult::ToolError(message) = result else {
        panic!("expected terminal rejection, got {result:?}");
    };
    assert!(message.contains("terminal"), "got: {message}");

    let file = file_store
        .read_file(
            SessionId::from_uuid(parent_workspace_id.uuid()),
            &existing_path,
        )
        .await
        .unwrap()
        .expect("result file");
    assert!(
        file.content.as_deref().unwrap().contains("original"),
        "file was overwritten: {file:?}"
    );
}

#[tokio::test]
async fn report_result_rejects_invalid_result_schema_payload() {
    let tool = ReportResultTool::new(
        SessionId::new(),
        everruns_contracts::typed_id::WorkspaceId::from_uuid(uuid::Uuid::new_v4()),
        SessionId::new(),
        "task_test".to_string(),
        json!({
            "type": "object",
            "properties": {"answer": {"type": "string"}},
            "required": ["answer"],
            "additionalProperties": false
        }),
    );
    let result = tool
        .execute_with_context(json!({"extra": true}), &ToolContext::new(SessionId::new()))
        .await;
    let ToolExecutionResult::ToolError(message) = result else {
        panic!("expected validation error, got {result:?}");
    };
    assert!(
        message.contains("answer") && message.contains("required"),
        "got: {message}"
    );
    assert!(
        message.contains("extra")
            && (message.contains("additional") || message.contains("not allowed")),
        "got: {message}"
    );
}

#[tokio::test]
async fn spawn_agent_subagent_stores_message_schema_and_wakes_on_activity() {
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
                "message_schema": {
                    "type": "object",
                    "properties": {"step": {"type": "string"}},
                    "required": ["step"],
                    "additionalProperties": false
                }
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
    assert_eq!(task.spec["message_schema"]["required"], json!(["step"]));
    assert_eq!(task.wake_policy, TaskWakePolicy::OnActivity);
}

#[tokio::test]
async fn report_progress_posts_structured_outbound_message() {
    let registry = Arc::new(InMemorySessionTaskRegistry::default());
    let parent_session_id = SessionId::new();
    let task = registry
        .create(CreateSessionTask {
            session_id: parent_session_id,
            id: None,
            kind: TASK_KIND_SUBAGENT.to_string(),
            display_name: "Runner".to_string(),
            spec: json!({
                "message_schema": {
                    "type": "object",
                    "properties": {"step": {"type": "string"}},
                    "required": ["step"],
                    "additionalProperties": false
                }
            }),
            state: SessionTaskState::Running,
            links: TaskLinks::default(),
            wake_policy: TaskWakePolicy::OnActivity,
        })
        .await
        .unwrap();

    let tool = ReportTaskProgressTool::new(
        parent_session_id,
        task.id.clone(),
        task.attempt,
        task.spec["message_schema"].clone(),
    );
    assert_eq!(tool.name(), "report_progress");
    let mut context = ToolContext::new(SessionId::new());
    context.session_task_registry = Some(registry.clone());

    let result = tool
        .execute_with_context(json!({"step": "tests-running"}), &context)
        .await;
    let ToolExecutionResult::Success(value) = result else {
        panic!("expected success, got {result:?}");
    };
    assert_eq!(value["status"], "posted");

    let messages = registry
        .list_messages(parent_session_id, &task.id, None, None)
        .await
        .unwrap();
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0].direction, TaskMessageDirection::Outbound);
    assert_eq!(
        messages[0].content,
        vec![TaskMessagePart::Data {
            data: json!({"step": "tests-running"})
        }]
    );
}

#[tokio::test]
async fn report_progress_rejects_stale_task_attempt() {
    let registry = Arc::new(InMemorySessionTaskRegistry::default());
    let parent_session_id = SessionId::new();
    let task = registry
        .create(CreateSessionTask {
            session_id: parent_session_id,
            id: None,
            kind: TASK_KIND_SUBAGENT.to_string(),
            display_name: "Runner".to_string(),
            spec: json!({"message_schema": {"type": "object"}}),
            state: SessionTaskState::Running,
            links: TaskLinks::default(),
            wake_policy: TaskWakePolicy::OnActivity,
        })
        .await
        .unwrap();
    let tool = ReportTaskProgressTool::new(
        parent_session_id,
        task.id.clone(),
        task.attempt,
        task.spec["message_schema"].clone(),
    );

    // Supersede the attempt the tool captured at construction.
    registry
        .update(
            parent_session_id,
            &task.id,
            SessionTaskUpdate {
                state: Some(SessionTaskState::Failed),
                increment_attempt: true,
                ..Default::default()
            },
        )
        .await
        .unwrap();

    let mut context = ToolContext::new(SessionId::new());
    context.session_task_registry = Some(registry.clone());
    let result = tool
        .execute_with_context(json!({"step": "late"}), &context)
        .await;
    assert!(
        matches!(result, ToolExecutionResult::InternalError(_)),
        "stale progress must be rejected, got {result:?}"
    );
    let messages = registry
        .list_messages(parent_session_id, &task.id, None, None)
        .await
        .unwrap();
    assert!(
        messages.is_empty(),
        "stale progress must not append messages"
    );
}

#[tokio::test]
async fn report_progress_rejects_invalid_message_schema_payload() {
    let tool = ReportTaskProgressTool::new(
        SessionId::new(),
        "task_test".to_string(),
        1,
        json!({
            "type": "object",
            "properties": {"step": {"type": "string"}},
            "required": ["step"],
            "additionalProperties": false
        }),
    );
    let result = tool
        .execute_with_context(
            json!({"step": 42, "extra": true}),
            &ToolContext::new(SessionId::new()),
        )
        .await;
    let ToolExecutionResult::ToolError(message) = result else {
        panic!("expected validation error, got {result:?}");
    };
    assert!(
        message.contains("step") && message.contains("string"),
        "got: {message}"
    );
    assert!(
        message.contains("extra")
            && (message.contains("additional") || message.contains("not allowed")),
        "got: {message}"
    );
}

#[test]
fn subagent_and_channel_message_tools_have_distinct_names() {
    // EVE-727: the subagent interim-progress tool must not share a wire name
    // with the conversation-facing `send_message` tool. `ToolRegistry` is keyed
    // by name, so a collision would silently drop one tool. This guards the
    // rename against regressions: both tools must coexist in one registry.
    use everruns_core::conversation::{SEND_MESSAGE_TOOL_NAME, SendMessageTool};
    use everruns_core::tools::ToolRegistry;

    let subagent = ReportTaskProgressTool::new(
        SessionId::new(),
        "task_test".to_string(),
        1,
        json!({"type": "object"}),
    );
    assert_eq!(subagent.name(), "report_progress");
    assert_eq!(SEND_MESSAGE_TOOL_NAME, "send_message");
    assert_ne!(subagent.name(), SEND_MESSAGE_TOOL_NAME);

    let mut registry = ToolRegistry::new();
    registry.register(SendMessageTool);
    registry.register(subagent);
    assert!(
        registry.has("send_message"),
        "send_message tool must survive"
    );
    assert!(
        registry.has("report_progress"),
        "subagent report_progress tool must survive"
    );
}

#[tokio::test]
async fn explicit_background_without_registry_errors() {
    let context = ToolContext::new(SessionId::new());
    let result = spawn(
        &context,
        json!({"name": "Runner", "instructions": "go", "mode": "background"}),
    )
    .await;
    let ToolExecutionResult::ToolError(msg) = result else {
        panic!("expected ToolError, got {result:?}");
    };
    assert!(
        msg.contains("task registry") && msg.contains("foreground"),
        "got: {msg}"
    );
}

#[tokio::test]
async fn default_mode_without_registry_degrades_to_foreground() {
    let store = Arc::new(MockPlatformStore::new());
    let context = spawn_context(&store, None);
    let result = spawn(&context, json!({"name": "Runner", "instructions": "go"})).await;
    let ToolExecutionResult::Success(value) = result else {
        panic!("expected success, got {result:?}");
    };
    // Foreground semantics: waited inline and returned the child's reply.
    assert_eq!(value["status"], "idle");
    assert_eq!(value["result"], "Hi!");
    assert!(value.get("mode").is_none());
}

#[tokio::test]
async fn background_spawn_returns_immediately_and_settles_task() {
    let store = Arc::new(MockPlatformStore::new());
    *store.wait_for_idle_status.lock().unwrap() = "completed".to_string();
    let registry = Arc::new(InMemorySessionTaskRegistry::default());
    let context = spawn_context(&store, Some(registry.clone()));

    let result = spawn(&context, json!({"name": "Runner", "instructions": "go"})).await;
    let ToolExecutionResult::Success(value) = result else {
        panic!("expected success, got {result:?}");
    };
    assert_eq!(value["status"], "running");
    assert_eq!(value["mode"], "background");
    let task_id = value["task_id"].as_str().expect("task_id").to_string();

    let task = wait_for_task_state(
        &registry,
        context.session_id,
        &task_id,
        SessionTaskState::Succeeded,
    )
    .await;
    // Background tasks wake the parent on terminal transition.
    assert_eq!(task.wake_policy, TaskWakePolicy::OnTerminal);
    assert_eq!(task.spec["mode"], "background");
    // Summary carries the child's last agent message.
    assert_eq!(task.summary.as_deref(), Some("Hi!"));
}

#[tokio::test]
async fn background_spawn_rejects_when_session_active_run_limit_reached() {
    let store = Arc::new(MockPlatformStore::new());
    *store.wait_for_idle_status.lock().unwrap() = "paused".to_string();
    let registry = Arc::new(InMemorySessionTaskRegistry::default());
    let context = spawn_context(&store, Some(registry));

    for index in 0..crate::background_run::MAX_ACTIVE_BACKGROUND_RUNS_PER_SESSION {
        let result = spawn(
            &context,
            json!({
                "name": format!("Runner {index}"),
                "instructions": "go",
            }),
        )
        .await;
        let ToolExecutionResult::Success(value) = result else {
            panic!("background spawn below the session limit should start: {result:?}");
        };
        assert_eq!(value["status"], "running");
    }

    let result = spawn(
        &context,
        json!({
            "name": "Runner over limit",
            "instructions": "go",
        }),
    )
    .await;
    let ToolExecutionResult::ToolError(message) = result else {
        panic!("background spawn should reject once the session limit is reached: {result:?}");
    };
    assert!(message.contains("active background runs per session"));
}

#[tokio::test]
async fn background_settles_bare_idle_as_completed() {
    // Local/embedded hosts run the child's turn synchronously inside
    // send_message and report a bare `idle`; the watcher must settle it.
    let store = Arc::new(MockPlatformStore::new());
    let registry = Arc::new(InMemorySessionTaskRegistry::default());
    let context = spawn_context(&store, Some(registry.clone()));

    let result = spawn(&context, json!({"name": "Runner", "instructions": "go"})).await;
    let ToolExecutionResult::Success(value) = result else {
        panic!("expected success, got {result:?}");
    };
    let task_id = value["task_id"].as_str().expect("task_id").to_string();
    wait_for_task_state(
        &registry,
        context.session_id,
        &task_id,
        SessionTaskState::Succeeded,
    )
    .await;
}

#[tokio::test]
async fn background_failed_child_settles_task_failed() {
    let store = Arc::new(MockPlatformStore::new());
    *store.wait_for_idle_status.lock().unwrap() = "failed".to_string();
    let registry = Arc::new(InMemorySessionTaskRegistry::default());
    let context = spawn_context(&store, Some(registry.clone()));

    let result = spawn(&context, json!({"name": "Runner", "instructions": "go"})).await;
    let ToolExecutionResult::Success(value) = result else {
        panic!("expected success, got {result:?}");
    };
    let task_id = value["task_id"].as_str().expect("task_id").to_string();
    let task = wait_for_task_state(
        &registry,
        context.session_id,
        &task_id,
        SessionTaskState::Failed,
    )
    .await;
    assert_eq!(task.error.as_ref().map(|e| e.kind.as_str()), Some("failed"));
}

#[tokio::test]
async fn explicit_foreground_blocks_and_returns_result() {
    let store = Arc::new(MockPlatformStore::new());
    *store.wait_for_idle_status.lock().unwrap() = "completed".to_string();
    let registry = Arc::new(InMemorySessionTaskRegistry::default());
    let context = spawn_context(&store, Some(registry.clone()));

    let result = spawn(
        &context,
        json!({"name": "Runner", "instructions": "go", "mode": "foreground"}),
    )
    .await;
    let ToolExecutionResult::Success(value) = result else {
        panic!("expected success, got {result:?}");
    };
    assert_eq!(value["status"], "completed");
    assert_eq!(value["result"], "Hi!");
    // Foreground spawn settles the task before returning.
    let task_id = value["task_id"].as_str().expect("task_id");
    let task = registry
        .get(context.session_id, task_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(task.state, SessionTaskState::Succeeded);
    assert_eq!(task.wake_policy, TaskWakePolicy::Silent);
}

#[tokio::test]
async fn reconcile_settles_finished_child() {
    let store = Arc::new(MockPlatformStore::new());
    *store.wait_for_idle_status.lock().unwrap() = "completed".to_string();
    let registry = Arc::new(InMemorySessionTaskRegistry::default());
    let context = spawn_context(&store, Some(registry.clone()));

    let child_id = SessionId::new();
    let task = registry
        .create(CreateSessionTask {
            session_id: context.session_id,
            id: None,
            kind: TASK_KIND_SUBAGENT.to_string(),
            display_name: "Runner".to_string(),
            spec: json!({"mode": "background"}),
            state: SessionTaskState::Running,
            links: TaskLinks {
                child_session_id: Some(child_id),
                ..Default::default()
            },
            wake_policy: TaskWakePolicy::OnTerminal,
        })
        .await
        .unwrap();

    SubagentTaskExecutor
        .reconcile(&task, &context)
        .await
        .expect("reconcile succeeds");

    let task = registry
        .get(context.session_id, &task.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(task.state, SessionTaskState::Succeeded);
    assert_eq!(task.summary.as_deref(), Some("Hi!"));
}

#[tokio::test]
async fn reconcile_is_noop_while_child_still_working() {
    let store = Arc::new(MockPlatformStore::new());
    *store.wait_for_idle_status.lock().unwrap() = "timeout (last status: Active)".to_string();
    let registry = Arc::new(InMemorySessionTaskRegistry::default());
    let context = spawn_context(&store, Some(registry.clone()));

    let task = registry
        .create(CreateSessionTask {
            session_id: context.session_id,
            id: None,
            kind: TASK_KIND_SUBAGENT.to_string(),
            display_name: "Runner".to_string(),
            spec: json!({"mode": "background"}),
            state: SessionTaskState::Running,
            links: TaskLinks {
                child_session_id: Some(SessionId::new()),
                ..Default::default()
            },
            wake_policy: TaskWakePolicy::OnTerminal,
        })
        .await
        .unwrap();

    SubagentTaskExecutor
        .reconcile(&task, &context)
        .await
        .expect("reconcile succeeds");

    let task = registry
        .get(context.session_id, &task.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(task.state, SessionTaskState::Running);
}
