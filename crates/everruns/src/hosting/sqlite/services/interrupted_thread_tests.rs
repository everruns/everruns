use super::*;
use crate::hosting::AgentBuild;
use everruns_core::session_task::{CreateSessionTask, TaskLinks, TaskWakePolicy};
use everruns_llmsim::{LlmSimConfig, SimToolCall, SimTurn};

fn agent(path: &Path) -> crate::Agent {
    let path = path.to_path_buf();
    let pause = crate::FunctionTool::new(
        "restart_boundary",
        "Wait at the restart boundary.",
        serde_json::json!({"type":"object","properties":{}}),
        move |_args| {
            let path = path.clone();
            async move {
                if !path.join("entered").exists() {
                    std::fs::write(path.join("entered"), "ready").map_err(|e| e.to_string())?;
                    std::future::pending::<()>().await;
                }
                // This tool explicitly opts into idempotent replay. Its fixture
                // effect also deduplicates independently of the delivery queue.
                match std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(path.join("recovery_effect"))
                {
                    Ok(mut file) => {
                        use std::io::Write;
                        file.write_all(b"one").map_err(|e| e.to_string())?;
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                    Err(e) => return Err(e.to_string()),
                }
                Ok::<_, String>(serde_json::json!({"recovered":true}))
            }
        },
    )
    .idempotent();
    crate::Agent::builder()
        .instructions("Complete the assigned check.")
        .model(crate::Model::simulated_with_config(LlmSimConfig::scripted(
            vec![
                SimTurn::ToolCalls(vec![SimToolCall {
                    name: "restart_boundary".into(),
                    arguments: serde_json::json!({}),
                    id: None,
                }]),
                SimTurn::Assistant("Recovered.".into()),
            ],
        )))
        .tool(pause)
        .build()
        .unwrap()
}
fn profile(path: &Path, parent: SessionId, isolated: bool) -> SqliteHosting {
    if isolated {
        SqliteHosting::open_session(path, parent)
    } else {
        SqliteHosting::open(path.join("host.db"))
    }
    .unwrap()
}

#[tokio::test]
async fn native_restart_seed_worker() {
    let Some(path) = std::env::var_os("EVERRUNS_NATIVE_THREAD_SEED") else {
        return;
    };
    let path = Path::new(&path);
    let isolated = std::env::var_os("EVERRUNS_NATIVE_THREAD_ISOLATED").is_some();
    let parent = SessionId::new();
    let build = AgentBuild::new("restart-thread", "v1");
    let hosting = profile(path, parent, isolated);
    let engine = crate::Engine::builder()
        .hosting(hosting.clone())
        .register(build.clone(), agent(path))
        .build();
    engine.create_registered(parent, &build).await.unwrap();
    let runner = HostedSessionRunner {
        engine: engine.downgrade(),
        hosting: hosting.clone(),
        registry: hosting.task_registry(),
    };
    let thread = runner
        .create_session(HarnessId::new(), None, Some("recover"), None, Some(parent))
        .await
        .unwrap()
        .id;
    let task = runner
        .registry
        .create(CreateSessionTask {
            session_id: parent,
            id: None,
            kind: TASK_KIND_ASSIGNMENT.into(),
            display_name: "recover".into(),
            spec: serde_json::json!({"brief":"work","worker":"self"}),
            state: SessionTaskState::Running,
            links: TaskLinks {
                child_session_id: Some(thread),
                ..Default::default()
            },
            wake_policy: TaskWakePolicy::Silent,
        })
        .await
        .unwrap();
    let content = everruns_capabilities::capabilities::threads::frame_brief("recover", "work");
    if std::env::var_os("EVERRUNS_NATIVE_THREAD_UNCLAIMED").is_some() {
        // Failure injection: durable acceptance and native admission committed,
        // but queue_input's spawned delivery worker has not claimed the row.
        // Drive that same admission through the existing native session seam.
        let id = format!("brief:{}", task.id);
        let work = hosting
            .for_session(parent)
            .unwrap()
            .services
            .thread_work
            .clone();
        work.enqueue(&crate::threads::work::Delivery {
            id: id.clone(),
            task: task.id.clone(),
            thread,
            parent,
            content: content.clone(),
            causes: Default::default(),
            interrupted: false,
        })
        .unwrap();
        let message = MessageId::from_uuid(uuid::Uuid::new_v5(
            &uuid::Uuid::NAMESPACE_OID,
            id.as_bytes(),
        ));
        engine
            .resume(thread)
            .await
            .unwrap()
            .send_with_id(message, content)
            .await
            .unwrap();
    } else {
        runner
            .queue_input(
                thread,
                &task.id,
                &format!("brief:{}", task.id),
                &content,
                &Default::default(),
            )
            .await
            .unwrap();
    }
    tokio::time::timeout(Duration::from_secs(5), async {
        while !path.join("entered").exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    if std::env::var_os("EVERRUNS_NATIVE_THREAD_UNCLAIMED").is_some() {
        let unclaimed = hosting
            .for_session(parent)
            .unwrap()
            .services
            .db
            .with_conn(|conn| {
                conn.query_row(
                    "SELECT owner IS NULL FROM framework_thread_inputs WHERE thread=?1",
                    [thread.to_string()],
                    |r| r.get::<_, bool>(0),
                )
            })
            .unwrap();
        assert!(
            unclaimed,
            "the acceptance-to-claim crash boundary is part of this proof"
        );
    }
    let background = runner
        .registry
        .create(CreateSessionTask {
            session_id: thread,
            id: None,
            kind: everruns_core::session_task::TASK_KIND_BACKGROUND_TOOL.into(),
            display_name: "lost preview".into(),
            spec: serde_json::json!({"reattachable":true}),
            state: SessionTaskState::Running,
            links: Default::default(),
            wake_policy: TaskWakePolicy::Silent,
        })
        .await
        .unwrap();
    runner
        .registry
        .update(
            thread,
            &background.id,
            SessionTaskUpdate {
                worker_id: Some(format!(
                    "background-tool:{}:{}",
                    std::process::id(),
                    uuid::Uuid::new_v4().simple()
                )),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let running_background = runner
        .registry
        .create(CreateSessionTask {
            session_id: thread,
            id: None,
            kind: everruns_core::session_task::TASK_KIND_BACKGROUND_TOOL.into(),
            display_name: "unobserved background work".into(),
            spec: serde_json::json!({"reattachable":true}),
            state: SessionTaskState::Running,
            links: Default::default(),
            wake_policy: TaskWakePolicy::Silent,
        })
        .await
        .unwrap();
    #[cfg(all(feature = "host-shell", target_os = "linux"))]
    let _command = crate::threads::tests::start_command(thread, path, "native_orphan").await;
    let events = engine
        .resume(thread)
        .await
        .unwrap()
        .events_after(0)
        .await
        .unwrap();
    let turn = events
        .iter()
        .find(|e| e.event_type() == "turn.started")
        .unwrap()
        .canonical_json()["data"]["turn_id"]
        .clone();
    let follow_up = if std::env::var_os("EVERRUNS_NATIVE_TERMINAL_FOLLOW_UP").is_some() {
        runner
            .registry
            .update(
                parent,
                &task.id,
                SessionTaskUpdate {
                    state: Some(SessionTaskState::Succeeded),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        hosting
            .for_session(parent)
            .unwrap()
            .services
            .thread_work
            .finish(&format!("brief:{}", task.id))
            .unwrap();
        Some(
            runner
                .registry
                .create(CreateSessionTask {
                    session_id: parent,
                    id: None,
                    kind: TASK_KIND_ASSIGNMENT.into(),
                    display_name: "fresh work".into(),
                    spec: serde_json::json!({"brief":"fresh work","worker":"self"}),
                    state: SessionTaskState::Running,
                    links: TaskLinks {
                        child_session_id: Some(thread),
                        ..Default::default()
                    },
                    wake_policy: TaskWakePolicy::Silent,
                })
                .await
                .unwrap()
                .id,
        )
    } else {
        None
    };
    std::fs::write(
        path.join("native.json"),
        serde_json::to_vec(
            &serde_json::json!({"parent":parent,"thread":thread,"task":task.id,"turn":turn,"background":background.id,"running_background":running_background.id,"follow_up":follow_up}),
        )
        .unwrap(),
    )
    .unwrap();
    std::process::exit(0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_supervisor_recovers_interrupted_assignment_after_process_exit() {
    for (isolated, unclaimed) in [(false, false), (true, false), (false, true), (true, true)] {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path();
        let mut seed = std::process::Command::new(std::env::current_exe().unwrap());
        seed.args([
            "--exact",
            "hosting::sqlite::services::interrupted_thread_tests::native_restart_seed_worker",
            "--nocapture",
        ])
        .env("EVERRUNS_NATIVE_THREAD_SEED", path);
        if isolated {
            seed.env("EVERRUNS_NATIVE_THREAD_ISOLATED", "1");
        }
        if unclaimed {
            seed.env("EVERRUNS_NATIVE_THREAD_UNCLAIMED", "1");
        }
        assert!(seed.status().unwrap().success());
        let manifest: Value =
            serde_json::from_slice(&std::fs::read(path.join("native.json")).unwrap()).unwrap();
        let parent: SessionId = manifest["parent"].as_str().unwrap().parse().unwrap();
        let thread: SessionId = manifest["thread"].as_str().unwrap().parse().unwrap();
        let task = manifest["task"].as_str().unwrap();
        let hosting = profile(path, parent, isolated);
        // The old process is confirmed exited. Advance its lease to expiry
        // instead of making an offline test wait for the wall-clock TTL.
        hosting
            .transaction(thread, |_, state| {
                state.expires = 0;
                state.runnable = true;
                Ok(())
            })
            .unwrap();
        let engine = crate::Engine::builder()
            .hosting(hosting.clone())
            .register(AgentBuild::new("restart-thread", "v1"), agent(path))
            .build();
        let shutdown = crate::CancellationToken::new();
        let stopped = shutdown.clone();
        let supervised = hosting.clone();
        let host_engine = engine.clone();
        let supervisor =
            tokio::spawn(async move { supervised.supervise(host_engine, stopped).await });
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if hosting
                    .task_registry()
                    .get(parent, task)
                    .await
                    .unwrap()
                    .unwrap()
                    .state
                    == SessionTaskState::AwaitingInput
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("supervisor recovered the assignment");
        for _ in 0..3 {
            hosting
                .for_session(parent)
                .unwrap()
                .recover_threads(&engine)
                .await
                .unwrap();
        }
        let events = engine
            .resume(thread)
            .await
            .unwrap()
            .events_after(0)
            .await
            .unwrap();
        assert_eq!(
            events
                .iter()
                .filter(|e| e.event_type() == "turn.started")
                .count(),
            1
        );
        assert_eq!(
            events
                .iter()
                .filter(|e| e.event_type() == "turn.completed")
                .count(),
            1
        );
        assert!(events.iter().any(|e| e.event_type() == "turn.completed"
            && e.canonical_json()["data"]["turn_id"] == manifest["turn"]));
        assert_eq!(
            events
                .iter()
                .filter(|e| e.event_type() == "input.message"
                    && e.canonical_json()
                        .to_string()
                        .contains("Automatic thread recovery"))
                .count(),
            1
        );
        assert_eq!(
            std::fs::read_to_string(path.join("recovery_effect")).unwrap(),
            "one"
        );
        let background = hosting
            .task_registry()
            .get(thread, manifest["background"].as_str().unwrap())
            .await
            .unwrap()
            .unwrap();
        assert!(
            background.state.is_terminal() || background.cancel_requested_at.is_some(),
            "old background work must be terminal or carry cancellation intent: {background:?}"
        );
        let running = hosting
            .task_registry()
            .get(thread, manifest["running_background"].as_str().unwrap())
            .await
            .unwrap()
            .unwrap();
        assert!(
            running.cancel_requested_at.is_some(),
            "request cancellation for still-running background work"
        );
        assert!(
            running.worker_id.is_none(),
            "canceled work must not be reclaimed for execution"
        );
        assert!(
            background
                .worker_id
                .as_deref()
                .is_some_and(|owner| owner.starts_with("background-tool:")),
            "a canceled background task must not be reclaimed by the authority"
        );
        #[cfg(all(feature = "host-shell", target_os = "linux"))]
        assert!(!crate::threads::tests::command_alive(path, "native_orphan"));
        shutdown.cancel();
        supervisor.await.unwrap().unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_acknowledged_terminal_turn_cannot_resume_under_a_new_assignment() {
    for isolated in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let path = root.path();
        let mut seed = std::process::Command::new(std::env::current_exe().unwrap());
        seed.args([
            "--exact",
            "hosting::sqlite::services::interrupted_thread_tests::native_restart_seed_worker",
            "--nocapture",
        ])
        .env("EVERRUNS_NATIVE_THREAD_SEED", path)
        .env("EVERRUNS_NATIVE_THREAD_UNCLAIMED", "1")
        .env("EVERRUNS_NATIVE_TERMINAL_FOLLOW_UP", "1");
        if isolated {
            seed.env("EVERRUNS_NATIVE_THREAD_ISOLATED", "1");
        }
        assert!(seed.status().unwrap().success());
        let manifest: Value =
            serde_json::from_slice(&std::fs::read(path.join("native.json")).unwrap()).unwrap();
        let parent: SessionId = manifest["parent"].as_str().unwrap().parse().unwrap();
        let thread: SessionId = manifest["thread"].as_str().unwrap().parse().unwrap();
        let hosting = profile(path, parent, isolated);
        hosting
            .transaction(thread, |_, state| {
                state.expires = 0;
                state.runnable = true;
                Ok(())
            })
            .unwrap();
        let engine = crate::Engine::builder()
            .hosting(hosting.clone())
            .register(AgentBuild::new("restart-thread", "v1"), agent(path))
            .build();
        let shutdown = crate::CancellationToken::new();
        let stopped = shutdown.clone();
        let supervised = hosting.clone();
        let running = engine.clone();
        let supervisor = tokio::spawn(async move { supervised.supervise(running, stopped).await });
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if hosting
                    .task_registry()
                    .get(parent, manifest["follow_up"].as_str().unwrap())
                    .await
                    .unwrap()
                    .unwrap()
                    .state
                    == SessionTaskState::AwaitingInput
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let events = engine
            .resume(thread)
            .await
            .unwrap()
            .events_after(0)
            .await
            .unwrap();
        assert!(
            !events.iter().any(|e| e.event_type() == "turn.completed"
                && e.canonical_json()["data"]["turn_id"] == manifest["turn"]),
            "the ended assignment's old turn must be canceled, never completed by replay"
        );
        assert!(events.iter().any(|e| e.event_type() == "turn.cancelled"
            && e.canonical_json()["data"]["turn_id"] == manifest["turn"]));
        assert_eq!(
            events
                .iter()
                .filter(|e| e.event_type() == "turn.completed")
                .count(),
            1,
            "the fresh assignment must execute its own turn after the old input is canceled"
        );
        assert_eq!(
            std::fs::read_to_string(path.join("recovery_effect")).unwrap(),
            "one"
        );
        assert_eq!(
            hosting
                .task_registry()
                .get(parent, manifest["task"].as_str().unwrap())
                .await
                .unwrap()
                .unwrap()
                .state,
            SessionTaskState::Succeeded
        );
        #[cfg(all(feature = "host-shell", target_os = "linux"))]
        assert!(!crate::threads::tests::command_alive(path, "native_orphan"));
        shutdown.cancel();
        supervisor.await.unwrap().unwrap();
    }
}
