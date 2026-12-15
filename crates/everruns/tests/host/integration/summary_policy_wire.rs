//! Offline policy regression through the public runtime's local summary path.
use everruns_contracts::driver_registry::{PromptCacheConfig, PromptCacheRetention};
use everruns_contracts::{BearerAuth, CapabilityRef, ChatDriver, Provider};
use everruns_core::events::{EventContext, EventRequest, InputMessageData};
use everruns_core::host::HostBackends;
use everruns_core::{Capability, CapabilityStatus, RuntimeMessage};
use everruns_drivers::openrouter::OpenRouterChatDriver;
use serde_json::{Value, json};
use wiremock::{Mock, MockServer, Request, ResponseTemplate, matchers::method};

struct RequestPolicy;

impl Capability for RequestPolicy {
    fn id(&self) -> &str {
        "summary_policy_fixture"
    }
    fn name(&self) -> &str {
        "Summary policy fixture"
    }
    fn description(&self) -> &str {
        "Explicit offline provider policy"
    }
    fn status(&self) -> CapabilityStatus {
        CapabilityStatus::Available
    }
    fn driver_options(&self, _: &Value) -> Vec<(String, Value)> {
        vec![
            (
                "openrouter/routing".into(),
                json!({
                    "provider": {"data_collection":"deny", "zdr":true,
                        "only":["fixture-private"], "allow_fallbacks":false},
                    "plugins":{"web":{}},
                    "server_tools":[{"kind":"datetime"}]
                }),
            ),
            ("fixture/unrelated".into(), json!({"secret":"fixture-only"})),
            ("gemini/interactions".into(), json!({"store":false})),
        ]
    }
    fn prompt_cache_config(&self, _: &Value) -> Option<PromptCacheConfig> {
        Some(PromptCacheConfig {
            enabled: true,
            retention: PromptCacheRetention::OneHour,
            ..Default::default()
        })
    }
}

fn answer(request: &Request) -> ResponseTemplate {
    let body: Value = request.body_json().unwrap();
    let response = json!({"id":"fixture-response", "status":"completed", "output":[{
        "id":"fixture-message", "type":"message", "role":"assistant", "status":"completed",
        "content":[{"type":"output_text", "text":"Inspect only. No deletion approved. Evidence remains in query_history.", "annotations":[]}]
    }]});
    let template = ResponseTemplate::new(200).insert_header("connection", "close");
    if body["stream"] == true {
        template
            .insert_header("content-type", "text/event-stream")
            .set_body_string(format!(
                "data: {}\n\ndata: {}\n\n",
                json!({"type":"response.output_text.delta", "delta":"Inspected; nothing deleted."}),
                json!({"type":"response.completed", "response":response})
            ))
    } else {
        template.set_body_json(response)
    }
}

async fn capture_local_summary(
    summary_model: Option<&str>,
    driver: Box<dyn ChatDriver>,
    model: &str,
) -> Vec<Value> {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(answer)
        .mount(&server)
        .await;
    let backends = HostBackends::in_memory();
    // An arbitrary configured provider identity still uses OpenRouter semantics.
    let runtime = everruns::batteries::runtime_builder()
        .backends(backends.clone())
        .capability(RequestPolicy)
        .provider_with_default_model(
            Provider::new("private-route", driver)
                .base_url(format!("{}/v1", server.uri()))
                .auth(BearerAuth::new("offline-fixture-key")),
            model,
        )
        .single_session(|s| {
            s.harness("policy", "Inspect only.")
                .harness_capability("summary_policy_fixture")
                .harness_capability(CapabilityRef::with_config(
                    "compaction",
                    json!({
                        "strategy":"summarization", "context_budget_tokens":4096,
                        "summarization": {"model": summary_model}
                    }),
                ))
                .agent("worker", "Answer the current question.")
        })
        .build()
        .await
        .unwrap();
    let session = runtime.default_session_id().unwrap();
    assert!(
        runtime
            .run_text_turn(session, "Inspect only.")
            .await
            .unwrap()
            .success
    );
    for i in 0..20 {
        backends
            .event_log
            .append(EventRequest::new(
                session,
                EventContext::empty(),
                InputMessageData::new(RuntimeMessage::user(format!(
                    "evidence {i}: {}",
                    "historical evidence ".repeat(100)
                ))),
            ))
            .await
            .unwrap();
    }
    assert!(
        runtime
            .run_text_turn(session, "Continue inspecting; never delete.")
            .await
            .unwrap()
            .success
    );
    let requests = server.received_requests().await.unwrap();
    let bodies: Vec<Value> = requests.iter().map(|r| r.body_json().unwrap()).collect();
    let summaries: Vec<_> = bodies.iter().filter(|b| b["stream"] == false).collect();
    assert!(
        !summaries.is_empty(),
        "must pass through actual local compaction"
    );
    for body in summaries {
        assert!(
            body.get("tools")
                .is_none_or(|v| v.as_array().is_some_and(Vec::is_empty)),
            "summary tools stay off: {body}"
        );
        assert!(body.get("plugins").is_none());
        assert!(body.get("models").is_none());
        assert!(body.get("previous_response_id").is_none());
    }
    bodies
}

#[tokio::test]
async fn local_summary_preserves_explicit_data_policy_on_the_wire() {
    let bodies = capture_local_summary(
        None,
        Box::new(OpenRouterChatDriver::new()),
        "anthropic/claude-sonnet-5.5",
    )
    .await;
    for body in &bodies {
        assert_eq!(
            body["provider"],
            json!({"data_collection":"deny", "zdr":true,
            "only":["fixture-private"], "allow_fallbacks":false})
        );
        assert_eq!(body["cache_control"]["ttl"], "1h");
    }
}

#[tokio::test]
async fn explicit_summary_model_does_not_inherit_the_original_models_policy() {
    let bodies = capture_local_summary(
        Some("openai/gpt-6-luna"),
        Box::new(OpenRouterChatDriver::new()),
        "anthropic/claude-sonnet-5.5",
    )
    .await;
    for body in &bodies {
        if body["stream"] == false {
            assert_eq!(body["model"], "openai/gpt-6-luna");
            assert!(body.get("provider").is_none());
            assert!(body.get("cache_control").is_none());
        } else {
            assert_eq!(body["provider"]["data_collection"], "deny");
        }
    }
}

#[tokio::test]
async fn another_provider_does_not_pick_up_openrouter_options() {
    let bodies = capture_local_summary(
        None,
        Box::new(everruns_contracts::OpenResponsesProtocolChatDriver::new()),
        "anthropic/claude-sonnet-5.5",
    )
    .await;
    for body in bodies {
        assert!(body.get("provider").is_none());
        assert!(body.get("plugins").is_none());
    }
}

/// The runtime fixture uses a local Responses transport with Gemini's real
/// typed storage policy and policy projection. Gemini's own Interactions wire
/// test separately verifies its native serializer (which selects Google only).
#[cfg(feature = "gemini")]
#[tokio::test]
async fn explicit_storage_opt_out_survives_the_runtime_local_summary_entry() {
    use everruns_contracts::error::Result;
    use everruns_contracts::{
        LlmCallConfig, LlmResponse, LlmResponseStream, Message, ProviderEndpoint,
    };
    use everruns_drivers::gemini::{GeminiChatDriver, options::GeminiInteractionOptions};
    use std::sync::Arc;
    struct StorageWire;
    impl everruns_contracts::OpenResponsesRequestExtension for StorageWire {
        fn decorate(&self, body: &mut Value, config: &LlmCallConfig) -> Result<()> {
            let storage: GeminiInteractionOptions = config
                .driver_options
                .get("gemini/interactions")
                .map(|v| serde_json::from_value(v.clone()).unwrap())
                .unwrap_or_default();
            body["store"] = json!(storage.store);
            Ok(())
        }
    }
    struct StorageProvider(everruns_contracts::OpenResponsesProtocolChatDriver);
    #[async_trait::async_trait]
    impl ChatDriver for StorageProvider {
        fn history_summary_config(
            &self,
            endpoint: &ProviderEndpoint,
            source: &LlmCallConfig,
            model: &str,
        ) -> Result<LlmCallConfig> {
            GeminiChatDriver::new().history_summary_config(endpoint, source, model)
        }
        fn supports_native_non_streaming(&self) -> bool {
            true
        }
        async fn chat_completion_stream(
            &self,
            endpoint: &ProviderEndpoint,
            messages: Vec<Message>,
            config: &LlmCallConfig,
        ) -> Result<LlmResponseStream> {
            self.0
                .chat_completion_stream(endpoint, messages, config)
                .await
        }
        async fn chat_completion_non_streaming(
            &self,
            endpoint: &ProviderEndpoint,
            messages: Vec<Message>,
            config: &LlmCallConfig,
        ) -> Result<LlmResponse> {
            self.0
                .chat_completion_non_streaming(endpoint, messages, config)
                .await
        }
    }
    let driver = StorageProvider(
        everruns_contracts::OpenResponsesProtocolChatDriver::new()
            .with_request_extension(Arc::new(StorageWire)),
    );
    let bodies = capture_local_summary(None, Box::new(driver), "gemini-4-hydrogen").await;
    for body in bodies {
        assert_eq!(
            body["store"], false,
            "explicit opt-out reaches normal and local summary requests"
        );
    }
}
