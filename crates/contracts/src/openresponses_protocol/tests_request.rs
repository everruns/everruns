//! Tests for the OpenResponses protocol: request.

// Open Responses Protocol Driver
//
// Implementation of the Open Responses specification (https://www.openresponses.org/)
// an open-source, vendor-neutral API standard for multi-provider LLM interfaces.
//
// Rate limit handling: On 429 errors, the driver automatically retries with
// exponential backoff, respecting x-ratelimit-reset-* and retry-after headers.
// Retry metadata is included in the response for observability.
//
// The spec is inspired by and interoperable with the OpenAI Responses API, offering:
// - One spec, many providers (OpenAI, Anthropic, Gemini, local models)
// - Agentic loop support with tool calls and state machines
// - Semantic streaming events (not raw text deltas)
// - 40-80% better cache utilization vs Chat Completions API
// - Native stateful conversation support
//
// Specification: https://www.openresponses.org/specification
// GitHub: https://github.com/openresponses/openresponses
//
// The Chat Completions API remains supported for backward compatibility.

use serde_json::json;

use crate::driver_registry::{ChatDriver, LlmCallConfig, Message, MessageContent, MessageRole};

use super::*;

use super::tests_support::*;

#[test]
fn explicit_cache_wire_options_are_model_gated() {
    let mut config = LlmCallConfig {
        model: "gpt-6-astra".to_string(),
        ..Default::default()
    };
    config.prompt_cache = Some(crate::driver_registry::PromptCacheConfig {
        retention: Default::default(),
        enabled: true,
        strategy: crate::driver_registry::PromptCacheStrategy::Explicit,
        ..Default::default()
    });
    let original = json!({"instructions": "Stable policy", "input": [{"role": "user", "content": "Changing question"}]});
    let mut body = original.clone();
    apply_cache_options(&mut body, &config, true, true, config.volatile_suffix_len);
    assert_eq!(
        body["prompt_cache_options"],
        json!({"ttl":"30m","mode":"explicit"})
    );
    assert!(body.get("instructions").is_none());
    assert_eq!(
        body["input"][0]["content"][0],
        json!({"type":"input_text","text":"Stable policy","prompt_cache_breakpoint":{"mode":"explicit"}})
    );
    assert_eq!(body["input"][1], original["input"][0]);
    let mut gateway = original.clone();
    apply_cache_options(
        &mut gateway,
        &config,
        false,
        true,
        config.volatile_suffix_len,
    );
    assert_eq!(gateway, original);
    config.model = "gpt-5.5".into();
    let mut older = original.clone();
    apply_cache_options(&mut older, &config, true, true, config.volatile_suffix_len);
    assert_eq!(older, original);
    config.model = "gpt-5.6-sol".into();
    config.prompt_cache.as_mut().unwrap().strategy =
        crate::driver_registry::PromptCacheStrategy::Auto;
    let mut implicit = original.clone();
    apply_cache_options(
        &mut implicit,
        &config,
        true,
        true,
        config.volatile_suffix_len,
    );
    assert_eq!(implicit["instructions"], original["instructions"]);
    assert_eq!(implicit["prompt_cache_options"]["mode"], "implicit");
}

/// EVE-598: the Responses request serializes `parallel_tool_calls` only when
/// the config sets it, preserving provider defaults when `None`.
#[test]
fn test_request_serializes_parallel_tool_calls() {
    let make = |flag: Option<bool>| ResponsesRequest {
        include: None,
        text: None,
        service_tier: None,
        model: "gpt-5.4".to_string(),
        input: vec![ResponsesInputItem::Message {
            r#type: "message".to_string(),
            role: "user".to_string(),
            content: ResponsesContent::Text("Hello".to_string()),
            phase: None,
        }],
        instructions: None,
        previous_response_id: None,
        temperature: None,
        max_output_tokens: None,
        stream: true,
        tools: None,
        reasoning: None,
        metadata: None,
        prompt_cache_key: None,
        parallel_tool_calls: flag,
    };

    // None → field omitted entirely (provider default preserved).
    let json = serde_json::to_value(make(None)).unwrap();
    assert!(json.get("parallel_tool_calls").is_none());

    // Some(true) → field present and true.
    let json = serde_json::to_value(make(Some(true))).unwrap();
    assert_eq!(json["parallel_tool_calls"], true);

    // Some(false) → field present and false.
    let json = serde_json::to_value(make(Some(false))).unwrap();
    assert_eq!(json["parallel_tool_calls"], false);
}

/// The speed selector serializes as `service_tier` only when set,
/// preserving the provider's default ("auto") routing when `None`.
#[test]
fn test_request_serializes_service_tier() {
    let make = |tier: Option<&str>| ResponsesRequest {
        service_tier: tier.map(str::to_string),
        model: "gpt-5.4".to_string(),
        input: vec![ResponsesInputItem::Message {
            r#type: "message".to_string(),
            role: "user".to_string(),
            content: ResponsesContent::Text("Hello".to_string()),
            phase: None,
        }],
        instructions: None,
        previous_response_id: None,
        temperature: None,
        max_output_tokens: None,
        stream: true,
        tools: None,
        reasoning: None,
        metadata: None,
        prompt_cache_key: None,
        parallel_tool_calls: None,
        text: None,
        include: None,
    };

    let json = serde_json::to_value(make(None)).unwrap();
    assert!(json.get("service_tier").is_none());

    for tier in ["flex", "priority", "fast", "ultrafast"] {
        let json = serde_json::to_value(make(Some(tier))).unwrap();
        assert_eq!(json["service_tier"], tier);
    }
}

/// Verbosity serializes as a nested `text.verbosity` object only when set,
/// preserving the provider's default output length when `None`.
#[test]
fn test_request_serializes_verbosity() {
    let make = |verbosity: Option<&str>| ResponsesRequest {
        include: None,
        service_tier: None,
        text: verbosity.map(|v| ResponsesText {
            verbosity: Some(v.to_string()),
            format: None,
        }),
        model: "gpt-5.6-sol".to_string(),
        input: vec![ResponsesInputItem::Message {
            r#type: "message".to_string(),
            role: "user".to_string(),
            content: ResponsesContent::Text("Hello".to_string()),
            phase: None,
        }],
        instructions: None,
        previous_response_id: None,
        temperature: None,
        max_output_tokens: None,
        stream: true,
        tools: None,
        reasoning: None,
        metadata: None,
        prompt_cache_key: None,
        parallel_tool_calls: None,
    };

    let json = serde_json::to_value(make(None)).unwrap();
    assert!(json.get("text").is_none());

    let json = serde_json::to_value(make(Some("low"))).unwrap();
    assert_eq!(json["text"]["verbosity"], "low");

    let json = serde_json::to_value(make(Some("high"))).unwrap();
    assert_eq!(json["text"]["verbosity"], "high");
}

#[test]
fn responses_file_parts_use_flat_wire_fields() {
    for (source, field) in [
        ("data:text/plain;base64,aGk=", "file_data"),
        ("https://example.com/note.txt", "file_url"),
    ] {
        for role in [MessageRole::User, MessageRole::Tool] {
            let is_tool = role == MessageRole::Tool;
            let mut message = Message::parts(
                role,
                vec![crate::message::LlmContentPart::File {
                    url: source.into(),
                    filename: Some("note.txt".into()),
                }],
            );
            if is_tool {
                message.tool_call_id = Some("call_file".into());
            }
            let wire = serde_json::to_value(OpenResponsesProtocolChatDriver::convert_message(
                &message, false,
            ))
            .unwrap();
            let parts = if is_tool { "output" } else { "content" };
            assert_eq!(
                wire[parts][0],
                json!({"type":"input_file",field:source,"filename":"note.txt"})
            );
        }
    }
}

#[test]
fn responses_compacted_files_use_flat_wire_fields() {
    for (source, field) in [
        ("data:application/pdf;base64,aGk=", "file_data"),
        ("https://example.com/report.pdf", "file_url"),
    ] {
        let compacted = CompactOutputItem::Message {
            role: "user".into(),
            content: CompactContent::Parts(vec![CompactContentPart::InputFile {
                file_data: source.into(),
                filename: Some("report.pdf".into()),
            }]),
        };
        let wire = serde_json::to_value(ResponsesInputItem::from(&compacted)).unwrap();
        assert_eq!(
            wire["content"][0],
            json!({"type":"input_file",field:source,"filename":"report.pdf"})
        );
    }
}

#[test]
fn tool_result_images_reach_function_call_output() {
    // A computer-use screenshot arrives as an image part on the tool message;
    // `function_call_output` must carry it as `input_image`, not drop it.
    let mut msg = Message::parts(
        MessageRole::Tool,
        vec![
            crate::message::LlmContentPart::text(r#"{"status":"ok"}"#),
            crate::message::LlmContentPart::image("data:image/png;base64,iVBORw0KGgo="),
        ],
    );
    msg.tool_call_id = Some("call_shot".to_string());

    let json = serde_json::to_value(OpenResponsesProtocolChatDriver::convert_message(
        &msg, false,
    ))
    .unwrap();
    assert_eq!(
        json,
        json!({
            "type": "function_call_output",
            "call_id": "call_shot",
            "output": [
                {"type": "input_text", "text": "{\"status\":\"ok\"}"},
                {"type": "input_image", "image_url": "data:image/png;base64,iVBORw0KGgo="}
            ]
        })
    );

    // Text-only parts still collapse to the plain string form.
    let mut text_only = Message::parts(
        MessageRole::Tool,
        vec![crate::message::LlmContentPart::text("done")],
    );
    text_only.tool_call_id = Some("call_text".to_string());
    let json = serde_json::to_value(OpenResponsesProtocolChatDriver::convert_message(
        &text_only, false,
    ))
    .unwrap();
    assert_eq!(json["output"], "done");
}

#[test]
fn test_build_input_extracts_system_as_instructions() {
    let messages = vec![
        Message::text(MessageRole::System, "You are a helpful assistant"),
        Message::text(MessageRole::User, "Hello"),
    ];

    let (instructions, input) = OpenResponsesProtocolChatDriver::build_input(&messages, false);

    assert_eq!(
        instructions,
        Some("You are a helpful assistant".to_string())
    );
    assert_eq!(input.len(), 1); // Only user message, system converted to instructions
}

#[test]
fn test_build_input_concatenates_multiple_system_messages() {
    // The agent system prompt plus a later system message (e.g. infinity
    // context's hidden-history notice or compaction's summary) must both
    // survive — the later one must not overwrite the real system prompt.
    let messages = vec![
        Message::text(MessageRole::System, "You are a helpful assistant"),
        Message::text(MessageRole::User, "Hello"),
        Message::text(
            MessageRole::System,
            "[3 earlier messages are not in this context.]",
        ),
    ];

    let (instructions, input) = OpenResponsesProtocolChatDriver::build_input(&messages, false);

    assert_eq!(
        instructions,
        Some(
            "You are a helpful assistant\n\n[3 earlier messages are not in this context.]"
                .to_string()
        )
    );
    assert_eq!(input.len(), 1); // Only the user message remains as input
}

#[test]
fn test_convert_role() {
    assert_eq!(
        OpenResponsesProtocolChatDriver::convert_role(&MessageRole::System),
        "developer"
    );
    assert_eq!(
        OpenResponsesProtocolChatDriver::convert_role(&MessageRole::User),
        "user"
    );
    assert_eq!(
        OpenResponsesProtocolChatDriver::convert_role(&MessageRole::Assistant),
        "assistant"
    );
    assert_eq!(
        OpenResponsesProtocolChatDriver::convert_role(&MessageRole::Tool),
        "tool"
    );
}

#[test]
fn test_build_input_with_tool_calls() {
    use crate::tool_types::ToolCall;

    // Simulate a conversation with tool calls:
    // 1. User asks a question
    // 2. Assistant calls a tool
    // 3. Tool returns result
    let messages = vec![
        Message::text(MessageRole::System, "You are helpful"),
        Message::text(MessageRole::User, "What time is it?"),
        Message {
            role: MessageRole::Assistant,
            content: MessageContent::Text(String::new()),
            tool_calls: Some(vec![ToolCall {
                id: "call_xyz789".to_string(),
                name: "get_current_time".to_string(),
                arguments: json!({"timezone": "UTC"}),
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
            content: MessageContent::Text("2025-01-19T10:30:00Z".to_string()),
            tool_calls: None,
            tool_call_id: Some("call_xyz789".to_string()),
            tool_result_status: None,
            phase: None,
            reasoning: Vec::new(),
            configuration_update: None,
            tool_changes: None,
            native_tool_calls: Vec::new(),
        },
    ];

    let (instructions, input) = OpenResponsesProtocolChatDriver::build_input(&messages, false);

    // System message becomes instructions
    assert_eq!(instructions, Some("You are helpful".to_string()));

    // Should have: user message, function_call, function_call_output
    assert_eq!(input.len(), 3);

    // Verify the function_call is present (second item, since assistant had empty content)
    let json = serde_json::to_value(&input[1]).unwrap();
    assert_eq!(json["type"], "function_call");
    assert_eq!(json["call_id"], "call_xyz789");
    assert_eq!(json["name"], "get_current_time");

    // Verify the function_call_output is present
    let json = serde_json::to_value(&input[2]).unwrap();
    assert_eq!(json["type"], "function_call_output");
    assert_eq!(json["call_id"], "call_xyz789");
    assert_eq!(json["output"], "2025-01-19T10:30:00Z");
}

#[test]
fn test_build_input_with_tool_calls_and_text() {
    use crate::tool_types::ToolCall;

    // Assistant message with both text content and tool calls
    let messages = vec![
        Message::text(MessageRole::User, "What time is it?"),
        Message {
            role: MessageRole::Assistant,
            content: MessageContent::Text("Let me check the time for you.".to_string()),
            tool_calls: Some(vec![ToolCall {
                id: "call_abc".to_string(),
                name: "get_time".to_string(),
                arguments: json!({}),
            }]),
            tool_call_id: None,
            tool_result_status: None,
            phase: None,
            reasoning: Vec::new(),
            configuration_update: None,
            tool_changes: None,
            native_tool_calls: Vec::new(),
        },
    ];

    let (_, input) = OpenResponsesProtocolChatDriver::build_input(&messages, false);

    // Should have: user message, assistant message, function_call
    assert_eq!(input.len(), 3);

    // First is user message
    let json = serde_json::to_value(&input[0]).unwrap();
    assert_eq!(json["role"], "user");

    // Second is assistant message with text
    let json = serde_json::to_value(&input[1]).unwrap();
    assert_eq!(json["role"], "assistant");

    // Third is function_call
    let json = serde_json::to_value(&input[2]).unwrap();
    assert_eq!(json["type"], "function_call");
    assert_eq!(json["call_id"], "call_abc");
}

// ========================================================================
// EVE-488: Stateful Responses continuations must not double-send context.
//
// When `previous_response_id` is set, the OpenAI Responses provider already
// holds the prior transcript server-side. Re-sending it in `input` causes
// double-counting. These tests pin the invariant that the delta-trim helper
// only keeps items strictly after the most recent assistant turn, and
// that the request-building path applies the trim when (and only when) a
// continuation handle is present.
// ========================================================================

/// Issue reproducer: a stateful continuation must not carry the full prior
/// transcript in `input` alongside `previous_response_id`. After trimming,
/// only the new tool result and any fresh user input should remain.
#[test]
fn openresponses_requests_should_not_mix_previous_response_id_with_full_transcript() {
    use crate::tool_types::ToolCall;

    // Simulate a multi-turn transcript: system + user + assistant(tool_call) + tool result.
    // This is the exact shape that gets reconstructed on a follow-up turn when
    // the runtime has a `previous_response_id` from the prior assistant turn.
    let messages = vec![
        Message::text(MessageRole::System, "You are helpful"),
        Message::text(MessageRole::User, "What time is it?"),
        Message {
            role: MessageRole::Assistant,
            content: MessageContent::Text("Let me check.".to_string()),
            tool_calls: Some(vec![ToolCall {
                id: "call_xyz789".to_string(),
                name: "get_current_time".to_string(),
                arguments: json!({"timezone": "UTC"}),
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
            content: MessageContent::Text("2025-01-19T10:30:00Z".to_string()),
            tool_calls: None,
            tool_call_id: Some("call_xyz789".to_string()),
            tool_result_status: None,
            phase: None,
            reasoning: Vec::new(),
            configuration_update: None,
            tool_changes: None,
            native_tool_calls: Vec::new(),
        },
    ];

    // Build the full transcript the same way the driver does.
    let (instructions, full_input) = OpenResponsesProtocolChatDriver::build_input(&messages, false);

    // Without trimming the full transcript leaks user + assistant + function_call
    // + function_call_output — exactly the bug.
    assert!(
        full_input.len() > 1,
        "sanity: full transcript has multi items"
    );

    // The trim performed when `previous_response_id` is present in the request
    // path must drop everything up to and including the last prior-assistant item.
    let delta = compute_delta_input_items(full_input);

    // Only the tool result (function_call_output) should remain.
    assert_eq!(
        delta.len(),
        1,
        "stateful continuation must only send delta items; got {} items",
        delta.len()
    );
    let json = serde_json::to_value(&delta[0]).unwrap();
    assert_eq!(json["type"], "function_call_output");
    assert_eq!(json["call_id"], "call_xyz789");
    assert_eq!(json["output"], "2025-01-19T10:30:00Z");

    // Instructions (system message) are NOT part of `input`; they're still sent
    // separately and that is correct — they don't count toward the invariant.
    assert_eq!(instructions, Some("You are helpful".to_string()));
}

/// Stateless mode (no previous_response_id): all input items are kept.
/// The trim helper is only invoked by the call path when previous_response_id
/// is set; this test pins that the helper produces correct delta output
/// regardless, leaving the fresh user message that follows the assistant turn.
#[test]
fn compute_delta_keeps_tail_after_assistant_message() {
    let items = vec![
        ResponsesInputItem::Message {
            r#type: "message".to_string(),
            role: "user".to_string(),
            content: ResponsesContent::Text("hi".to_string()),
            phase: None,
        },
        ResponsesInputItem::Message {
            r#type: "message".to_string(),
            role: "assistant".to_string(),
            content: ResponsesContent::Text("hello".to_string()),
            phase: None,
        },
        ResponsesInputItem::Message {
            r#type: "message".to_string(),
            role: "user".to_string(),
            content: ResponsesContent::Text("follow up".to_string()),
            phase: None,
        },
    ];
    let trimmed = compute_delta_input_items(items);
    assert_eq!(trimmed.len(), 1);
    let json = serde_json::to_value(&trimmed[0]).unwrap();
    assert_eq!(json["role"], "user");
    assert_eq!(
        json["content"], "follow up",
        "trim keeps the fresh user message that arrived after the assistant turn"
    );
}

/// Stateful continuation with parallel tool calls: every tool output that
/// follows the prior assistant's function_call items is kept. The function_call
/// items themselves belong to server-side state and are dropped.
#[test]
fn compute_delta_keeps_tool_results_after_last_assistant_turn() {
    let items = vec![
        ResponsesInputItem::Message {
            r#type: "message".to_string(),
            role: "user".to_string(),
            content: ResponsesContent::Text("do two things".to_string()),
            phase: None,
        },
        ResponsesInputItem::Message {
            r#type: "message".to_string(),
            role: "assistant".to_string(),
            content: ResponsesContent::Text("ok".to_string()),
            phase: None,
        },
        ResponsesInputItem::FunctionCall {
            r#type: "function_call".to_string(),
            call_id: "call_a".to_string(),
            name: "tool_a".to_string(),
            arguments: "{}".to_string(),
        },
        ResponsesInputItem::FunctionCall {
            r#type: "function_call".to_string(),
            call_id: "call_b".to_string(),
            name: "tool_b".to_string(),
            arguments: "{}".to_string(),
        },
        ResponsesInputItem::FunctionCallOutput {
            r#type: "function_call_output".to_string(),
            call_id: "call_a".to_string(),
            output: "a result".to_string().into(),
        },
        ResponsesInputItem::FunctionCallOutput {
            r#type: "function_call_output".to_string(),
            call_id: "call_b".to_string(),
            output: "b result".to_string().into(),
        },
    ];

    let trimmed = compute_delta_input_items(items);

    // The function_call items live in server-side state. The delta carries
    // only the tool outputs the client produced for them.
    assert_eq!(trimmed.len(), 2);
    for item in &trimmed {
        let json = serde_json::to_value(item).unwrap();
        assert_eq!(json["type"], "function_call_output");
    }
}

/// Defensive: if no prior-assistant item is present (caller passed only fresh
/// user input), all items are kept as delta.
#[test]
fn compute_delta_keeps_all_items_when_no_assistant_turn_present() {
    let items = vec![
        ResponsesInputItem::Message {
            r#type: "message".to_string(),
            role: "user".to_string(),
            content: ResponsesContent::Text("one".to_string()),
            phase: None,
        },
        ResponsesInputItem::Message {
            r#type: "message".to_string(),
            role: "user".to_string(),
            content: ResponsesContent::Text("two".to_string()),
            phase: None,
        },
    ];
    let trimmed = compute_delta_input_items(items);
    assert_eq!(trimmed.len(), 2);
}

/// Reasoning items from a prior assistant turn are also dropped by the trim.
#[test]
fn compute_delta_drops_prior_reasoning_items() {
    let items = vec![
        ResponsesInputItem::Reasoning {
            r#type: "reasoning".to_string(),
            id: "rs_00000001".to_string(),
            encrypted_content: "encrypted-blob".to_string(),
            summary: Vec::new(),
        },
        ResponsesInputItem::Message {
            r#type: "message".to_string(),
            role: "assistant".to_string(),
            content: ResponsesContent::Text("prior".to_string()),
            phase: None,
        },
        ResponsesInputItem::FunctionCallOutput {
            r#type: "function_call_output".to_string(),
            call_id: "call_z".to_string(),
            output: "result".to_string().into(),
        },
    ];
    let trimmed = compute_delta_input_items(items);
    assert_eq!(trimmed.len(), 1);
    let json = serde_json::to_value(&trimmed[0]).unwrap();
    assert_eq!(json["type"], "function_call_output");
}

#[test]
fn finalize_input_skips_trim_when_previous_response_id_is_none() {
    let items = sample_full_transcript_items();
    let original_len = items.len();
    let out = finalize_input_for_request(items, &None);
    assert_eq!(
        out.len(),
        original_len,
        "stateless mode keeps the full transcript so the model has context"
    );
}

#[test]
fn finalize_input_drops_locally_orphaned_tool_output_without_previous_response_id() {
    let items = vec![
        ResponsesInputItem::Message {
            r#type: "message".to_string(),
            role: "user".to_string(),
            content: ResponsesContent::Text("fresh".to_string()),
            phase: None,
        },
        ResponsesInputItem::FunctionCallOutput {
            r#type: "function_call_output".to_string(),
            call_id: "call_trimmed".to_string(),
            output: "result".to_string().into(),
        },
    ];

    let out = finalize_input_for_request(items, &None);

    assert_eq!(out.len(), 1);
    let json = serde_json::to_value(&out[0]).unwrap();
    assert_eq!(json["type"], "message");
}

#[test]
fn finalize_input_keeps_tool_output_with_previous_response_id_even_without_local_call() {
    let items = vec![
        ResponsesInputItem::FunctionCallOutput {
            r#type: "function_call_output".to_string(),
            call_id: "call_server_side".to_string(),
            output: "stateful result".to_string().into(),
        },
        ResponsesInputItem::Message {
            r#type: "message".to_string(),
            role: "user".to_string(),
            content: ResponsesContent::Text("follow-up".to_string()),
            phase: None,
        },
    ];

    let out = finalize_input_for_request(items, &Some("resp_prev_42".to_string()));

    assert_eq!(out.len(), 2);
    let json = serde_json::to_value(&out[0]).unwrap();
    assert_eq!(json["type"], "function_call_output");
    assert_eq!(json["call_id"], "call_server_side");
}

#[test]
fn finalize_input_trims_when_previous_response_id_is_set() {
    let items = sample_full_transcript_items();
    let out = finalize_input_for_request(items, &Some("resp_prev_42".to_string()));
    assert_eq!(
        out.len(),
        1,
        "stateful continuation must drop everything up to and including the prior assistant message"
    );
    let json = serde_json::to_value(&out[0]).unwrap();
    assert_eq!(json["type"], "message");
    assert_eq!(json["role"], "user");
    // Only the post-assistant follow-up survives.
    let txt = json["content"].as_str().unwrap_or("");
    assert_eq!(txt, "follow-up");
}

#[test]
fn finalize_input_allows_empty_input_with_previous_response_id() {
    let out = finalize_input_for_request(vec![], &Some("resp_anything".to_string()));
    assert!(
        out.is_empty(),
        "empty delta is valid — the provider can resume purely from the response id"
    );
}

#[test]
fn finalize_input_drops_dangling_function_call_without_previous_response_id() {
    // The exact incident: an early `read_file` call survived compaction but
    // its tool output was evicted (keep_recent_tool_outputs), leaving a
    // dangling `function_call`.
    let items = vec![
        user_message("fresh"),
        function_call("call_pHJNxIuwzLppFsQK5nJrDOpZ", "read_file"),
    ];

    let out = finalize_input_for_request(items, &None);

    assert_eq!(out.len(), 1);
    assert!(
        unpaired_function_call_ids(&out).is_empty(),
        "the dangling function_call must be dropped"
    );
    let json = serde_json::to_value(&out[0]).unwrap();
    assert_eq!(json["type"], "message");
}

#[test]
fn finalize_input_preserves_paired_function_call_and_output() {
    let items = vec![
        user_message("what time is it?"),
        function_call("call_ok", "get_current_time"),
        function_call_output("call_ok"),
    ];

    let out = finalize_input_for_request(items, &None);

    assert_eq!(out.len(), 3, "an intact call/output pair must survive");
    assert!(unpaired_function_call_ids(&out).is_empty());
}

#[test]
fn finalize_input_compaction_drops_only_the_dangling_old_call() {
    // Post-compaction model view equivalent to keep_recent_tool_outputs = 3:
    // one old call whose output was masked away, followed by three intact
    // recent pairs. Only the dangling old call is dropped; the recent pairs
    // and the surrounding messages are preserved.
    let mut items = vec![
        user_message("long session"),
        function_call("call_old", "read_file"),
    ];
    for i in 0..3 {
        let id = format!("call_recent_{i}");
        items.push(function_call(&id, "tool"));
        items.push(function_call_output(&id));
    }

    let out = finalize_input_for_request(items, &None);

    assert!(
        unpaired_function_call_ids(&out).is_empty(),
        "no dangling function_call may remain after repair"
    );
    assert!(
        !out.iter().any(|item| matches!(
            item,
            ResponsesInputItem::FunctionCall { call_id, .. } if call_id == "call_old"
        )),
        "the old dangling call must be removed"
    );
    // 1 user message + 3 intact recent pairs (6 items) = 7.
    assert_eq!(out.len(), 7);
}

#[test]
fn unpaired_function_call_ids_reports_both_directions() {
    let items = vec![
        function_call("call_no_output", "read_file"), // EVE-597: dangling call
        function_call_output("out_no_call"),          // EVE-519: orphan output
        function_call("paired", "tool"),
        function_call_output("paired"),
    ];

    let mut ids = unpaired_function_call_ids(&items);
    ids.sort();
    assert_eq!(
        ids,
        vec!["call_no_output".to_string(), "out_no_call".to_string()]
    );
}

/// Production 2026-10-16: OpenRouter answered 429 with `Retry-After: 45`.
/// The 45s hint did not fit the 30s retry budget, so the turn failed 282 ms
/// in with "exhausted after 0 retries over 30.0s". A hint that cannot fit the
/// budget must fall back to backoff and still retry.
#[tokio::test]
async fn retry_after_longer_than_budget_still_retries_within_budget() {
    use wiremock::matchers::method;
    use wiremock::{Mock, MockServer, ResponseTemplate};
    let server = MockServer::builder().start().await;
    Mock::given(method("POST"))
        .respond_with(
            ResponseTemplate::new(429)
                .insert_header("retry-after", "45")
                .set_body_string("rate limited upstream"),
        )
        .up_to_n_times(1)
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .respond_with(successful_auth_stream())
        .expect(1)
        .mount(&server)
        .await;
    let provider = crate::runtime_provider::RuntimeProvider::new(
        "retry-after-test",
        OpenResponsesProtocolChatDriver::new(),
    )
    .base_url(format!("{}/v1", server.uri()))
    .auth(RecordingAuth {
        requests: std::sync::Arc::new(std::sync::Mutex::new(Vec::new())),
        fail_on: None,
    });
    // Default 30s budget; millisecond backoff keeps the test fast.
    let retry_config = crate::llm_retry::LlmRetryConfig {
        initial_backoff: std::time::Duration::from_millis(1),
        max_backoff: std::time::Duration::from_millis(1),
        jitter_factor: 0.0,
        ..Default::default()
    };
    assert!(std::time::Duration::from_secs(45) > retry_config.max_retry_elapsed);
    let driver = OpenResponsesProtocolChatDriver::new().with_retry_config(retry_config);
    let stream = driver
        .chat_completion_stream(
            provider.endpoint(),
            vec![Message::text(MessageRole::User, "hi")],
            &auth_test_config(),
        )
        .await
        .expect("a Retry-After beyond the budget must still allow a retry");
    assert_authenticated_stream(stream).await;
    assert_eq!(server.received_requests().await.unwrap().len(), 2);
}

#[test]
fn cache_retention_defaults_to_short_tier() {
    use crate::driver_registry::{PromptCacheConfig, PromptCacheRetention, PromptCacheStrategy};
    for (retention, ttl, anthropic) in [
        (PromptCacheRetention::Default, "30m", None),
        (PromptCacheRetention::FiveMinutes, "30m", None),
        (PromptCacheRetention::ThirtyMinutes, "30m", None),
        (PromptCacheRetention::OneHour, "30m", Some("1h")),
        (PromptCacheRetention::TwelveHours, "12h", Some("1h")),
    ] {
        assert_eq!(retention.anthropic_ttl(), anthropic);
        assert_eq!(
            serde_json::from_value::<PromptCacheRetention>(json!(retention)).unwrap(),
            retention
        );
        for strategy in [PromptCacheStrategy::Auto, PromptCacheStrategy::Explicit] {
            let mut config = LlmCallConfig::new("gpt-6.1-sol");
            config.prompt_cache = Some(PromptCacheConfig {
                enabled: true,
                retention,
                strategy,
                ..Default::default()
            });
            let original = json!({"instructions":"policy", "input":[]});
            let mut body = original.clone();
            apply_cache_options(&mut body, &config, true, true, config.volatile_suffix_len);
            assert_eq!(body["prompt_cache_options"]["ttl"], ttl);
            let mut azure = original.clone();
            apply_cache_options(&mut azure, &config, true, false, config.volatile_suffix_len);
            assert_eq!(azure["prompt_cache_options"]["ttl"], "30m");
            config.prompt_cache.as_mut().unwrap().enabled = false;
            let mut disabled = original.clone();
            apply_cache_options(
                &mut disabled,
                &config,
                true,
                true,
                config.volatile_suffix_len,
            );
            assert_eq!(disabled, original);
        }
    }
}

#[test]
fn unconfigured_cache_defaults_require_native_model_and_endpoint() {
    let original = json!({"instructions":"policy", "input":[]});
    for (model, native, official, expected) in [
        ("gpt-6.1-sol", true, true, true),
        ("gpt-5.6-sol", true, true, true),
        ("gpt-5.5", true, true, false),
        ("gpt-unknown", true, true, false),
        ("gpt-6.1-sol", false, true, false),
        ("gpt-6.1-sol", true, false, false),
    ] {
        let mut body = original.clone();
        apply_cache_options(&mut body, &LlmCallConfig::new(model), native, official, 0);
        if expected {
            assert_eq!(
                body["prompt_cache_options"],
                json!({"ttl":"30m", "mode":"implicit"})
            );
            assert_eq!(body["instructions"], original["instructions"]);
        } else {
            assert_eq!(body, original);
        }
    }
}

/// Auto caches growing history while keeping reusable instructions in input.
#[test]
fn auto_cache_keeps_instructions_cacheable_and_history_implicit() {
    use crate::driver_registry::{PromptCacheConfig, PromptCacheStrategy};
    let original = json!({"instructions":"policy", "input":[{"role":"user","content":"q"}]});
    for model in ["gpt-6.2-sol", "gpt-6.2-astra", "gpt-6.3-astra"] {
        let mut configured = LlmCallConfig::new(model);
        configured.prompt_cache = Some(PromptCacheConfig {
            enabled: true,
            strategy: PromptCacheStrategy::Auto,
            ..Default::default()
        });
        for config in [configured, LlmCallConfig::new(model)] {
            let mut body = original.clone();
            apply_cache_options(&mut body, &config, true, true, config.volatile_suffix_len);
            assert_eq!(body["prompt_cache_options"]["mode"], "implicit", "{model}");
            assert!(body.get("instructions").is_none(), "{model}");
            assert_eq!(
                body["input"][0]["content"][0]["prompt_cache_breakpoint"],
                json!({"mode":"explicit"}),
                "{model}"
            );
            assert!(uses_cacheable_instructions(&config, true, true), "{model}");
        }
    }
    // Models that cache implicitly keep implicit mode under `Auto`.
    let config = LlmCallConfig::new("gpt-6.1-sol");
    let mut body = original.clone();
    apply_cache_options(&mut body, &config, true, true, config.volatile_suffix_len);
    assert_eq!(body["prompt_cache_options"]["mode"], "implicit");
    assert!(!uses_cacheable_instructions(&config, true, true));
    // Gateways get no cache options at all, so nothing moves.
    assert!(!uses_cacheable_instructions(
        &LlmCallConfig::new("gpt-6.2-sol"),
        false,
        true
    ));
}

#[test]
fn auto_explicit_cache_covers_history_and_skips_volatile_facts() {
    let mut config = LlmCallConfig::new("gpt-6.2-sol");
    config.volatile_suffix_len = 1;
    let original = json!({"instructions":"policy", "input":[
        {"role":"user","content":"original task"},
        {"type":"function_call","call_id":"c","name":"read","arguments":"{}"},
        {"type":"function_call_output","call_id":"c","output":"large immutable result"},
        {"role":"user","content":"volatile clock"}
    ]});
    let mut body = original.clone();
    apply_cache_options(&mut body, &config, true, true, config.volatile_suffix_len);
    assert_eq!(
        body["input"][1]["content"][0]["prompt_cache_breakpoint"],
        json!({"mode":"explicit"})
    );
    assert_eq!(
        body["input"][3]["output"][0]["prompt_cache_breakpoint"],
        json!({"mode":"explicit"})
    );
    assert_eq!(body["input"][4], original["input"][3]);
    assert_eq!(body["input"][2], original["input"][1]);

    // Stable-prefix-only remains an intentional, separate choice.
    config.prompt_cache = Some(crate::driver_registry::PromptCacheConfig {
        enabled: true,
        strategy: crate::driver_registry::PromptCacheStrategy::Explicit,
        ..Default::default()
    });
    let mut prefix_only = original.clone();
    apply_cache_options(
        &mut prefix_only,
        &config,
        true,
        true,
        config.volatile_suffix_len,
    );
    assert_eq!(prefix_only["input"][1], original["input"][0]);
    assert_eq!(prefix_only["input"][3], original["input"][2]);
}

#[test]
fn auto_explicit_cache_works_without_instructions() {
    let config = LlmCallConfig::new("gpt-6.2-sol");
    let mut body = json!({"input":[{"role":"user","content":"large input"}]});
    apply_cache_options(&mut body, &config, true, true, config.volatile_suffix_len);
    assert_eq!(
        body["input"][0]["content"][0]["prompt_cache_breakpoint"],
        json!({"mode":"explicit"})
    );
}

#[test]
fn history_breakpoints_are_bounded_and_preserve_opaque_items() {
    let mut config = LlmCallConfig::new("gpt-6.2-sol");
    config.volatile_suffix_len = 1;
    let mut body = json!({"instructions":"policy", "input":[
        {"role":"user","content":"first"},
        {"type":"compaction","encrypted_content":"opaque"},
        {"role":"assistant","content":[{"type":"output_text","text":"answer"}]},
        {"type":"function_call_output","call_id":"a","output":"a"},
        {"type":"function_call_output","call_id":"b","output":"b"},
        {"role":"user","content":[{"type":"input_image","image_url":"image"},{"type":"input_text","text":"next"}]},
        {"role":"user","content":"clock"}
    ]});
    let before = body.clone();
    apply_cache_options(&mut body, &config, true, true, config.volatile_suffix_len);
    assert_eq!(
        body.to_string().matches("prompt_cache_breakpoint").count(),
        3
    );
    assert!(
        body["input"][1]["content"][0]
            .get("prompt_cache_breakpoint")
            .is_none()
    );
    assert!(
        body["input"][4]["output"][0]
            .get("prompt_cache_breakpoint")
            .is_none()
    );
    assert!(
        body["input"][5]["output"][0]
            .get("prompt_cache_breakpoint")
            .is_some()
    );
    assert!(
        body["input"][6]["content"][1]
            .get("prompt_cache_breakpoint")
            .is_some()
    );
    for i in [1, 2, 6] {
        assert_eq!(body["input"][i + 1], before["input"][i]);
    }
    assert_eq!(
        body["input"][6]["content"][0],
        before["input"][5]["content"][0]
    );
}

#[test]
fn volatile_boundary_counts_serialized_items_including_inline_changes() {
    let mut volatile = Message::text(MessageRole::User, "volatile facts");
    volatile.tool_changes = Some(crate::tool_changes::ToolChanges {
        note: Some("new tool instructions".into()),
        ..Default::default()
    });
    let messages = vec![Message::text(MessageRole::User, "stable task"), volatile];
    let mode = Some(super::tool_changes::InlineToolChanges {
        hosted_search: false,
    });
    let (_, input) =
        OpenResponsesProtocolChatDriver::build_input_with_reasoning(&messages, false, mode, None);
    let (_, tail) = OpenResponsesProtocolChatDriver::build_input_with_reasoning(
        &messages[1..],
        false,
        mode,
        None,
    );
    assert_eq!(tail.len(), 2);
    let mut body = json!({"input":input});
    apply_cache_options(
        &mut body,
        &LlmCallConfig::new("gpt-6.2-sol"),
        true,
        true,
        tail.len(),
    );
    assert!(
        body["input"][0]["content"][0]
            .get("prompt_cache_breakpoint")
            .is_some()
    );
    assert_eq!(body["input"][1]["content"], "volatile facts");
    assert_eq!(
        body.to_string().matches("prompt_cache_breakpoint").count(),
        1
    );
}
