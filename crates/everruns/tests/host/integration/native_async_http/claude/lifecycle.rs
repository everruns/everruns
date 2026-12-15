//! Conflict ordering and conservative recovery use the ordinary Act pipeline.
use super::*;

struct ConflictPeer(AtomicUsize);
impl wiremock::Respond for ConflictPeer {
    fn respond(&self, request: &wiremock::Request) -> ResponseTemplate {
        let index = self.0.fetch_add(1, Ordering::SeqCst);
        let body: Value = serde_json::from_slice(&request.body).unwrap();
        response(
            index,
            match index {
                0 => vec![json!({"type":"tool_use","id":"slow","name":"slow_lookup","input":{}})],
                1 => vec![json!({"type":"tool_use","id":"fast","name":"fast_lookup","input":{}})],
                2 => {
                    assert!(body.to_string().contains("42"), "{body}");
                    assert!(body.to_string().contains('7'), "{body}");
                    vec![json!({"type":"text","text":"Both ordered lookups completed: 42 and 7."})]
                }
                _ => panic!("Unexpected request {index}"),
            },
        )
    }
}

#[tokio::test]
async fn conflicts_remain_ordered_across_model_responses() {
    let server = MockServer::start().await;
    let fixture = Arc::new(Fixture::default());
    fixture.conflict.store(true, Ordering::SeqCst);
    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .respond_with(ConflictPeer(AtomicUsize::new(0)))
        .expect(3)
        .mount(&server)
        .await;
    let journal = Arc::new(RuntimeJournal::default());
    let session = SessionId::new();
    let runtime = recovery_runtime(fixture.clone(), journal.clone(), &server, session).await;
    let release = async {
        loop {
            let admitted = journal.0.lock().await.values().any(|(_, state)| {
                state
                    .tool_results
                    .as_ref()
                    .is_some_and(|state| state["calls"]["fast"]["started"] == true)
            });
            if admitted {
                break;
            }
            tokio::task::yield_now().await;
        }
        assert_eq!(fixture.slow_calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            fixture.fast_calls.load(Ordering::SeqCst),
            0,
            "conflicting call cannot overtake the running call"
        );
        fixture.release.notify_one();
    };
    let (turn, ()) = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        tokio::join!(
            runtime.run_text_turn(session, "Run the ordered lookups"),
            release
        )
    })
    .await
    .unwrap();
    assert!(turn.unwrap().success);
    assert_eq!(fixture.fast_calls.load(Ordering::SeqCst), 1);
}

struct UncertainPeer {
    calls: AtomicUsize,
    fixture: Arc<Fixture>,
}
impl wiremock::Respond for UncertainPeer {
    fn respond(&self, request: &wiremock::Request) -> ResponseTemplate {
        let index = self.calls.fetch_add(1, Ordering::SeqCst);
        let body: Value = serde_json::from_slice(&request.body).unwrap();
        response(
            index,
            match index {
                0 => vec![json!({"type":"tool_use","id":"slow","name":"slow_lookup","input":{}})],
                1 => {
                    self.fixture.waiting.notify_one();
                    vec![
                        json!({"type":"tool_use","id":"wait1","name":"wait","input":{"timeout_seconds":60}}),
                    ]
                }
                2 => {
                    assert!(body.to_string().contains("unknown"), "{body}");
                    vec![
                        json!({"type":"text","text":"The interrupted lookup has an unknown outcome."}),
                    ]
                }
                _ => panic!("Unexpected request {index}"),
            },
        )
    }
}

#[tokio::test]
async fn replacement_never_replays_an_uncertain_effectful_call() {
    let server = MockServer::start().await;
    let fixture = Arc::new(Fixture::default());
    fixture.effectful.store(true, Ordering::SeqCst);
    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .respond_with(UncertainPeer {
            calls: AtomicUsize::new(0),
            fixture: fixture.clone(),
        })
        .expect(3)
        .mount(&server)
        .await;
    let journal = Arc::new(RuntimeJournal::default());
    let session = SessionId::new();
    let runtime =
        Arc::new(recovery_runtime(fixture.clone(), journal.clone(), &server, session).await);
    let owned = runtime.clone();
    let running = tokio::spawn(async move { owned.run_text_turn(session, "Start").await });
    tokio::time::timeout(
        std::time::Duration::from_secs(10),
        fixture.waiting.notified(),
    )
    .await
    .unwrap();
    running.abort();
    assert!(running.await.unwrap_err().is_cancelled());
    for (owner, _) in journal.0.lock().await.values_mut() {
        *owner = None;
    }
    let turn = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        runtime.resume_interrupted_turn(session, TurnSteering::new()),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(turn.success, "{turn:?}");
    assert_eq!(
        fixture.slow_calls.load(Ordering::SeqCst),
        1,
        "effectful execution must not restart"
    );
    assert_eq!(
        runtime
            .messages(session)
            .await
            .unwrap()
            .iter()
            .filter(|m| m.tool_call_id() == Some("slow"))
            .count(),
        1
    );
}

struct DrainInbox(AtomicBool);
#[async_trait]
impl everruns_core::host::TurnInbox for DrainInbox {
    async fn take(
        &self,
        _: SessionId,
    ) -> everruns_contracts::error::Result<Vec<everruns_contracts::typed_id::MessageId>> {
        Ok(vec![])
    }
    async fn pending_input(&self, _: SessionId) -> everruns_contracts::error::Result<bool> {
        self.0.store(true, Ordering::SeqCst);
        Ok(false)
    }
    async fn after_reason(
        &self,
        _: SessionId,
        _: bool,
    ) -> everruns_contracts::error::Result<everruns_core::host::PendingInput> {
        Ok(Default::default())
    }
    async fn close(&self, _: SessionId) -> everruns_contracts::error::Result<()> {
        Ok(())
    }
    async fn park(
        &self,
        _: SessionId,
        _: TurnId,
        _: Vec<everruns_contracts::tool_types::ToolCall>,
        _: everruns_core::engine::TurnState,
    ) -> everruns_contracts::error::Result<()> {
        panic!("async work must not park as a client tool")
    }
    fn should_hand_off(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

#[tokio::test]
async fn draining_a_held_wait_preserves_replay_for_the_replacement() {
    use everruns_core::host::{RuntimeHostAdapter, TurnDrive, drive_turn, turn_entry_plan};
    let server = MockServer::start().await;
    let fixture = Arc::new(Fixture::default());
    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .respond_with(RecoveryPeer {
            calls: AtomicUsize::new(0),
            fixture: fixture.clone(),
        })
        .expect(4)
        .mount(&server)
        .await;
    let journal = Arc::new(RuntimeJournal::default());
    let session = SessionId::new();
    let runtime = recovery_runtime(fixture.clone(), journal.clone(), &server, session).await;
    let snapshot = runtime
        .load_resolved_turn(1, session)
        .await
        .unwrap()
        .snapshot;
    let input = runtime
        .persist_accepted_input(
            session,
            AcceptedTurnInput::new(everruns_core::InputMessage::user("Start")),
        )
        .await
        .unwrap();
    let drive = TurnDrive::new(
        session,
        1,
        TurnId::new(),
        input,
        snapshot.harness_id,
        snapshot.agent_id,
        snapshot.workspace_id,
    );
    let (execution, plan) = turn_entry_plan(&runtime, &drive).await.unwrap();
    let error = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        drive_turn(
            &runtime,
            &DrainInbox(AtomicBool::new(false)),
            drive,
            execution,
            plan,
        ),
    )
    .await
    .unwrap()
    .unwrap_err();
    assert!(everruns_core::host::is_handed_off(&error));
    assert_eq!(fixture.slow_calls.load(Ordering::SeqCst), 1);
    assert!(
        journal
            .0
            .lock()
            .await
            .values()
            .all(|(owner, state)| owner.is_none() && state.tool_results_pending)
    );
    assert!(
        !runtime
            .messages(session)
            .await
            .unwrap()
            .iter()
            .any(|m| m.tool_call_id() == Some("slow")),
        "handoff must not settle a safe running call as failed"
    );
    let release = async {
        fixture.progress_received.notified().await;
        fixture.release.notify_one();
    };
    let (turn, ()) = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        tokio::join!(
            runtime.resume_interrupted_turn(session, TurnSteering::new()),
            release
        )
    })
    .await
    .unwrap();
    assert!(turn.unwrap().success);
    assert_eq!(fixture.slow_calls.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn unavailable_tool_returns_an_original_call_error_without_executing() {
    let server = MockServer::start().await;
    let fixture = Arc::new(Fixture::default());
    let count = Arc::new(AtomicUsize::new(0));
    Mock::given(method("POST")).and(path("/v1/messages"))
        .respond_with(move |request: &wiremock::Request| {
            let index = count.fetch_add(1, Ordering::SeqCst);
            response(index, match index {
                0 => vec![json!({"type":"tool_use","id":"unavailable","name":"not_authorized","input":{}})],
                1 => {
                    let body: Value = serde_json::from_slice(&request.body).unwrap();
                    let result = body["messages"].as_array().unwrap().iter().flat_map(|m| m["content"].as_array().unwrap()).find(|b| b["tool_use_id"] == "unavailable").unwrap();
                    assert_eq!(result["status"], "failed");
                    assert!(result["content"].as_str().unwrap().contains("authorized"));
                    vec![json!({"type":"text","text":"That tool is unavailable."})]
                }
                _ => panic!("Unexpected model request"),
            })
        }).expect(2).mount(&server).await;
    let session = SessionId::new();
    let runtime = recovery_runtime(
        fixture.clone(),
        Arc::new(RuntimeJournal::default()),
        &server,
        session,
    )
    .await;
    let turn = runtime
        .run_text_turn(session, "Use the tool")
        .await
        .unwrap();
    assert!(turn.success, "{turn:?}");
    assert_eq!(fixture.slow_calls.load(Ordering::SeqCst), 0);
    assert_eq!(fixture.fast_calls.load(Ordering::SeqCst), 0);
}
