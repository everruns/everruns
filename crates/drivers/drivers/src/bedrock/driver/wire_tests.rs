//! ConverseStream wire tests: a response cut off at `max_tokens`, or carrying
//! tool input that does not parse, never hands a partial call to execution and
//! never substitutes `{}` for input the model did not finish.

use aws_sdk_bedrockruntime::Client;
use aws_sdk_bedrockruntime::config::{
    BehaviorVersion, Builder as BedrockConfigBuilder, Credentials, Region,
};
use aws_smithy_types::event_stream::{Header, HeaderValue, Message as Frame};
use everruns_contracts::driver_registry::{
    LlmCallConfig, LlmCompletionMetadata, LlmStreamEvent, Message, MessageRole,
};
use everruns_contracts::tool_types::ToolCall;
use futures::StreamExt;
use serde_json::{Value, json};

use super::{BedrockAuth, BedrockChatDriver};

fn event(kind: &'static str, payload: Value) -> Vec<u8> {
    let frame = Frame::new(serde_json::to_vec(&payload).unwrap())
        .add_header(Header::new(
            ":message-type",
            HeaderValue::String("event".into()),
        ))
        .add_header(Header::new(":event-type", HeaderValue::String(kind.into())))
        .add_header(Header::new(
            ":content-type",
            HeaderValue::String("application/json".into()),
        ));
    let mut bytes = Vec::new();
    aws_smithy_eventstream::frame::write_message_to(&frame, &mut bytes).unwrap();
    bytes
}

fn tool_start(index: u32, id: &str, name: &str) -> Vec<u8> {
    event(
        "contentBlockStart",
        json!({"contentBlockIndex": index, "start": {"toolUse": {"toolUseId": id, "name": name}}}),
    )
}

fn tool_input(index: u32, input: &str) -> Vec<u8> {
    event(
        "contentBlockDelta",
        json!({"contentBlockIndex": index, "delta": {"toolUse": {"input": input}}}),
    )
}

fn block_stop(index: u32) -> Vec<u8> {
    event("contentBlockStop", json!({"contentBlockIndex": index}))
}

fn message_stop(reason: &str) -> Vec<u8> {
    event("messageStop", json!({"stopReason": reason}))
}

/// Replay one ConverseStream body through the real driver and collect the
/// last tool-call set it handed on and the completion metadata.
async fn stream(frames: Vec<Vec<u8>>) -> (Vec<ToolCall>, LlmCompletionMetadata) {
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let server = MockServer::builder().start().await;
    Mock::given(method("POST"))
        .and(path("/model/model/converse-stream"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "application/vnd.amazon.eventstream")
                .set_body_bytes(frames.concat()),
        )
        .expect(1)
        .mount(&server)
        .await;
    let client = Client::from_conf(
        BedrockConfigBuilder::new()
            .behavior_version(BehaviorVersion::latest())
            .region(Region::new("us-east-1"))
            .credentials_provider(Credentials::new("a", "s", None, None, "test"))
            .endpoint_url(server.uri())
            .build(),
    );
    let provider = everruns_contracts::Provider::new("bedrock", BedrockChatDriver::new())
        .auth(BedrockAuth { client });
    let mut events = provider
        .chat_completion_stream(
            vec![Message::text(MessageRole::User, "write the files")],
            &LlmCallConfig::new("model"),
        )
        .await
        .unwrap();
    let (mut calls, mut done) = (Vec::new(), None);
    while let Some(event) = events.next().await {
        match event.unwrap() {
            LlmStreamEvent::ToolCalls(set) => calls = set,
            LlmStreamEvent::Done(metadata) => done = Some(*metadata),
            _ => {}
        }
    }
    (calls, done.expect("stream ends with Done"))
}

/// `max_tokens` lands while the second call is still streaming its input. The
/// first call closed its block and runs; the cut one is dropped and counted,
/// never run (it used to run as `{}`, or fail the whole stream on bad JSON).
#[tokio::test]
async fn max_tokens_drops_the_cut_call_and_keeps_the_closed_one() {
    let (calls, metadata) = stream(vec![
        tool_start(0, "t1", "read_file"),
        tool_input(0, r#"{"path":"a.txt"}"#),
        block_stop(0),
        tool_start(1, "t2", "write_file"),
        tool_input(1, r#"{"path":"b.txt","content":"lor"#),
        message_stop("max_tokens"),
    ])
    .await;
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert_eq!(calls[0].id, "t1");
    assert_eq!(calls[0].arguments, json!({"path": "a.txt"}));
    assert_eq!(metadata.finish_reason.as_deref(), Some("length"));
    assert_eq!(
        metadata.provider_finish_reason.as_deref(),
        Some("max_tokens")
    );
    assert_eq!(metadata.tool_calls_dropped, 1);
    assert_eq!(metadata.tool_calls_truncated_executed, 1);
}

/// A call cut off before any input arrived used to run as `{}`.
#[tokio::test]
async fn max_tokens_before_any_input_drops_the_call() {
    let (calls, metadata) = stream(vec![
        tool_start(0, "t1", "write_file"),
        message_stop("max_tokens"),
    ])
    .await;
    assert!(calls.is_empty(), "{calls:?}");
    assert_eq!(metadata.finish_reason.as_deref(), Some("length"));
    assert_eq!(metadata.tool_calls_dropped, 1);
    assert_eq!(metadata.tool_calls_truncated_executed, 0);
}

/// A `tool_use` stop runs its calls; input that does not parse withholds that
/// call (counted) instead of failing the stream, and a call with no input is
/// an ordinary no-argument call.
#[tokio::test]
async fn tool_use_stop_withholds_only_unparseable_input() {
    let (calls, metadata) = stream(vec![
        tool_start(0, "t1", "list"),
        block_stop(0),
        tool_start(1, "t2", "bash"),
        tool_input(1, r#"{"command":"ls"#),
        block_stop(1),
        message_stop("tool_use"),
    ])
    .await;
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert_eq!(calls[0].id, "t1");
    assert_eq!(calls[0].arguments, json!({}));
    assert_eq!(metadata.finish_reason.as_deref(), Some("tool_calls"));
    assert_eq!(metadata.tool_calls_dropped, 1);
    assert_eq!(metadata.tool_calls_truncated_executed, 0);
}

/// One real SDK request/response per transport: Ergo effort, cache placement,
/// reasoning replay and disjoint usage must agree on both paths.
#[tokio::test]
async fn ergo_wire_preserves_reasoning_tools_cache_and_limits_on_both_transports() {
    use everruns_contracts::ToolDefinition;
    use everruns_contracts::driver_registry::PromptCacheConfig;
    use everruns_contracts::model::ReasoningEffort;
    use everruns_contracts::reasoning::{ReasoningContentPart, ReasoningText};
    use wiremock::{
        Mock, MockServer, ResponseTemplate,
        matchers::{method, path},
    };
    let encrypted = "b3BhcXVlLWVyZ28="; // synthetic opaque-ergo bytes
    let frames = [
        event(
            "contentBlockDelta",
            json!({"contentBlockIndex":0,"delta":{"reasoningContent":{"redactedContent":encrypted}}}),
        ),
        block_stop(0),
        tool_start(1, "call-ergo", "lookup"),
        tool_input(1, r#"{"id":7}"#),
        block_stop(1),
        message_stop("tool_use"),
        event(
            "metadata",
            json!({"usage":{"inputTokens":10,"outputTokens":20,"totalTokens":160,"cacheReadInputTokens":100,"cacheWriteInputTokens":30},"metrics":{"latencyMs":1}}),
        ),
    ];
    let whole = json!({
        "output":{"message":{"role":"assistant","content":[
            {"reasoningContent":{"redactedContent":encrypted}},
            {"toolUse":{"toolUseId":"call-ergo","name":"lookup","input":{"id":7}}}
        ]}},"stopReason":"tool_use",
        "usage":{"inputTokens":10,"outputTokens":20,"totalTokens":160,"cacheReadInputTokens":100,"cacheWriteInputTokens":30},"metrics":{"latencyMs":1}
    });
    for native in [false, true] {
        let server = MockServer::start().await;
        let suffix = if native {
            "converse"
        } else {
            "converse-stream"
        };
        let response = if native {
            ResponseTemplate::new(200).set_body_json(&whole)
        } else {
            ResponseTemplate::new(200)
                .insert_header("content-type", "application/vnd.amazon.eventstream")
                .set_body_bytes(frames.concat())
        };
        Mock::given(method("POST"))
            .and(path(format!("/model/global.amazon.ergo-1.0/{suffix}")))
            .respond_with(response)
            .expect(1)
            .mount(&server)
            .await;
        let client = Client::from_conf(
            BedrockConfigBuilder::new()
                .behavior_version(BehaviorVersion::latest())
                .region(Region::new("us-east-1"))
                .credentials_provider(Credentials::new("a", "s", None, None, "test"))
                .endpoint_url(server.uri())
                .build(),
        );
        let provider = everruns_contracts::Provider::new("bedrock", BedrockChatDriver::new())
            .auth(BedrockAuth { client });
        let mut config = LlmCallConfig::new("global.amazon.ergo-1.0");
        config.prefer_non_streaming = native;
        config.reasoning_effort = Some(ReasoningEffort::Xhigh);
        let schema = json!({"type":"object","properties":{"answer":{"type":"integer"}},"required":["answer"],"additionalProperties":false});
        config.response_format = Some(
            everruns_contracts::structured_output::ResponseFormat::json_schema(
                "answer",
                schema.clone(),
            ),
        );
        config.temperature = Some(0.7);
        config.prompt_cache = Some(PromptCacheConfig {
            enabled: true,
            ..Default::default()
        });
        config.tools = vec![ToolDefinition::function(
            "lookup",
            "Look up a value",
            json!({"type":"object","properties":{"id":{"type":"integer"}},"required":["id"]}),
        )];
        let mut prior = Message::text(MessageRole::Assistant, "Earlier answer");
        prior.reasoning = vec![
            ReasoningContentPart::opaque("bedrock")
                .with_encrypted(encrypted)
                .with_text(ReasoningText::Redacted),
        ];
        let mut stream = provider
            .chat_completion_stream(
                vec![
                    Message::text(MessageRole::System, "System"),
                    prior,
                    Message::text(MessageRole::User, "Look up 7"),
                ],
                &config,
            )
            .await
            .unwrap();
        let (mut parts, mut calls, mut metadata, mut text) =
            (Vec::new(), Vec::new(), None, String::new());
        while let Some(event) = stream.next().await {
            match event.unwrap() {
                LlmStreamEvent::ReasoningItem(part) => parts.push(part),
                LlmStreamEvent::TextDelta(delta) => text.push_str(&delta),
                LlmStreamEvent::ToolCalls(value) => calls = value,
                LlmStreamEvent::Done(value) => metadata = Some(value),
                _ => {}
            }
        }
        assert!(text.is_empty());
        assert_eq!(parts.len(), 1);
        assert_eq!(parts[0].encrypted.as_deref(), Some(encrypted));
        assert_eq!(parts[0].text, Some(ReasoningText::Redacted));
        assert_eq!(calls[0].arguments, json!({"id":7}));
        let metadata = metadata.unwrap();
        assert_eq!(
            (
                metadata.prompt_tokens,
                metadata.completion_tokens,
                metadata.cache_read_tokens,
                metadata.cache_creation_tokens,
                metadata.total_tokens
            ),
            (Some(10), Some(20), Some(100), Some(30), Some(160))
        );
        let requests = server.received_requests().await.unwrap();
        let body: Value = serde_json::from_slice(&requests[0].body).unwrap();
        assert_eq!(
            body["outputConfig"],
            json!({"effort":"xhigh","textFormat":{"type":"json_schema","structure":{"jsonSchema":{"name":"answer","schema":schema.to_string()}}}})
        );
        assert_eq!(body["inferenceConfig"], json!({"maxTokens":8192}));
        assert_eq!(
            body["system"],
            json!([{"text":"System"},{"cachePoint":{"type":"default"}}])
        );
        assert_eq!(body["toolConfig"]["tools"].as_array().unwrap().len(), 1);
        assert!(!body["toolConfig"].to_string().contains("cachePoint"));
        assert_eq!(
            body["messages"][0]["content"][0],
            json!({"reasoningContent":{"redactedContent":encrypted}})
        );
        assert!(!body["messages"].to_string().contains("cachePoint"));
    }
}
