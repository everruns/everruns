//! Real driver, Act execution and turn input against a deterministic HTTP peer.
use super::*;
use everruns_contracts::{
    CapabilityRef,
    driver_registry::DriverRegistry,
    model_spec::ModelSpec,
    typed_id::{HarnessId, SessionId, TurnId},
};
use everruns_core::host::{AcceptedTurnInput, TurnSteering};
use everruns_core::{Capability, Tool, ToolExecutionResult};
use serde_json::Value;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

#[derive(Default)]
struct Fixture {
    emit_progress: AtomicBool,
    async_fast: AtomicBool,
    conflict: AtomicBool,
    effectful: AtomicBool,
    auto_compaction: AtomicBool,
    large_result_bytes: AtomicUsize,
    started: Notify,
    release: Notify,
    waiting: Notify,
    answered: Notify,
    progress: Notify,
    progress_received: Notify,
    slow_calls: AtomicUsize,
    fast_calls: AtomicUsize,
    order: std::sync::Mutex<Vec<&'static str>>,
}
struct Tools(Arc<Fixture>);
impl Capability for Tools {
    fn id(&self) -> &str {
        "async_fixture"
    }
    fn name(&self) -> &str {
        "Async fixture"
    }
    fn description(&self) -> &str {
        "Controlled slow and fast lookups"
    }
    fn tools(&self) -> Vec<Box<dyn Tool>> {
        vec![
            Box::new(Lookup(self.0.clone(), true)),
            Box::new(Lookup(self.0.clone(), false)),
        ]
    }
}
struct Lookup(Arc<Fixture>, bool);
#[async_trait]
impl Tool for Lookup {
    fn name(&self) -> &str {
        if self.1 { "slow_lookup" } else { "fast_lookup" }
    }
    fn description(&self) -> &str {
        "Read-only lookup"
    }
    fn parameters_schema(&self) -> Value {
        json!({"type":"object","properties":{}})
    }
    fn hints(&self) -> ToolHints {
        let mut hints =
            ToolHints::default().with_readonly(!self.0.effectful.load(Ordering::SeqCst));
        if self.0.conflict.load(Ordering::SeqCst) {
            hints.concurrency_class = Some("fixture-workspace".into());
        }
        hints
    }
    async fn execute_with_context(
        &self,
        arguments: Value,
        context: &everruns_core::ToolContext,
    ) -> ToolExecutionResult {
        if self.1 && self.0.emit_progress.load(Ordering::SeqCst) {
            self.0.slow_calls.fetch_add(1, Ordering::SeqCst);
            self.0.started.notify_one();
            self.0.progress.notified().await;
            context
                .emit_progress(self.name(), "Read 12 of 20 records; still running.")
                .await;
            self.0.release.notified().await;
            ToolExecutionResult::success(json!({"answer":42}))
        } else {
            self.execute(arguments).await
        }
    }
    async fn execute(&self, _: Value) -> ToolExecutionResult {
        self.0
            .order
            .lock()
            .unwrap()
            .push(if self.1 { "slow" } else { "fast" });
        if self.1 {
            self.0.slow_calls.fetch_add(1, Ordering::SeqCst);
            self.0.started.notify_one();
            self.0.release.notified().await;
        } else {
            self.0.fast_calls.fetch_add(1, Ordering::SeqCst);
        }
        let mut result = json!({"answer": if self.1 {42} else {7}});
        let bytes = self.0.large_result_bytes.load(Ordering::SeqCst);
        if bytes > 0 {
            result["evidence"] = json!("large-result-evidence ".repeat(bytes / 22 + 1));
        }
        ToolExecutionResult::success(result)
    }
}

fn response(index: usize, content: Vec<Value>) -> ResponseTemplate {
    let stop = if content.iter().any(|b| b["type"] == "tool_use") {
        "tool_use"
    } else {
        "end_turn"
    };
    let mut frames = vec![
        json!({"type":"message_start","message":{"id":format!("msg_{index}"),"type":"message","role":"assistant","model":"claude-opus-5-5","content":[],"usage":{"input_tokens":10,"output_tokens":0}}}),
    ];
    for (i, block) in content.into_iter().enumerate() {
        if block["type"] == "text" {
            frames.push(json!({"type":"content_block_start","index":i,"content_block":{"type":"text","text":""}}));
            frames.push(json!({"type":"content_block_delta","index":i,"delta":{"type":"text_delta","text":block["text"]}}));
        } else {
            frames.push(json!({"type":"content_block_start","index":i,"content_block":block}));
        }
        frames.push(json!({"type":"content_block_stop","index":i}));
    }
    frames.push(json!({"type":"message_delta","delta":{"stop_reason":stop,"stop_sequence":null},"usage":{"output_tokens":5}}));
    frames.push(json!({"type":"message_stop"}));
    let body = frames
        .iter()
        .map(|frame| {
            format!(
                "event: {}\ndata: {}\n\n",
                frame["type"].as_str().unwrap(),
                frame
            )
        })
        .collect::<String>();
    ResponseTemplate::new(200)
        .insert_header("content-type", "text/event-stream")
        .insert_header("connection", "close")
        .set_body_string(body)
}

struct Peer {
    calls: AtomicUsize,
    fixture: Arc<Fixture>,
}
impl wiremock::Respond for Peer {
    fn respond(&self, request: &wiremock::Request) -> ResponseTemplate {
        let index = self.calls.fetch_add(1, Ordering::SeqCst);
        let body: Value = serde_json::from_slice(&request.body).unwrap();
        assert!(
            body["tools"]
                .as_array()
                .unwrap()
                .iter()
                .any(|t| t["type"] == "wait_20261101")
        );
        assert!(body.get("previous_response_id").is_none());
        let content = match index {
            0 => vec![json!({"type":"tool_use","id":"slow","name":"slow_lookup","input":{}})],
            1 => {
                assert!(body.to_string().contains("running"));
                vec![json!({"type":"tool_use","id":"fast","name":"fast_lookup","input":{}})]
            }
            2 => {
                self.fixture.waiting.notify_one();
                vec![
                    json!({"type":"tool_use","id":"wait1","name":"wait","input":{"timeout_seconds":60}}),
                ]
            }
            3 => {
                assert!(body.to_string().contains("Read 12 of 20 records"), "{body}");
                self.fixture.progress_received.notify_one();
                vec![
                    json!({"type":"tool_use","id":"wait2","name":"wait","input":{"timeout_seconds":60}}),
                ]
            }
            4 => {
                assert!(body.to_string().contains("quick question"), "{body}");
                assert_eq!(self.fixture.slow_calls.load(Ordering::SeqCst), 1);
                self.fixture.answered.notify_one();
                vec![json!({"type":"text","text":"The quick answer is 7."})]
            }
            5 => {
                assert!(body.to_string().contains("42"), "{body}");
                vec![json!({"type":"text","text":"The slow lookup returned 42."})]
            }
            6 => vec![json!({"type":"text","text":"The result is still 42."})],
            _ => panic!("unexpected extra model request {index}: {body}"),
        };
        response(index, content)
    }
}

#[tokio::test]
async fn slow_call_allows_independent_tool_and_user_question_before_final_delivery() {
    use everruns_core::host::{HarnessBuilder, HostBackends, HostComposition, SessionBuilder};
    let server = MockServer::start().await;
    let fixture = Arc::new(Fixture::default());
    fixture.emit_progress.store(true, Ordering::SeqCst);
    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .respond_with(Peer {
            calls: AtomicUsize::new(0),
            fixture: fixture.clone(),
        })
        .expect(7)
        .mount(&server)
        .await;
    let mut capabilities = everruns_core::CapabilityRegistry::new();
    capabilities.register(Tools(fixture.clone()));
    capabilities.register(everruns_core::builtins::NativeAsyncToolsCapability);
    let journal = Arc::new(RuntimeJournal::default());
    let harness = HarnessId::new();
    let session = SessionId::new();
    let runtime = everruns::batteries::runtime_builder()
        .host_composition(HostComposition::new(capabilities, DriverRegistry::new()))
        .backends(HostBackends::in_memory().with_native_async_store(journal.clone()))
        .provider(
            Provider::new(
                "claude",
                everruns_drivers::anthropic::AnthropicChatDriver::new(),
            )
            .base_url(format!("{}/v1", server.uri()))
            .auth(BearerAuth::new("fixture")),
        )
        .default_model(ModelSpec::on("claude", "claude-opus-5-5"))
        .harness(
            HarnessBuilder::new("async", "Use lookups and answer questions while they run.")
                .id(harness)
                .capability("async_fixture")
                .capability(CapabilityRef::with_config(
                    "native_async_tools",
                    if fixture.async_fast.load(Ordering::SeqCst) {
                        json!({"tools":{"slow_lookup":null,"fast_lookup":null}})
                    } else {
                        json!({"tools":{"slow_lookup":null}})
                    },
                ))
                .build(),
        )
        .session(SessionBuilder::new(harness).id(session).build())
        .build()
        .await
        .unwrap();
    let steering = TurnSteering::new();
    let steer = async {
        fixture.waiting.notified().await;
        fixture.progress.notify_one();
        fixture.progress_received.notified().await;
        steering
            .try_push(AcceptedTurnInput::new(everruns_core::InputMessage::user(
                "A quick question: what is seven?",
            )))
            .unwrap();
        fixture.answered.notified().await;
        fixture.release.notify_one();
    };
    let (result, ()) = tokio::time::timeout(std::time::Duration::from_secs(15), async {
        tokio::join!(
            runtime.run_steerable_turn(
                session,
                AcceptedTurnInput::new(everruns_core::InputMessage::user("Start the slow lookup.")),
                TurnId::new(),
                steering.clone()
            ),
            steer
        )
    })
    .await
    .expect("async turn must make progress");
    let result = result.unwrap();
    assert!(result.success, "{result:?}");
    assert!(result.response.contains("42"), "{result:?}");
    assert_eq!(fixture.slow_calls.load(Ordering::SeqCst), 1);
    assert_eq!(fixture.fast_calls.load(Ordering::SeqCst), 1);
    let messages = runtime.messages(session).await.unwrap();
    assert_eq!(
        messages
            .iter()
            .filter(|m| m.tool_call_id() == Some("slow"))
            .count(),
        1
    );
    assert_eq!(
        runtime
            .events()
            .await
            .unwrap()
            .iter()
            .filter(|e| e.event_type == "turn.completed")
            .count(),
        1
    );
    let again = runtime
        .run_text_turn(session, "Remind me of the result.")
        .await
        .unwrap();
    assert!(again.success, "{again:?}");
    assert!(again.response.contains("42"));
    let entries = journal.0.lock().await;
    assert_eq!(
        entries.len(),
        1,
        "completed turns reuse one bounded conversation journal"
    );
    assert!(entries.values().all(|(owner, _)| owner.is_none()));
}

mod budget;
mod checkpoint;
mod compaction;
mod lifecycle;
mod recovery_order;
mod redirect;

struct RecoveryPeer {
    calls: AtomicUsize,
    fixture: Arc<Fixture>,
}
impl wiremock::Respond for RecoveryPeer {
    fn respond(&self, request: &wiremock::Request) -> ResponseTemplate {
        let index = self.calls.fetch_add(1, Ordering::SeqCst);
        let body: Value = serde_json::from_slice(&request.body).unwrap();
        let blocks = match index {
            0 => vec![json!({"type":"tool_use","id":"slow","name":"slow_lookup","input":{}})],
            1 => {
                self.fixture.waiting.notify_one();
                vec![
                    json!({"type":"tool_use","id":"wait1","name":"wait","input":{"timeout_seconds":60}}),
                ]
            }
            2 => {
                self.fixture.progress_received.notify_one();
                vec![
                    json!({"type":"tool_use","id":"wait2","name":"wait","input":{"timeout_seconds":60}}),
                ]
            }
            3 => {
                assert!(body.to_string().contains("42"), "{body}");
                vec![json!({"type":"text","text":"Recovered result: 42."})]
            }
            _ => panic!("unexpected recovery request {index}: {body}"),
        };
        response(index, blocks)
    }
}

#[tokio::test]
async fn replacement_resumes_the_original_call_without_a_phantom_finished_turn() {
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
    let runtime =
        Arc::new(recovery_runtime(fixture.clone(), journal.clone(), &server, session).await);
    let owned = runtime.clone();
    let running = tokio::spawn(async move {
        owned
            .run_steerable_turn(
                session,
                AcceptedTurnInput::new(everruns_core::InputMessage::user("Start the lookup.")),
                TurnId::new(),
                TurnSteering::new(),
            )
            .await
    });
    tokio::time::timeout(
        std::time::Duration::from_secs(10),
        fixture.waiting.notified(),
    )
    .await
    .unwrap();
    running.abort();
    assert!(running.await.unwrap_err().is_cancelled());
    // Simulate the lost process's native-journal lease expiring. Canonical
    // execution history and the saved provider transcript remain intact.
    for (owner, _) in journal.0.lock().await.values_mut() {
        *owner = None;
    }
    let release = async {
        fixture.progress_received.notified().await;
        fixture.release.notify_one();
    };
    let (result, ()) = tokio::time::timeout(std::time::Duration::from_secs(15), async {
        tokio::join!(
            runtime.resume_interrupted_turn(session, TurnSteering::new()),
            release
        )
    })
    .await
    .expect("replacement must resume");
    let result = result.unwrap();
    assert!(result.success, "{result:?}");
    assert!(result.response.contains("42"), "{result:?}");
    assert_eq!(
        fixture.slow_calls.load(Ordering::SeqCst),
        2,
        "only the replay-safe lookup restarts"
    );
    let messages = runtime.messages(session).await.unwrap();
    assert_eq!(
        messages
            .iter()
            .filter(|message| message.tool_call_id() == Some("slow"))
            .count(),
        1
    );
    assert!(
        journal
            .0
            .lock()
            .await
            .values()
            .all(|(owner, state)| owner.is_none() && state.can_complete())
    );
}

async fn recovery_runtime(
    fixture: Arc<Fixture>,
    journal: Arc<dyn everruns_core::native_async_store::NativeAsyncStore>,
    server: &MockServer,
    session: SessionId,
) -> everruns_core::host::InProcessRuntime {
    recovery_runtime_with_limit(fixture, journal, server, session, 20).await
}

async fn recovery_runtime_with_limit(
    fixture: Arc<Fixture>,
    journal: Arc<dyn everruns_core::native_async_store::NativeAsyncStore>,
    server: &MockServer,
    session: SessionId,
    max_iterations: usize,
) -> everruns_core::host::InProcessRuntime {
    use everruns_core::host::{HarnessBuilder, HostBackends, HostComposition, SessionBuilder};
    let mut capabilities = everruns_core::CapabilityRegistry::new();
    capabilities.register(Tools(fixture.clone()));
    capabilities.register(everruns_core::builtins::NativeAsyncToolsCapability);
    let harness = HarnessId::new();
    everruns::batteries::runtime_builder()
        .host_composition(HostComposition::new(capabilities, DriverRegistry::new()))
        .backends(HostBackends::in_memory().with_native_async_store(journal.clone()))
        .provider(
            Provider::new(
                "claude",
                everruns_drivers::anthropic::AnthropicChatDriver::new(),
            )
            .base_url(format!("{}/v1", server.uri()))
            .auth(BearerAuth::new("fixture")),
        )
        .default_model(ModelSpec::on("claude", "claude-opus-5-5"))
        .harness(
            HarnessBuilder::new("async", "Use lookups and answer questions while they run.")
                .id(harness)
                .capability("async_fixture")
                .capability(CapabilityRef::with_config(
                    "native_async_tools",
                    if fixture.async_fast.load(Ordering::SeqCst) {
                        json!({"tools":{"slow_lookup":null,"fast_lookup":null}})
                    } else {
                        json!({"tools":{"slow_lookup":null}})
                    },
                ))
                .build(),
        )
        .session(
            SessionBuilder::new(harness)
                .id(session)
                .max_iterations(max_iterations)
                .build(),
        )
        .build()
        .await
        .unwrap()
}

mod staged;
