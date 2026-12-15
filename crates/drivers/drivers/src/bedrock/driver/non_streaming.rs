//! Native Converse completion, sharing the streamed tool-settlement rules.
use super::*;

/// Fold a whole Converse response with the same tool-settlement and accounting
/// rules as ConverseStream. Transient failures are retried by the shared LLM
/// retry layer from their classified error kind.
pub(super) fn native_converse_events(response: &Value, model: &str) -> Result<LlmResponseStream> {
    let Some(content) = response["output"]["message"]["content"].as_array() else {
        return Err(AgentLoopError::llm("Bedrock Converse returned no message"));
    };
    let mut events = Vec::new();
    let mut pending = HashMap::new();
    let mut stopped = HashSet::new();
    for (index, block) in content.iter().enumerate() {
        if let Some(text) = block["text"].as_str() {
            events.push(Ok(LlmStreamEvent::TextDelta(text.to_string())));
        } else if let Some(reasoning) = block.get("reasoningContent") {
            if let Some(part) = crate::bedrock::reasoning::from_block(reasoning) {
                if let Some(text) = part.display_text() {
                    events.push(Ok(LlmStreamEvent::ReasoningDelta {
                        delta: text,
                        summary: false,
                    }));
                }
                events.push(Ok(LlmStreamEvent::ReasoningItem(part)));
            }
        } else if let Some(call) = block.get("toolUse") {
            pending.insert(
                index,
                PartialToolCall {
                    id: call["toolUseId"].as_str().unwrap_or_default().to_string(),
                    name: call["name"].as_str().unwrap_or_default().to_string(),
                    input_json: call["input"].to_string(),
                },
            );
            stopped.insert(index);
        }
    }
    let raw = response["stopReason"].as_str().unwrap_or_default();
    let settled = settle_tool_calls(pending, &stopped, raw);
    llm_telemetry::warn_tool_calls_dropped("bedrock", model, settled.dropped, raw);
    llm_telemetry::warn_tool_calls_truncated_executed(
        "bedrock",
        model,
        settled.truncated_executed,
        raw,
    );
    if !settled.calls.is_empty() {
        events.push(Ok(LlmStreamEvent::ToolCalls(settled.calls)));
    }
    let mut metadata = LlmCompletionMetadata::default();
    metadata.model = Some(model.to_string());
    metadata.finish_reason = Some(normalize_stop_reason(raw));
    metadata.provider_finish_reason = Some(raw.to_string());
    metadata.tool_calls_dropped = settled.dropped;
    metadata.tool_calls_truncated_executed = settled.truncated_executed;
    apply_usage(&response["usage"], &mut metadata);
    events.push(Ok(LlmStreamEvent::Done(Box::new(metadata))));
    Ok(Box::pin(futures::stream::iter(events)))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn native_converse_preserves_tool_arguments_and_cache_accounting() {
        use wiremock::{
            Mock, MockServer, ResponseTemplate,
            matchers::{method, path},
        };
        let server = MockServer::start().await;
        Mock::given(method("POST")).and(path("/model/model/converse"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "output":{"message":{"role":"assistant","content":[{"text":"answer"},{"toolUse":{"toolUseId":"call-native","name":"lookup","input":{"id":18446744073709551615_u64}}}]}},
                "stopReason":"tool_use", "usage":{"inputTokens":70,"outputTokens":20,"totalTokens":130,"cacheReadInputTokens":30,"cacheWriteInputTokens":10},"metrics":{"latencyMs":1}
            }))).expect(1).mount(&server).await;
        let provider = everruns_contracts::Provider::new("test", BedrockChatDriver::new()).auth(
            BedrockAuth::new(BedrockCredential::new(
                "synthetic-access",
                "synthetic-secret",
                "us-east-1",
            ))
            .with_endpoint(server.uri()),
        );
        let result = provider
            .chat_completion_non_streaming(
                vec![Message::text(MessageRole::User, "work")],
                &LlmCallConfig::new("model"),
            )
            .await
            .unwrap();
        assert_eq!(result.text, "answer");
        assert_eq!(
            result.tool_calls.unwrap()[0].arguments,
            serde_json::json!({"id":18446744073709551615_u64})
        );
        assert_eq!(result.metadata.prompt_tokens, Some(70));
        assert_eq!(result.metadata.completion_tokens, Some(20));
        assert_eq!(result.metadata.cache_read_tokens, Some(30));
        assert_eq!(result.metadata.cache_creation_tokens, Some(10));
        assert_eq!(result.metadata.total_tokens, Some(130));
        assert_eq!(result.metadata.finish_reason.as_deref(), Some("tool_calls"));
    }
}
