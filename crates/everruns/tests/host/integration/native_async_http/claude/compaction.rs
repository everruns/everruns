//! Local summary production and replay through the ordinary async host.
use super::*;
use everruns_core::compaction_checkpoint::{
    PORTABLE_COMPACTION_FORMAT_VERSION as FORMAT, PORTABLE_COMPACTION_MODEL as MODEL,
    PORTABLE_COMPACTION_PROVIDER as PROVIDER,
};
use everruns_core::host::{HarnessBuilder, HostBackends, HostComposition, SessionBuilder};

async fn runtime(
    fixture: Arc<Fixture>,
    backends: HostBackends,
    server: &MockServer,
    session: SessionId,
    harness: HarnessId,
    proactive: bool,
) -> everruns_core::host::InProcessRuntime {
    let strategy = if fixture.auto_compaction.load(Ordering::SeqCst) {
        "auto"
    } else {
        "summarization"
    };
    let mut registry = everruns::batteries::runtime_capability_registry();
    registry.register(Tools(fixture));
    everruns::batteries::runtime_builder()
        .host_composition(HostComposition::new(registry, DriverRegistry::new()))
        .backends(backends)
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
            HarnessBuilder::new("async", "Use lookups and preserve continuity.")
                .id(harness)
                .capability("async_fixture")
                .capability(CapabilityRef::with_config(
                    "native_async_tools",
                    json!({"tools":{"fast_lookup":null,"slow_lookup":null}}),
                ))
                .capability(CapabilityRef::with_config(
                    "compaction",
                    json!({"strategy":strategy,"context_budget_tokens":4096,"proactive":proactive}),
                ))
                .build(),
        )
        .session(SessionBuilder::new(harness).id(session).build())
        .build()
        .await
        .unwrap()
}
async fn pressure(backends: &HostBackends, session: SessionId, prefix: &str) {
    use everruns_core::{
        RuntimeMessage,
        events::{EventContext, EventRequest, InputMessageData},
    };
    for i in 0..20 {
        backends
            .event_log
            .append(EventRequest::new(
                session,
                EventContext::empty(),
                InputMessageData::new(RuntimeMessage::user(format!(
                    "{prefix}-{i}: {}",
                    "historical evidence ".repeat(100)
                ))),
            ))
            .await
            .unwrap();
    }
}
struct Peer {
    requests: AtomicUsize,
    summaries: AtomicUsize,
    continued: AtomicUsize,
}
impl Peer {
    fn respond(&self, request: &wiremock::Request) -> ResponseTemplate {
        let body: Value = request.body_json().unwrap();
        if body
            .get("tools")
            .is_none_or(|v| v.as_array().is_some_and(Vec::is_empty))
        {
            self.summaries.fetch_add(1, Ordering::SeqCst);
            assert!(
                body.get("tools")
                    .is_none_or(|v| v.as_array().is_some_and(Vec::is_empty)),
                "summary must use an ordinary tool-free driver"
            );
            if body["stream"] == true {
                return response(
                    999,
                    vec![
                        json!({"type":"text","text":"COMPACTED_PREFIX: Earlier evidence was read; seven is the lookup result."}),
                    ],
                );
            }
            return ResponseTemplate::new(200).insert_header("connection","close").set_body_json(json!({
                "id":"summary", "type":"message", "role":"assistant", "model":"claude-opus-5-5",
                "content":[{"type":"text","text":"COMPACTED_PREFIX: Earlier evidence was read; seven is the lookup result."}],
                "stop_reason":"end_turn", "stop_sequence":null, "usage":{"input_tokens":20,"output_tokens":10}
            }));
        }
        let index = self.requests.fetch_add(1, Ordering::SeqCst);
        let blocks: Vec<_> = body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|m| m["content"].as_array().unwrap())
            .collect();
        let continuing = body.to_string().contains("Continue after checkpoint");
        let content = if index == 0 || body.to_string().contains("Request the old call") {
            vec![json!({"type":"tool_use","id":"original_fast","name":"fast_lookup","input":{}})]
        } else if continuing {
            assert!(body.to_string().contains("COMPACTED_PREFIX"));
            assert!(!body.to_string().contains("old-prefix-0:"));
            if self.continued.fetch_add(1, Ordering::SeqCst) == 0 {
                let outputs: Vec<_> = blocks
                    .iter()
                    .filter(|b| b["tool_use_id"] == "original_fast")
                    .collect();
                assert_eq!(outputs.len(), 1);
                assert_eq!(outputs[0]["status"], "completed");
            }
            vec![json!({"type":"text","text":"Continued from compacted history."})]
        } else if blocks
            .iter()
            .any(|b| b["tool_use_id"] == "original_fast" && b["status"] == "completed")
        {
            vec![json!({"type":"text","text":"FINAL_ANSWER: seven delivered."})]
        } else {
            vec![
                json!({"type":"tool_use","id":format!("wait-{index}"),"name":"wait","input":{"timeout_seconds":60}}),
            ]
        };
        response(index, content)
    }
}
fn peer() -> Arc<Peer> {
    Arc::new(Peer {
        requests: AtomicUsize::new(0),
        summaries: AtomicUsize::new(0),
        continued: AtomicUsize::new(0),
    })
}
#[tokio::test]
async fn completed_turn_compacts_and_reopens_with_one_original_result_and_bounded_journal() {
    let server = MockServer::start().await;
    let peer = peer();
    let responder = peer.clone();
    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .respond_with(move |r: &wiremock::Request| responder.respond(r))
        .mount(&server)
        .await;
    let fixture = Arc::new(Fixture::default());
    let journal = Arc::new(RuntimeJournal::default());
    let backends = HostBackends::in_memory().with_native_async_store(journal.clone());
    let session = SessionId::new();
    let harness = HarnessId::new();
    let host = runtime(
        fixture.clone(),
        backends.clone(),
        &server,
        session,
        harness,
        false,
    )
    .await;
    pressure(&backends, session, "old-prefix").await;
    assert!(
        host.run_text_turn(session, "Run the lookup")
            .await
            .unwrap()
            .success
    );
    assert_eq!(peer.summaries.load(Ordering::SeqCst), 0);
    assert!(
        journal
            .0
            .lock()
            .await
            .values()
            .all(|(owner, s)| owner.is_none() && s.can_complete())
    );
    drop(host);
    for round in 0..2 {
        let host = runtime(
            fixture.clone(),
            backends.clone(),
            &server,
            session,
            harness,
            true,
        )
        .await;
        if round > 0 {
            pressure(&backends, session, "later-prefix").await;
        }
        let result = host
            .run_text_turn(session, "Continue after checkpoint")
            .await
            .unwrap();
        assert!(result.success, "{result:?}");
        assert!(
            backends
                .compaction_checkpoint_store
                .get_latest_format(session, PROVIDER, MODEL, FORMAT)
                .await
                .unwrap()
                .is_some()
        );
        let entries = journal.0.lock().await;
        assert_eq!(
            entries.len(),
            1,
            "checkpoint floors retain one journal lineage"
        );
        let (_, state) = entries.values().next().unwrap();
        assert!(state.can_complete());
        let transcript = state.tool_results.as_ref().unwrap()["transcript"].to_string();
        assert!(!transcript.contains("old-prefix-0:"));
        assert!(
            transcript.len() < 24_000,
            "stored transcript must shrink: {}",
            transcript.len()
        );
        assert_eq!(fixture.fast_calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            host.messages(session)
                .await
                .unwrap()
                .iter()
                .filter(|m| m.tool_call_id() == Some("original_fast"))
                .count(),
            1
        );
    }
    assert!(peer.summaries.load(Ordering::SeqCst) >= 2);
    {
        let entries = journal.0.lock().await;
        let protocol = entries
            .values()
            .next()
            .unwrap()
            .1
            .tool_results
            .as_ref()
            .unwrap();
        assert!(!protocol["transcript"].to_string().contains("original_fast"));
        assert!(protocol["calls"]["original_fast"]["terminal"] == true);
    }
    let reopened = runtime(fixture.clone(), backends, &server, session, harness, true).await;
    let reused = reopened
        .run_text_turn(session, "Request the old call")
        .await
        .unwrap();
    assert!(!reused.success);
    assert!(
        reused
            .error
            .unwrap()
            .contains("provider reused a tool call ID")
    );
    assert_eq!(fixture.fast_calls.load(Ordering::SeqCst), 1);
}

struct PauseCheckpoint {
    inner: RuntimeJournal,
    pause: AtomicBool,
    paused: Notify,
    final_answer: bool,
}
#[async_trait]
impl everruns_core::native_async_store::NativeAsyncStore for PauseCheckpoint {
    async fn acquire(
        &self,
        lease: everruns_core::native_async_store::NativeAsyncLease,
    ) -> Result<everruns_contracts::native_async::NativeAsyncCheckpoint> {
        self.inner.acquire(lease).await
    }
    async fn load(
        &self,
        lease: everruns_core::native_async_store::NativeAsyncLease,
    ) -> Result<everruns_contracts::native_async::NativeAsyncCheckpoint> {
        self.inner.load(lease).await
    }
    async fn renew(
        &self,
        lease: everruns_core::native_async_store::NativeAsyncLease,
    ) -> Result<()> {
        self.inner.renew(lease).await
    }
    async fn release(
        &self,
        lease: everruns_core::native_async_store::NativeAsyncLease,
    ) -> Result<()> {
        self.inner.release(lease).await
    }
    async fn save(
        &self,
        lease: everruns_core::native_async_store::NativeAsyncLease,
        state: &everruns_contracts::native_async::NativeAsyncCheckpoint,
    ) -> Result<()> {
        let stop = state.tool_results.as_ref().is_some_and(|p| {
            if self.final_answer {
                p["staged_message"].is_object()
                    && p["staged_message"].to_string().contains("FINAL_ANSWER")
            } else {
                p["compacted_through"].is_number()
            }
        }) && self.pause.swap(false, Ordering::SeqCst);
        if stop && !self.final_answer {
            self.paused.notify_one();
            std::future::pending::<()>().await;
        }
        self.inner.save(lease, state).await?;
        if stop {
            self.paused.notify_one();
            std::future::pending::<()>().await;
        }
        Ok(())
    }
}
async fn pause_recovery(final_answer: bool) {
    let server = MockServer::start().await;
    let peer = peer();
    let responder = peer.clone();
    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .respond_with(move |r: &wiremock::Request| responder.respond(r))
        .mount(&server)
        .await;
    let fixture = Arc::new(Fixture::default());
    let journal = Arc::new(PauseCheckpoint {
        inner: RuntimeJournal::default(),
        pause: AtomicBool::new(true),
        paused: Notify::new(),
        final_answer,
    });
    let backends = HostBackends::in_memory().with_native_async_store(journal.clone());
    let session = SessionId::new();
    let harness = HarnessId::new();
    if !final_answer {
        let host = runtime(
            fixture.clone(),
            backends.clone(),
            &server,
            session,
            harness,
            false,
        )
        .await;
        pressure(&backends, session, "old-prefix").await;
        assert!(
            host.run_text_turn(session, "Run the lookup")
                .await
                .unwrap()
                .success
        );
    }
    let host = Arc::new(
        runtime(
            fixture.clone(),
            backends.clone(),
            &server,
            session,
            harness,
            !final_answer,
        )
        .await,
    );
    if final_answer {
        pressure(&backends, session, "old-prefix").await;
    }
    let owned = host.clone();
    let running = tokio::spawn(async move {
        owned
            .run_text_turn(
                session,
                if final_answer {
                    "Run the lookup"
                } else {
                    "Continue after checkpoint"
                },
            )
            .await
    });
    tokio::time::timeout(
        std::time::Duration::from_secs(10),
        journal.paused.notified(),
    )
    .await
    .unwrap();
    let requests = peer.requests.load(Ordering::SeqCst);
    let summaries = peer.summaries.load(Ordering::SeqCst);
    if final_answer {
        let entries = journal.inner.0.lock().await;
        let (_, state) = entries.values().next().unwrap();
        let p = state.tool_results.as_ref().unwrap();
        assert!(
            p["calls"]
                .as_object()
                .unwrap()
                .values()
                .all(|c| c["terminal"] == true)
        );
        assert!(p["staged_message"].is_object());
        assert!(!state.can_complete());
        assert_eq!(p["compaction_ready"], false);
        drop(entries);
    } else {
        assert!(
            backends
                .compaction_checkpoint_store
                .get_latest_format(session, PROVIDER, MODEL, FORMAT)
                .await
                .unwrap()
                .is_some()
        );
        let entries = journal.inner.0.lock().await;
        let p = entries
            .values()
            .next()
            .unwrap()
            .1
            .tool_results
            .as_ref()
            .unwrap();
        assert_eq!(p["compaction_ready"], true);
        assert!(
            p["compacted_through"].is_null(),
            "journal update has not committed"
        );
    }
    running.abort();
    assert!(running.await.unwrap_err().is_cancelled());
    drop(host);
    for (owner, _) in journal.inner.0.lock().await.values_mut() {
        *owner = None;
    }
    let reopened = runtime(
        fixture.clone(),
        backends.clone(),
        &server,
        session,
        harness,
        true,
    )
    .await;
    let result = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        reopened.resume_interrupted_turn(session, TurnSteering::new()),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(result.success, "{result:?}");
    assert_eq!(fixture.fast_calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        peer.summaries.load(Ordering::SeqCst),
        summaries,
        "reuse the installed summary and never summarize a staged response"
    );
    assert_eq!(
        peer.requests.load(Ordering::SeqCst),
        requests + usize::from(!final_answer)
    );
    let entries = journal.inner.0.lock().await;
    assert_eq!(entries.len(), 1);
    assert!(
        entries
            .values()
            .all(|(owner, s)| owner.is_none() && s.can_complete())
    );
    assert_eq!(
        reopened
            .messages(session)
            .await
            .unwrap()
            .iter()
            .filter(|m| m.tool_call_id() == Some("original_fast"))
            .count(),
        1
    );
    if final_answer {
        assert!(
            backends
                .compaction_checkpoint_store
                .get_latest_format(session, PROVIDER, MODEL, FORMAT)
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(
            reopened
                .messages(session)
                .await
                .unwrap()
                .iter()
                .filter(|m| m.text().is_some_and(|t| t.contains("FINAL_ANSWER")))
                .count(),
            1
        );
    }
}
#[tokio::test]
async fn installed_summary_survives_a_crash_before_the_async_epoch_save() {
    pause_recovery(false).await;
}
#[tokio::test]
async fn a_staged_final_answer_blocks_compaction_even_after_all_tools_finish() {
    pause_recovery(true).await;
}

#[tokio::test]
async fn a_held_wait_keeps_async_history_intact_under_compaction_pressure() {
    let server = MockServer::start().await;
    let fixture = Arc::new(Fixture::default());
    fixture.emit_progress.store(true, Ordering::SeqCst);
    let peer = peer();
    let responder = peer.clone();
    let controlled = fixture.clone();
    Mock::given(method("POST")).and(path("/v1/messages")).respond_with(move |request:&wiremock::Request| {
        let body:Value=request.body_json().unwrap();
        if body.get("tools").is_none_or(|v|v.as_array().is_some_and(Vec::is_empty)) {return responder.respond(request);}
        let index=responder.requests.fetch_add(1,Ordering::SeqCst);
        response(index,match index {
            0=>vec![json!({"type":"tool_use","id":"slow","name":"slow_lookup","input":{}})],
            1=>{controlled.waiting.notify_one();vec![json!({"type":"tool_use","id":"wait1","name":"wait","input":{"timeout_seconds":60}})]},
            2=>{controlled.progress_received.notify_one();vec![json!({"type":"tool_use","id":"wait2","name":"wait","input":{"timeout_seconds":60}})]},
            3=>{assert!(body.to_string().contains("42"));vec![json!({"type":"text","text":"The lookup returned 42."})]},
            _=>panic!("unexpected request {index}"),
        })
    }).mount(&server).await;
    let journal = Arc::new(RuntimeJournal::default());
    let backends = HostBackends::in_memory().with_native_async_store(journal.clone());
    let session = SessionId::new();
    let harness = HarnessId::new();
    let host = Arc::new(
        runtime(
            fixture.clone(),
            backends.clone(),
            &server,
            session,
            harness,
            true,
        )
        .await,
    );
    let owned = host.clone();
    let running =
        tokio::spawn(async move { owned.run_text_turn(session, "Start the slow lookup").await });
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            if journal.0.lock().await.values().any(|(_, s)| {
                s.tool_results.as_ref().is_some_and(|p| {
                    p["hold"] == true && p["waits"].as_array().is_some_and(|a| !a.is_empty())
                })
            }) {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    pressure(&backends, session, "late-pressure").await;
    fixture.progress.notify_one();
    tokio::time::timeout(
        std::time::Duration::from_secs(10),
        fixture.progress_received.notified(),
    )
    .await
    .unwrap();
    assert_eq!(peer.summaries.load(Ordering::SeqCst), 0);
    assert!(
        journal
            .0
            .lock()
            .await
            .values()
            .all(|(_, s)| !s.can_complete()
                && s.tool_results.as_ref().unwrap()["compaction_ready"] == false)
    );
    assert!(
        backends
            .compaction_checkpoint_store
            .get_latest_format(session, PROVIDER, MODEL, FORMAT)
            .await
            .unwrap()
            .is_none()
    );
    fixture.release.notify_one();
    assert!(
        tokio::time::timeout(std::time::Duration::from_secs(10), running)
            .await
            .unwrap()
            .unwrap()
            .unwrap()
            .success
    );
    assert_eq!(fixture.slow_calls.load(Ordering::SeqCst), 1);
    assert_eq!(peer.summaries.load(Ordering::SeqCst), 0);
    assert!(
        backends
            .compaction_checkpoint_store
            .get_latest_format(session, PROVIDER, MODEL, FORMAT)
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn rejected_summary_can_retry_without_reexecuting_tools_or_dispatching_the_main_model() {
    let server = MockServer::start().await;
    let peer = peer();
    let responder = peer.clone();
    let reject = Arc::new(AtomicBool::new(false));
    let rejecting = reject.clone();
    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .respond_with(move |request: &wiremock::Request| {
            let body: Value = request.body_json().unwrap();
            if body
                .get("tools")
                .is_none_or(|v| v.as_array().is_some_and(Vec::is_empty))
                && rejecting.load(Ordering::SeqCst)
            {
                return response(999, vec![]);
            }
            responder.respond(request)
        })
        .mount(&server)
        .await;
    let fixture = Arc::new(Fixture::default());
    let journal = Arc::new(RuntimeJournal::default());
    let backends = HostBackends::in_memory().with_native_async_store(journal.clone());
    let session = SessionId::new();
    let harness = HarnessId::new();
    let host = runtime(
        fixture.clone(),
        backends.clone(),
        &server,
        session,
        harness,
        false,
    )
    .await;
    pressure(&backends, session, "old-prefix").await;
    assert!(
        host.run_text_turn(session, "Run the lookup")
            .await
            .unwrap()
            .success
    );
    drop(host);
    let before = peer.requests.load(Ordering::SeqCst);
    reject.store(true, Ordering::SeqCst);
    let host = runtime(
        fixture.clone(),
        backends.clone(),
        &server,
        session,
        harness,
        true,
    )
    .await;
    let failed = host
        .run_text_turn(session, "Continue after checkpoint")
        .await
        .unwrap();
    assert!(!failed.success);
    assert!(failed.error.unwrap().contains("Context summary failed"));
    assert_eq!(peer.requests.load(Ordering::SeqCst), before);
    assert!(
        backends
            .compaction_checkpoint_store
            .get_latest_format(session, PROVIDER, MODEL, FORMAT)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(fixture.fast_calls.load(Ordering::SeqCst), 1);
    drop(host);
    reject.store(false, Ordering::SeqCst);
    let reopened = runtime(
        fixture.clone(),
        backends.clone(),
        &server,
        session,
        harness,
        true,
    )
    .await;
    let retried = reopened
        .run_text_turn(session, "Continue after checkpoint")
        .await
        .unwrap();
    assert!(retried.success, "{retried:?}");
    assert_eq!(fixture.fast_calls.load(Ordering::SeqCst), 1);
    assert_eq!(peer.requests.load(Ordering::SeqCst), before + 1);
    let entries = journal.0.lock().await;
    assert_eq!(entries.len(), 1);
    assert!(
        entries
            .values()
            .all(|(owner, s)| owner.is_none() && s.can_complete())
    );
}

#[tokio::test]
async fn a_checkpoint_floor_cannot_hide_the_requirement_to_keep_async_mode_enabled() {
    use everruns_core::compaction_checkpoint::{
        CompactionCheckpoint, CompactionCheckpointPayload, PortableContinuity,
    };
    let server = MockServer::start().await;
    let peer = peer();
    let responder = peer.clone();
    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .respond_with(move |r: &wiremock::Request| responder.respond(r))
        .mount(&server)
        .await;
    let fixture = Arc::new(Fixture::default());
    let journal = Arc::new(RuntimeJournal::default());
    let backends = HostBackends::in_memory().with_native_async_store(journal);
    let session = SessionId::new();
    let harness = HarnessId::new();
    let host = runtime(
        fixture.clone(),
        backends.clone(),
        &server,
        session,
        harness,
        true,
    )
    .await;
    assert!(
        host.run_text_turn(session, "Run the lookup")
            .await
            .unwrap()
            .success
    );
    let boundary = host
        .events()
        .await
        .unwrap()
        .iter()
        .filter(|e| e.event_type == "output.message.completed")
        .map(|e| i64::from(e.sequence.unwrap()))
        .max()
        .unwrap();
    // Inject a committed replacement covering every marker, as can happen
    // after installation but before the new main response is committed.
    backends
        .compaction_checkpoint_store
        .install(CompactionCheckpoint {
            id: uuid::Uuid::new_v4(),
            session_id: session,
            source_sequence: boundary,
            provider_type: PROVIDER.into(),
            model: MODEL.into(),
            format_version: FORMAT,
            payload: CompactionCheckpointPayload::Portable {
                continuity: PortableContinuity {
                    text: "COMPACTED_PREFIX seven was delivered.".into(),
                    pinned: vec![],
                    producer_provider: "anthropic".into(),
                    producer_model: "claude-opus-5-5".into(),
                    source_fingerprint: [0; 32],
                    prompt_version: 1,
                    usage: json!({}),
                },
            },
        })
        .await
        .unwrap();
    let mut definition = backends
        .harness_store
        .get_harness(harness)
        .await
        .unwrap()
        .unwrap();
    definition
        .capabilities
        .retain(|c| c.id() != "native_async_tools");
    backends
        .harness_store
        .add_harness(harness, definition)
        .await
        .unwrap();
    let before = server.received_requests().await.unwrap().len();
    let error = host
        .run_text_turn(session, "Continue after checkpoint")
        .await
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("native_async_tools must remain enabled"),
        "{error}"
    );
    assert_eq!(server.received_requests().await.unwrap().len(), before);
    assert_eq!(fixture.fast_calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn auto_compaction_does_not_count_masking_that_async_history_cannot_apply() {
    let server = MockServer::start().await;
    let peer = peer();
    let responder = peer.clone();
    let compacted = Arc::new(AtomicBool::new(false));
    let observed = compacted.clone();
    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .respond_with(move |request: &wiremock::Request| {
            let body: Value = request.body_json().unwrap();
            let main = body
                .get("tools")
                .is_some_and(|v| v.as_array().is_some_and(|a| !a.is_empty()));
            if main && body.to_string().contains("Continue auto compaction") {
                let wire = body.to_string();
                observed.store(
                    wire.contains("COMPACTED_PREFIX") && !wire.contains("large-result-evidence"),
                    Ordering::SeqCst,
                );
                responder.requests.fetch_add(1, Ordering::SeqCst);
                return response(
                    99,
                    vec![json!({"type":"text","text":"Continued after the large result."})],
                );
            }
            responder.respond(request)
        })
        .mount(&server)
        .await;
    let fixture = Arc::new(Fixture::default());
    fixture.auto_compaction.store(true, Ordering::SeqCst);
    fixture.large_result_bytes.store(128_000, Ordering::SeqCst);
    let journal = Arc::new(RuntimeJournal::default());
    let backends = HostBackends::in_memory().with_native_async_store(journal.clone());
    let session = SessionId::new();
    let harness = HarnessId::new();
    let host = runtime(
        fixture.clone(),
        backends.clone(),
        &server,
        session,
        harness,
        false,
    )
    .await;
    assert!(
        host.run_text_turn(session, "Run the lookup")
            .await
            .unwrap()
            .success
    );
    drop(host);
    let reopened = runtime(
        fixture.clone(),
        backends.clone(),
        &server,
        session,
        harness,
        true,
    )
    .await;
    let result = reopened
        .run_text_turn(session, "Continue auto compaction")
        .await
        .unwrap();
    assert!(result.success, "{result:?}");
    assert!(
        compacted.load(Ordering::SeqCst),
        "the actual request must use the compacted prefix, not an unmasked large result"
    );
    assert!(peer.summaries.load(Ordering::SeqCst) > 0);
    let entries = journal.0.lock().await;
    assert_eq!(entries.len(), 1);
    assert!(
        entries
            .values()
            .all(|(owner, s)| owner.is_none() && s.can_complete())
    );
    assert!(
        !entries
            .values()
            .next()
            .unwrap()
            .1
            .tool_results
            .as_ref()
            .unwrap()["transcript"]
            .to_string()
            .contains("large-result-evidence")
    );
    assert_eq!(fixture.fast_calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        reopened
            .messages(session)
            .await
            .unwrap()
            .iter()
            .filter(|m| m.tool_call_id() == Some("original_fast"))
            .count(),
        1
    );
}
