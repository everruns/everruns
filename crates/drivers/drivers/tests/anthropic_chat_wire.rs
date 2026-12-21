#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]
// Golden-event wire tests for the Anthropic streaming driver (EVE-672).
//
// These pin the exact `LlmStreamEvent` sequence the Anthropic driver emits for
// captured Messages-API SSE responses (text, extended thinking, and a
// fragmented tool_use). They give the shared streaming refactor a golden
// contract to preserve: the conversion internals may change, but these fixtures
// must still produce the same events.
//
// Anthropic frames each SSE event with an `event:` type line and a `data:` JSON
// line, and reports disjoint token buckets (input tokens are already
// cache-exclusive), so `prompt_tokens` passes through unchanged.

// Every mock answers with `Connection: close`. The drivers share one process-wide
// HTTP client, and wiremock recycles a dropped server's port to the next test, so a
// pooled keep-alive connection driven by another test's runtime could otherwise
// serve this test and fail mid-stream (see anthropic_computer_toolset_wire.rs).

use everruns_contracts::driver_registry::{
    CacheDiagnosticsConfig, LlmCallConfig, LlmCompletionMetadata, LlmResponseStream,
    LlmStreamEvent, Message, MessageRole, PromptCacheConfig, PromptCacheRetention,
    PromptCacheStrategy,
};
use everruns_contracts::model::ReasoningEffort;
use everruns_contracts::tool_types::{ToolCall, ToolDefinition};
use everruns_contracts::{Provider, StaticHeaderAuth};
use everruns_drivers::anthropic::AnthropicChatDriver;
use futures::StreamExt;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn config(model: &str) -> LlmCallConfig {
    LlmCallConfig::new(model)
}

#[derive(Debug, PartialEq)]
enum Golden {
    Text(String),
    Thinking(String),
    /// One completed reasoning block: its text paired with the signature that
    /// signs *that* block.
    ReasoningItem {
        text: Option<String>,
        signature: Option<String>,
        redacted: bool,
    },
    ToolCall {
        name: String,
        args: String,
    },
    Done {
        total: Option<u32>,
        prompt: Option<u32>,
        completion: Option<u32>,
        cache_read: Option<u32>,
        cache_creation: Option<u32>,
        finish: Option<String>,
    },
    Error(String),
}

fn golden(event: LlmStreamEvent) -> Golden {
    match event {
        LlmStreamEvent::TextDelta(t) => Golden::Text(t),
        LlmStreamEvent::ReasoningDelta { delta, .. } => Golden::Thinking(delta),
        LlmStreamEvent::ReasoningItem(item) => Golden::ReasoningItem {
            text: match &item.text {
                Some(everruns_contracts::reasoning::ReasoningText::Plain { text }) => {
                    Some(text.clone())
                }
                _ => None,
            },
            signature: item.signature.clone(),
            redacted: matches!(
                item.text,
                Some(everruns_contracts::reasoning::ReasoningText::Redacted)
            ),
        },
        LlmStreamEvent::ToolCalls(calls) => {
            let tc = &calls[0];
            Golden::ToolCall {
                name: tc.name.clone(),
                args: tc.arguments.to_string(),
            }
        }
        LlmStreamEvent::Done(meta) => {
            let LlmCompletionMetadata {
                total_tokens,
                prompt_tokens,
                completion_tokens,
                cache_read_tokens,
                cache_creation_tokens,
                finish_reason,
                ..
            } = *meta;
            Golden::Done {
                total: total_tokens,
                prompt: prompt_tokens,
                completion: completion_tokens,
                cache_read: cache_read_tokens,
                cache_creation: cache_creation_tokens,
                finish: finish_reason,
            }
        }
        LlmStreamEvent::Error(e) => Golden::Error(e.to_string()),
        other => panic!("unexpected event variant in golden capture: {other:?}"),
    }
}

/// Drain a stream into its golden-event sequence, dropping the empty text
/// deltas the driver emits as internal filler between meaningful events.
async fn drain_golden(mut stream: LlmResponseStream) -> Vec<Golden> {
    let mut out = Vec::new();
    while let Some(item) = stream.next().await {
        let g = golden(item.expect("stream item should not be a transport error"));
        if matches!(&g, Golden::Text(t) if t.is_empty()) {
            continue;
        }
        out.push(g);
    }
    out
}

/// Frame an Anthropic SSE event: `event: <type>` + `data: <json>` + blank line.
fn sse_event(event: &str, data: &str) -> String {
    format!("event: {event}\ndata: {data}\n\n")
}

async fn mount_sse(server: &MockServer, body: String) {
    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("connection", "close")
                .set_body_raw(body, "text/event-stream"),
        )
        .mount(server)
        .await;
}

fn driver(server: &MockServer) -> Provider {
    Provider::new("anthropic-test", AnthropicChatDriver::new())
        .base_url(format!("{}/v1/messages", server.uri()))
        .auth(StaticHeaderAuth::new("x-api-key", "test-key"))
}

#[tokio::test]
async fn provider_reported_model_is_distinct_and_optional() {
    for reported in [Some("claude-opus-4-5-20251101"), None] {
        let server = MockServer::start().await;
        let mut start = serde_json::json!({
            "type": "message_start",
            "message": {"id": "msg_model", "usage": {"input_tokens": 1}}
        });
        if let Some(model) = reported {
            start["message"]["model"] = serde_json::json!(model);
        }
        let body = [
            sse_event("message_start", &start.to_string()),
            sse_event(
                "message_delta",
                r#"{"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":1}}"#,
            ),
            sse_event("message_stop", r#"{"type":"message_stop"}"#),
        ]
        .concat();
        mount_sse(&server, body).await;

        let response = driver(&server)
            .chat_completion(
                vec![Message::text(MessageRole::User, "hi")],
                &config("claude-sonnet-latest"),
            )
            .await
            .expect("completion should succeed");

        assert_eq!(
            response.metadata.model.as_deref(),
            Some("claude-sonnet-latest")
        );
        assert_eq!(response.metadata.response_model.as_deref(), reported);
    }
}

/// Fast mode: a turn asking for `fast` (or OpenAI's `priority` alias) sends
/// `speed: "fast"` only on models whose profile offers it, and the speed
/// Anthropic reports in `usage.speed` comes back as the served tier that
/// prices the call at the fast rate.
#[tokio::test]
async fn fast_mode_is_sent_where_offered_and_reported_as_served_tier() {
    for (model, requested, sent, served) in [
        ("claude-opus-5-5", Some("fast"), Some("fast"), Some("fast")),
        (
            "claude-fable-5-2",
            Some("priority"),
            Some("fast"),
            Some("fast"),
        ),
        (
            "claude-mythos-5-2[1m]",
            Some("fast"),
            Some("fast"),
            Some("fast"),
        ),
        ("claude-opus-5-5", Some("default"), None, None),
        ("claude-opus-5-5", None, None, None),
        // No fast mode on the Claude API, or only behind a beta flag: never sent.
        ("claude-opus-5-6", Some("fast"), None, None),
        ("claude-sonnet-5-6", Some("fast"), None, None),
        ("claude-sonnet-5-5", Some("fast"), None, None),
        ("claude-opus-4-8", Some("fast"), None, None),
    ] {
        let server = MockServer::start().await;
        let usage_speed = served.unwrap_or("standard");
        let body = [
            sse_event(
                "message_start",
                &format!(
                    r#"{{"type":"message_start","message":{{"id":"msg_fast","usage":{{"input_tokens":3,"speed":"{usage_speed}"}}}}}}"#
                ),
            ),
            sse_event(
                "message_delta",
                &format!(
                    r#"{{"type":"message_delta","delta":{{"stop_reason":"end_turn"}},"usage":{{"output_tokens":2,"speed":"{usage_speed}"}}}}"#
                ),
            ),
            sse_event("message_stop", r#"{"type":"message_stop"}"#),
        ]
        .concat();
        mount_sse(&server, body).await;

        let mut call = config(model);
        call.speed = requested.map(str::to_owned);
        let response = driver(&server)
            .chat_completion(vec![Message::text(MessageRole::User, "hi")], &call)
            .await
            .expect("completion should succeed");

        let case = format!("{model} {requested:?}");
        let requests = server.received_requests().await.unwrap();
        let sent_body: serde_json::Value = serde_json::from_slice(&requests[0].body).unwrap();
        assert_eq!(sent_body["speed"].as_str(), sent, "{case}");
        assert_eq!(response.metadata.service_tier.as_deref(), served, "{case}");
    }
}

/// Text streaming: `message_start` carries input/cache usage, two text deltas
/// stream, and `message_delta` + `message_stop` close with output tokens. The
/// golden output is the two text deltas plus a `Done` with disjoint buckets
/// (Anthropic reports input tokens already excluding cache reads).
#[tokio::test]
async fn text_stream_golden_events() {
    let server = MockServer::start().await;
    let body = [
        sse_event(
            "message_start",
            r#"{"type":"message_start","message":{"id":"msg_1","model":"claude","usage":{"input_tokens":10,"cache_read_input_tokens":4,"cache_creation_input_tokens":2}}}"#,
        ),
        sse_event(
            "content_block_start",
            r#"{"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}"#,
        ),
        sse_event(
            "content_block_delta",
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Hello"}}"#,
        ),
        sse_event(
            "content_block_delta",
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":", world"}}"#,
        ),
        sse_event(
            "content_block_stop",
            r#"{"type":"content_block_stop","index":0}"#,
        ),
        sse_event(
            "message_delta",
            r#"{"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":5}}"#,
        ),
        sse_event("message_stop", r#"{"type":"message_stop"}"#),
    ]
    .concat();
    mount_sse(&server, body).await;

    let stream = driver(&server)
        .chat_completion_stream(
            vec![Message::text(MessageRole::User, "hi")],
            &config("claude-opus-4-5"),
        )
        .await
        .expect("stream should start");

    assert_eq!(
        drain_golden(stream).await,
        vec![
            Golden::Text("Hello".into()),
            Golden::Text(", world".into()),
            Golden::Done {
                total: Some(15),  // input(10) + output(5)
                prompt: Some(10), // disjoint: input passes through
                completion: Some(5),
                cache_read: Some(4),
                cache_creation: Some(2),
                finish: Some("stop".into()),
            },
        ]
    );
}

/// Extended-thinking streaming: a thinking block emits `thinking_delta`s and a
/// terminal `signature_delta`, followed by a text block. The golden output
/// pins the thinking deltas, the signature, and the visible text.
#[tokio::test]
async fn thinking_stream_golden_events() {
    let server = MockServer::start().await;
    let body = [
        sse_event(
            "message_start",
            r#"{"type":"message_start","message":{"id":"msg_2","usage":{"input_tokens":8}}}"#,
        ),
        sse_event(
            "content_block_start",
            r#"{"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":""}}"#,
        ),
        sse_event(
            "content_block_delta",
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"Let me think"}}"#,
        ),
        sse_event(
            "content_block_delta",
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"sig-abc"}}"#,
        ),
        sse_event(
            "content_block_stop",
            r#"{"type":"content_block_stop","index":0}"#,
        ),
        sse_event(
            "content_block_start",
            r#"{"type":"content_block_start","index":1,"content_block":{"type":"text","text":""}}"#,
        ),
        sse_event(
            "content_block_delta",
            r#"{"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"Answer"}}"#,
        ),
        sse_event(
            "content_block_stop",
            r#"{"type":"content_block_stop","index":1}"#,
        ),
        sse_event(
            "message_delta",
            r#"{"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":7}}"#,
        ),
        sse_event("message_stop", r#"{"type":"message_stop"}"#),
    ]
    .concat();
    mount_sse(&server, body).await;

    let stream = driver(&server)
        .chat_completion_stream(
            vec![Message::text(MessageRole::User, "think")],
            &config("claude-opus-4-5"),
        )
        .await
        .expect("stream should start");

    assert_eq!(
        drain_golden(stream).await,
        vec![
            Golden::Thinking("Let me think".into()),
            Golden::ReasoningItem {
                text: Some("Let me think".into()),
                signature: Some("sig-abc".into()),
                redacted: false,
            },
            Golden::Text("Answer".into()),
            Golden::Done {
                total: Some(15),
                prompt: Some(8),
                completion: Some(7),
                cache_read: None,
                cache_creation: None,
                finish: Some("stop".into()),
            },
        ]
    );
}

/// Tool-use streaming: a `tool_use` content block whose input JSON arrives
/// fragmented via `input_json_delta`, finalized at `content_block_stop`, then a
/// `message_delta` with `stop_reason: "tool_use"` emits the `ToolCalls` event.
#[tokio::test]
async fn fragmented_tool_use_golden_events() {
    let server = MockServer::start().await;
    let body = [
        sse_event(
            "message_start",
            r#"{"type":"message_start","message":{"id":"msg_3","usage":{"input_tokens":12}}}"#,
        ),
        sse_event(
            "content_block_start",
            r#"{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_1","name":"get_weather"}}"#,
        ),
        sse_event(
            "content_block_delta",
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"city\":"}}"#,
        ),
        sse_event(
            "content_block_delta",
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"\"Paris\"}"}}"#,
        ),
        sse_event(
            "content_block_stop",
            r#"{"type":"content_block_stop","index":0}"#,
        ),
        sse_event(
            "message_delta",
            r#"{"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":9}}"#,
        ),
        sse_event("message_stop", r#"{"type":"message_stop"}"#),
    ]
    .concat();
    mount_sse(&server, body).await;

    let stream = driver(&server)
        .chat_completion_stream(
            vec![Message::text(MessageRole::User, "weather?")],
            &config("claude-opus-4-5"),
        )
        .await
        .expect("stream should start");

    assert_eq!(
        drain_golden(stream).await,
        vec![
            Golden::ToolCall {
                name: "get_weather".into(),
                args: r#"{"city":"Paris"}"#.into(),
            },
            Golden::Done {
                total: Some(21),
                prompt: Some(12),
                completion: Some(9),
                cache_read: None,
                cache_creation: None,
                finish: Some("tool_calls".into()),
            },
        ]
    );
}

/// A response that hits `max_tokens` while (or after) writing a `tool_use`
/// block never runs the call. The discard is reported with the raw stop
/// reason, whether the block was still open or already closed; a `tool_use`
/// stop drops nothing.
#[tokio::test]
async fn truncated_tool_use_reports_dropped_calls_with_raw_stop_reason() {
    for (stop, close_block, dropped, finish) in [
        ("max_tokens", false, 1, "length"),
        ("max_tokens", true, 1, "length"),
        ("tool_use", true, 0, "tool_calls"),
    ] {
        let server = MockServer::start().await;
        let mut body = vec![
            sse_event(
                "message_start",
                r#"{"type":"message_start","message":{"id":"msg_cut","usage":{"input_tokens":3}}}"#,
            ),
            sse_event(
                "content_block_start",
                r#"{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_1","name":"write_file"}}"#,
            ),
            sse_event(
                "content_block_delta",
                r#"{"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"path\":\"a\"}"}}"#,
            ),
        ];
        if close_block {
            body.push(sse_event(
                "content_block_stop",
                r#"{"type":"content_block_stop","index":0}"#,
            ));
        }
        body.push(sse_event(
            "message_delta",
            &format!(
                r#"{{"type":"message_delta","delta":{{"stop_reason":"{stop}"}},"usage":{{"output_tokens":4}}}}"#
            ),
        ));
        body.push(sse_event("message_stop", r#"{"type":"message_stop"}"#));
        mount_sse(&server, body.concat()).await;

        let response = driver(&server)
            .chat_completion(
                vec![Message::text(MessageRole::User, "write")],
                &config("claude-opus-4-5"),
            )
            .await
            .expect("completion should succeed");

        let label = format!("{stop} close={close_block}");
        assert_eq!(response.metadata.tool_calls_dropped, dropped, "{label}");
        assert_eq!(
            response.metadata.provider_finish_reason.as_deref(),
            Some(stop),
            "{label}"
        );
        assert_eq!(
            response.metadata.finish_reason.as_deref(),
            Some(finish),
            "{label}"
        );
        assert_eq!(response.metadata.completion_tokens, Some(4), "{label}");
        assert_eq!(response.tool_calls.is_some(), dropped == 0, "{label}");
    }
}

#[tokio::test]
async fn hosted_tool_search_content_is_captured_verbatim_in_stream_order() {
    let server = MockServer::start().await;
    let events = [
        (
            "message_start",
            r#"{"type":"message_start","message":{"id":"msg_search","usage":{"input_tokens":12}}}"#,
        ),
        (
            "content_block_start",
            r#"{"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":""}}"#,
        ),
        (
            "content_block_delta",
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"first"}}"#,
        ),
        (
            "content_block_delta",
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"sig-1"}}"#,
        ),
        (
            "content_block_stop",
            r#"{"type":"content_block_stop","index":0}"#,
        ),
        (
            "content_block_start",
            r#"{"type":"content_block_start","index":1,"content_block":{"type":"server_tool_use","id":"srv_1","name":"tool_search_tool_bm25","input":{}}}"#,
        ),
        (
            "content_block_delta",
            r#"{"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"{\"query\":\"weather\"}"}}"#,
        ),
        (
            "content_block_stop",
            r#"{"type":"content_block_stop","index":1}"#,
        ),
        (
            "content_block_start",
            r#"{"type":"content_block_start","index":2,"content_block":{"type":"tool_search_tool_result","tool_use_id":"srv_1","content":{"type":"tool_search_tool_result_error","error_code":"too_many_requests"}}}"#,
        ),
        (
            "content_block_stop",
            r#"{"type":"content_block_stop","index":2}"#,
        ),
        (
            "content_block_start",
            r#"{"type":"content_block_start","index":3,"content_block":{"type":"thinking","thinking":""}}"#,
        ),
        (
            "content_block_delta",
            r#"{"type":"content_block_delta","index":3,"delta":{"type":"thinking_delta","thinking":"second"}}"#,
        ),
        (
            "content_block_delta",
            r#"{"type":"content_block_delta","index":3,"delta":{"type":"signature_delta","signature":"sig-2"}}"#,
        ),
        (
            "content_block_stop",
            r#"{"type":"content_block_stop","index":3}"#,
        ),
        (
            "content_block_start",
            r#"{"type":"content_block_start","index":4,"content_block":{"type":"text","text":""}}"#,
        ),
        (
            "content_block_delta",
            r#"{"type":"content_block_delta","index":4,"delta":{"type":"text_delta","text":"Calling the selected tool."}}"#,
        ),
        (
            "content_block_stop",
            r#"{"type":"content_block_stop","index":4}"#,
        ),
        (
            "content_block_start",
            r#"{"type":"content_block_start","index":5,"content_block":{"type":"tool_use","id":"toolu_1","name":"get_weather","input":{}}}"#,
        ),
        (
            "content_block_delta",
            r#"{"type":"content_block_delta","index":5,"delta":{"type":"input_json_delta","partial_json":"{\"city\":\"Paris\"}"}}"#,
        ),
        (
            "content_block_stop",
            r#"{"type":"content_block_stop","index":5}"#,
        ),
        (
            "message_delta",
            r#"{"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":9}}"#,
        ),
        ("message_stop", r#"{"type":"message_stop"}"#),
    ];
    mount_sse(
        &server,
        events
            .into_iter()
            .map(|(event, data)| sse_event(event, data))
            .collect(),
    )
    .await;

    let mut stream = driver(&server)
        .chat_completion_stream(
            vec![Message::text(MessageRole::User, "weather?")],
            &config("claude-opus-5"),
        )
        .await
        .expect("stream should start");
    let mut metadata = None;
    while let Some(item) = stream.next().await {
        if let LlmStreamEvent::Done(done) = item.expect("stream event should succeed") {
            metadata = Some(*done);
        }
    }

    assert_eq!(
        metadata
            .expect("stream should finish")
            .provider_opaque_content
            .expect("Anthropic content should be retained")
            .content,
        serde_json::json!([
            {"type":"thinking","thinking":"first","signature":"sig-1"},
            {"type":"server_tool_use","id":"srv_1","name":"tool_search_tool_bm25","input":{"query":"weather"}},
            {"type":"tool_search_tool_result","tool_use_id":"srv_1","content":{"type":"tool_search_tool_result_error","error_code":"too_many_requests"}},
            {"type":"thinking","thinking":"second","signature":"sig-2"},
            {"type":"text","text":"Calling the selected tool."},
            {"type":"tool_use","id":"toolu_1","name":"get_weather","input":{"city":"Paris"}}
        ])
    );
}

/// Cache diagnostics (`cache-diagnosis` beta) and caller-supplied headers.
///
/// The request must carry the beta flag, an explicit `diagnostics` object with
/// the previous message id, and the caller's extra headers — with an extra
/// header replacing (not duplicating) a header the driver already set. The
/// response's `diagnostics` payload and message id must land on the completion
/// metadata so the next turn can chain `previous_message_id`.
#[tokio::test]
async fn cache_diagnostics_and_extra_headers_round_trip() {
    let server = MockServer::start().await;
    let body = [
        sse_event(
            "message_start",
            r#"{"type":"message_start","message":{"id":"msg_2","model":"claude","usage":{"input_tokens":10},"diagnostics":{"divergence":{"location":"tools"}}}}"#,
        ),
        sse_event(
            "message_delta",
            r#"{"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":5}}"#,
        ),
        sse_event("message_stop", r#"{"type":"message_stop"}"#),
    ]
    .concat();
    mount_sse(&server, body).await;

    let mut call_config = config("claude-opus-4-5");
    call_config.cache_diagnostics = Some(CacheDiagnosticsConfig {
        enabled: true,
        previous_message_id: Some("msg_1".to_string()),
    });
    call_config.extra_headers = vec![
        ("x-trace-id".to_string(), "trace-42".to_string()),
        ("anthropic-version".to_string(), "2099-01-01".to_string()),
        ("Host".to_string(), "elsewhere.example".to_string()),
    ];

    let mut stream = driver(&server)
        .chat_completion_stream(vec![Message::text(MessageRole::User, "hi")], &call_config)
        .await
        .expect("stream should start");

    let mut metadata = None;
    while let Some(item) = stream.next().await {
        if let LlmStreamEvent::Done(meta) = item.expect("no transport error") {
            metadata = Some(*meta);
        }
    }
    let metadata = metadata.expect("stream should finish with Done");
    assert_eq!(metadata.response_id.as_deref(), Some("msg_2"));
    assert_eq!(
        metadata.cache_diagnostics,
        Some(serde_json::json!({"divergence": {"location": "tools"}}))
    );

    let requests = server.received_requests().await.expect("recorded requests");
    let request = requests.first().expect("one request");

    let beta = request
        .headers
        .get("anthropic-beta")
        .expect("beta header")
        .to_str()
        .unwrap();
    assert!(
        beta.contains("cache-diagnosis-2026-04-07"),
        "beta header should opt into diagnostics, got {beta}"
    );
    assert_eq!(
        request.headers.get("x-trace-id").unwrap().to_str().unwrap(),
        "trace-42"
    );
    // An extra header overrides the driver's own value exactly once.
    let versions: Vec<_> = request
        .headers
        .get_all("anthropic-version")
        .iter()
        .map(|value| value.to_str().unwrap())
        .collect();
    assert_eq!(versions, vec!["2099-01-01"]);
    // Connection-level headers are never taken from the caller.
    assert_ne!(
        request.headers.get("host").unwrap().to_str().unwrap(),
        "elsewhere.example"
    );

    let sent: serde_json::Value = serde_json::from_slice(&request.body).expect("json body");
    assert_eq!(sent["diagnostics"]["previous_message_id"], "msg_1");
}

/// Opting in without a prior message must send `previous_message_id: null`
/// rather than omitting the field — that is how a first turn opts in.
#[tokio::test]
async fn cache_diagnostics_first_turn_sends_explicit_null() {
    let server = MockServer::start().await;
    mount_sse(
        &server,
        sse_event("message_stop", r#"{"type":"message_stop"}"#),
    )
    .await;

    let mut call_config = config("claude-opus-4-5");
    call_config.cache_diagnostics = Some(CacheDiagnosticsConfig {
        enabled: true,
        previous_message_id: None,
    });

    let stream = driver(&server)
        .chat_completion_stream(vec![Message::text(MessageRole::User, "hi")], &call_config)
        .await
        .expect("stream should start");
    let _ = drain_golden(stream).await;

    let requests = server.received_requests().await.expect("recorded requests");
    let sent: serde_json::Value =
        serde_json::from_slice(&requests.first().expect("one request").body).expect("json body");
    assert!(sent["diagnostics"].is_object());
    assert!(sent["diagnostics"]["previous_message_id"].is_null());
}

/// A request that does not opt in sends no `diagnostics` object and no
/// diagnostics beta flag.
#[tokio::test]
async fn cache_diagnostics_absent_when_not_requested() {
    let server = MockServer::start().await;
    mount_sse(
        &server,
        sse_event("message_stop", r#"{"type":"message_stop"}"#),
    )
    .await;

    let stream = driver(&server)
        .chat_completion_stream(
            vec![Message::text(MessageRole::User, "hi")],
            &config("claude-opus-4-5"),
        )
        .await
        .expect("stream should start");
    let _ = drain_golden(stream).await;

    let requests = server.received_requests().await.expect("recorded requests");
    let request = requests.first().expect("one request");
    let sent: serde_json::Value = serde_json::from_slice(&request.body).expect("json body");
    assert!(sent.get("diagnostics").is_none());
    assert!(
        request
            .headers
            .get("anthropic-beta")
            .is_none_or(|value| !value.to_str().unwrap().contains("cache-diagnosis"))
    );
}

async fn assert_clear_at_tool_loop_wire(model: &str) {
    let server = MockServer::start().await;
    let body = [
        sse_event(
            "message_start",
            r#"{"type":"message_start","message":{"id":"msg_clear","model":"claude-opus-5-5","usage":{"input_tokens":10},"input_transformations":[]}}"#,
        ),
        sse_event(
            "message_delta",
            r#"{"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":1}}"#,
        ),
        sse_event("message_stop", r#"{"type":"message_stop"}"#),
    ]
    .concat();
    mount_sse(&server, body).await;

    let mut facts = Message::text(MessageRole::System, "<facts>turn one</facts>");
    facts.mark_turn_scoped_system();
    let turn_one = vec![
        Message::text(MessageRole::System, "agent prompt"),
        Message::text(MessageRole::User, "task"),
        facts,
    ];
    let stream = driver(&server)
        .chat_completion_stream(turn_one.clone(), &config(model))
        .await
        .expect("first stream should start");
    let _ = drain_golden(stream).await;

    let mut assistant = Message::text(MessageRole::Assistant, "");
    assistant.tool_calls = Some(vec![ToolCall {
        id: "call_1".to_string(),
        name: "read_file".to_string(),
        arguments: serde_json::json!({"path": "/tmp/a"}),
    }]);
    let mut result = Message::text(MessageRole::Tool, "contents");
    result.tool_call_id = Some("call_1".to_string());
    let mut next_facts = Message::text(MessageRole::System, "<facts>turn two</facts>");
    next_facts.mark_turn_scoped_system();
    let mut warning = Message::text(MessageRole::System, "loop warning");
    warning.mark_turn_scoped_system();
    let mut turn_two = turn_one;
    turn_two.extend([assistant, result, next_facts, warning]);
    let stream = driver(&server)
        .chat_completion_stream(turn_two, &config(model))
        .await
        .expect("second stream should start");
    let _ = drain_golden(stream).await;

    let requests = server.received_requests().await.expect("recorded requests");
    // Two deliberate calls, and a reconnect may add more: the transport
    // reissues the request on a transport error, so under CI load this
    // legitimately sees three (EVE-1106; #3753 did this for Gemini).
    // The property under test is about content, not about how many times the
    // transport connected, so take the first and last recorded requests: a
    // replay of either turn carries that turn's body, so whichever one is
    // retried, the pair still spans turn one and turn two.
    assert!(
        requests.len() >= 2,
        "expected at least the two deliberate calls, saw {}",
        requests.len()
    );
    let first_request = requests.first().expect("the first turn's request");
    let second_request = requests.last().expect("the second turn's request");
    let first: serde_json::Value = serde_json::from_slice(&first_request.body).unwrap();
    let second: serde_json::Value = serde_json::from_slice(&second_request.body).unwrap();
    let first_messages = first["messages"].as_array().unwrap();
    let second_messages = second["messages"].as_array().unwrap();
    assert_eq!(
        &second_messages[..first_messages.len()],
        first_messages.as_slice()
    );
    assert_eq!(
        first_messages[1]["clear_at"],
        serde_json::json!("next_user_message")
    );
    assert_eq!(
        second_messages.last().unwrap()["clear_at"],
        serde_json::json!("next_user_message")
    );
    for (request, payload) in [(first_request, &first), (second_request, &second)] {
        let beta = request
            .headers
            .get("anthropic-beta")
            .expect("beta header")
            .to_str()
            .unwrap();
        assert!(beta.contains("mid-conversation-system-clear-at-2026-08-21"));
        assert!(beta.contains("thinking-binding-controls-2026-08-01"));
        if let Some(wire_model) = model.strip_suffix("[1m]") {
            assert!(beta.contains("context-1m-2025-08-07"));
            assert_eq!(payload["model"], wire_model);
        }
        assert_eq!(
            payload["thinking"]["block_binding"]["prefix_mismatch_behavior"],
            "drop_block"
        );
    }
}

#[tokio::test]
async fn clear_at_tool_loop_keeps_the_wire_prefix_append_only() {
    assert_clear_at_tool_loop_wire("claude-opus-5-5").await;
}

#[tokio::test]
async fn dated_1m_models_keep_clear_at_on_the_wire() {
    for model in [
        "claude-opus-5-5-20260101[1m]",
        "claude-fable-5-1-20260901[1m]",
    ] {
        assert_clear_at_tool_loop_wire(model).await;
    }
}
/// Interleaved thinking: two thinking blocks in one response, each signed
/// separately, with a tool call between them.
///
/// This is the shape the interleaved-thinking beta produces, and the beta is
/// enabled whenever budget thinking meets tools — the normal agent
/// configuration. The previous model concatenated both blocks' text into one
/// string and kept only the last signature, producing a block whose signature
/// does not sign its content, which Anthropic rejects. Each block must survive
/// as its own artifact with its own signature.
#[tokio::test]
async fn interleaved_thinking_keeps_each_signature_with_its_own_block() {
    let server = MockServer::start().await;
    let body = [
        sse_event(
            "message_start",
            r#"{"type":"message_start","message":{"id":"msg_i","usage":{"input_tokens":8}}}"#,
        ),
        // First thinking block.
        sse_event(
            "content_block_start",
            r#"{"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":""}}"#,
        ),
        sse_event(
            "content_block_delta",
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"First I check the logs"}}"#,
        ),
        sse_event(
            "content_block_delta",
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"sig-first"}}"#,
        ),
        sse_event(
            "content_block_stop",
            r#"{"type":"content_block_stop","index":0}"#,
        ),
        // Second thinking block, separately signed.
        sse_event(
            "content_block_start",
            r#"{"type":"content_block_start","index":1,"content_block":{"type":"thinking","thinking":""}}"#,
        ),
        sse_event(
            "content_block_delta",
            r#"{"type":"content_block_delta","index":1,"delta":{"type":"thinking_delta","thinking":"Now I read the diff"}}"#,
        ),
        sse_event(
            "content_block_delta",
            r#"{"type":"content_block_delta","index":1,"delta":{"type":"signature_delta","signature":"sig-second"}}"#,
        ),
        sse_event(
            "content_block_stop",
            r#"{"type":"content_block_stop","index":1}"#,
        ),
        sse_event(
            "message_delta",
            r#"{"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":7}}"#,
        ),
        sse_event("message_stop", r#"{"type":"message_stop"}"#),
    ]
    .concat();
    mount_sse(&server, body).await;

    let stream = driver(&server)
        .chat_completion_stream(
            vec![Message::text(MessageRole::User, "think twice")],
            &config("claude-opus-4-5"),
        )
        .await
        .expect("stream should start");

    let events = drain_golden(stream).await;
    let items: Vec<&Golden> = events
        .iter()
        .filter(|g| matches!(g, Golden::ReasoningItem { .. }))
        .collect();

    assert_eq!(
        items,
        vec![
            &Golden::ReasoningItem {
                text: Some("First I check the logs".into()),
                signature: Some("sig-first".into()),
                redacted: false,
            },
            &Golden::ReasoningItem {
                text: Some("Now I read the diff".into()),
                signature: Some("sig-second".into()),
                redacted: false,
            },
        ],
        "each thinking block must keep the signature that signs it; \
         concatenating them and keeping the last signature is what the \
         provider rejects"
    );
}

/// Withheld reasoning (`redacted_thinking`) arrives whole and carries no
/// readable text, but is still a replayable artifact. It was previously
/// unrepresented anywhere in the workspace and silently dropped.
#[tokio::test]
async fn redacted_thinking_survives_as_an_opaque_artifact() {
    let server = MockServer::start().await;
    let body = [
        sse_event(
            "message_start",
            r#"{"type":"message_start","message":{"id":"msg_r","usage":{"input_tokens":4}}}"#,
        ),
        sse_event(
            "content_block_start",
            r#"{"type":"content_block_start","index":0,"content_block":{"type":"redacted_thinking","data":"ENCRYPTED_BLOB"}}"#,
        ),
        sse_event(
            "content_block_stop",
            r#"{"type":"content_block_stop","index":0}"#,
        ),
        sse_event(
            "message_delta",
            r#"{"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":2}}"#,
        ),
        sse_event("message_stop", r#"{"type":"message_stop"}"#),
    ]
    .concat();
    mount_sse(&server, body).await;

    let stream = driver(&server)
        .chat_completion_stream(
            vec![Message::text(MessageRole::User, "hi")],
            &config("claude-opus-4-5"),
        )
        .await
        .expect("stream should start");

    let events = drain_golden(stream).await;
    assert!(
        events.iter().any(|g| matches!(
            g,
            Golden::ReasoningItem {
                redacted: true,
                text: None,
                ..
            }
        )),
        "redacted_thinking must survive as an opaque artifact, got: {events:?}"
    );
}

/// Every effort that asks for reasoning must put a thinking budget on the wire.
///
/// `minimal` is the case this guards. It had no arm in the effort-to-budget
/// mapping and fell through to "no budget", so the request went out with no
/// thinking block at all: selecting the lowest non-zero effort was silently
/// identical to selecting none. A user asking for a little reasoning got none,
/// with nothing logged and nothing failing.
///
/// `none` is the deliberate opposite and must stay absent from the wire.
#[tokio::test]
async fn every_reasoning_effort_sends_a_thinking_budget() {
    for (effort, expected) in [
        (ReasoningEffort::Minimal, Some(1024)),
        (ReasoningEffort::Low, Some(1024)),
        (ReasoningEffort::Medium, Some(4096)),
        (ReasoningEffort::High, Some(16384)),
        (ReasoningEffort::Xhigh, Some(32768)),
        (ReasoningEffort::None, None),
    ] {
        let server = MockServer::start().await;
        mount_sse(
            &server,
            sse_event("message_stop", r#"{"type":"message_stop"}"#),
        )
        .await;

        let mut call_config = config("claude-opus-4-5");
        call_config.reasoning_effort = Some(effort);

        let stream = driver(&server)
            .chat_completion_stream(vec![Message::text(MessageRole::User, "hi")], &call_config)
            .await
            .expect("stream should start");
        let _ = drain_golden(stream).await;

        let requests = server.received_requests().await.expect("recorded requests");
        let sent: serde_json::Value =
            serde_json::from_slice(&requests.first().expect("one request").body)
                .expect("json body");

        match expected {
            Some(budget) => {
                assert_eq!(
                    sent["thinking"]["budget_tokens"].as_u64(),
                    Some(budget),
                    "effort {effort} must request a {budget}-token thinking budget, \
                     sent: {}",
                    sent["thinking"]
                );
                assert_eq!(
                    sent["thinking"]["type"].as_str(),
                    Some("enabled"),
                    "effort {effort} must enable thinking"
                );
            }
            None => assert!(
                sent.get("thinking").is_none_or(serde_json::Value::is_null),
                "effort {effort} means no reasoning, so no thinking block belongs \
                 on the wire, sent: {}",
                sent["thinking"]
            ),
        }
    }
}

/// Asked to, the driver hands back the body it sent, byte for byte the JSON
/// the provider received; not asked, it records nothing.
#[tokio::test]
async fn captured_request_body_is_the_body_on_the_wire() {
    for capture in [true, false] {
        let server = MockServer::start().await;
        let body = [
            sse_event(
                "message_start",
                r#"{"type":"message_start","message":{"id":"msg_c","usage":{"input_tokens":1}}}"#,
            ),
            sse_event(
                "message_delta",
                r#"{"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":1}}"#,
            ),
            sse_event("message_stop", r#"{"type":"message_stop"}"#),
        ]
        .concat();
        mount_sse(&server, body).await;
        let mut config = config("claude-sonnet-latest");
        config.capture_request = capture;

        let response = driver(&server)
            .chat_completion(vec![Message::text(MessageRole::User, "hi")], &config)
            .await
            .expect("completion should succeed");

        let requests = server.received_requests().await.unwrap();
        let sent: serde_json::Value = requests.last().unwrap().body_json().unwrap();
        assert_eq!(sent["messages"][0]["role"], "user");
        assert_eq!(response.metadata.request_body, capture.then_some(sent));
    }
}

/// Send one cached request and return the body on the wire plus the
/// completion metadata. The response reports a cache write split by TTL.
async fn cached_round_trip(
    strategy: PromptCacheStrategy,
    retention: PromptCacheRetention,
) -> (serde_json::Value, LlmCompletionMetadata) {
    let server = MockServer::start().await;
    let body = [
        sse_event(
            "message_start",
            r#"{"type":"message_start","message":{"id":"msg_1","model":"claude","usage":{"input_tokens":10,"cache_creation_input_tokens":300,"cache_creation":{"ephemeral_5m_input_tokens":100,"ephemeral_1h_input_tokens":200}}}}"#,
        ),
        sse_event(
            "message_delta",
            r#"{"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":5}}"#,
        ),
        sse_event("message_stop", r#"{"type":"message_stop"}"#),
    ]
    .concat();
    mount_sse(&server, body).await;

    let mut call_config = config("claude-sonnet-5-5");
    call_config.prompt_cache = Some(PromptCacheConfig {
        enabled: true,
        strategy,
        retention,
        ..Default::default()
    });
    call_config.tools = vec![ToolDefinition::function(
        "lookup",
        "look something up",
        serde_json::json!({"type":"object"}),
    )];
    let messages = vec![
        Message::text(MessageRole::System, "stable instructions"),
        Message::text(MessageRole::User, "first question"),
        Message::text(MessageRole::Assistant, "first answer"),
        Message::text(MessageRole::User, "second question"),
    ];

    let mut stream = driver(&server)
        .chat_completion_stream(messages, &call_config)
        .await
        .expect("stream should start");
    let mut metadata = None;
    while let Some(item) = stream.next().await {
        if let LlmStreamEvent::Done(meta) = item.expect("no transport error") {
            metadata = Some(*meta);
        }
    }
    let requests = server.received_requests().await.expect("recorded requests");
    let sent = serde_json::from_slice(&requests[0].body).expect("json body");
    (sent, metadata.expect("stream should finish with Done"))
}

/// Every `cache_control` object in the request, in wire order.
fn breakpoints(body: &serde_json::Value) -> Vec<serde_json::Value> {
    let mut found = Vec::new();
    for tool in body["tools"].as_array().into_iter().flatten() {
        found.extend(tool.get("cache_control").cloned());
    }
    for block in body["system"].as_array().into_iter().flatten() {
        found.extend(block.get("cache_control").cloned());
    }
    for message in body["messages"].as_array().into_iter().flatten() {
        for block in message["content"].as_array().into_iter().flatten() {
            found.extend(block.get("cache_control").cloned());
        }
    }
    found
}

#[tokio::test]
async fn one_hour_retention_sets_ttl_on_every_breakpoint_and_reports_the_long_writes() {
    let (body, metadata) =
        cached_round_trip(PromptCacheStrategy::Auto, PromptCacheRetention::OneHour).await;
    let marks = breakpoints(&body);
    assert_eq!(marks.len(), 4, "tools, system and two messages: {body}");
    for mark in marks {
        assert_eq!(mark, serde_json::json!({"type":"ephemeral","ttl":"1h"}));
    }
    assert_eq!(metadata.cache_creation_tokens, Some(300));
    assert_eq!(metadata.cache_creation_1h_tokens, Some(200));
}

#[tokio::test]
async fn default_and_short_retentions_keep_the_five_minute_default() {
    for retention in [
        PromptCacheRetention::Default,
        PromptCacheRetention::FiveMinutes,
        PromptCacheRetention::ThirtyMinutes,
    ] {
        let (body, _) = cached_round_trip(PromptCacheStrategy::Auto, retention).await;
        for mark in breakpoints(&body) {
            assert_eq!(
                mark,
                serde_json::json!({"type":"ephemeral"}),
                "{retention:?}"
            );
        }
    }
}

#[tokio::test]
async fn explicit_strategy_caches_tools_and_system_but_not_the_conversation() {
    let (body, _) =
        cached_round_trip(PromptCacheStrategy::Explicit, PromptCacheRetention::Default).await;
    assert!(body["tools"][0]["cache_control"].is_object(), "{body}");
    assert!(body["system"][0]["cache_control"].is_object(), "{body}");
    for message in body["messages"].as_array().unwrap() {
        for block in message["content"].as_array().into_iter().flatten() {
            assert!(block.get("cache_control").is_none(), "{body}");
        }
    }
}
