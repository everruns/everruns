//! Streaming-event handling and tool-call accumulation.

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
use std::sync::{Arc, Mutex};

use crate::driver_registry::{LlmCompletionMetadata, LlmStreamEvent, disjoint_prompt_tokens};
use crate::error::{AgentLoopError, Result};
use crate::llm_retry::RetryMetadata;
use crate::openresponses_types::{self as types, StreamingEvent};
use crate::tool_types::ToolCall;

/// Accumulator for tool call arguments during streaming
#[derive(Clone, Default)]
pub(crate) struct ToolCallAccumulator {
    /// Item ID in the stream
    pub(crate) id: String,
    /// Unique call ID for the function call
    pub(crate) call_id: String,
    /// Function name
    pub(crate) name: String,
    /// Accumulated JSON arguments
    pub(crate) arguments: String,
    /// Only terminal items are executable. Announced siblings can still carry
    /// partial arguments when another call finishes first.
    pub(crate) completed: bool,
}

/// The tool calls one response has described so far, and what has already been
/// handed to the consumer.
///
/// A gateway is free to carry a call's identity on any of the frames that
/// describe it: `response.output_item.added` names it, the argument deltas
/// stream its body, `response.output_item.done` repeats both in full, and the
/// terminal `response` resource lists it once more. Only `.added` used to be
/// read for the name, so a stream that dropped or mis-shaped that one frame
/// left an entry that [`Self::snapshot`] filtered away: the model called a
/// tool and the agent saw a plain text answer instead, with nothing downstream
/// able to tell that apart from the model choosing to stop.
#[derive(Default)]
pub(crate) struct ToolCallStream {
    pub(crate) calls: Vec<ToolCallAccumulator>,
    /// Signatures of the set handed to the consumer by the last `ToolCalls`
    /// event, so reconciling at completion stays a no-op when the incremental
    /// frames already delivered everything.
    pub(crate) emitted: Vec<(String, String, String)>,
    /// Item and call ids already handed on as native calls. The terminal
    /// `response` lists those items again; folding them back in would emit an
    /// async call a second time as a synchronous `ToolCalls` entry, which the
    /// native coordinator rejects as a reused call id with different inputs.
    pub(crate) native: Vec<String>,
}

impl ToolCallStream {
    fn is_native(&self, id: &str, call_id: &str) -> bool {
        self.native.iter().any(|known| {
            (!id.is_empty() && known == id) || (!call_id.is_empty() && known == call_id)
        })
    }

    /// Take a call out of the synchronous set: it was handed on as a native call.
    pub(crate) fn mark_native(&mut self, id: &str, call_id: &str) {
        self.calls.retain(|tc| {
            !((!id.is_empty() && (tc.id == id || tc.call_id == id))
                || (!call_id.is_empty() && (tc.call_id == call_id || tc.id == call_id)))
        });
        self.native.extend(
            [id, call_id]
                .into_iter()
                .filter(|known| !known.is_empty())
                .map(str::to_owned),
        );
    }

    /// Append one streamed argument fragment to its call.
    pub(crate) fn observe_arguments_delta(&mut self, item_id: &str, delta: &str) {
        if self.is_native(item_id, "") {
            return;
        }
        match self.calls.iter_mut().find(|tc| tc.id == item_id) {
            Some(entry) if !entry.completed => entry.arguments.push_str(delta),
            Some(_) => {}
            None => self.calls.push(ToolCallAccumulator {
                id: item_id.to_string(),
                arguments: delta.to_string(),
                ..Default::default()
            }),
        }
    }

    /// Fold a whole `function_call` item into the set.
    ///
    /// Every field is last-writer-wins over the frames that carry it, and an
    /// empty field means "this frame does not carry it" rather than "cleared",
    /// so a later identity-free frame cannot erase a known name.
    #[expect(
        clippy::expect_used,
        reason = "The accumulator entry was just pushed, so the call set cannot be empty"
    )]
    pub(crate) fn observe_item(&mut self, id: &str, call_id: &str, name: &str, arguments: &str) {
        if self.is_native(id, call_id) {
            return;
        }
        // Match on either identifier: the frames do not all carry both, and a
        // gateway that omits `id` entirely would otherwise collapse every
        // parallel call in the response into one entry.
        let existing = self.calls.iter().position(|tc| {
            (!id.is_empty() && tc.id == id) || (!call_id.is_empty() && tc.call_id == call_id)
        });
        let entry = match existing {
            Some(index) => &mut self.calls[index],
            None => {
                self.calls.push(ToolCallAccumulator::default());
                self.calls.last_mut().expect("entry just pushed")
            }
        };
        if !id.is_empty() {
            entry.id = id.to_string();
        }
        if !call_id.is_empty() {
            entry.call_id = call_id.to_string();
        }
        if !name.is_empty() {
            entry.name = name.to_string();
        }
        // Whole-item frames carry the complete argument string, so they replace
        // the streamed fragments rather than appending to them.
        if !arguments.is_empty() {
            entry.arguments = arguments.to_string();
        }
    }

    /// Fold every `function_call` item of a terminal `response` resource in.
    pub(crate) fn observe_response(&mut self, output: &[types::OutputItem]) {
        for item in output {
            // THREAT[TM-LLM-041]: A truncated terminal item is model-controlled
            // data, not an executable call, even when its partial body is JSON.
            // It is recorded unfinished so it counts as dropped, never run.
            if let types::OutputItem::FunctionCall {
                id,
                call_id,
                name,
                arguments,
                status,
                ..
            } = item
            {
                if matches!(status, types::ItemStatus::Completed) {
                    self.observe_item(id, call_id, name, arguments);
                    self.mark_complete(id, call_id);
                } else {
                    self.observe_unfinished(id, call_id, name, arguments);
                }
            }
        }
    }

    /// The JSON-fallback twin of [`Self::observe_response`].
    pub(crate) fn observe_response_json(&mut self, response: &Value) {
        let Some(output) = response.get("output").and_then(|o| o.as_array()) else {
            return;
        };
        for item in output {
            if let Some((id, arguments)) = super::hosted_tools::mcp_approval_call(item) {
                self.observe_approval(&id, &arguments);
                continue;
            }
            if let Some((call_id, arguments)) =
                crate::openai_computer::computer_call_arguments(item)
            {
                self.observe_computer_call(&call_id, &arguments);
                continue;
            }
            if item.get("type").and_then(|t| t.as_str()) != Some("function_call") {
                continue;
            }
            let field = |key: &str| item.get(key).and_then(|v| v.as_str()).unwrap_or("");
            let (id, call_id) = (field("id"), field("call_id"));
            // Unfinished items stay recorded but unexecutable (TM-LLM-041).
            if function_call_finished(item, response) {
                self.observe_item(id, call_id, field("name"), field("arguments"));
                self.mark_complete(id, call_id);
            } else {
                self.observe_unfinished(id, call_id, field("name"), field("arguments"));
            }
        }
    }

    /// Record a call the terminal response lists as unfinished, so it counts
    /// as dropped. A call an earlier frame already finished keeps that record.
    fn observe_unfinished(&mut self, id: &str, call_id: &str, name: &str, arguments: &str) {
        let finished = self.calls.iter().any(|tc| {
            tc.completed
                && ((!id.is_empty() && tc.id == id)
                    || (!call_id.is_empty() && tc.call_id == call_id))
        });
        if !finished {
            self.observe_item(id, call_id, name, arguments);
        }
    }

    /// Fold in a remote MCP approval request as a finished synthetic call.
    pub(crate) fn observe_approval(&mut self, id: &str, arguments: &str) {
        let name = crate::openai_hosted_tools::OPENAI_MCP_APPROVAL_TOOL;
        self.observe_item(id, id, name, arguments);
        self.mark_complete(id, id);
    }

    /// Fold in a finished `computer_call` as a call of the `computer` tool
    /// (EVE-1133). The client runs it; see `openresponses_protocol::computer`.
    pub(crate) fn observe_computer_call(&mut self, call_id: &str, arguments: &Value) {
        let name = crate::native_computer::COMPUTER_TOOL_NAME;
        self.observe_item(call_id, call_id, name, &arguments.to_string());
        self.mark_complete(call_id, call_id);
    }

    pub(crate) fn mark_complete(&mut self, id: &str, call_id: &str) {
        if let Some(entry) = self.calls.iter_mut().find(|tc| {
            (!id.is_empty() && tc.id == id) || (!call_id.is_empty() && tc.call_id == call_id)
        }) {
            entry.completed = true;
        }
    }

    /// The complete tool-call set observed so far, or `None` when it is empty
    /// or identical to the set already emitted.
    ///
    /// Always the full set, never a delta: the engine's stream reader
    /// *overwrites* its tool-call list on every `ToolCalls` event, so an event
    /// carrying only the newest call would drop the earlier ones.
    pub(crate) fn take_unemitted(&mut self) -> Option<Vec<ToolCall>> {
        let snapshot = self.snapshot();
        let signature: Vec<(String, String, String)> = snapshot
            .iter()
            .map(|tc| (tc.id.clone(), tc.name.clone(), tc.arguments.to_string()))
            .collect();
        if signature.is_empty() || signature == self.emitted {
            return None;
        }
        self.emitted = signature;
        Some(snapshot)
    }

    /// Calls handed on although the response itself ended incomplete. Their
    /// own arguments are complete (the item finished and parsed); the response
    /// was cut off after them. Observability only (see `llm_telemetry`).
    pub(crate) fn truncated_executed(&self, response_incomplete: bool) -> u32 {
        if !response_incomplete {
            return 0;
        }
        let count = self
            .calls
            .iter()
            .filter(|tc| tc.completed && !tc.name.is_empty())
            .filter(|tc| executable_arguments(&tc.arguments).is_some())
            .count();
        u32::try_from(count).unwrap_or(u32::MAX)
    }

    /// Calls the model started that can never run, so [`Self::snapshot`]
    /// withholds them: the item never finished (the response was cut off
    /// mid-call, or its done frame never arrived), or it finished with
    /// arguments that are not JSON. Reported as `tool_calls_dropped`; the
    /// engine's truncation gate decides what the model is told.
    pub(crate) fn dropped(&self) -> u32 {
        let count = self
            .calls
            .iter()
            .filter(|tc| !tc.name.is_empty())
            .filter(|tc| !tc.completed || executable_arguments(&tc.arguments).is_none())
            .count();
        u32::try_from(count).unwrap_or(u32::MAX)
    }

    pub(crate) fn snapshot(&self) -> Vec<ToolCall> {
        self.calls
            .iter()
            .filter(|tc| tc.completed && !tc.name.is_empty())
            .filter_map(|tc| {
                // THREAT[TM-LLM-041]: arguments that do not parse are a cut-off
                // or corrupt body. They used to fall back to `{}` so the tool
                // would reject them (EVE-1083), but `{}` is a valid call for a
                // tool whose fields are all optional, so it could run with
                // inputs the model never sent. The call is withheld instead and
                // counted in `dropped`; the engine tells the model it did not
                // run.
                let Some(arguments) = executable_arguments(&tc.arguments) else {
                    tracing::warn!(
                        tool = %tc.name,
                        call_id = %tc.call_id,
                        "OpenResponses: unparseable tool-call arguments, call withheld"
                    );
                    return None;
                };
                // A blank argument string runs as `{}`. That is right for a
                // tool without inputs, but it is also what a gateway that lost
                // the body looks like, and the tool then fails on a missing
                // field with nothing in the logs to say where `{}` came from.
                if tc.arguments.trim().is_empty() {
                    tracing::warn!(
                        tool = %tc.name,
                        call_id = %tc.call_id,
                        "OpenResponses: tool call finished with no arguments, running it with {{}}"
                    );
                }
                Some(ToolCall {
                    id: tc.call_id.clone(),
                    name: tc.name.clone(),
                    arguments,
                })
            })
            .collect()
    }
}

/// Whether a terminal response lists a function call as finished.
///
/// OpenRouter's non-streaming Muse responses list the first call with
/// `status: completed` and every later call of the same response with no
/// status at all. Those calls are as finished as the response that carries
/// them, so a missing status counts as finished when the response itself
/// completed. Any explicit status other than `completed`, or a missing one in
/// a response that did not complete, stays unfinished (TM-LLM-041).
pub(crate) fn function_call_finished(item: &Value, response: &Value) -> bool {
    match item.get("status") {
        None | Some(Value::Null) => {
            response.get("status").and_then(Value::as_str) == Some("completed")
        }
        Some(status) => status.as_str() == Some("completed"),
    }
}

/// The arguments a finished call runs with. An empty string is the ordinary
/// shape of a no-argument call and means `{}`; anything else must parse.
fn executable_arguments(raw: &str) -> Option<Value> {
    if raw.trim().is_empty() {
        return Some(json!({}));
    }
    serde_json::from_str(raw).ok()
}

/// Finish reason for a response that ended normally: what the stream already
/// derived, else `tool_calls` when the model ended on calls that were all
/// withheld (so the engine sees a tool turn whose calls were lost, not a
/// plain answer), else `stop`.
pub(crate) fn completed_finish_reason(existing: Option<String>, dropped: u32) -> String {
    existing.unwrap_or_else(|| if dropped > 0 { "tool_calls" } else { "stop" }.to_string())
}

/// Decode a completed native call only after its terminal item is available.
/// This keeps custom-call metadata intact while preserving the stream's normal
/// full-snapshot behavior for synchronous function calls.
#[expect(
    clippy::unwrap_used,
    reason = "Streaming metadata locks contain only internal state and never invoke user code; retain fail-closed poison handling"
)]
pub(crate) fn completed_tool_call_event(
    item: &Value,
    accumulated: &Mutex<ToolCallStream>,
    finish_reason: &Mutex<Option<String>>,
) -> Result<LlmStreamEvent> {
    let mut complete = item.clone();
    if item.get("type").and_then(Value::as_str) == Some("function_call") {
        let acc = accumulated.lock().unwrap();
        if let Some(tc) = acc
            .calls
            .iter()
            .find(|tc| item.get("id").and_then(Value::as_str) == Some(tc.id.as_str()))
        {
            for (field, value) in [
                ("arguments", &tc.arguments),
                ("name", &tc.name),
                ("call_id", &tc.call_id),
            ] {
                if complete.get(field).is_none() {
                    complete[field] = Value::String(value.clone());
                }
            }
        }
    }

    let call: crate::native_async::NativeToolCall = serde_json::from_value(complete)
        .map_err(|_| AgentLoopError::llm("invalid completed tool call"))?;
    *finish_reason.lock().unwrap() = Some("tool_calls".to_string());
    if call.is_async() || matches!(call, crate::native_async::NativeToolCall::Custom { .. }) {
        // Native calls are checkpointed verbatim, so they must be well formed.
        call.validate()?;
        let item_id = item.get("id").and_then(Value::as_str).unwrap_or_default();
        accumulated.lock().unwrap().mark_native(item_id, call.id());
        return Ok(LlmStreamEvent::NativeToolCall(call));
    }
    // A synchronous call joins the accumulator below: arguments that are not
    // JSON withhold that call (see `ToolCallStream::snapshot`) rather than
    // failing the turn over one malformed call.

    let crate::native_async::NativeToolCall::Function {
        call_id,
        name,
        arguments,
        ..
    } = call
    else {
        unreachable!()
    };
    let id = item
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or(&call_id)
        .to_string();
    let mut acc = accumulated.lock().unwrap();
    acc.observe_item(&id, &call_id, &name, &arguments);
    acc.mark_complete(&id, &call_id);
    Ok(acc
        .take_unemitted()
        .map(LlmStreamEvent::ToolCalls)
        .unwrap_or_else(|| LlmStreamEvent::TextDelta(String::new())))
}

/// Handle typed streaming events from the OpenResponses API
#[allow(clippy::too_many_arguments)]
#[expect(
    clippy::unwrap_used,
    reason = "Streaming metadata locks contain only internal state and never invoke user code; retain fail-closed poison handling"
)]
pub(crate) fn handle_streaming_event(
    event: StreamingEvent,
    input_tokens: &Mutex<u32>,
    output_tokens: &Mutex<u32>,
    cache_read_tokens: &Mutex<Option<u32>>,
    accumulated_tool_calls: &Mutex<ToolCallStream>,
    finish_reason: &Mutex<Option<String>>,
    deferred_events: &Mutex<Vec<LlmStreamEvent>>,
    model: String,
    retry_metadata: Option<Arc<RetryMetadata>>,
) -> LlmStreamEvent {
    match event {
        StreamingEvent::OutputTextDelta { delta, .. } => LlmStreamEvent::TextDelta(delta),

        StreamingEvent::ReasoningDelta { delta, .. } => LlmStreamEvent::ReasoningDelta {
            delta,
            summary: false,
        },

        StreamingEvent::ReasoningTextDelta { delta, .. } => LlmStreamEvent::ReasoningDelta {
            delta,
            summary: false,
        },

        StreamingEvent::ReasoningSummaryDelta { delta, .. } => {
            // A reasoning summary is a reasoning artifact, so it belongs on the
            // reasoning channel — flagged as a summary rather than raw
            // chain-of-thought. It must not become assistant text: that would
            // persist it as the model's answer and replay it as the model's own
            // prior output. See `knowledge/execution/events.md`.
            LlmStreamEvent::ReasoningDelta {
                delta,
                summary: true,
            }
        }

        StreamingEvent::FunctionCallArgumentsDelta { item_id, delta, .. } => {
            accumulated_tool_calls
                .lock()
                .unwrap()
                .observe_arguments_delta(&item_id, &delta);
            LlmStreamEvent::TextDelta(String::new())
        }

        StreamingEvent::OutputItemAdded { item, .. } => {
            match item {
                Some(types::OutputItem::FunctionCall {
                    id,
                    call_id,
                    name,
                    arguments,
                    ..
                }) => {
                    accumulated_tool_calls
                        .lock()
                        .unwrap()
                        .observe_item(&id, &call_id, &name, &arguments);
                    LlmStreamEvent::TextDelta(String::new())
                }
                // OpenAI Responses stamps the assistant item's phase on
                // `response.output_item.added`, i.e. before any text delta of
                // that item. Surface it as a best-effort streamed hint (EVE-774)
                // so consumers can classify commentary vs final answer while
                // streaming; the terminal Done metadata stays authoritative.
                Some(types::OutputItem::Message {
                    phase: Some(phase_str),
                    ..
                }) => match crate::execution_phase::ExecutionPhase::from_provider_str(&phase_str) {
                    Some(phase) => LlmStreamEvent::MessagePhase(phase),
                    None => LlmStreamEvent::TextDelta(String::new()),
                },
                _ => LlmStreamEvent::TextDelta(String::new()),
            }
        }

        StreamingEvent::OutputItemDone { item, .. } => {
            match item {
                Some(types::OutputItem::FunctionCall {
                    id,
                    call_id,
                    name,
                    arguments,
                    ..
                }) => {
                    // The done frame describes the finished call in full, so it
                    // is the authoritative record of it; the accumulator only
                    // fills in what streamed earlier.
                    let mut acc = accumulated_tool_calls.lock().unwrap();
                    acc.observe_item(&id, &call_id, &name, &arguments);
                    if let Some(tool_calls) = acc.take_unemitted() {
                        *finish_reason.lock().unwrap() = Some("tool_calls".to_string());
                        return LlmStreamEvent::ToolCalls(tool_calls);
                    }
                    LlmStreamEvent::TextDelta(String::new())
                }
                Some(types::OutputItem::Reasoning {
                    id,
                    summary,
                    content: _, // plaintext reasoning content is intentionally not propagated
                    encrypted_content,
                }) => {
                    // Plaintext reasoning content from the provider is intentionally
                    // dropped here so it never reaches persisted events. Only the
                    // provider's opaque encrypted artifact and curated summary text
                    // travel forward.
                    let safe_summary: Vec<String> = summary
                        .into_iter()
                        .filter_map(|part| match part {
                            types::ContentPart::SummaryText { text } => Some(text),
                            _ => None,
                        })
                        .collect();
                    tracing::debug!(
                        item_id = %id,
                        encrypted_len = encrypted_content.as_ref().map(|s| s.len()).unwrap_or(0),
                        summary_segments = safe_summary.len(),
                        "OpenResponses: received reasoning item"
                    );
                    let mut item =
                        crate::reasoning::ReasoningContentPart::opaque("openai").with_item_id(id);
                    if let Some(encrypted) = encrypted_content {
                        item = item.with_encrypted(encrypted);
                    }
                    if !safe_summary.is_empty() {
                        item = item.with_text(crate::reasoning::ReasoningText::Summary {
                            parts: safe_summary,
                        });
                    }
                    LlmStreamEvent::ReasoningItem(item)
                }
                _ => LlmStreamEvent::TextDelta(String::new()),
            }
        }

        StreamingEvent::ResponseCompleted { response, .. }
        | StreamingEvent::ResponseIncomplete { response, .. } => {
            // Reconcile against the response's own output list before ending
            // the stream. Every incremental frame is best-effort: one that is
            // dropped, reordered, or shaped differently by a gateway would
            // otherwise lose the call silently, and the finish reason below is
            // derived from what this driver emitted, so nothing downstream
            // could tell that apart from the model choosing to stop.
            if matches!(
                response.status,
                types::ResponseStatus::Completed | types::ResponseStatus::Incomplete
            ) {
                let mut acc = accumulated_tool_calls.lock().unwrap();
                acc.observe_response(&response.output);
                if let Some(tool_calls) = acc.take_unemitted() {
                    *finish_reason.lock().unwrap() = Some("tool_calls".to_string());
                    // The consumer overwrites its tool-call list on each event,
                    // so re-emitting the full set is a no-op when the
                    // incremental frames already delivered it.
                    deferred_events
                        .lock()
                        .unwrap()
                        .push(LlmStreamEvent::ToolCalls(tool_calls));
                }
            }

            // Extract usage
            if let Some(usage) = &response.usage {
                *input_tokens.lock().unwrap() = usage.input_tokens;
                *output_tokens.lock().unwrap() = usage.output_tokens;
                if let Some(details) = &usage.input_tokens_details {
                    *cache_read_tokens.lock().unwrap() = Some(details.cached_tokens);
                }
            }

            let dropped = accumulated_tool_calls.lock().unwrap().dropped();
            let reason = match response.status {
                types::ResponseStatus::Completed => {
                    completed_finish_reason(finish_reason.lock().unwrap().clone(), dropped)
                }
                types::ResponseStatus::Failed => {
                    tracing::warn!(
                        response_id = %response.id,
                        error = ?response.error,
                        "OpenResponsesDriver: response completed with 'failed' status"
                    );
                    "error".to_string()
                }
                types::ResponseStatus::Cancelled => "cancelled".to_string(),
                types::ResponseStatus::Incomplete => super::completion_contract::incomplete_reason(
                    response
                        .incomplete_details
                        .as_ref()
                        .map(|details| details.reason.as_str()),
                ),
                _ => "unknown".to_string(),
            };

            // Extract phase from the last assistant message in output items.
            // The API assigns the phase; we preserve it as-is for subsequent requests.
            let phase = response.output.iter().rev().find_map(|item| {
                if let types::OutputItem::Message { phase, .. } = item {
                    phase.clone()
                } else {
                    None
                }
            });

            let input = *input_tokens.lock().unwrap();
            let output = *output_tokens.lock().unwrap();
            let cached = *cache_read_tokens.lock().unwrap();
            let written = response
                .usage
                .as_ref()
                .and_then(|u| u.input_tokens_details.as_ref())
                .and_then(|d| d.cache_write_tokens);
            let reasoning_used = response
                .usage
                .as_ref()
                .and_then(|u| u.output_tokens_details.as_ref())
                .map(|d| d.reasoning_tokens);
            let provider_cost_usd = response.usage.as_ref().and_then(|u| u.cost);
            let mut hosted_tool_calls = std::collections::BTreeMap::new();
            if let Some(used) = response
                .usage
                .as_ref()
                .and_then(|u| u.server_tool_use.clone())
            {
                let usage = serde_json::json!({ "server_tool_use": used });
                super::hosted_tools::add_server_tool_use(&mut hosted_tool_calls, Some(&usage));
            }
            let web_citations = super::citations::web_citations(
                serde_json::to_value(&response.output).ok().as_ref(),
            );
            let incomplete = matches!(response.status, types::ResponseStatus::Incomplete);
            let provider_reason = incomplete
                .then_some(response.incomplete_details.as_ref())
                .flatten()
                .map(|details| details.reason.clone());
            let truncated_executed = accumulated_tool_calls
                .lock()
                .unwrap()
                .truncated_executed(incomplete);
            crate::llm_telemetry::warn_tool_calls_truncated_executed(
                "openai_responses",
                &model,
                truncated_executed,
                provider_reason.as_deref().unwrap_or(&reason),
            );
            crate::llm_telemetry::warn_tool_calls_dropped(
                "openai_responses",
                &model,
                dropped,
                provider_reason.as_deref().unwrap_or(&reason),
            );

            LlmStreamEvent::Done(Box::new(LlmCompletionMetadata {
                // `input` is OpenAI's cache-inclusive prompt count; normalize to
                // non-cached input (disjoint convention).
                total_tokens: Some(input + output),
                prompt_tokens: Some(
                    disjoint_prompt_tokens(input, cached).saturating_sub(written.unwrap_or(0)),
                ),
                completion_tokens: Some(output),
                cache_read_tokens: cached,
                cache_creation_tokens: written,
                cache_creation_12h_tokens: response
                    .usage
                    .as_ref()
                    .and_then(|u| u.input_tokens_details.as_ref())
                    .and_then(|d| d.cache_write_tokens_details.as_ref())
                    .map(|d| d.ttl_12h_tokens),
                reasoning_tokens: reasoning_used,
                provider_cost_usd,
                service_tier: response.service_tier,
                model: Some(model),
                response_model: Some(response.model),
                finish_reason: Some(reason),
                provider_finish_reason: provider_reason,
                tool_calls_dropped: dropped,
                tool_calls_truncated_executed: truncated_executed,
                retry_metadata: retry_metadata.map(|arc| (*arc).clone()),
                response_id: Some(response.id),
                phase,
                hosted_tool_calls,
                web_citations,
                ..Default::default()
            }))
        }

        StreamingEvent::Error { error, .. } => {
            tracing::warn!(
                error_code = error.code.as_deref().unwrap_or("none"),
                error_message = %error.message,
                "OpenResponsesDriver: received streaming error event from provider"
            );
            LlmStreamEvent::Error(crate::driver_registry::LlmStreamError::provider(
                error.code,
                None,
                error.message,
            ))
        }

        StreamingEvent::ResponseFailed { response, .. } => {
            let error = response.error.unwrap_or(types::Error {
                code: "processing_error".to_string(),
                message: "The provider failed while processing the response".to_string(),
            });
            tracing::warn!(
                response_id = %response.id,
                error_code = %error.code,
                error_message = %error.message,
                "OpenResponsesDriver: response failed in stream"
            );
            LlmStreamEvent::Error(crate::driver_registry::LlmStreamError::provider(
                Some(error.code),
                None,
                error.message,
            ))
        }

        StreamingEvent::RefusalDone { refusal, .. } => {
            LlmStreamEvent::Error(super::refusal::error(&refusal))
        }

        // All other events: emit empty delta to maintain stream continuity
        _ => LlmStreamEvent::TextDelta(String::new()),
    }
}

// ============================================================================
// OpenAI Responses API Types
// ============================================================================
