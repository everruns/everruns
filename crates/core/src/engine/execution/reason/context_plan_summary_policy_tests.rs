// Request-local summary policy and sampling regression.
#[tokio::test]
async fn request_local_overflow_summary_supports_models_without_temperature() {
    struct RecordingSummary {
        inner: DefaultSamplingOnly,
        configs: std::sync::Mutex<Vec<LlmCallConfig>>,
    }
    #[async_trait::async_trait]
    impl ChatDriver for RecordingSummary {
        async fn chat_completion_stream(
            &self,
            endpoint: &crate::engine::ProviderEndpoint,
            messages: Vec<Message>,
            config: &LlmCallConfig,
        ) -> Result<LlmResponseStream> {
            self.configs.lock().unwrap().push(config.clone());
            self.inner
                .chat_completion_stream(endpoint, messages, config)
                .await
        }
    }
    let journal = history(80);
    let driver = RecordingSummary {
        inner: DefaultSamplingOnly(Summarizer {
            calls: AtomicUsize::new(0),
            finish: "stop",
        }),
        configs: Default::default(),
    };
    let mut source = LlmCallConfig::new("model-a");
    source.prompt_cache = Some(everruns_contracts::driver_registry::PromptCacheConfig {
        enabled: false,
        retention: everruns_contracts::driver_registry::PromptCacheRetention::FiveMinutes,
        ..Default::default()
    });
    source
        .extra_headers
        .push(("authorization".into(), "fixture-secret".into()));
    source.driver_options.insert(
        "fixture/opaque".into(),
        serde_json::json!({"tools":["delete"]}),
    );
    source.temperature = Some(0.8);
    source.max_tokens = Some(9999);
    source
        .metadata
        .insert("session_id".into(), "session_example".into());
    source
        .metadata
        .insert("eval_case_id".into(), "case_example".into());
    source
        .metadata
        .insert("secret_context".into(), "must-not-copy".into());
    let mut wire: Vec<_> = journal
        .0
        .iter()
        .map(crate::llm_conversions::llm_message_from_message)
        .collect();
    let result = super::super::compaction::apply_reactive_compaction(
        super::super::compaction::ReactiveCompactionContext {
            retriever: &journal,
            history: &journal.0,
            allow_portable: false,
            chat_driver: &driver,
            policy: policy().as_ref(),
            checkpoint_store: None,
            event_emitter: &TestEventEmitter::new(),
            event_context: &EventContext::default(),
            session_id: SessionId::new(),
            message_source_sequence: None,
            provider_type: "openrouter",
            provider_id: "configured-provider",
            model: "model-a",
            summarization_model_fallback: "model-a",
            system_prompt: None,
            stateful_response_continuation: false,
        },
        &mut wire,
        &mut source,
    )
    .await
    .unwrap();
    assert!(result.is_some());
    assert_eq!(
        driver.inner.0.calls.load(Ordering::SeqCst),
        1,
        "must summarize, not silently fall back to trimming"
    );
    let configs = driver.configs.lock().unwrap();
    let summary = &configs[0];
    assert_eq!(summary.prompt_cache, source.prompt_cache);
    assert!(summary.extra_headers.is_empty());
    assert!(summary.driver_options.is_empty());
    assert!(summary.tools.is_empty());
    assert!(summary.temperature.is_none());
    assert_eq!(summary.metadata.get("session_id").map(String::as_str), Some("session_example"));
    assert_eq!(summary.metadata.get("eval_case_id").map(String::as_str), Some("case_example"));
    assert_eq!(
        summary.metadata.get("purpose").map(String::as_str),
        Some("compaction_summary")
    );
    assert!(!summary.metadata.contains_key("secret_context"));
    assert_eq!(
        summary.max_tokens,
        Some(2000),
        "summary budget retains precedence"
    );
}
