//! Input-item assembly: delta computation, orphan repair, and cache options.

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

use serde_json::{Value, json};
use std::collections::HashSet;

use crate::driver_registry::LlmCallConfig;
use crate::error::{AgentLoopError, LlmErrorKind};

use super::*;

/// Trim input items to the "delta" window for a stateful Responses continuation.
///
/// When a request carries `previous_response_id`, OpenAI already holds the prior
/// transcript server-side. Re-sending it in `input` double-counts context (charges
/// the user twice and inflates prompt-cache keys). The invariant is:
///
///   **A request must not mix `previous_response_id` with prior transcript input.**
///
/// "Delta" is everything strictly after the last item that belonged to a prior
/// assistant turn. Items that belong to a prior assistant turn are: assistant
/// `Message`, `Reasoning`, and `FunctionCall` (the assistant's own tool calls).
/// What remains as delta is typically `FunctionCallOutput` items (tool results
/// the client produced) plus any fresh user `Message`s.
///
/// Defensive behavior: if no prior-assistant item is found (e.g., the caller
/// passed only fresh user input), all items are treated as delta and kept. An
/// empty input is also valid — the provider can resume purely from
/// `previous_response_id`.
pub(crate) fn configuration_update_item(
    effort: crate::model::ReasoningEffort,
) -> ResponsesInputItem {
    ResponsesInputItem::ConfigurationUpdate {
        r#type: "configuration_update".into(),
        reasoning: crate::compact::ConfigurationReasoning { effort },
    }
}

pub(crate) fn coalesce_configuration_updates(
    items: Vec<ResponsesInputItem>,
) -> Vec<ResponsesInputItem> {
    let mut output = Vec::with_capacity(items.len());
    for item in items {
        if matches!(item, ResponsesInputItem::ConfigurationUpdate { .. })
            && matches!(
                output.last(),
                Some(ResponsesInputItem::ConfigurationUpdate { .. })
            )
        {
            output.pop();
        }
        output.push(item);
    }
    output
}

pub(crate) fn compute_delta_input_items(items: Vec<ResponsesInputItem>) -> Vec<ResponsesInputItem> {
    // Find the index of the last item that is part of a prior assistant turn.
    let last_assistant_turn_idx = items
        .iter()
        .enumerate()
        .rev()
        .find_map(|(i, item)| match item {
            ResponsesInputItem::Message { role, .. } if role == "assistant" => Some(i),
            ResponsesInputItem::Reasoning { .. } => Some(i),
            ResponsesInputItem::FunctionCall { .. } => Some(i),
            // A replayed MCP approval request is the prior response's output.
            ResponsesInputItem::ProviderItem(item)
                if item.get("type").and_then(Value::as_str) == Some("mcp_approval_request") =>
            {
                Some(i)
            }
            _ => None,
        });

    match last_assistant_turn_idx {
        Some(idx) => items.into_iter().skip(idx + 1).collect(),
        // No prior-assistant items in input — defensive: keep all items as delta.
        None => items,
    }
}

/// The single decision point for whether a Responses request `input` should be
/// trimmed to the delta window. Extracted so the call path can be regression-tested
/// without spinning up an HTTP mock — protects against accidentally removing the
/// `previous_response_id.is_some()` guard that enforces the stateful invariant.
pub(crate) fn finalize_input_for_request(
    input_items: Vec<ResponsesInputItem>,
    previous_response_id: &Option<String>,
) -> Vec<ResponsesInputItem> {
    coalesce_configuration_updates(if previous_response_id.is_some() {
        compute_delta_input_items(input_items)
    } else {
        repair_unpaired_function_call_items(input_items)
    })
}

/// Find `call_id`s that break the OpenAI/Codex Responses tool-pairing invariant
/// for a stateless full-replay `input`: a serialized `function_call` with no
/// matching `function_call_output` (EVE-597) or a `function_call_output` with
/// no matching `function_call` (EVE-519). An empty result means the input is
/// protocol-valid in both directions.
pub(crate) fn unpaired_function_call_ids(items: &[ResponsesInputItem]) -> Vec<String> {
    let call_ids: HashSet<&str> = items
        .iter()
        .filter_map(|item| match item {
            ResponsesInputItem::FunctionCall { call_id, .. } => Some(call_id.as_str()),
            _ => None,
        })
        .collect();
    let output_ids: HashSet<&str> = items
        .iter()
        .filter_map(|item| match item {
            ResponsesInputItem::FunctionCallOutput { call_id, .. } => Some(call_id.as_str()),
            _ => None,
        })
        .collect();

    items
        .iter()
        .filter_map(|item| match item {
            ResponsesInputItem::FunctionCall { call_id, .. }
                if !output_ids.contains(call_id.as_str()) =>
            {
                Some(call_id.clone())
            }
            ResponsesInputItem::FunctionCallOutput { call_id, .. }
                if !call_ids.contains(call_id.as_str()) =>
            {
                Some(call_id.clone())
            }
            _ => None,
        })
        .collect()
}

/// Repair a stateless full-replay Responses `input` so every `function_call` is
/// paired with its `function_call_output` and vice versa.
///
/// OpenAI/Codex Responses reject requests that contain a `function_call`
/// without a matching `function_call_output` ("No tool output found for
/// function call …", EVE-597) or a `function_call_output` without a matching
/// `function_call` ("No tool call found for function call output", EVE-519).
/// Long-session compaction / model-view masking can evict one side of a pair —
/// e.g. `keep_recent_tool_outputs = 3` drops an old tool result while its
/// assistant `function_call` survives — leaving the serialized request
/// protocol-invalid and producing a permanent 400 on every continuation.
///
/// Tool-call pairs are atomic here: when only one side survives we drop both so
/// the request stays valid rather than 400ing at the provider. Dropped dangling
/// items are logged with their `call_id` to point at the responsible
/// compaction/serialization stage.
pub(crate) fn repair_unpaired_function_call_items(
    input_items: Vec<ResponsesInputItem>,
) -> Vec<ResponsesInputItem> {
    let unpaired: HashSet<String> = unpaired_function_call_ids(&input_items)
        .into_iter()
        .collect();

    if unpaired.is_empty() {
        return input_items;
    }

    tracing::warn!(
        unpaired_call_ids = ?unpaired,
        "dropping unpaired function_call / function_call_output items before \
         stateless Responses replay; one side of the pair was likely evicted by \
         compaction or model-view masking (EVE-597/EVE-519)"
    );

    input_items
        .into_iter()
        .filter(|item| match item {
            ResponsesInputItem::FunctionCall { call_id, .. }
            | ResponsesInputItem::FunctionCallOutput { call_id, .. } => {
                !unpaired.contains(call_id.as_str())
            }
            _ => true,
        })
        .collect()
}

/// Breakpoints belong on content blocks, never the top-level instructions string.
/// Apply after serialization so ordinary input and compact-item replay stay lossless.
/// The prompt cache `apply_cache_options` acts on: the configured one when
/// enabled, else the qualified first-party endpoint's automatic default.
fn effective_cache(
    config: &LlmCallConfig,
    native_openai: bool,
    extended_retention: bool,
) -> Option<crate::driver_registry::PromptCacheConfig> {
    if !native_openai || !crate::openai_compat::supports_cache_options(&config.model) {
        return None;
    }
    // Only the qualified first-party endpoint gets an automatic default.
    // Explicit disable wins; compatible endpoints retain their opt-in behavior.
    match &config.prompt_cache {
        Some(cache) if cache.enabled => Some(cache.clone()),
        None if extended_retention => Some(crate::driver_registry::PromptCacheConfig {
            enabled: true,
            ..Default::default()
        }),
        _ => None,
    }
}

/// Whether reusable instructions move into `input`, requiring full replay so
/// a stateful continuation cannot append the developer prefix a second time.
pub(crate) fn uses_cacheable_instructions(
    config: &LlmCallConfig,
    native_openai: bool,
    extended_retention: bool,
) -> bool {
    effective_cache(config, native_openai, extended_retention).is_some_and(|cache| {
        cache.strategy == crate::driver_registry::PromptCacheStrategy::Explicit
            || crate::openai_compat::requires_cacheable_instructions(&config.model)
    })
}

#[expect(
    clippy::unwrap_used,
    reason = "The request builder always emits an object with an input array before applying cache options"
)]
pub(crate) fn apply_cache_options(
    body: &mut Value,
    config: &LlmCallConfig,
    native_openai: bool,
    extended_retention: bool,
    volatile_input_items: usize,
) {
    let Some(cache) = effective_cache(config, native_openai, extended_retention) else {
        return;
    };
    let explicit = cache.strategy == crate::driver_registry::PromptCacheStrategy::Explicit;
    body["prompt_cache_options"] = json!({"ttl": if extended_retention { cache.retention.openai_responses_ttl() } else { "30m" }, "mode": if explicit { "explicit" } else { "implicit" }});
    if uses_cacheable_instructions(config, native_openai, extended_retention)
        && let Some(instructions) = body
            .get("instructions")
            .and_then(Value::as_str)
            .map(str::to_owned)
    {
        body.as_object_mut().unwrap().remove("instructions");
        body["input"].as_array_mut().unwrap().insert(
            0,
            json!({
                "type": "message", "role": "developer", "content": [{
                    "type": "input_text", "text": instructions,
                    "prompt_cache_breakpoint": {"mode": "explicit"}
                }]
            }),
        );
    }
    if !explicit && crate::openai_compat::requires_cacheable_instructions(&config.model) {
        mark_stable_history(body, volatile_input_items);
    }
}

/// Keep the last stable tool/user boundaries available when an implicit write
/// ends on volatile facts. Two history writes, the developer prefix and the
/// implicit write fit the provider's four-write limit. Normalize all stable
/// eligible items, so sliding the markers never changes their content shape.
fn mark_stable_history(body: &mut Value, volatile_suffix_len: usize) {
    let Some(input) = body.get_mut("input").and_then(Value::as_array_mut) else {
        return;
    };
    let stable_end = input.len().saturating_sub(volatile_suffix_len);
    let mut candidates = Vec::new();
    for index in 0..stable_end {
        let tool_output = input[index]["type"] == "function_call_output";
        let field = if tool_output {
            "output"
        } else if input[index]["role"] == "user"
            && input[index]
                .get("type")
                .is_none_or(|kind| kind == "message")
        {
            "content"
        } else {
            continue;
        };
        let Some(content) = input[index].get_mut(field) else {
            continue;
        };
        if let Some(text) = content.as_str() {
            *content = json!([{"type":"input_text", "text":text}]);
        }
        let Some(blocks) = content.as_array() else {
            continue;
        };
        // Never edit opaque provider items, assistant reasoning, images, or
        // caller JSON nested inside a tool result. Only input text is marked.
        let Some(block) = blocks
            .iter()
            .rposition(|block| block["type"] == "input_text")
        else {
            continue;
        };
        // A parallel tool batch needs one boundary after its final result.
        if tool_output
            && index + 1 < stable_end
            && input[index + 1]["type"] == "function_call_output"
        {
            continue;
        }
        candidates.push((index, field, block));
    }
    for (index, field, block) in candidates.into_iter().rev().take(2) {
        input[index][field][block]["prompt_cache_breakpoint"] = json!({"mode":"explicit"});
    }
}

pub(crate) fn is_missing_tool_output_continuation_error(error: &AgentLoopError) -> bool {
    if !matches!(error.llm_error_kind(), Some(LlmErrorKind::InvalidRequest)) {
        return false;
    }
    let message = error.to_string().to_ascii_lowercase();
    let identifies_response_chain = message.contains("previous_response")
        || message.contains("previous response")
        || message.contains("referenced response");
    let reports_missing_chain = message.contains("not found")
        || message.contains("expired")
        || message.contains("no longer")
        || message.contains("does not exist");

    message.contains("no tool output found for function call")
        || message.contains("no tool call found for function call output")
        || (identifies_response_chain && reports_missing_chain)
}

/// The provider refused replayed reasoning it can no longer decrypt: OpenRouter
/// reports "reasoning encrypted_content has expired", OpenAI
/// `invalid_encrypted_content` ("The encrypted content for item rs_… could not
/// be verified"). Reasoning state is time-limited or key-rotated upstream, so
/// a resumed conversation hits this on every turn until it is dropped.
pub(crate) fn is_rejected_reasoning_replay_error(error: &AgentLoopError) -> bool {
    if !matches!(error.llm_error_kind(), Some(LlmErrorKind::InvalidRequest)) {
        return false;
    }
    let message = error.to_string().to_ascii_lowercase();
    if message.contains("invalid_encrypted_content") {
        return true;
    }
    let names_encrypted_reasoning =
        message.contains("encrypted_content") || message.contains("encrypted content");
    names_encrypted_reasoning
        && (message.contains("expired")
            || message.contains("could not be verified")
            || message.contains("could not be decrypted")
            || message.contains("invalid"))
}

/// Drop every replayed reasoning item, typed or provider-native. Returns
/// whether anything was removed, so a caller only retries a request that
/// actually changed.
pub(crate) fn strip_replayed_reasoning(input: &mut Vec<ResponsesInputItem>) -> bool {
    let before = input.len();
    input.retain(|item| match item {
        ResponsesInputItem::Reasoning { .. } => false,
        ResponsesInputItem::ProviderItem(value) => value["type"] != "reasoning",
        _ => true,
    });
    input.len() != before
}

#[cfg(test)]
mod tests {
    use super::{is_missing_tool_output_continuation_error, is_rejected_reasoning_replay_error};
    use crate::error::AgentLoopError;

    #[test]
    fn classifies_rejected_reasoning_replay_errors() {
        for message in [
            r#"{"error":{"code":400,"message":"reasoning encrypted_content has expired"}}"#,
            r#"{"error":{"code":"invalid_encrypted_content","message":"The encrypted content for item rs_1 could not be verified."}}"#,
        ] {
            let error = AgentLoopError::llm_http(400, message, message);
            assert!(
                is_rejected_reasoning_replay_error(&error),
                "expected rejected reasoning for {message:?}"
            );
        }
        let unrelated = AgentLoopError::llm_http(
            400,
            "referenced response not found or expired",
            "referenced response not found or expired",
        );
        assert!(!is_rejected_reasoning_replay_error(&unrelated));
        let unavailable = AgentLoopError::llm_http(
            503,
            "reasoning encrypted_content has expired",
            "reasoning encrypted_content has expired",
        );
        assert!(!is_rejected_reasoning_replay_error(&unavailable));
    }

    #[test]
    fn classifies_expired_or_missing_response_chain_errors() {
        for message in [
            "referenced response not found or expired",
            "previous_response_id not found",
        ] {
            let error = AgentLoopError::llm_http(400, message, message);
            assert!(
                is_missing_tool_output_continuation_error(&error),
                "expected continuation error for {message:?}"
            );
        }
    }

    #[test]
    fn rejects_unrelated_or_non_invalid_request_errors() {
        let unauthorized = AgentLoopError::llm_http(
            401,
            "referenced response not found or expired",
            "referenced response not found or expired",
        );
        assert!(!is_missing_tool_output_continuation_error(&unauthorized));

        let reasoning_required = AgentLoopError::llm_http(
            400,
            "reasoning is mandatory for this model",
            "reasoning is mandatory for this model",
        );
        assert!(!is_missing_tool_output_continuation_error(
            &reasoning_required
        ));
    }
}
