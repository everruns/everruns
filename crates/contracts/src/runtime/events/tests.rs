//! Tests moved out of events.rs: tests.

use crate::runtime::typed_id::{EventId, MessageId, SessionId, TurnId};
use chrono::Utc;
use std::collections::HashMap;
use uuid::Uuid;

use super::*;
use crate::runtime::driver_registry::PromptCacheStrategy;
use serde_json::json;

/// Build an assistant message whose reasoning part carries every kind of
/// opaque replay state, plus readable text that must survive.
fn message_with_replay_state() -> RuntimeMessage {
    let mut message = RuntimeMessage::assistant("the answer");
    message.content.push(ContentPart::reasoning(
        crate::reasoning::ReasoningContentPart::opaque("anthropic")
            .with_item_id("rs_abc")
            .with_signature("sig-do-not-publish")
            .with_encrypted("enc-do-not-publish")
            .with_text(crate::reasoning::ReasoningText::Plain {
                text: "visible reasoning".to_string(),
            }),
    ));
    message.content.push(ContentPart::ProviderOpaque(
        crate::ProviderOpaqueContent::new(
            "anthropic",
            json!([{"type": "thinking", "signature": "OPAQUE-SIGNATURE"}]),
        ),
    ));
    message
}

fn generation_metadata() -> LlmGenerationMetadata {
    LlmGenerationMetadata {
        model: "test-model".to_string(),
        provider: Some("anthropic".to_string()),
        response_model: None,
        provider_id: None,
        usage: None,
        duration_ms: None,
        time_to_first_token_ms: None,
        success: true,
        error: None,
        finish_reasons: None,
        response_id: None,
        retry: None,
        compaction: None,
        request_options: None,
        cost_components: Vec::new(),
        provider_finish_reason: None,
        tool_calls_dropped: 0,
        tool_calls_truncated_executed: 0,
        truncation_gate: None,
        tool_changes: None,
    }
}

fn reasoning_part(message: &RuntimeMessage) -> &crate::reasoning::ReasoningContentPart {
    message
        .content
        .iter()
        .find_map(|part| match part {
            ContentPart::Reasoning(r) => Some(r),
            _ => None,
        })
        .expect("reasoning part")
}
fn assert_no_provider_opaque(message: &RuntimeMessage) {
    assert!(
        !message
            .content
            .iter()
            .any(|part| matches!(part, ContentPart::ProviderOpaque(_)))
    );
}

/// The events read path must strip the same replay state the message read
/// path strips, or `GET .../events` republishes what `GET .../messages`
/// withholds (EVE-933).
#[test]
fn into_public_strips_replay_state_from_completed_messages() {
    let data = EventData::OutputMessageCompleted(OutputMessageCompletedData::new(
        message_with_replay_state(),
    ));

    let EventData::OutputMessageCompleted(public) = data.into_public() else {
        panic!("variant must be preserved");
    };
    let part = reasoning_part(&public.message);
    assert_no_provider_opaque(&public.message);

    assert_eq!(part.signature, None, "signature must not be published");
    assert_eq!(
        part.encrypted, None,
        "encrypted payload must not be published"
    );
    assert_eq!(
        part.item_id.as_deref(),
        Some("rs_abc"),
        "the provider id is an identifier, not replay state"
    );
    assert_eq!(
        part.display_text().as_deref(),
        Some("visible reasoning"),
        "readable reasoning is content and must survive"
    );
}

#[test]
fn into_public_strips_replay_state_from_input_and_generation_messages() {
    let EventData::InputMessage(input) =
        EventData::InputMessage(InputMessageData::new(message_with_replay_state())).into_public()
    else {
        panic!("variant must be preserved");
    };
    assert_eq!(reasoning_part(&input.message).signature, None);
    assert_no_provider_opaque(&input.message);
    assert_eq!(reasoning_part(&input.message).encrypted, None);
    assert_eq!(
        reasoning_part(&input.message).display_text().as_deref(),
        Some("visible reasoning")
    );

    // The prompt replayed to the provider carries the same artifacts.
    let generation = LlmGenerationData {
        request_body: None,
        request: None,
        messages: vec![message_with_replay_state()],
        tools: Vec::new(),
        output: LlmGenerationOutput {
            text: Some("the answer".to_string()),
            tool_calls: Vec::new(),
        },
        metadata: generation_metadata(),
    };
    let EventData::LlmGeneration(public) = EventData::LlmGeneration(generation).into_public()
    else {
        panic!("variant must be preserved");
    };
    assert_eq!(reasoning_part(&public.messages[0]).signature, None);
    assert_no_provider_opaque(&public.messages[0]);
    assert_eq!(reasoning_part(&public.messages[0]).encrypted, None);
    assert_eq!(
        reasoning_part(&public.messages[0])
            .display_text()
            .as_deref(),
        Some("visible reasoning")
    );
    assert_eq!(public.output.text.as_deref(), Some("the answer"));
}

/// `needs_public_projection` gates the SSE clone, so a variant it misses is
/// a variant that leaks.
#[test]
fn needs_public_projection_covers_every_message_bearing_variant() {
    assert!(
        EventData::InputMessage(InputMessageData::new(RuntimeMessage::user("hi")))
            .needs_public_projection()
    );
    assert!(
        EventData::OutputMessageCompleted(OutputMessageCompletedData::new(
            RuntimeMessage::assistant("hi")
        ))
        .needs_public_projection()
    );
    assert!(
        EventData::LlmGeneration(LlmGenerationData {
            request_body: None,
            request: None,
            messages: Vec::new(),
            tools: Vec::new(),
            output: LlmGenerationOutput {
                text: None,
                tool_calls: Vec::new(),
            },
            metadata: generation_metadata(),
        })
        .needs_public_projection()
    );
    assert!(
        !EventData::ReasonItem(ReasonItemData {
            turn_id: TurnId::new(),
            provider: "openai".to_string(),
            model: None,
            item_id: "rs_abc".to_string(),
            summary: Vec::new(),
            token_count: None,
        })
        .needs_public_projection(),
        "a message-free variant must not pay for a clone"
    );
}

#[test]
fn test_llm_generation_data_success() {
    let messages = vec![
        RuntimeMessage::user("Hello"),
        RuntimeMessage::assistant("Hi there!"),
    ];
    let tools = vec![ToolDefinitionSummary {
        name: "get_weather".to_string(),
        display_name: None,
        category: None,
        capability_id: None,
        capability_name: None,
        description: "Get weather for a city".to_string(),
    }];
    let tool_calls = vec![ToolCall {
        id: "call_weather".into(),
        name: "get_weather".into(),
        arguments: json!({"city": "Kyiv"}),
    }];
    let data = LlmGenerationData::success(
        messages.clone(),
        tools.clone(),
        Some("Hi there!".to_string()),
        tool_calls.clone(),
        "gpt-5.2".to_string(),
        Some("openai".to_string()),
        Some(TokenUsage {
            input_tokens: 10,
            output_tokens: 5,
            cache_read_tokens: None,
            cache_creation_tokens: None,
            actual_cost_usd: None,
            estimated_cost_usd: None,
            effective_cost_usd: None,
        }),
        Some(100),
        Some(25), // time_to_first_token_ms
    );

    assert_eq!(
        serde_json::to_value(&data.messages).unwrap(),
        serde_json::to_value(messages).unwrap()
    );
    assert_eq!(
        serde_json::to_value(&data.tools).unwrap(),
        serde_json::to_value(tools).unwrap()
    );
    assert_eq!(
        serde_json::to_value(&data.output.tool_calls).unwrap(),
        serde_json::to_value(tool_calls).unwrap()
    );
    assert_eq!(data.output.text.as_deref(), Some("Hi there!"));
    assert_eq!(
        serde_json::to_value(&data.metadata).unwrap(),
        json!({
            "model": "gpt-5.2", "provider": "openai", "success": true,
            "usage": {"input_tokens": 10, "output_tokens": 5},
            "duration_ms": 100, "time_to_first_token_ms": 25, "finish_reasons": ["tool_calls"]
        })
    );
}

#[test]
fn test_llm_generation_data_with_full_metadata() {
    let messages = vec![RuntimeMessage::user("Hello")];
    let data = LlmGenerationData::success_with_metadata(
        messages.clone(),
        vec![],
        Some("Hi!".to_string()),
        vec![],
        "claude-opus-5".to_string(),
        Some("anthropic".to_string()),
        Some(TokenUsage {
            input_tokens: 5,
            output_tokens: 3,
            cache_read_tokens: None,
            cache_creation_tokens: None,
            actual_cost_usd: None,
            estimated_cost_usd: None,
            effective_cost_usd: None,
        }),
        Some(50),
        Some(25), // time_to_first_token_ms
        Some(vec!["end_turn".to_string()]),
        Some("msg_12345".to_string()),
    );

    assert_eq!(
        serde_json::to_value(&data.messages).unwrap(),
        serde_json::to_value(&messages).unwrap()
    );
    assert_eq!(
        serde_json::to_value(&data.metadata).unwrap(),
        json!({
            "model": "claude-opus-5", "provider": "anthropic",
            "usage": {"input_tokens": 5, "output_tokens": 3},
            "duration_ms": 50, "time_to_first_token_ms": 25,
            "success": true, "finish_reasons": ["end_turn"], "response_id": "msg_12345"
        })
    );
    assert_eq!(
        serde_json::to_value(&data.output).unwrap(),
        json!({"text": "Hi!"})
    );
    assert!(data.tools.is_empty());
}

#[test]
fn test_llm_generation_data_failure() {
    let messages = vec![RuntimeMessage::user("Hello")];
    let data = LlmGenerationData::failure(
        messages.clone(),
        vec![],
        "gpt-5.2".to_string(),
        Some("openai".to_string()),
        "Rate limit exceeded".to_string(),
        Some(50),
        None, // time_to_first_token_ms
    );

    assert_eq!(
        serde_json::to_value(&data.messages).unwrap(),
        serde_json::to_value(messages).unwrap()
    );
    assert_eq!(
        serde_json::to_value(&data.metadata).unwrap(),
        json!({
            "model": "gpt-5.2", "provider": "openai", "success": false,
            "error": "Rate limit exceeded", "duration_ms": 50, "finish_reasons": ["error"]
        })
    );
    assert_eq!(serde_json::to_value(&data.output).unwrap(), json!({}));
    assert!(data.tools.is_empty());
}

#[test]
fn test_delta_events_are_ephemeral() {
    let session_id = SessionId::new();
    let turn_id = TurnId::new();

    let voice = VoiceTranscriptData {
        voice_connection_id: "voice_1".into(),
        item_id: Some("item_2".into()),
        response_id: None,
        phase: None,
        delta: "world".into(),
        accumulated: "Hello world".into(),
    };
    let cases: Vec<(EventData, bool)> = vec![
        (
            OutputMessageDeltaData {
                turn_id,
                message_id: MessageId::new(),
                delta: "world".into(),
                accumulated: "Hello world".into(),
                phase: None,
            }
            .into(),
            true,
        ),
        (
            ReasonThinkingDeltaData {
                turn_id,
                delta: "next".into(),
                accumulated: "first next".into(),
            }
            .into(),
            true,
        ),
        (
            ToolOutputDeltaData {
                tool_call_id: "call_123".into(),
                tool_name: "bash".into(),
                delta: "line".into(),
                stream: "stdout".into(),
            }
            .into(),
            true,
        ),
        (EventData::VoiceInputTranscriptDelta(voice.clone()), true),
        (EventData::VoiceOutputTranscriptDelta(voice.clone()), true),
        (
            EventData::VoiceInputTranscriptCompleted(voice.clone()),
            false,
        ),
        (EventData::VoiceOutputTranscriptCompleted(voice), false),
        (
            OutputMessageCompletedData::new(RuntimeMessage::assistant("done")).into(),
            false,
        ),
        (
            LlmGenerationData::success(
                vec![],
                vec![],
                Some("done".into()),
                vec![],
                "model".into(),
                None,
                None,
                None,
                None,
            )
            .into(),
            false,
        ),
    ];
    for (data, expected) in cases {
        let request = EventRequest::new(session_id, EventContext::empty(), data);
        assert_eq!(
            request.is_ephemeral(),
            expected,
            "{} request",
            request.event_type
        );
        let event = request.into_event(EventId::new(), 7);
        assert_eq!(event.is_ephemeral(), expected, "{} event", event.event_type);
    }
}

#[test]
fn test_llm_generation_data_with_request_options() {
    let mut provider_options = HashMap::new();
    provider_options.insert(
        "openai".to_string(),
        json!({ "previous_response_id": true }),
    );

    let data = LlmGenerationData::success(
        vec![RuntimeMessage::user("Hello")],
        vec![],
        Some("Hi".to_string()),
        vec![],
        "gpt-5.4".to_string(),
        Some("openai".to_string()),
        None,
        Some(42),
        Some(12),
    )
    .with_request_options(LlmRequestOptions {
        temperature: Some(0.5),
        max_tokens: Some(256),
        reasoning_effort: Some("high".into()),
        stream: Some(false),
        prompt_cache: Some(LlmPromptCacheInfo {
            enabled: true,
            strategy: PromptCacheStrategy::Auto,
            provider_mode: Some("prompt_cache_key".to_string()),
            retention: None,
        }),
        tool_search: Some(LlmToolSearchInfo {
            enabled: true,
            threshold: 8,
        }),
        provider_options,
        metadata: HashMap::from([("project".into(), "test".into())]),
    });

    let json = serde_json::to_value(&data).unwrap();
    assert_eq!(
        json["metadata"]["request_options"],
        json!({
            "temperature": 0.5, "max_tokens": 256, "reasoning_effort": "high", "stream": false,
            "prompt_cache": {"enabled": true, "strategy": "auto", "provider_mode": "prompt_cache_key"},
            "tool_search": {"enabled": true, "threshold": 8},
            "provider_options": {"openai": {"previous_response_id": true}}, "metadata": {"project": "test"}
        })
    );
    let empty = LlmGenerationData::success(
        vec![],
        vec![],
        None,
        vec![],
        "model".into(),
        None,
        None,
        None,
        None,
    )
    .with_request_options(LlmRequestOptions::default());
    assert!(
        serde_json::to_value(empty).unwrap()["metadata"]
            .get("request_options")
            .is_none()
    );
}

#[test]
fn test_output_message_started_data_without_model() {
    let turn_id = TurnId::from_uuid(Uuid::now_v7());
    let data = OutputMessageStartedData {
        reasoning_state: None,
        turn_id,
        message_id: MessageId::new(),
        model: None,
        iteration: None,
        phase: None,
    };

    // Model should be skipped when None
    let json = serde_json::to_value(&data).unwrap();
    assert!(json.get("model").is_none());
}

#[test]
fn test_output_message_lifecycle_shares_message_id() {
    let turn_id = TurnId::new();
    let message_id = MessageId::from_uuid(Uuid::from_u128(3));
    let next_message_id = MessageId::from_uuid(Uuid::from_u128(4));

    let started = OutputMessageStartedData {
        reasoning_state: None,
        turn_id,
        message_id,
        model: None,
        iteration: Some(1),
        phase: None,
    };
    let next_started = OutputMessageStartedData {
        reasoning_state: None,
        turn_id,
        message_id: next_message_id,
        model: None,
        iteration: Some(2),
        phase: None,
    };
    let delta = OutputMessageDeltaData {
        turn_id,
        message_id,
        delta: "Hello".to_string(),
        accumulated: "Hello".to_string(),
        phase: None,
    };
    let replaced = OutputMessageReplacedData {
        turn_id,
        message_id,
        guardrail_capability_id: "guardrails".to_string(),
        guardrail_id: "example".to_string(),
        reason_code: "blocked".to_string(),
        replacement: "Safe response".to_string(),
    };
    let completed = OutputMessageCompletedData::new(
        RuntimeMessage::assistant("Safe response").with_id(message_id),
    );

    for value in [
        serde_json::to_value(started).unwrap(),
        serde_json::to_value(delta).unwrap(),
        serde_json::to_value(replaced).unwrap(),
    ] {
        assert_eq!(value["message_id"], message_id.to_string());
    }
    let completed = serde_json::to_value(completed).unwrap();
    assert_eq!(completed["message"]["id"], message_id.to_string());
    assert_eq!(
        completed["message"]["content"],
        json!([{"type": "text", "text": "Safe response"}])
    );
    let next = serde_json::to_value(next_started).unwrap();
    assert_eq!(next["message_id"], next_message_id.to_string());
    assert_eq!(next["iteration"], 2);
}

#[test]
fn test_output_message_phase_hint_serde() {
    let turn_id = TurnId::new();
    let message_id = MessageId::new();
    for (phase, wire) in [
        (None, None),
        (Some(ExecutionPhase::Commentary), Some("commentary")),
        (Some(ExecutionPhase::FinalAnswer), Some("final_answer")),
    ] {
        let cases: Vec<(&str, EventData)> = vec![
            (
                "output.message.started",
                OutputMessageStartedData {
                    reasoning_state: None,
                    turn_id,
                    message_id,
                    model: None,
                    iteration: None,
                    phase,
                }
                .into(),
            ),
            (
                "output.message.delta",
                OutputMessageDeltaData {
                    turn_id,
                    message_id,
                    delta: "done".into(),
                    accumulated: "nearly done".into(),
                    phase,
                }
                .into(),
            ),
        ];
        for (kind, data) in cases {
            let json = serde_json::to_value(&data).unwrap();
            assert_eq!(
                json.get("phase"),
                wire.map(serde_json::Value::from).as_ref(),
                "{kind}"
            );
            let decoded = deserialize_event_data(kind, json.clone());
            assert!(!decoded.is_unsupported(), "{kind}");
            assert_eq!(serde_json::to_value(decoded).unwrap(), json);
        }
    }
}

#[test]
fn test_event_deserialize_reason_item_uses_event_type_dispatch() {
    let turn_id = TurnId::from_uuid(Uuid::now_v7());
    let payload = serde_json::json!({
        "id": EventId::new().to_string(),
        "type": REASON_ITEM,
        "ts": Utc::now().to_rfc3339(),
        "session_id": SessionId::from_uuid(Uuid::now_v7()).to_string(),
        "context": {"trace_id": "t", "span_id": "s", "parent_span_id": null},
        "data": {
            "turn_id": turn_id.to_string(),
            "provider": "openai",
            "model": "gpt-5",
            "item_id": "rs_event",
            "summary": ["safe"],
            "token_count": 9
        }
    });

    let event: Event = serde_json::from_value(payload.clone()).expect("event deserializes");
    assert_eq!(serde_json::to_value(&event.data).unwrap(), payload["data"]);
    match event.data {
        EventData::ReasonItem(data) => {
            assert_eq!(data.turn_id, turn_id);
            assert_eq!(data.provider, "openai");
            assert_eq!(data.item_id, "rs_event");
            assert_eq!(data.token_count, Some(9));
        }
        other => panic!("expected reason.item data, got {}", other.event_type()),
    }
}

#[test]
fn test_event_request_deserialize_reason_item_uses_event_type_dispatch() {
    let turn_id = TurnId::from_uuid(Uuid::now_v7());
    let payload = serde_json::json!({
        "type": REASON_ITEM,
        "ts": Utc::now().to_rfc3339(),
        "session_id": SessionId::from_uuid(Uuid::now_v7()).to_string(),
        "context": {"trace_id": "t", "span_id": "s", "parent_span_id": null},
        "data": {
            "turn_id": turn_id.to_string(),
            "provider": "openai",
            "item_id": "rs_request",
                "summary": ["safe"]
        }
    });

    let req: EventRequest = serde_json::from_value(payload.clone()).expect("request deserializes");
    assert_eq!(serde_json::to_value(&req.data).unwrap(), payload["data"]);
    match req.data {
        EventData::ReasonItem(data) => {
            assert_eq!(data.turn_id, turn_id);
            assert_eq!(data.provider, "openai");
            assert_eq!(data.item_id, "rs_request");
        }
        other => panic!("expected reason.item data, got {}", other.event_type()),
    }
}

/// Regression guard for EVE-485: the persisted `reason.item` event must
/// never carry plaintext hidden reasoning content, and must not carry the
/// opaque replay state either — signatures and encrypted context are what
/// the driver hands back to the provider, not event data.
/// Assert structurally on parsed JSON keys rather than substrings so a
/// payload value that happens to contain "content"/"thinking" cannot mask
/// the guard.
#[test]
fn test_reason_item_data_excludes_plaintext_reasoning() {
    let turn_id = TurnId::from_uuid(Uuid::now_v7());
    let data = ReasonItemData {
        turn_id,
        provider: "openai".to_string(),
        model: Some("gpt-5".to_string()),
        item_id: "rs_secret".to_string(),
        // Deliberately stuff the substrings the old guard checked into a
        // legitimate value to prove the structural check still rejects
        // them when present only as values.
        summary: vec!["safe summary mentioning content and thinking".to_string()],
        token_count: Some(1),
    };

    let value = serde_json::to_value(&data).expect("serializable");
    let object = value.as_object().expect("data serializes to JSON object");
    for forbidden in [
        "content",
        "reasoning_text",
        "thinking",
        "reasoning_content",
        "raw_reasoning",
        // Opaque replay state: carried on the message's reasoning parts and
        // handed back to the provider, never published as event data.
        "encrypted_content",
        "signature",
        "encrypted",
    ] {
        assert!(
            !object.contains_key(forbidden),
            "ReasonItemData JSON must not expose `{forbidden}` key, got: {object:?}",
        );
    }
    // The only sanctioned field that carries reasoning text.
    assert!(object.contains_key("summary"));
}

/// The serving model is carried on the wire and omitted when the provider did
/// not report one. Downstream exporters read this JSON directly, so an
/// always-present `"response_model": null` would make "unreported" and
/// "reported as nothing" indistinguishable to them.
#[test]
fn response_model_serializes_only_when_the_provider_reported_one() {
    let unreported = serde_json::to_value(generation_metadata()).unwrap();
    assert!(
        unreported.get("response_model").is_none(),
        "an unreported serving model must not appear at all: {unreported}"
    );

    let mut meta = generation_metadata();
    meta.response_model = Some("test-model-20250929".to_string());
    let reported = serde_json::to_value(&meta).unwrap();
    assert_eq!(
        reported.get("response_model").and_then(|v| v.as_str()),
        Some("test-model-20250929")
    );

    let round_tripped: LlmGenerationMetadata = serde_json::from_value(reported).unwrap();
    assert_eq!(
        round_tripped.response_model.as_deref(),
        Some("test-model-20250929")
    );
    assert_eq!(round_tripped.model, "test-model");
}

#[test]
fn captured_request_bodies_drop_inline_media_and_publish_without_replay_state() {
    let image = format!("data:image/png;base64,{}", "A".repeat(4096));
    let body = json!({
        "messages": [
            {"role": "user", "content": [
                {"type": "image_url", "image_url": {"url": image}},
                {"type": "image", "source": {"type": "base64", "data": "B".repeat(4096)}},
                {"type": "text", "text": "short data: kept"}
            ]},
            {"role": "assistant", "content": [
                {"type": "thinking", "thinking": "visible", "signature": "sig-do-not-publish"},
                {"type": "redacted_thinking", "data": "enc-do-not-publish"}
            ]}
        ],
        "input": [{"type": "reasoning", "encrypted_content": "enc-do-not-publish"}]
    });
    let data = LlmGenerationData::success(
        Vec::new(),
        Vec::new(),
        None,
        Vec::new(),
        "m".to_string(),
        None,
        None,
        None,
        None,
    )
    .with_request_body(Some(body));
    let stored = data.request_body.clone().unwrap();
    assert_eq!(
        stored["messages"][0]["content"][0]["image_url"]["url"],
        json!("[data:image/png;base64, 4118 bytes omitted]")
    );
    assert_eq!(
        stored["messages"][0]["content"][1]["source"]["data"],
        json!("[base64, 4096 bytes omitted]")
    );
    assert_eq!(
        stored["messages"][0]["content"][2]["text"],
        json!("short data: kept")
    );

    let EventData::LlmGeneration(public) = EventData::LlmGeneration(data).into_public() else {
        panic!("variant must be preserved");
    };
    let text = public.request_body.unwrap().to_string();
    assert!(!text.contains("do-not-publish"), "{text}");
    assert!(text.contains("visible"));
}

#[test]
fn public_messages_allow_only_reviewed_metadata_and_preserve_replay() {
    let mut message = message_with_replay_state();
    message.metadata = Some(
        serde_json::from_value(json!({
            "model": "test-model", "reasoning_effort": "high",
            "everruns_client_message_id": "client-1", "source": "schedule",
            "everruns_origin": "task_wake", "error_code": "provider_rate_limited",
            "error_fields": {"retry_after": 7, "internal": "CANARY"},
            "initiator": {"type": "user", "user_id": "user-1", "secret": "CANARY"},
            "page_context": {"route": "/agents", "internal": "CANARY"},
            "custom": {"customer_reference": "order-1"},
            "tool_changes": {"system_prompt": "CANARY", "baseline": [{"secret": "CANARY"}]},
            "everruns_script_run": {"stdin": "CANARY"},
            "future_internal": {"nested": "CANARY"}
        }))
        .unwrap(),
    );
    let stored = serde_json::to_value(&message).unwrap();
    for data in [
        EventData::InputMessage(InputMessageData::new(message.clone())),
        EventData::OutputMessageCompleted(OutputMessageCompletedData::new(message.clone())),
        EventData::LlmGeneration(LlmGenerationData {
            request_body: None,
            request: None,
            messages: vec![message.clone()],
            tools: Vec::new(),
            output: LlmGenerationOutput {
                text: Some("answer".into()),
                tool_calls: Vec::new(),
            },
            metadata: generation_metadata(),
        }),
    ] {
        let public = serde_json::to_value(data.into_public()).unwrap();
        assert!(!public.to_string().contains("CANARY"), "{public}");
    }
    let public = serde_json::to_value(message.clone().into_public()).unwrap();
    assert_eq!(public["metadata"]["model"], "test-model");
    assert_eq!(
        public["metadata"]["error_fields"],
        json!({"retry_after": 7})
    );
    assert_eq!(
        public["metadata"]["initiator"],
        json!({"type":"user","user_id":"user-1"})
    );
    assert_eq!(
        public["metadata"]["page_context"],
        json!({"route":"/agents"})
    );
    assert_eq!(
        public["metadata"]["custom"],
        json!({"customer_reference":"order-1"})
    );
    assert_eq!(serde_json::to_value(&message).unwrap(), stored);
    assert_eq!(
        serde_json::to_value(message.clone().into_public().into_public()).unwrap(),
        public
    );
}

#[test]
fn public_execution_json_matches_typed_event_metadata_boundary() {
    for data in [
        EventData::InputMessage(InputMessageData::new(RuntimeMessage::user("hi"))),
        EventData::OutputMessageCompleted(OutputMessageCompletedData::new(
            RuntimeMessage::assistant("hi"),
        )),
        EventData::LlmGeneration(LlmGenerationData {
            request_body: None,
            request: None,
            messages: vec![RuntimeMessage::user("hi")],
            tools: Vec::new(),
            output: LlmGenerationOutput {
                text: Some("answer".into()),
                tool_calls: Vec::new(),
            },
            metadata: generation_metadata(),
        }),
    ] {
        let event = Event::new(SessionId::new(), EventContext::empty(), data)
            .with_metadata(json!({"initiator":{"type":"user","user_id":"u1","source":"CANARY"},"authority":"CANARY"}));
        let mut raw = serde_json::to_value(&event).unwrap();
        for pointer in ["/data/message", "/data/messages/0"] {
            if let Some(message) = raw.pointer_mut(pointer) {
                message["metadata"] = json!({"model":"test","unknown":"CANARY","tool_changes":{"system_prompt":"CANARY"}});
            }
        }
        if event.event_type == "llm.generation" {
            raw["data"]["metadata"]["tool_changes"] = json!({"system_prompt":"CANARY"});
        }
        let typed: Event = serde_json::from_value(raw.clone()).unwrap();
        let typed = serde_json::to_value(typed.into_public()).unwrap();
        let wire = crate::execution_api::public_event(&raw);
        assert!(!wire.to_string().contains("CANARY"), "{wire}");
        assert_eq!(wire, typed);
        assert!(raw.to_string().contains("CANARY"));
    }
}
