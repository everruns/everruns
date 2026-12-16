//! Tests for the OpenResponses protocol: recovering a rejected request by
//! retrying once with a repaired body.

use serde_json::json;

use crate::driver_registry::{ChatDriver, LlmCallConfig, Message, MessageContent, MessageRole};
use crate::llm_retry::LlmRetryConfig;

use super::*;

#[tokio::test]
async fn rejected_stateful_continuation_replays_repaired_transcript_once() {
    use crate::tool_types::ToolCall;
    use futures::StreamExt;
    use serde_json::json;
    use wiremock::matchers::{body_partial_json, method};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let server = MockServer::builder().start().await;
    Mock::given(method("POST"))
        .and(body_partial_json(json!({
            "previous_response_id": "resp_tool_turn"
        })))
        .respond_with(ResponseTemplate::new(400).set_body_json(json!({
            "error": {
                "type": "invalid_request_error",
                "message": "referenced response not found or expired"
            }
        })))
        .expect(1)
        .mount(&server)
        .await;
    let completed = r#"data: {"type":"response.completed","response":{"id":"resp_recovered","status":"completed","model":"gpt-5.4","output":[],"usage":{"input_tokens":4,"output_tokens":1,"total_tokens":5}}}

"#;
    Mock::given(method("POST"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(completed),
        )
        .expect(1)
        .mount(&server)
        .await;

    let endpoint = crate::runtime_provider::RuntimeProvider::new(
        "stateful-test",
        OpenResponsesProtocolChatDriver::new(),
    )
    .base_url(format!("{}/v1", server.uri()))
    .auth(crate::runtime_provider::BearerAuth::new("test-key"));
    let driver = OpenResponsesProtocolChatDriver::new()
        .with_stateful_responses(true)
        .with_retry_config(LlmRetryConfig::no_retry());
    let messages = vec![
        Message::text(MessageRole::User, "inspect the project"),
        Message {
            role: MessageRole::Assistant,
            content: MessageContent::Text(String::new()),
            tool_calls: Some(vec![ToolCall {
                id: "call_1".to_string(),
                name: "read_file".to_string(),
                arguments: json!({"path": "Cargo.toml"}),
            }]),
            tool_call_id: None,
            tool_result_status: None,
            phase: None,
            reasoning: Vec::new(),
            configuration_update: None,
            tool_changes: None,
            native_tool_calls: Vec::new(),
        },
        Message {
            role: MessageRole::Tool,
            content: MessageContent::Text("[package]".to_string()),
            tool_calls: None,
            tool_call_id: Some("call_1".to_string()),
            tool_result_status: None,
            phase: None,
            reasoning: Vec::new(),
            configuration_update: None,
            tool_changes: None,
            native_tool_calls: Vec::new(),
        },
    ];
    let config = LlmCallConfig {
        model: "gpt-5.4".to_string(),
        reasoning_effort: Some(crate::model::ReasoningEffort::High),
        previous_response_id: Some("resp_tool_turn".to_string()),
        ..Default::default()
    };

    let mut stream = driver
        .chat_completion_stream(endpoint.endpoint(), messages, &config)
        .await
        .expect("continuation should recover");
    while let Some(event) = stream.next().await {
        event.expect("valid recovered event");
    }

    let requests = server.received_requests().await.expect("requests");
    assert_eq!(requests.len(), 2);
    let first: serde_json::Value = requests[0].body_json().expect("first body");
    let second: serde_json::Value = requests[1].body_json().expect("second body");
    assert_eq!(first["previous_response_id"], "resp_tool_turn");
    assert!(
        first.get("include").is_none(),
        "stateful continuations must not request encrypted reasoning: {first}"
    );
    assert!(second.get("previous_response_id").is_none());
    assert_eq!(
        second["include"],
        json!(["reasoning.encrypted_content"]),
        "stateless recovery must request replayable reasoning: {second}"
    );
    let replay = second["input"].as_array().expect("replay input");
    assert!(replay.iter().any(|item| item["type"] == "function_call"));
    assert!(
        replay
            .iter()
            .any(|item| item["type"] == "function_call_output")
    );
}

/// A provider that no longer honours replayed reasoning (OpenRouter's
/// "reasoning encrypted_content has expired", OpenAI's
/// `invalid_encrypted_content`) rejects the whole request. The driver retries
/// once with the opaque reasoning dropped, so a resumed conversation keeps
/// going instead of failing every turn.
#[tokio::test]
async fn expired_reasoning_replay_retries_once_without_reasoning() {
    use futures::StreamExt;
    use wiremock::matchers::{body_string_contains, method};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let server = MockServer::builder().start().await;
    Mock::given(method("POST"))
        .and(body_string_contains("stale_reasoning_token"))
        .respond_with(ResponseTemplate::new(400).set_body_json(json!({
            "error": {
                "code": 400,
                "message": "reasoning encrypted_content has expired"
            }
        })))
        .expect(1)
        .mount(&server)
        .await;
    let completed = r#"data: {"type":"response.completed","response":{"id":"resp_recovered","status":"completed","model":"gpt-5.4","output":[],"usage":{"input_tokens":4,"output_tokens":1,"total_tokens":5}}}

"#;
    Mock::given(method("POST"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(completed),
        )
        .expect(1)
        .mount(&server)
        .await;

    let endpoint = crate::runtime_provider::RuntimeProvider::new(
        "stateless-test",
        OpenResponsesProtocolChatDriver::new(),
    )
    .base_url(format!("{}/v1", server.uri()))
    .auth(crate::runtime_provider::BearerAuth::new("test-key"));
    let driver =
        OpenResponsesProtocolChatDriver::new().with_retry_config(LlmRetryConfig::no_retry());
    let messages = vec![
        Message::text(MessageRole::User, "think about this"),
        Message {
            configuration_update: None,
            tool_changes: None,
            native_tool_calls: Vec::new(),
            role: MessageRole::Assistant,
            content: MessageContent::Text("Thought about it.".to_string()),
            tool_calls: None,
            tool_call_id: None,
            tool_result_status: None,
            phase: None,
            reasoning: vec![
                crate::reasoning::ReasoningContentPart::opaque("openai")
                    .with_item_id("rs_stale")
                    .with_encrypted("stale_reasoning_token"),
            ],
        },
        Message::text(MessageRole::User, "and now?"),
    ];
    let config = LlmCallConfig {
        model: "gpt-5.4".to_string(),
        reasoning_effort: Some(crate::model::ReasoningEffort::High),
        ..Default::default()
    };

    let mut stream = driver
        .chat_completion_stream(endpoint.endpoint(), messages, &config)
        .await
        .expect("expired reasoning should recover");
    while let Some(event) = stream.next().await {
        event.expect("valid recovered event");
    }

    let requests = server.received_requests().await.expect("requests");
    assert_eq!(requests.len(), 2);
    let first: serde_json::Value = requests[0].body_json().expect("first body");
    let second: serde_json::Value = requests[1].body_json().expect("second body");
    let has_reasoning = |body: &serde_json::Value| {
        body["input"]
            .as_array()
            .expect("input")
            .iter()
            .any(|item| item["type"] == "reasoning")
    };
    assert!(
        has_reasoning(&first),
        "first attempt replays reasoning: {first}"
    );
    assert!(
        !has_reasoning(&second),
        "recovery must drop the expired reasoning: {second}"
    );
    let input = second["input"].as_array().expect("input");
    assert_eq!(
        input.len(),
        3,
        "the rest of the transcript survives: {second}"
    );
    assert_eq!(input[1]["role"], "assistant");
}
