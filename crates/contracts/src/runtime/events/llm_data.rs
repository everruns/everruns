//! Payloads describing one LLM generation: request options, metadata and outcome.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;

#[cfg(feature = "openapi")]
use utoipa::ToSchema;

use super::*;

/// LLM generation output
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(ToSchema))]
pub struct LlmGenerationOutput {
    /// Text response from the model
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,

    /// Tool calls requested by the model
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<ToolCall>,
}

/// Request options applied to an LLM generation.
///
/// These fields capture request-side intent such as prompt caching or deferred
/// tool loading. They complement `usage`, which captures what actually happened.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(ToSchema))]
pub struct LlmRequestOptions {
    /// Sampling temperature sent with the request, when set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f32>,
    /// Maximum output tokens requested, when set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u32>,
    /// Reasoning / thinking effort level requested, as the string sent to the
    /// provider (`low`, `medium`, `high`, ...), when set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<String>,
    /// Whether the request used the provider's streaming mode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stream: Option<bool>,
    /// Prompt caching configuration for this request.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompt_cache: Option<LlmPromptCacheInfo>,
    /// Deferred tool-loading configuration for this request.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_search: Option<LlmToolSearchInfo>,
    /// Provider-specific request options that do not warrant dedicated fields.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub provider_options: HashMap<String, Value>,
    /// General request metadata passed to the LLM provider for tracking and observability.
    /// Includes embedder-supplied labels merged with system tracking keys (session_id, turn_id, etc.).
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub metadata: HashMap<String, String>,
}

impl LlmRequestOptions {
    pub fn is_empty(&self) -> bool {
        self.temperature.is_none()
            && self.max_tokens.is_none()
            && self.reasoning_effort.is_none()
            && self.stream.is_none()
            && self.prompt_cache.is_none()
            && self.tool_search.is_none()
            && self.provider_options.is_empty()
            && self.metadata.is_empty()
    }
}

/// Request-side prompt cache settings for an LLM generation.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(ToSchema))]
pub struct LlmPromptCacheInfo {
    /// Whether prompt caching was enabled on the request.
    pub enabled: bool,
    /// Strategy used to enable prompt caching.
    pub strategy: crate::runtime::driver_registry::PromptCacheStrategy,
    /// Provider-specific prompt-cache mode used by the driver.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider_mode: Option<String>,
    /// Cache retention the driver requested after snapping to what the
    /// provider supports (`5m`, `30m`, `1h`). Absent when the provider's
    /// retention is not configurable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retention: Option<String>,
}

/// Request-side tool_search settings for an LLM generation.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(ToSchema))]
pub struct LlmToolSearchInfo {
    /// Whether tool_search was enabled on the request.
    pub enabled: bool,
    /// Minimum number of tools before deferred loading activates.
    pub threshold: usize,
}

/// Metadata about an LLM generation
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(ToSchema))]
pub struct LlmGenerationMetadata {
    /// Model identifier used for generation
    #[cfg_attr(feature = "openapi", schema(example = "claude-sonnet-4-6"))]
    pub model: String,

    /// Provider type (openai, anthropic, etc.)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(example = "anthropic"))]
    pub provider: Option<String>,

    /// The provider account that served the call: the id of the org's
    /// provider row (`provider_...`) when the host resolves models from
    /// stored providers. Usage tracking reads it to record which provider row
    /// was billed and whether that row is host-managed, which is what tells
    /// managed spend apart from the org's own keys (BYOK).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(
        feature = "openapi",
        schema(example = "provider_01933b5a00007000800000000000001")
    )]
    pub provider_id: Option<String>,

    /// Model the provider reported actually serving the request.
    ///
    /// `model` is what was *asked for*, which is routinely an alias that
    /// resolves at request time — `claude-sonnet-4-6` served by
    /// `claude-sonnet-4-6-20260217`, or an OpenRouter route landing on one
    /// upstream of several. Collapsing the two loses the only record of which
    /// weights produced the answer, which is what a regression in output
    /// quality has to be correlated against.
    ///
    /// `None` when the provider reported no model, which is the honest answer:
    /// consumers fall back to `model` rather than being told the alias was
    /// confirmed.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(example = "claude-sonnet-4-6-20260217"))]
    pub response_model: Option<String>,

    /// Token usage statistics
    #[serde(skip_serializing_if = "Option::is_none")]
    pub usage: Option<TokenUsage>,

    /// Duration of the generation in milliseconds
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(example = 1_842u64))]
    pub duration_ms: Option<u64>,

    /// Time to first token in milliseconds (streaming latency)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(example = 312u64))]
    pub time_to_first_token_ms: Option<u64>,

    /// Whether the generation was successful
    #[cfg_attr(feature = "openapi", schema(example = true))]
    pub success: bool,

    /// Error message if generation failed
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(example = "provider returned 503"))]
    pub error: Option<String>,

    /// Finish reasons from the LLM (e.g., ["stop"], ["tool_calls"])
    /// Required for gen-ai semantic conventions
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(example = json!(["tool_calls"])))]
    pub finish_reasons: Option<Vec<String>>,

    /// The provider's own finish/stop reason, verbatim (`max_tokens`,
    /// `MAX_TOKENS`, `max_output_tokens`, ...). `finish_reasons` carries the
    /// normalized value; this keeps the provider vocabulary it came from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(example = "max_tokens"))]
    pub provider_finish_reason: Option<String>,

    /// Tool calls the model started that the driver discarded because the
    /// response was cut off or rejected. Omitted when zero.
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    #[cfg_attr(feature = "openapi", schema(example = 1u32))]
    pub tool_calls_dropped: u32,

    /// Tool calls handed on for execution from a response that was cut off.
    /// Their own arguments are complete: a call whose arguments were cut off
    /// or do not parse is dropped (`tool_calls_dropped`), never run with `{}`.
    /// Omitted when zero.
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    #[cfg_attr(feature = "openapi", schema(example = 1u32))]
    pub tool_calls_truncated_executed: u32,

    /// What the output-truncation gate did because this generation lost tool
    /// calls (`finish_reason` `length`, or arguments that did not parse):
    /// `retried` (the model was told and the turn ran another generation) or
    /// `failed` (the turn ended with an error). Omitted when the gate did not
    /// act.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(example = "retried"))]
    pub truncation_gate: Option<String>,

    /// Tool change recorded for this generation: the baseline tool list when
    /// it started an epoch, or what was added, redefined or removed since
    /// (see [`crate::tool_changes`]). Omitted when the tools did not change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(value_type = Option<Object>))]
    pub tool_changes: Option<Box<crate::tool_changes::ToolChanges>>,

    /// Unique response identifier from the LLM provider
    /// Required for gen-ai semantic conventions
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(example = "msg_01ABCDef0123456789"))]
    pub response_id: Option<String>,

    /// Retry information if rate limit retries occurred
    /// Contains number of retries and total wait time
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retry: Option<LlmRetryInfo>,

    /// Compaction information if context was compressed before generation
    /// Occurs when the conversation context exceeded the model's limit
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compaction: Option<LlmCompactionInfo>,

    /// Request-side driver options that were enabled for this generation.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request_options: Option<LlmRequestOptions>,

    /// Billable components of this generation and what each cost, when the
    /// generation bills more than its tokens (provider-run tools, hosted
    /// containers, a managed harness). A component whose `cost_usd` is `None`
    /// is an explicit unknown amount, never a zero: budgets debit the priced
    /// components and record the unknown ones (EVE-1125). Empty for an
    /// ordinary token-billed generation.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cost_components: Vec<LlmCostComponent>,
}

fn is_zero_u32(value: &u32) -> bool {
    *value == 0
}

impl LlmGenerationMetadata {
    /// Components billed at an amount nobody could price.
    pub fn unpriced_cost_components(&self) -> impl Iterator<Item = &LlmCostComponent> {
        self.cost_components
            .iter()
            .filter(|component| component.cost_usd.is_none())
    }
}

/// One billable component of a generation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(ToSchema))]
pub struct LlmCostComponent {
    /// What is billed: `model_tokens`, `hosted_tool`, or `container`.
    #[cfg_attr(feature = "openapi", schema(example = "hosted_tool"))]
    pub kind: String,
    /// Which one, e.g. the model or the provider item type
    /// (`web_search_call`).
    #[cfg_attr(feature = "openapi", schema(example = "web_search_call"))]
    pub name: String,
    /// Billed units (tokens, calls), when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(example = 2u64))]
    pub quantity: Option<u64>,
    /// USD amount. `None` is an explicit unknown amount, not zero.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(example = 0.02))]
    pub cost_usd: Option<f64>,
}

impl LlmCostComponent {
    /// Component kind for the model's token usage.
    pub const MODEL_TOKENS: &'static str = "model_tokens";
    /// Component kind for a provider-run tool billed per call.
    pub const HOSTED_TOOL: &'static str = "hosted_tool";
    /// Component kind for provider-hosted compute (sandbox containers).
    pub const CONTAINER: &'static str = "container";

    pub fn new(
        kind: &str,
        name: impl Into<String>,
        quantity: Option<u64>,
        cost_usd: Option<f64>,
    ) -> Self {
        Self {
            kind: kind.to_string(),
            name: name.into(),
            quantity,
            cost_usd,
        }
    }
}

/// Information about rate limit retries during LLM generation
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(ToSchema))]
pub struct LlmRetryInfo {
    /// Number of retry attempts made (0 = succeeded on first try)
    pub attempts: u32,

    /// Total time spent waiting between retries in milliseconds
    pub total_wait_ms: u64,
}

/// Information about context compaction performed before LLM generation
///
/// When the conversation context exceeds the model's limit, compaction is
/// automatically triggered to compress the context before retrying.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(ToSchema))]
pub struct LlmCompactionInfo {
    /// Whether compaction was performed
    pub compacted: bool,

    /// Number of input tokens before compaction
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input_tokens_before: Option<u32>,

    /// Number of input tokens after compaction
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input_tokens_after: Option<u32>,

    /// Duration of the compaction operation in milliseconds
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,

    /// Provider-reported cost of the compaction call itself, in USD.
    ///
    /// Attribution only: the native call has its own `llm.generation` usage
    /// record. Consumers must not add this amount to the main call again.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cost_usd: Option<f64>,

    /// Price-table estimate for the native compaction call, kept distinct from
    /// authoritative provider cost and used in effective spend when it is absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_cost_usd: Option<f64>,
}

impl LlmCompactionInfo {
    /// Create info for a successful compaction
    pub fn new(
        input_tokens_before: Option<u32>,
        input_tokens_after: Option<u32>,
        duration_ms: Option<u64>,
        cost_usd: Option<f64>,
    ) -> Self {
        Self {
            compacted: true,
            input_tokens_before,
            input_tokens_after,
            duration_ms,
            cost_usd,
            estimated_cost_usd: None,
        }
    }

    /// Attach a separately attributable estimate without declaring it actual.
    pub fn with_estimated_cost(mut self, cost: Option<f64>) -> Self {
        self.estimated_cost_usd = cost;
        self
    }
}

/// Data for llm.generation event
///
/// Emitted after each LLM API call: what the call did (`output`, `metadata`)
/// and what it was sent. As emitted, the prompt is inline (`messages`,
/// `tools`, `request_body`); the store that persists the event moves it to
/// the session's request store and leaves a [`LlmRequestRef`] in `request`
/// (see `llm_request.rs`). Events stored before that keep it inline.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(ToSchema))]
pub struct LlmGenerationData {
    /// Messages sent to the LLM (including system prompt). Empty once the
    /// prompt is stored apart (`request` is set then).
    #[serde(default)]
    pub messages: Vec<RuntimeMessage>,

    /// Tools available to the LLM for this generation
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<ToolDefinitionSummary>,

    /// Output from the LLM
    pub output: LlmGenerationOutput,

    /// Metadata about the generation
    pub metadata: LlmGenerationMetadata,

    /// The request body exactly as the driver serialized it for the
    /// provider, when the driver captures it (see
    /// [`crate::driver_registry::LlmCallConfig::capture_request`]).
    ///
    /// `messages` above is the runtime's view of the prompt; this is the
    /// provider's: its roles, its content blocks, its tool schemas and cache
    /// markers. Absent for drivers that do not capture.
    ///
    /// THREAT[TM-LLM-039]: the body repeats the prompt `messages` already
    /// carries, so it widens nothing beyond this event's existing audience.
    /// Credentials travel in headers and are never part of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(value_type = Option<Object>))]
    pub request_body: Option<Value>,

    /// Where the prompt is kept once it is stored apart from the event: the
    /// digest, role, size and source message of each message, and the
    /// digests of the tool list and the provider body. Absent while the
    /// prompt is inline.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request: Option<Box<LlmRequestRef>>,
}

/// Inline media longer than this is replaced in a captured request body.
const INLINE_MEDIA_KEEP_BYTES: usize = 1024;

/// Replace base64 payloads (`data:` URLs, and long `data` fields as in
/// Anthropic image sources and Gemini `inline_data`) with a size note.
fn omit_inline_media(value: &mut Value, key: Option<&str>) {
    match value {
        Value::String(text)
            if text.len() > INLINE_MEDIA_KEEP_BYTES
                && (text.starts_with("data:") || key == Some("data")) =>
        {
            let kind = text
                .split_once(',')
                .filter(|_| text.starts_with("data:"))
                .map_or("base64", |(head, _)| head);
            *text = format!("[{kind}, {} bytes omitted]", text.len());
        }
        Value::Array(items) => items.iter_mut().for_each(|v| omit_inline_media(v, None)),
        Value::Object(map) => map
            .iter_mut()
            .for_each(|(k, v)| omit_inline_media(v, Some(k.as_str()))),
        _ => {}
    }
}

/// Keys whose values are provider replay state: reasoning signatures and
/// encrypted reasoning or compaction blobs. Never published.
const REPLAY_STATE_KEYS: &[&str] = &[
    "signature",
    "encrypted_content",
    "thought_signature",
    "thoughtSignature",
];

/// The publishable form of a captured request body: replay state (the same
/// artifacts [`RuntimeMessage::into_public`] drops from messages) replaced by
/// a placeholder, wherever in the provider's shape it appears.
pub fn public_request_body(mut body: Value) -> Value {
    fn walk(value: &mut Value) {
        match value {
            Value::Array(items) => items.iter_mut().for_each(walk),
            Value::Object(map) => {
                let redacted_block =
                    map.get("type").and_then(Value::as_str) == Some("redacted_thinking");
                for (key, v) in map.iter_mut() {
                    if REPLAY_STATE_KEYS.contains(&key.as_str())
                        || (redacted_block && key == "data")
                    {
                        *v = Value::String("[omitted]".to_string());
                    } else {
                        walk(v);
                    }
                }
            }
            _ => {}
        }
    }
    walk(&mut body);
    body
}

impl LlmGenerationData {
    /// Create a successful generation event
    #[allow(clippy::too_many_arguments)]
    pub fn success(
        messages: Vec<RuntimeMessage>,
        tools: Vec<ToolDefinitionSummary>,
        text: Option<String>,
        tool_calls: Vec<ToolCall>,
        model: String,
        provider: Option<String>,
        usage: Option<TokenUsage>,
        duration_ms: Option<u64>,
        time_to_first_token_ms: Option<u64>,
    ) -> Self {
        // Infer finish reasons from content
        let finish_reasons = if !tool_calls.is_empty() {
            Some(vec!["tool_calls".to_string()])
        } else {
            Some(vec!["stop".to_string()])
        };

        Self {
            request_body: None,
            request: None,
            messages,
            tools,
            output: LlmGenerationOutput { text, tool_calls },
            metadata: LlmGenerationMetadata {
                model,
                provider,
                response_model: None,
                provider_id: None,
                usage,
                duration_ms,
                time_to_first_token_ms,
                success: true,
                error: None,
                finish_reasons,
                provider_finish_reason: None,
                tool_calls_dropped: 0,
                tool_calls_truncated_executed: 0,
                truncation_gate: None,
                tool_changes: None,
                response_id: None,
                retry: None,
                compaction: None,
                request_options: None,
                cost_components: Vec::new(),
            },
        }
    }

    /// Create a successful generation event with full metadata
    #[allow(clippy::too_many_arguments)]
    pub fn success_with_metadata(
        messages: Vec<RuntimeMessage>,
        tools: Vec<ToolDefinitionSummary>,
        text: Option<String>,
        tool_calls: Vec<ToolCall>,
        model: String,
        provider: Option<String>,
        usage: Option<TokenUsage>,
        duration_ms: Option<u64>,
        time_to_first_token_ms: Option<u64>,
        finish_reasons: Option<Vec<String>>,
        response_id: Option<String>,
    ) -> Self {
        Self {
            request_body: None,
            request: None,
            messages,
            tools,
            output: LlmGenerationOutput { text, tool_calls },
            metadata: LlmGenerationMetadata {
                model,
                provider,
                response_model: None,
                provider_id: None,
                usage,
                duration_ms,
                time_to_first_token_ms,
                success: true,
                error: None,
                finish_reasons,
                provider_finish_reason: None,
                tool_calls_dropped: 0,
                tool_calls_truncated_executed: 0,
                truncation_gate: None,
                tool_changes: None,
                response_id,
                retry: None,
                compaction: None,
                request_options: None,
                cost_components: Vec::new(),
            },
        }
    }

    /// Create a successful generation event with retry information
    #[allow(clippy::too_many_arguments)]
    pub fn success_with_retry(
        messages: Vec<RuntimeMessage>,
        tools: Vec<ToolDefinitionSummary>,
        text: Option<String>,
        tool_calls: Vec<ToolCall>,
        model: String,
        provider: Option<String>,
        usage: Option<TokenUsage>,
        duration_ms: Option<u64>,
        time_to_first_token_ms: Option<u64>,
        finish_reasons: Option<Vec<String>>,
        response_id: Option<String>,
        retry: Option<LlmRetryInfo>,
    ) -> Self {
        Self {
            request_body: None,
            request: None,
            messages,
            tools,
            output: LlmGenerationOutput { text, tool_calls },
            metadata: LlmGenerationMetadata {
                model,
                provider,
                response_model: None,
                provider_id: None,
                usage,
                duration_ms,
                time_to_first_token_ms,
                success: true,
                error: None,
                finish_reasons,
                provider_finish_reason: None,
                tool_calls_dropped: 0,
                tool_calls_truncated_executed: 0,
                truncation_gate: None,
                tool_changes: None,
                response_id,
                retry,
                compaction: None,
                request_options: None,
                cost_components: Vec::new(),
            },
        }
    }

    /// Create a failed generation event
    pub fn failure(
        messages: Vec<RuntimeMessage>,
        tools: Vec<ToolDefinitionSummary>,
        model: String,
        provider: Option<String>,
        error: String,
        duration_ms: Option<u64>,
        time_to_first_token_ms: Option<u64>,
    ) -> Self {
        Self {
            request_body: None,
            request: None,
            messages,
            tools,
            output: LlmGenerationOutput {
                text: None,
                tool_calls: vec![],
            },
            metadata: LlmGenerationMetadata {
                model,
                provider,
                response_model: None,
                provider_id: None,
                usage: None,
                duration_ms,
                time_to_first_token_ms,
                success: false,
                error: Some(error),
                finish_reasons: Some(vec!["error".to_string()]),
                provider_finish_reason: None,
                tool_calls_dropped: 0,
                tool_calls_truncated_executed: 0,
                truncation_gate: None,
                tool_changes: None,
                response_id: None,
                retry: None,
                compaction: None,
                request_options: None,
                cost_components: Vec::new(),
            },
        }
    }

    /// Set compaction info on this generation event
    ///
    /// Call this when context was compacted before a successful retry.
    pub fn with_compaction(mut self, compaction: LlmCompactionInfo) -> Self {
        self.metadata.compaction = Some(compaction);
        self
    }

    /// Record the model the provider reported serving, when it reported one.
    ///
    /// A builder rather than another positional argument: the `success_*`
    /// constructors already carry a `too_many_arguments` waiver, and the
    /// serving model is only known once the completion metadata comes back.
    /// Attach the request body the driver captured, with inline media cut.
    ///
    /// The runtime's messages refer to images and files by id; a provider
    /// body carries them inline as base64, which would turn one event into
    /// megabytes. Those strings are replaced by a note of their size.
    pub fn with_request_body(mut self, request_body: Option<Value>) -> Self {
        self.request_body = request_body.map(|mut body| {
            omit_inline_media(&mut body, None);
            body
        });
        self
    }

    pub fn with_response_model(mut self, response_model: Option<String>) -> Self {
        self.metadata.response_model = response_model;
        self
    }

    /// Record the provider account that served the call (see
    /// [`LlmGenerationMetadata::provider_id`]).
    pub fn with_provider_id(mut self, provider_id: Option<String>) -> Self {
        self.metadata.provider_id = provider_id;
        self
    }

    /// Set the generation's billable components (see
    /// [`LlmGenerationMetadata::cost_components`]).
    pub fn with_cost_components(mut self, components: Vec<LlmCostComponent>) -> Self {
        self.metadata.cost_components = components;
        self
    }

    /// Record how the provider ended the response: its raw stop reason and the
    /// tool calls a driver discarded or ran from a truncated response.
    pub fn with_stop_details(
        mut self,
        provider_finish_reason: Option<String>,
        tool_calls_dropped: u32,
        tool_calls_truncated_executed: u32,
    ) -> Self {
        self.metadata.provider_finish_reason = provider_finish_reason;
        self.metadata.tool_calls_dropped = tool_calls_dropped;
        self.metadata.tool_calls_truncated_executed = tool_calls_truncated_executed;
        self
    }

    /// Record what the output-truncation gate did with this generation.
    pub fn with_truncation_gate(mut self, action: Option<&str>) -> Self {
        self.metadata.truncation_gate = action.map(str::to_owned);
        self
    }

    /// Record the tool change this generation's request carried.
    pub fn with_tool_changes(mut self, changes: Option<crate::tool_changes::ToolChanges>) -> Self {
        self.metadata.tool_changes = changes.map(Box::new);
        self
    }

    /// Set retry info on this generation event
    pub fn with_retry(mut self, retry: LlmRetryInfo) -> Self {
        self.metadata.retry = Some(retry);
        self
    }

    /// Set request-side options on this generation event.
    pub fn with_request_options(mut self, request_options: LlmRequestOptions) -> Self {
        if !request_options.is_empty() {
            self.metadata.request_options = Some(request_options);
        }
        self
    }
}

// ============================================================================
// Extended Thinking Event Data Types
// ============================================================================
