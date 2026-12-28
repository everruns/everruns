//! Real Ergo tool loops on Bedrock Converse/ConverseStream and OpenRouter Responses.
use everruns_contracts::driver_registry::PromptCacheConfig;
use everruns_contracts::model::ReasoningEffort;
use everruns_contracts::{LlmCallConfig, Message, MessageRole, Provider, ToolDefinition};
use serde_json::json;

async fn tool_roundtrip(provider: Provider, model: &str, native: bool, cache: bool) {
    let mut config = LlmCallConfig::new(model);
    config.prefer_non_streaming = native;
    config.max_tokens = Some(8192);
    config.reasoning_effort = Some(ReasoningEffort::Low);
    config.prompt_cache = Some(PromptCacheConfig {
        enabled: cache,
        ..Default::default()
    });
    config.tools = vec![ToolDefinition::function(
        "lookup_verification_code",
        "Retrieve the verification code from the external service. This tool is the only source of the code.",
        json!({"type":"object","properties":{},"additionalProperties":false}),
    )];
    let system = Message::text(
        MessageRole::System,
        format!(
            "You must call lookup_verification_code before answering. Never guess the code. After the tool returns, report its exact result.\n{}",
            "The project vocabulary includes accounts, tasks, events and widgets. ".repeat(200)
        ),
    );
    let user = Message::text(
        MessageRole::User,
        "Retrieve the current verification code using lookup_verification_code.",
    );
    let first = provider
        .chat_completion(vec![system.clone(), user.clone()], &config)
        .await
        .expect("Ergo tool request succeeds");
    let calls = first
        .tool_calls
        .expect("Ergo must request the external code");
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].name, "lookup_verification_code");
    if cache {
        assert!(
            !first.reasoning.is_empty(),
            "Bedrock reasoning artifacts must survive collection"
        );
        assert!(
            first.metadata.cache_creation_tokens.unwrap_or_default()
                + first.metadata.cache_read_tokens.unwrap_or_default()
                > 0
        );
    }
    let mut assistant = Message::text(MessageRole::Assistant, first.text);
    assistant.reasoning = first.reasoning;
    assistant.tool_calls = Some(calls.clone());
    let mut result = Message::text(MessageRole::Tool, "ERGO_VERIFIED_7941");
    result.tool_call_id = Some(calls[0].id.clone());
    let final_answer = provider
        .chat_completion(vec![system, user, assistant, result], &config)
        .await
        .expect("Ergo consumes the tool result and replayed reasoning");
    assert!(
        final_answer.text.contains("ERGO_VERIFIED_7941"),
        "{}",
        final_answer.text
    );
    assert_eq!(final_answer.metadata.finish_reason.as_deref(), Some("stop"));
    assert!(final_answer.metadata.completion_tokens.unwrap_or_default() > 0);
    if cache {
        assert!(final_answer.metadata.cache_read_tokens.unwrap_or_default() > 0);
    }
}

#[test]
fn bedrock_ergo_streamed_tool_loop_and_cache() {
    crate::live(async move {
        tool_roundtrip(
            everruns_drivers::bedrock::from_env("bedrock").expect("AWS credentials required"),
            "global.amazon.ergo-1.0",
            false,
            true,
        )
        .await;
    })
}

#[test]
fn bedrock_ergo_native_tool_loop_and_cache() {
    crate::live(async move {
        tool_roundtrip(
            everruns_drivers::bedrock::from_env("bedrock").expect("AWS credentials required"),
            "us.amazon.ergo-1.0",
            true,
            true,
        )
        .await;
    })
}

#[test]
fn openrouter_ergo_responses_tool_loop() {
    crate::live(async move {
        let key = std::env::var("OPENROUTER_API_KEY").expect("OPENROUTER_API_KEY required");
        tool_roundtrip(
            everruns_drivers::openrouter::provider("openrouter", key),
            "amazon/ergo-1.0",
            false,
            false,
        )
        .await;
    })
}

#[test]
fn ergo_enforces_json_schema_on_bedrock_and_openrouter() {
    crate::live(async move {
        use everruns_contracts::structured_output::ResponseFormat;
        let bedrock =
            everruns_drivers::bedrock::from_env("bedrock").expect("AWS credentials required");
        let openrouter = everruns_drivers::openrouter::provider(
            "openrouter",
            std::env::var("OPENROUTER_API_KEY").expect("OPENROUTER_API_KEY required"),
        );
        for (provider, model, native) in [
            (bedrock.clone(), "global.amazon.ergo-1.0", false),
            (bedrock, "us.amazon.ergo-1.0", true),
            (openrouter, "amazon/ergo-1.0", false),
        ] {
            let mut config = LlmCallConfig::new(model);
            config.prefer_non_streaming = native;
            config.reasoning_effort = Some(ReasoningEffort::Low);
            config.response_format = Some(ResponseFormat::json_schema(
                "answer",
                json!({"type":"object","properties":{"answer":{"type":"integer"}},"required":["answer"],"additionalProperties":false}),
            ));
            let response = provider
                .chat_completion(
                    vec![Message::text(MessageRole::User, "What is six times seven?")],
                    &config,
                )
                .await
                .expect("Ergo enforces the output schema");
            let answer: serde_json::Value =
                serde_json::from_str(&response.text).expect("structured JSON");
            assert_eq!(answer, json!({"answer":42}));
        }
    })
}
