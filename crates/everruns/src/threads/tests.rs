//! Offline host-restart proofs through Engine attach/resume and the local runner.
#![allow(deprecated)]
use super::*;
use crate::{Agent, LocalConfig, Model};
use everruns_contracts::typed_id::{MessageId, TurnId};
use everruns_core::events::{
    EventContext, EventData, EventRequest, InputMessageData, TurnStartedData,
};
use everruns_core::session_task::{
    CreateSessionTask, NewTaskMessage, SessionTaskUpdate, TaskLinks, TaskMessageDirection,
    TaskMessagePart, TaskWakePolicy,
};
use std::path::Path;
use std::time::Duration;

fn agent(path: &Path) -> Agent {
    Agent::builder()
        .instructions("Complete the requested work.")
        .model(Model::simulated("RECOVERED_EFFECT"))
        .capability(Threads::new())
        .local(LocalConfig::new(path))
        .build()
        .unwrap()
}
async fn workspace_agent(
    path: &Path,
    recovering: bool,
) -> (Agent, Arc<super::workspace_tests::GitThreadWorkspaces>) {
    let provider = super::workspace_tests::git_provider(&path.join("isolated"), false).await;
    let model = if recovering {
        crate::LlmSimConfig::scripted(vec![
            crate::SimTurn::ToolCalls(vec![crate::SimToolCall {
                name: "write_file".into(),
                arguments: serde_json::json!({"path":"/workspace/after-recovery.txt","content":"same recovered head"}),
                id: Some("recovery-file".into()),
            }]),
            crate::SimTurn::Assistant("RECOVERED_EFFECT".into()),
        ]).with_response_delay(Duration::from_secs(2))
    } else {
        crate::LlmSimConfig::fixed("RECOVERED_EFFECT")
    };
    let configured = Agent::builder()
        .instructions("Complete the requested work.")
        .model(Model::simulated_with_config(model))
        .capability(Threads::new())
        .local(LocalConfig::new(path))
        .workspace_policy(crate::WorkspacePolicy::read_write())
        .thread_workspaces(provider.clone())
        .build()
        .unwrap();
    (configured, provider)
}
async fn runner(engine: &Engine, agent: &Agent) -> Arc<EngineSessionRunner> {
    engine
        .backends_for(agent)
        .await
        .map_err(crate::agent::BackendInitError::into_agent_loop)
        .unwrap()
        .hub
        .as_ref()
        .unwrap()
        .runner
        .lock()
        .unwrap()
        .as_ref()
        .unwrap()
        .upgrade()
        .unwrap()
}
async fn assignment(
    runner: &EngineSessionRunner,
    parent: SessionId,
    thread: SessionId,
) -> SessionTask {
    runner.registry.create(CreateSessionTask {
        session_id: parent, id:None, kind:TASK_KIND_ASSIGNMENT.into(), display_name:"Restart work".into(),
        spec:serde_json::json!({"title":"Restart work","brief":"ORIGINAL_BRIEF","worker":"self"}),
        state:SessionTaskState::Running,links:TaskLinks { child_session_id:Some(thread), ..Default::default() },wake_policy:TaskWakePolicy::Silent,
    }).await.unwrap()
}
async fn child(runner: &EngineSessionRunner, parent: SessionId) -> SessionId {
    runner
        .create_session(
            HarnessId::new(),
            None,
            Some("Restart work"),
            None,
            Some(parent),
        )
        .await
        .unwrap()
        .id
}
async fn events(
    engine: &Engine,
    agent: &Agent,
    session: SessionId,
) -> Vec<everruns_core::events::Event> {
    let log = engine
        .backends_for(agent)
        .await
        .map_err(crate::agent::BackendInitError::into_agent_loop)
        .unwrap()
        .host
        .event_log
        .clone();
    let limit = EventReadLimit::new(256).unwrap();
    log.read_page(EventReadRequest::new(session, limit))
        .await
        .unwrap()
        .events
}

#[cfg(all(feature = "host-shell", target_os = "linux"))]
pub(crate) async fn start_command(
    thread: SessionId,
    path: &Path,
    name: &str,
) -> tokio::task::JoinHandle<()> {
    use everruns_core::host::capabilities::shell::{ApprovalPolicy, BashTool, HostShellConfig};
    use everruns_core::host::containment::ContainmentMode;
    use everruns_core::tools::Tool;
    let context = everruns_core::ToolContext::with_file_store(
        thread,
        Arc::new(everruns_core::host::RealDiskFileStore::new(path).unwrap()),
    );
    let tool = BashTool::new(HostShellConfig {
        containment: ContainmentMode::FullAccess,
        approval: ApprovalPolicy::Never,
        ..Default::default()
    });
    let command = format!("sleep 300 & echo $! > {name}.pid; wait");
    let running = tokio::spawn(async move {
        let _ = tool
            .execute_with_context(serde_json::json!({"command":command}), &context)
            .await;
    });
    tokio::time::timeout(Duration::from_secs(5), async {
        while !path.join(format!("{name}.pid")).exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    running
}
#[cfg(all(feature = "host-shell", target_os = "linux"))]
pub(crate) fn command_alive(path: &Path, name: &str) -> bool {
    let pid = std::fs::read_to_string(path.join(format!("{name}.pid"))).unwrap();
    match std::fs::read_to_string(format!("/proc/{}/stat", pid.trim())) {
        Ok(stat) => stat.rsplit_once(')').unwrap().1.split_whitespace().next() != Some("Z"),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(error) => panic!("command ownership check failed: {error}"),
    }
}

#[tokio::test]
async fn restart_seed_worker() {
    let Some(path) = std::env::var_os("EVERRUNS_THREAD_RESTART_SEED") else {
        return;
    };
    let path = Path::new(&path);
    let agent = if std::env::var_os("EVERRUNS_THREAD_RESTART_WORKSPACE").is_some() {
        workspace_agent(path, false).await.0
    } else {
        agent(path)
    };
    let engine = Engine::new();
    let parent = engine.create(agent.clone());
    parent.run("initialize").await.unwrap();
    let runner = runner(&engine, &agent).await;
    let thread = child(&runner, parent.session_id()).await;
    let mut task = assignment(&runner, parent.session_id(), thread).await;
    if std::env::var("EVERRUNS_THREAD_RESTART_BEFORE_QUEUE").as_deref() == Ok("awaiting_relay") {
        let content = everruns_capabilities::capabilities::threads::frame_brief(
            "Restart work",
            "ORIGINAL_BRIEF",
        );
        runner
            .enqueue(
                thread,
                &task.id,
                &format!("brief:{}", task.id),
                &content,
                &Default::default(),
            )
            .await
            .unwrap();
        runner.drain(thread).await.unwrap();
        runner
            .registry
            .record_message(
                parent.session_id(),
                &task.id,
                NewTaskMessage {
                    direction: TaskMessageDirection::Inbound,
                    content: vec![TaskMessagePart::text("QUEUED_ANSWER")],
                    in_reply_to: None,
                    expected_attempt: None,
                },
            )
            .await
            .unwrap();
    }
    if std::env::var("EVERRUNS_THREAD_RESTART_BEFORE_QUEUE").as_deref() == Ok("after_finished") {
        let content = everruns_capabilities::capabilities::threads::frame_brief(
            "Restart work",
            "ORIGINAL_BRIEF",
        );
        runner
            .enqueue(
                thread,
                &task.id,
                &format!("brief:{}", task.id),
                &content,
                &Default::default(),
            )
            .await
            .unwrap();
        runner.drain(thread).await.unwrap();
        runner
            .registry
            .update(
                parent.session_id(),
                &task.id,
                SessionTaskUpdate {
                    state: Some(SessionTaskState::Succeeded),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        task = assignment(&runner, parent.session_id(), thread).await;
    }
    if std::env::var_os("EVERRUNS_THREAD_RESTART_BEFORE_QUEUE").is_some() {
        std::fs::write(
            path.join("restart.json"),
            serde_json::to_vec(
                &serde_json::json!({"parent":parent.session_id(),"thread":thread,"task":task.id}),
            )
            .unwrap(),
        )
        .unwrap();
        std::process::exit(0);
    }
    let id = format!("brief:{}", task.id);
    let brief =
        everruns_capabilities::capabilities::threads::frame_brief("Restart work", "ORIGINAL_BRIEF");
    runner
        .enqueue(thread, &task.id, &id, &brief, &Default::default())
        .await
        .unwrap();
    assert!(runner.work.claim(thread).unwrap().is_some());
    let message = MessageId::from_uuid(uuid::Uuid::new_v5(
        &uuid::Uuid::NAMESPACE_OID,
        id.as_bytes(),
    ));
    let turn = TurnId::new();
    let mut input =
        everruns_core::host::AcceptedTurnInput::new(InputMessage::user(brief)).into_message();
    input.id = message;
    let log = engine
        .backends_for(&agent)
        .await
        .map_err(crate::agent::BackendInitError::into_agent_loop)
        .unwrap()
        .host
        .event_log
        .clone();
    log.append(EventRequest::new(
        thread,
        EventContext::empty(),
        InputMessageData::new(input),
    ))
    .await
    .unwrap();
    log.append(EventRequest::new(
        thread,
        EventContext::turn(turn, message),
        TurnStartedData {
            turn_id: turn,
            input_message_id: message,
            input_content: Some("ORIGINAL_BRIEF".into()),
            agent_id: None,
            agent_name: None,
            agent_description: None,
            origin: None,
        },
    ))
    .await
    .unwrap();
    #[cfg(all(feature = "host-shell", target_os = "linux"))]
    let _running = start_command(thread, path, "orphan").await;
    // Process loss between durable relay recording and queue acceptance.
    let relay = runner
        .registry
        .record_message(
            parent.session_id(),
            &task.id,
            NewTaskMessage {
                direction: TaskMessageDirection::Inbound,
                content: vec![TaskMessagePart::text("QUEUED_RELAY")],
                in_reply_to: None,
                expected_attempt: None,
            },
        )
        .await
        .unwrap();
    if std::env::var_os("EVERRUNS_THREAD_RESTART_TERMINAL").is_some() {
        runner
            .registry
            .update(
                parent.session_id(),
                &task.id,
                SessionTaskUpdate {
                    state: Some(SessionTaskState::Succeeded),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
    }
    let workspace = engine
        .resume(thread)
        .await
        .unwrap()
        .workspace_head()
        .map(|h| h.binding().clone());
    std::fs::write(path.join("restart.json"),serde_json::to_vec(&serde_json::json!({"parent":parent.session_id(),"thread":thread,"task":task.id,"turn":turn,"relay":relay.id,"workspace":workspace})).unwrap()).unwrap();
    // Deliberately bypass Drop: the outbox claim must remain owned by a dead PID.
    std::process::exit(0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reopen_recovers_same_thread_and_assignment_and_deduplicates_retries() {
    let directory = tempfile::tempdir().unwrap();
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "threads::tests::restart_seed_worker",
            "--nocapture",
        ])
        .env("EVERRUNS_THREAD_RESTART_SEED", directory.path())
        .env("EVERRUNS_THREAD_RESTART_WORKSPACE", "1")
        .status()
        .unwrap();
    assert!(status.success());
    let manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(directory.path().join("restart.json")).unwrap())
            .unwrap();
    let parent: SessionId = manifest["parent"].as_str().unwrap().parse().unwrap();
    let thread: SessionId = manifest["thread"].as_str().unwrap().parse().unwrap();
    let task = manifest["task"].as_str().unwrap();
    #[cfg(all(feature = "host-shell", target_os = "linux"))]
    let sibling = {
        assert!(command_alive(directory.path(), "orphan"));
        start_command(SessionId::new(), directory.path(), "sibling").await
    };
    let (agent, provider) = workspace_agent(directory.path(), true).await;
    let engine = Engine::new();
    engine.attach(parent, agent.clone()).await.unwrap();
    let handle = engine.resume(parent).await.unwrap();
    let runner = runner(&engine, &agent).await;
    #[cfg(all(feature = "host-shell", target_os = "linux"))]
    {
        tokio::time::timeout(Duration::from_secs(5), async {
            while !runner.active.lock().unwrap().contains_key(&thread) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert!(!command_alive(directory.path(), "orphan"));
        let resumed_command = start_command(thread, directory.path(), "resumed").await;
        for _ in 0..3 {
            runner.recover_parent(parent).await.unwrap();
        }
        assert!(
            command_alive(directory.path(), "resumed"),
            "repeated reconciliation must preserve commands owned by the recovered live turn"
        );
        resumed_command.abort();
        let _ = resumed_command.await;
    }
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            let history = events(&engine, &agent, thread).await;
            if history
                .iter()
                .filter(|e| e.event_type == everruns_core::TURN_COMPLETED)
                .count()
                == 1
                && runner
                    .registry
                    .get(parent, task)
                    .await
                    .unwrap()
                    .unwrap()
                    .state
                    == SessionTaskState::AwaitingInput
                && !runner.work.pending_task(task).unwrap()
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("recovery and queued relay completed");
    for _ in 0..3 {
        runner.recover_parent(parent).await.unwrap();
        runner.drain(thread).await.unwrap();
    }
    let history = events(&engine, &agent, thread).await;
    let inputs: Vec<_> = history
        .iter()
        .filter_map(|e| match &e.data {
            EventData::InputMessage(data) => Some(&data.message),
            _ => None,
        })
        .collect();
    assert_eq!(inputs.len(), 3, "original, recovery note, and one relay");
    assert_eq!(
        inputs
            .iter()
            .filter(|m| format!("{:?}", m.content).contains("Automatic thread recovery"))
            .count(),
        1
    );
    assert_eq!(
        inputs
            .iter()
            .filter(|m| format!("{:?}", m.content).contains("QUEUED_RELAY"))
            .count(),
        1
    );
    assert_eq!(
        history
            .iter()
            .filter(|e| e.event_type == everruns_core::TURN_STARTED)
            .count(),
        1,
        "queued corrections were delivered before the original turn resumed"
    );
    assert!(
        history
            .iter()
            .any(|e| e.event_type == everruns_core::TURN_COMPLETED
                && e.context.turn_id.map(|id| id.to_string()).as_deref()
                    == manifest["turn"].as_str())
    );
    assert_eq!(
        runner
            .sessions
            .get_session(thread)
            .await
            .unwrap()
            .unwrap()
            .parent_session_id,
        Some(parent)
    );
    let reopened = engine.resume(thread).await.unwrap();
    let head = reopened.workspace_head().unwrap();
    assert_eq!(
        serde_json::to_value(head.binding()).unwrap(),
        manifest["workspace"]
    );
    assert_eq!(
        std::fs::read_to_string(
            head.file_system()
                .host_path("/")
                .unwrap()
                .join("after-recovery.txt")
        )
        .unwrap(),
        "same recovered head",
        "the recovered turn's file tool must operate in the persisted child head"
    );
    assert_eq!(
        provider.calls.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "restart must reopen the persisted head without provisioning a replacement"
    );
    assert_eq!(
        std::fs::read_to_string(head.file_system().host_path("/").unwrap().join("seed.txt"))
            .unwrap(),
        "Restart work"
    );
    let threads = list(&handle).await.unwrap();
    assert_eq!(threads.len(), 1);
    assert_eq!(threads[0].id, thread);
    assert_eq!(threads[0].assignments, 1);
    assert_eq!(
        runner
            .registry
            .get(parent, task)
            .await
            .unwrap()
            .unwrap()
            .state,
        SessionTaskState::AwaitingInput
    );
    #[cfg(all(feature = "host-shell", target_os = "linux"))]
    {
        tokio::time::timeout(Duration::from_secs(5), async {
            while command_alive(directory.path(), "orphan") {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("thread command and descendants stopped");
        assert!(
            command_alive(directory.path(), "sibling"),
            "sibling command survived cleanup"
        );
        sibling.abort();
        let _ = sibling.await;
    }
}

#[tokio::test]
async fn completed_closed_unowned_and_live_claims_are_not_replayed() {
    let directory = tempfile::tempdir().unwrap();
    let agent = agent(directory.path());
    let engine = Engine::new();
    let parent = engine.create(agent.clone());
    parent.run("initialize").await.unwrap();
    let runner = runner(&engine, &agent).await;
    for state in [SessionTaskState::Succeeded, SessionTaskState::Canceled] {
        let thread = child(&runner, parent.session_id()).await;
        let task = assignment(&runner, parent.session_id(), thread).await;
        runner
            .enqueue(
                thread,
                &task.id,
                &format!("brief:{}", task.id),
                "must not run",
                &Default::default(),
            )
            .await
            .unwrap();
        runner
            .registry
            .update(
                parent.session_id(),
                &task.id,
                SessionTaskUpdate {
                    state: Some(state),
                    state_detail: Some(THREAD_RESOLVED_DETAIL.into()),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        runner.drain(thread).await.unwrap();
        assert!(events(&engine, &agent, thread).await.is_empty());
    }
    let mut unowned = SessionBuilder::new(HarnessId::new()).build();
    unowned.parent_session_id = Some(parent.session_id());
    runner.sessions.add_session(unowned.clone()).await.unwrap();
    assignment(&runner, parent.session_id(), unowned.id).await;
    let live = child(&runner, parent.session_id()).await;
    let task = assignment(&runner, parent.session_id(), live).await;
    runner
        .enqueue(
            live,
            &task.id,
            &format!("brief:{}", task.id),
            &everruns_capabilities::capabilities::threads::frame_brief(
                "Restart work",
                "ORIGINAL_BRIEF",
            ),
            &Default::default(),
        )
        .await
        .unwrap();
    assert!(runner.work.claim(live).unwrap().is_some());
    for _ in 0..3 {
        runner.recover_parent(parent.session_id()).await.unwrap();
        runner.drain(live).await.unwrap();
    }
    assert!(
        events(&engine, &agent, live).await.is_empty(),
        "a live process's claim was preserved"
    );
    assert!(
        events(&engine, &agent, unowned.id).await.is_empty(),
        "unknown ownership is not permission to replay"
    );
    runner.work.release(&format!("brief:{}", task.id)).unwrap();
}

#[cfg(all(feature = "host-shell", target_os = "linux"))]
#[tokio::test]
async fn closing_a_thread_stops_its_commands_and_explicit_reopen_allows_new_work() {
    let directory = tempfile::tempdir().unwrap();
    let agent = agent(directory.path());
    let engine = Engine::new();
    let parent = engine.create(agent.clone());
    parent.run("initialize").await.unwrap();
    let runner = runner(&engine, &agent).await;
    let thread = child(&runner, parent.session_id()).await;
    let task = assignment(&runner, parent.session_id(), thread).await;
    let running = start_command(thread, directory.path(), "closing").await;
    let sibling_session = child(&runner, parent.session_id()).await;
    let sibling = start_command(sibling_session, directory.path(), "closing_sibling").await;
    runner
        .registry
        .update(
            parent.session_id(),
            &task.id,
            SessionTaskUpdate {
                state: Some(SessionTaskState::Canceled),
                state_detail: Some(THREAD_RESOLVED_DETAIL.into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), running)
        .await
        .unwrap()
        .unwrap();
    assert!(!command_alive(directory.path(), "closing"));
    assert!(command_alive(directory.path(), "closing_sibling"));
    runner
        .set_session_archived(thread, false, "reopen")
        .await
        .unwrap();
    let reopened = start_command(thread, directory.path(), "reopened").await;
    runner
        .set_session_archived(thread, true, "close")
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), reopened)
        .await
        .unwrap()
        .unwrap();
    assert!(!command_alive(directory.path(), "reopened"));
    assert!(command_alive(directory.path(), "closing_sibling"));
    sibling.abort();
    let _ = sibling.await;
}

#[tokio::test]
async fn framework_start_thread_durably_accepts_the_brief_and_runs_its_member() {
    use everruns_llmsim::{LlmSimConfig, SimToolCall, SimTurn};
    let directory = tempfile::tempdir().unwrap();
    let worker = Agent::builder()
        .name("worker")
        .instructions("Finish this assignment.")
        .model(Model::simulated_with_config(LlmSimConfig::scripted(vec![
            SimTurn::ToolCalls(vec![SimToolCall {
                name: "finish".into(),
                arguments: serde_json::json!({"summary":"checked member result"}),
                id: None,
            }]),
            SimTurn::Assistant("done".into()),
        ])))
        .build()
        .unwrap();
    let parent_agent=Agent::builder().instructions("Delegate the work.")
        .model(Model::simulated_with_config(LlmSimConfig::scripted(vec![
            SimTurn::ToolCalls(vec![SimToolCall { name:"start_thread".into(),arguments:serde_json::json!({"title":"Member work","brief":"Run the check","agent":"worker"}),id:None }]),
            SimTurn::Assistant("delegated".into()),
        ]))).threads_with(worker).local(LocalConfig::new(directory.path())).build().unwrap();
    let engine = Engine::new();
    let parent = engine.create(parent_agent.clone());
    assert!(parent.run("Run the member check").await.unwrap().success);
    let threads = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let threads = list(&parent).await.unwrap();
            if threads.len() == 1 && threads[0].status == ThreadStatus::ReadyForReview {
                break threads;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("start_thread ran its registered member");
    assert_eq!(threads[0].summary.as_deref(), Some("checked member result"));
    assert_eq!(threads[0].assignments, 1);
    let runner = runner(&engine, &parent_agent).await;
    for _ in 0..3 {
        runner.recover_parent(parent.session_id()).await.unwrap();
    }
    assert_eq!(
        events(&engine, &parent_agent, threads[0].id)
            .await
            .iter()
            .filter(|e| e.event_type == "input.message")
            .count(),
        1
    );
}

#[tokio::test]
async fn local_finished_input_retries_settlement_without_another_turn() {
    let directory = tempfile::tempdir().unwrap();
    let agent = agent(directory.path());
    let engine = Engine::new();
    let parent = engine.create(agent.clone());
    parent.run("initialize").await.unwrap();
    let runner = runner(&engine, &agent).await;
    let thread = child(&runner, parent.session_id()).await;
    let task = assignment(&runner, parent.session_id(), thread).await;
    let id = format!("brief:{}", task.id);
    let content =
        everruns_capabilities::capabilities::threads::frame_brief("Restart work", "ORIGINAL_BRIEF");
    runner
        .enqueue(thread, &task.id, &id, &content, &Default::default())
        .await
        .unwrap();
    runner.drain(thread).await.unwrap();
    let before = events(&engine, &agent, thread).await;
    // The outcome is committed, but the host lost its delivery acknowledgement.
    crate::local::SqliteDb::open(directory.path().join("local.db"))
        .unwrap()
        .with_conn(|conn| {
            conn.execute(
                "UPDATE framework_thread_inputs SET done=0,owner=?1 WHERE id=?2",
                crate::sqlite::params![i32::MAX, id],
            )
        })
        .unwrap();
    for _ in 0..3 {
        runner.drain(thread).await.unwrap();
    }
    assert_eq!(events(&engine, &agent, thread).await.len(), before.len());
    assert_eq!(
        runner
            .registry
            .get(parent.session_id(), &task.id)
            .await
            .unwrap()
            .unwrap()
            .state,
        SessionTaskState::AwaitingInput
    );
}

#[tokio::test]
async fn restart_delivers_a_brief_recorded_before_queue_acceptance_once() {
    let directory = tempfile::tempdir().unwrap();
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "threads::tests::restart_seed_worker",
            "--nocapture",
        ])
        .env("EVERRUNS_THREAD_RESTART_SEED", directory.path())
        .env("EVERRUNS_THREAD_RESTART_BEFORE_QUEUE", "1")
        .status()
        .unwrap();
    assert!(status.success());
    let manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(directory.path().join("restart.json")).unwrap())
            .unwrap();
    let parent: SessionId = manifest["parent"].as_str().unwrap().parse().unwrap();
    let thread: SessionId = manifest["thread"].as_str().unwrap().parse().unwrap();
    let agent = agent(directory.path());
    let engine = Engine::new();
    engine.attach(parent, agent.clone()).await.unwrap();
    let runner = runner(&engine, &agent).await;
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if events(&engine, &agent, thread)
                .await
                .iter()
                .any(|e| e.event_type == everruns_core::TURN_COMPLETED)
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    for _ in 0..3 {
        runner.recover_parent(parent).await.unwrap();
        runner.drain(thread).await.unwrap();
    }
    let history = events(&engine, &agent, thread).await;
    assert_eq!(
        history
            .iter()
            .filter(|e| e.event_type == "input.message")
            .count(),
        1
    );
    assert_eq!(
        history
            .iter()
            .filter(|e| e.event_type == "turn.started")
            .count(),
        1
    );
    assert_eq!(runner.registry.list(parent, None).await.unwrap().len(), 1);
}

#[tokio::test]
async fn a_new_assignment_brief_does_not_settle_from_the_previous_assignments_outcome() {
    let directory = tempfile::tempdir().unwrap();
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "threads::tests::restart_seed_worker",
            "--nocapture",
        ])
        .env("EVERRUNS_THREAD_RESTART_SEED", directory.path())
        .env("EVERRUNS_THREAD_RESTART_BEFORE_QUEUE", "after_finished")
        .status()
        .unwrap();
    assert!(status.success());
    let manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(directory.path().join("restart.json")).unwrap())
            .unwrap();
    let parent: SessionId = manifest["parent"].as_str().unwrap().parse().unwrap();
    let thread: SessionId = manifest["thread"].as_str().unwrap().parse().unwrap();
    let agent = agent(directory.path());
    let engine = Engine::new();
    engine.attach(parent, agent.clone()).await.unwrap();
    let runner = runner(&engine, &agent).await;
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if events(&engine, &agent, thread)
                .await
                .iter()
                .filter(|e| e.event_type == everruns_core::TURN_COMPLETED)
                .count()
                == 2
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the new assignment brief was delivered");
    for _ in 0..3 {
        runner.recover_parent(parent).await.unwrap();
        runner.drain(thread).await.unwrap();
    }
    assert_eq!(
        events(&engine, &agent, thread)
            .await
            .iter()
            .filter(|e| e.event_type == "input.message")
            .count(),
        2
    );
    assert_eq!(runner.registry.list(parent, None).await.unwrap().len(), 2);
    assert_eq!(
        runner
            .registry
            .get(parent, manifest["task"].as_str().unwrap())
            .await
            .unwrap()
            .unwrap()
            .state,
        SessionTaskState::AwaitingInput
    );
}

#[cfg(all(feature = "host-shell", target_os = "linux"))]
#[tokio::test]
async fn closing_an_unowned_assignment_link_does_not_clean_up_its_commands() {
    let directory = tempfile::tempdir().unwrap();
    let agent = agent(directory.path());
    let engine = Engine::new();
    let parent = engine.create(agent.clone());
    parent.run("initialize").await.unwrap();
    let runner = runner(&engine, &agent).await;
    let mut record = SessionBuilder::new(HarnessId::new()).build();
    record.parent_session_id = Some(parent.session_id());
    runner.sessions.add_session(record.clone()).await.unwrap();
    let task = assignment(&runner, parent.session_id(), record.id).await;
    let running = start_command(record.id, directory.path(), "unowned").await;
    runner
        .registry
        .update(
            parent.session_id(),
            &task.id,
            SessionTaskUpdate {
                state: Some(SessionTaskState::Canceled),
                state_detail: Some(THREAD_RESOLVED_DETAIL.into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert!(
        command_alive(directory.path(), "unowned"),
        "an unowned task link did not authorize command cleanup"
    );
    assert!(
        runner
            .set_session_archived(record.id, true, "close")
            .await
            .is_err()
    );
    running.abort();
    let _ = running.await;
}

#[tokio::test]
async fn a_relay_recorded_while_awaiting_input_survives_the_queue_acceptance_gap() {
    let directory = tempfile::tempdir().unwrap();
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "threads::tests::restart_seed_worker",
            "--nocapture",
        ])
        .env("EVERRUNS_THREAD_RESTART_SEED", directory.path())
        .env("EVERRUNS_THREAD_RESTART_BEFORE_QUEUE", "awaiting_relay")
        .status()
        .unwrap();
    assert!(status.success());
    let manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(directory.path().join("restart.json")).unwrap())
            .unwrap();
    let parent: SessionId = manifest["parent"].as_str().unwrap().parse().unwrap();
    let thread: SessionId = manifest["thread"].as_str().unwrap().parse().unwrap();
    let agent = agent(directory.path());
    let engine = Engine::new();
    engine.attach(parent, agent.clone()).await.unwrap();
    let runner = runner(&engine, &agent).await;
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if events(&engine, &agent, thread)
                .await
                .iter()
                .filter(|event| event.event_type == everruns_core::TURN_COMPLETED)
                .count()
                == 2
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    for _ in 0..3 {
        runner.recover_parent(parent).await.unwrap();
        runner.drain(thread).await.unwrap();
    }
    let history = events(&engine, &agent, thread).await;
    assert_eq!(
        history
            .iter()
            .filter(|event| event.event_type == "input.message"
                && serde_json::to_string(&event.data)
                    .unwrap()
                    .contains("QUEUED_ANSWER"))
            .count(),
        1
    );
    assert_eq!(runner.registry.list(parent, None).await.unwrap().len(), 1);
}

#[cfg(all(feature = "host-shell", target_os = "linux"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_paused_closed_scan_cannot_stop_a_reopened_follow_up_or_settle_it_from_the_old_task() {
    let root = tempfile::tempdir().unwrap();
    let configured = agent(root.path());
    let engine = Engine::new();
    let parent = engine.create(configured.clone());
    parent.run("initialize").await.unwrap();
    let runner = runner(&engine, &configured).await;
    let thread = child(&runner, parent.session_id()).await;
    let old = assignment(&runner, parent.session_id(), thread).await;
    runner
        .registry
        .update(
            parent.session_id(),
            &old.id,
            SessionTaskUpdate {
                state: Some(SessionTaskState::Canceled),
                state_detail: Some(THREAD_RESOLVED_DETAIL.into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let captured = Arc::new(tokio::sync::Notify::new());
    let proceed = Arc::new(tokio::sync::Notify::new());
    let parent_id = parent.session_id();
    let scan = {
        let runner = runner.clone();
        let captured = captured.clone();
        let proceed = proceed.clone();
        tokio::spawn(async move {
            let snapshot =
                super::lifecycle::latest_assignment(runner.registry.as_ref(), parent_id, thread)
                    .await
                    .unwrap()
                    .unwrap();
            assert_eq!(
                snapshot.state_detail.as_deref(),
                Some(THREAD_RESOLVED_DETAIL)
            );
            captured.notify_one();
            proceed.notified().await;
            runner.cancel_thread(thread).await.unwrap();
            runner
                .cleanup_terminal_assignment(snapshot.session_id, thread, &snapshot.id)
                .await
                .unwrap();
        })
    };
    captured.notified().await;
    runner
        .registry
        .update(
            parent.session_id(),
            &old.id,
            SessionTaskUpdate {
                state_detail: Some("reopened".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    runner
        .set_session_archived(thread, false, "reopen")
        .await
        .unwrap();
    let fresh = assignment(&runner, parent.session_id(), thread).await;
    let command = start_command(thread, root.path(), "fresh_after_reopen").await;
    proceed.notify_one();
    scan.await.unwrap();
    assert!(command_alive(root.path(), "fresh_after_reopen"));
    for outcome in [
        ThreadTurn::Started,
        ThreadTurn::Completed,
        ThreadTurn::Failed,
    ] {
        settle_thread_assignment(
            runner.registry.as_ref(),
            parent.session_id(),
            thread,
            &old.id,
            outcome,
        )
        .await
        .unwrap();
    }
    assert_eq!(
        runner
            .registry
            .get(parent.session_id(), &fresh.id)
            .await
            .unwrap()
            .unwrap()
            .state,
        SessionTaskState::Running
    );
    command.abort();
    let _ = command.await;
}

#[cfg(all(feature = "host-shell", target_os = "linux"))]
#[tokio::test]
async fn terminal_interruption_is_cleaned_once_without_replaying_or_stopping_fresh_commands() {
    let root = tempfile::tempdir().unwrap();
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "threads::tests::restart_seed_worker",
            "--nocapture",
        ])
        .env("EVERRUNS_THREAD_RESTART_SEED", root.path())
        .env("EVERRUNS_THREAD_RESTART_TERMINAL", "1")
        .status()
        .unwrap();
    assert!(status.success());
    let manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(root.path().join("restart.json")).unwrap()).unwrap();
    let parent: SessionId = manifest["parent"].as_str().unwrap().parse().unwrap();
    let thread: SessionId = manifest["thread"].as_str().unwrap().parse().unwrap();
    let task = manifest["task"].as_str().unwrap();
    let configured = agent(root.path());
    let engine = Engine::new();
    engine.attach(parent, configured.clone()).await.unwrap();
    let runner = runner(&engine, &configured).await;
    runner.recover_parent(parent).await.unwrap();
    assert!(!runner.work.pending_task(task).unwrap());
    tokio::time::timeout(Duration::from_secs(3), async {
        while command_alive(root.path(), "orphan") {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let command = start_command(thread, root.path(), "after_terminal_cleanup").await;
    for _ in 0..3 {
        runner.recover_parent(parent).await.unwrap();
    }
    assert!(command_alive(root.path(), "after_terminal_cleanup"));
    assert!(
        !events(&engine, &configured, thread)
            .await
            .iter()
            .any(|e| e.event_type == everruns_core::TURN_COMPLETED)
    );
    command.abort();
    let _ = command.await;
}
