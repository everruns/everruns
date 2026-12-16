use super::*;
use crate::hosting::AgentBuild;
use everruns_core::session_task::{CreateSessionTask, TaskLinks, TaskWakePolicy};
use std::sync::atomic::{AtomicUsize, Ordering};

#[tokio::test]
async fn hosted_thread_reopen_reuses_finished_admission_and_settles_once() {
    for isolated in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("host.db");
        let parent = SessionId::new();
        let build = AgentBuild::new("thread-recovery", "v1");
        let effects = Arc::new(AtomicUsize::new(0));
        let agent = || {
            let effects = effects.clone();
            crate::Agent::builder()
                .instructions("Complete the assigned work.")
                .model(crate::Model::simulated("done"))
                .on_turn_start(move |_| {
                    let effects = effects.clone();
                    async move {
                        effects.fetch_add(1, Ordering::SeqCst);
                    }
                })
                .build()
                .unwrap()
        };
        let open = || {
            if isolated {
                SqliteHosting::open_session(directory.path(), parent)
            } else {
                SqliteHosting::open(&path)
            }
            .unwrap()
        };
        let hosting = open();
        let engine = crate::Engine::builder()
            .hosting(hosting.clone())
            .register(build.clone(), agent())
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
        let id = format!("brief:{}", task.id);
        let content = everruns_capabilities::capabilities::threads::frame_brief("recover", "work");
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
        assert!(work.claim(thread).unwrap().is_some());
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
            .unwrap()
            .wait()
            .await
            .unwrap();
        assert_eq!(effects.load(Ordering::SeqCst), 1);
        // Failure injection: host disappeared after canonical completion,
        // before assignment settlement and the delivery acknowledgement.
        hosting
            .for_session(parent)
            .unwrap()
            .services
            .db
            .with_conn(|conn| {
                conn.execute(
                    "UPDATE framework_thread_inputs SET owner=?1 WHERE id=?2",
                    crate::sqlite::params![i32::MAX, id],
                )
            })
            .unwrap();
        drop((runner, engine, hosting, work));
        let hosting = open();
        let engine = crate::Engine::builder()
            .hosting(hosting.clone())
            .register(build.clone(), agent())
            .build();
        let local = hosting.for_session(parent).unwrap();
        for _ in 0..3 {
            local.recover_threads(&engine).await.unwrap();
            tokio::task::yield_now().await;
        }
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if local
                    .services
                    .registry
                    .get(parent, &task.id)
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
        assert_eq!(
            effects.load(Ordering::SeqCst),
            1,
            "finished receipt did not execute again"
        );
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
                .filter(|e| e.event_type() == "input.message")
                .count(),
            1
        );
        assert_eq!(
            events
                .iter()
                .filter(|e| e.event_type() == "turn.started")
                .count(),
            1
        );
        assert_eq!(
            HostedSessionRunner {
                engine: engine.downgrade(),
                hosting,
                registry: local.task_registry()
            }
            .parent(thread)
            .await
            .unwrap(),
            Some(parent)
        );
    }
}

#[cfg(all(feature = "host-shell", target_os = "linux"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_stale_closed_scan_preserves_reopened_commands_and_admissions() {
    for isolated in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let parent = SessionId::new();
        let hosting = if isolated {
            SqliteHosting::open_session(root.path(), parent)
        } else {
            SqliteHosting::open(root.path().join("host.db"))
        }
        .unwrap();
        let build = AgentBuild::new("stale-close", "v1");
        let configured = crate::Agent::builder()
            .instructions("Work.")
            .model(crate::Model::simulated("done"))
            .build()
            .unwrap();
        let engine = crate::Engine::builder()
            .hosting(hosting.clone())
            .register(build.clone(), configured)
            .build();
        engine.create_registered(parent, &build).await.unwrap();
        let runner = HostedSessionRunner {
            engine: engine.downgrade(),
            hosting: hosting.clone(),
            registry: hosting.task_registry(),
        };
        let thread = runner
            .create_session(HarnessId::new(), None, Some("work"), None, Some(parent))
            .await
            .unwrap()
            .id;
        let create = || CreateSessionTask {
            session_id: parent,
            id: None,
            kind: TASK_KIND_ASSIGNMENT.into(),
            display_name: "work".into(),
            spec: serde_json::json!({"brief":"work","worker":"self"}),
            state: SessionTaskState::Running,
            links: TaskLinks {
                child_session_id: Some(thread),
                ..Default::default()
            },
            wake_policy: TaskWakePolicy::Silent,
        };
        let old = runner.registry.create(create()).await.unwrap();
        runner
            .registry
            .update(
                parent,
                &old.id,
                SessionTaskUpdate {
                    state: Some(SessionTaskState::Canceled),
                    state_detail: Some(THREAD_RESOLVED_DETAIL.into()),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        runner.close_thread(parent, thread).await.unwrap();
        let captured = Arc::new(tokio::sync::Notify::new());
        let proceed = Arc::new(tokio::sync::Notify::new());
        let scan = {
            let runner = runner.clone();
            let captured = captured.clone();
            let proceed = proceed.clone();
            tokio::spawn(async move {
                assert!(runner.thread_closed(thread).await.unwrap());
                captured.notify_one();
                proceed.notified().await;
                runner.close_thread(parent, thread).await.unwrap();
            })
        };
        captured.notified().await;
        runner
            .registry
            .update(
                parent,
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
        let fresh = runner.registry.create(create()).await.unwrap();
        let id = format!("brief:{}", fresh.id);
        let work = hosting
            .for_session(parent)
            .unwrap()
            .services
            .thread_work
            .clone();
        work.enqueue(&crate::threads::work::Delivery {
            id: id.clone(),
            task: fresh.id.clone(),
            parent,
            thread,
            content: "new work".into(),
            causes: Default::default(),
            interrupted: false,
        })
        .unwrap();
        let mut input = everruns_core::RuntimeMessage::user("new work");
        input.id = MessageId::from_uuid(uuid::Uuid::new_v5(
            &uuid::Uuid::NAMESPACE_OID,
            id.as_bytes(),
        ));
        hosting.admit(thread, input, false).await.unwrap();
        let command =
            crate::threads::tests::start_command(thread, root.path(), "new_native_command").await;
        proceed.notify_one();
        scan.await.unwrap();
        assert!(crate::threads::tests::command_alive(
            root.path(),
            "new_native_command"
        ));
        assert!(
            work.pending_task(&fresh.id).unwrap(),
            "stale cleanup cannot acknowledge a fresh admission"
        );
        assert!(hosting.status(thread).await.unwrap().runnable);
        command.abort();
        let _ = command.await;
    }
}
