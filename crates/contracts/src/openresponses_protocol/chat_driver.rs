//! The `ChatDriver` implementation for the OpenResponses wire protocol.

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

use crate::error_causes::WithCauses as _;
use async_trait::async_trait;
use futures::StreamExt;
use http::header::HeaderMap;
use serde_json::Value;
use std::sync::{Arc, Mutex};

use crate::driver_registry::{
    ChatDriver, LlmCallConfig, LlmCompletionMetadata, LlmResponseStream, LlmStreamEvent, Message,
    disjoint_prompt_tokens,
};
use crate::error::{AgentLoopError, Result};
use crate::openresponses_types::StreamingEvent;

use super::*;

#[async_trait]
impl ChatDriver for OpenResponsesProtocolChatDriver {
    fn tool_request_projection(
        &self,
        endpoint: &crate::ProviderEndpoint,
        messages: &[Message],
        config: &LlmCallConfig,
    ) -> crate::ToolRequestProjection {
        if self
            .inline_changes_for(endpoint, messages, config)
            .is_some()
        {
            crate::ToolRequestProjection::BaselineWithChanges
        } else {
            crate::ToolRequestProjection::Current
        }
    }

    fn supports_native_non_streaming(&self) -> bool {
        self.request_extension
            .as_ref()
            .is_none_or(|extension| extension.supports_native_non_streaming())
    }

    async fn chat_completion_non_streaming(
        &self,
        endpoint: &crate::ProviderEndpoint,
        messages: Vec<Message>,
        config: &LlmCallConfig,
    ) -> Result<crate::driver_registry::LlmResponse> {
        let mut config = config.clone();
        config.prefer_non_streaming = true;
        self.chat_completion(endpoint, messages, &config).await
    }

    fn supports_stateful_responses(&self) -> bool {
        self.stateful_responses.unwrap_or(false)
    }

    #[expect(
        clippy::unwrap_used,
        reason = "Streaming metadata locks and checked item variants are internal invariants; retain fail-closed handling"
    )]
    async fn chat_completion_stream(
        &self,
        endpoint: &crate::runtime_provider::ProviderEndpoint,
        messages: Vec<Message>,
        config: &LlmCallConfig,
    ) -> Result<LlmResponseStream> {
        crate::openai_compat::validate_config(config)?;
        let api_url = endpoint.url("responses").ok_or_else(|| {
            AgentLoopError::Configuration("Open Responses provider has no base URL".to_string())
        })?;
        // Check the provider-specific model profile before sending native
        // Responses features. OpenAI-compatible gateways may share base model
        // metadata without supporting OpenAI-only extensions such as phases or
        // hosted tool_search.
        let supports_phases = self.native_phases;
        let supports_tool_search = self.hosted_tool_search;

        // Native computer tool (EVE-1133): which transcript calls replay as
        // computer items, decided on the full transcript before delta trimming.
        let native_computer = self.native_computer_for(config);
        // The native computer tool stands in for the `computer` function tool,
        // and native web search for the `web_search` one.
        let native_search = self.native_web_search_for(config).is_some();
        let mut replaced = Vec::new();
        if native_computer.is_some() {
            replaced.push(crate::native_computer::COMPUTER_TOOL_NAME);
        }
        if native_search {
            replaced.push(crate::native_web_search::WEB_SEARCH_FUNCTION_TOOL);
        }
        let inline_tool_changes = self.inline_changes_for(endpoint, &messages, config);
        // Inline mode sends the epoch's system prompt too; prompt text added
        // since rides in the changes' notes.
        let sent = crate::tool_changes::with_system_prompt(
            &messages,
            config
                .system_prompt_baseline
                .as_deref()
                .filter(|_| inline_tool_changes.is_some()),
        );
        let (instructions, transcript_input_items) = Self::build_input_with_reasoning(
            &sent,
            supports_phases,
            inline_tool_changes,
            self.plaintext_reasoning_provider,
        );
        // One message can render several input items (for example tool output
        // followed by an inline tool change). Exclude the entire volatile message,
        // not just its last serialized item, from explicit cache boundaries.
        let volatile_input_items = if config.volatile_suffix_len == 0 {
            0
        } else {
            Self::build_input_with_reasoning(
                &sent[sent.len().saturating_sub(config.volatile_suffix_len)..],
                supports_phases,
                inline_tool_changes,
                self.plaintext_reasoning_provider,
            )
            .1
            .len()
        };
        let computer_call_ids = if native_computer.is_some() {
            super::computer::computer_call_ids(&transcript_input_items)
        } else {
            Default::default()
        };
        let mut transcript_input_items =
            super::hosted_tools::replay_mcp_approvals(transcript_input_items);
        let update_state = config.reasoning_state.as_ref().filter(|_| {
            supports_phases
                && crate::reasoning_updates::supports_configuration_updates(&config.model)
        });
        if let Some(state) = update_state {
            if !state.is_supported() {
                return Err(AgentLoopError::Configuration(
                    "unsupported Astra configuration effort".into(),
                ));
            }
            if let Some(effort) = state.pending {
                // Insert before the fresh input, not before the preceding
                // assistant output, so delta trimming and fallback agree.
                let delta_len = compute_delta_input_items(transcript_input_items.clone()).len();
                let boundary = transcript_input_items.len() - delta_len;
                transcript_input_items.insert(boundary, configuration_update_item(effort));
            }
            transcript_input_items = coalesce_configuration_updates(transcript_input_items);
        } else {
            transcript_input_items
                .retain(|item| !matches!(item, ResponsesInputItem::ConfigurationUpdate { .. }));
        }
        let full_replay_input_items = transcript_input_items.clone();

        // Only chain via `previous_response_id` when the endpoint actually persists
        // responses server-side. Stateless OpenAI-compatible gateways (OpenRouter,
        // Gemini compat, …) accept the field but ignore it, so chaining there drops
        // the conversation from turn 2 onward (EVE-523). For those we send no
        // continuation handle and replay the full transcript in `input` below.
        let mut previous_response_id = if self.stateful_responses.unwrap_or(false) {
            config.previous_response_id.clone()
        } else {
            None
        };

        // Cacheable instructions move into input. Replaying the full
        // transcript avoids appending that developer prefix again on every
        // previous_response_id continuation (instructions normally do not persist).
        if uses_cacheable_instructions(
            config,
            self.native_prompt_cache_options,
            crate::openai_protocol::is_openai_api_url(&api_url),
        ) {
            previous_response_id = None;
        }

        // Native compact output replaces history through its durable source
        // boundary. Messages supplied here are the raw suffix written after that
        // boundary, so append them without rewriting or trimming the checkpoint.
        // This is mutually exclusive with server-side continuation state.
        let input_items = match &config.provider_opaque_context {
            Some(crate::driver_registry::ProviderOpaqueContext::OpenResponsesCompact {
                output,
                reasoning_state,
            }) => {
                previous_response_id = None;
                let mut input_items: Vec<_> = output.iter().map(ResponsesInputItem::from).collect();
                if update_state.is_some()
                    && let Some(effort) = reasoning_state.as_ref().and_then(|state| state.effective)
                {
                    input_items.push(configuration_update_item(effort));
                }
                input_items.extend(transcript_input_items);
                coalesce_configuration_updates(input_items)
            }
            Some(_) | None => {
                finalize_input_for_request(transcript_input_items, &previous_response_id)
            }
        };

        let input_items = super::computer::replay_computer_calls(input_items, &computer_call_ids);

        // Inline changes keep the epoch's baseline as `tools`; the changes
        // since ride in `input`.
        let sent_tools = match (inline_tool_changes, config.tool_baseline.as_deref()) {
            (Some(_), Some(baseline)) => baseline,
            _ => config.tools.as_slice(),
        };
        let function_tools: Vec<ToolDefinition> = sent_tools
            .iter()
            .filter(|tool| !replaced.contains(&tool.name()))
            .cloned()
            .collect();
        let mut tools = if function_tools.is_empty() {
            None
        } else if let Some(ref ts_config) = config.tool_search {
            if ts_config.enabled && supports_tool_search {
                Some(Self::convert_tools_with_search(
                    &function_tools,
                    ts_config.threshold,
                ))
            } else {
                Some(Self::convert_tools(&function_tools))
            }
        } else {
            Some(Self::convert_tools(&function_tools))
        };
        let hosted_tools = self.hosted_tools_for(config)?;
        if !hosted_tools.is_empty() {
            tools
                .get_or_insert_with(Vec::new)
                .extend(hosted_tools.into_iter().map(ResponsesTool::Hosted));
        }

        let should_include_reasoning = config
            .reasoning_effort
            .is_some_and(|effort| effort.requests_reasoning())
            || update_state.is_some();
        let mut request = self.completion_request(
            config,
            input_items,
            instructions,
            previous_response_id,
            tools,
            update_state.is_some(),
        );
        request.stream = !(config.prefer_non_streaming
            && !config.limits.needs_incremental_events()
            && self.supports_native_non_streaming()
            && !(self.background_mode && super::background::wants_background(config)));

        // Log request details for debugging LLM errors.
        // Only log request shape to avoid leaking prompt or metadata contents.
        {
            let tool_count = request.tools.as_ref().map_or(0, |t| t.len());
            let input_count = request.input.len();
            let has_instructions = request.instructions.is_some();
            let has_reasoning = request.reasoning.is_some();
            let has_previous_response = request.previous_response_id.is_some();
            tracing::debug!(
                model = %request.model,
                input_items = input_count,
                tool_count = tool_count,
                has_instructions = has_instructions,
                has_reasoning = has_reasoning,
                has_previous_response = has_previous_response,
                api_url = %api_url,
                "OpenResponsesDriver: sending request"
            );
        }

        // Serialize the vendor-neutral request, then let any provider-specific
        // extension (e.g. OpenRouter) layer extra fields and headers onto it.
        let mut background = self.background_mode && super::background::wants_background(config);
        let mut request_body = self.finish_request_body(
            &request,
            endpoint,
            &api_url,
            config,
            volatile_input_items,
            background,
        )?;
        let mut extension_headers = HeaderMap::new();
        if let Some(extension) = &self.request_extension {
            extension.decorate_headers(&mut extension_headers, config)?;
        }

        // The call's identity is the request as first built, so a durable
        // retry recognises the response an earlier attempt left running.
        let background_responses = background.then(|| {
            super::background::BackgroundResponses::new(
                self.http_client(),
                endpoint,
                &api_url,
                &extension_headers,
                config,
                &request_body,
            )
        });
        let reattached = match &background_responses {
            Some(responses) => responses.reattach().await,
            None => None,
        };
        let attached_id = reattached.as_ref().map(|(_, id)| id.clone());

        // Establish the SSE stream, transparently reconnecting on a transport
        // failure that lands before the first event is decoded (the "error
        // decoding response body" flake). Header-phase retries (429/5xx and
        // transient send failures) are handled inside the per-attempt send.
        // Opt-in WebSocket transport (see `websocket.rs`). `None` means it was
        // not wanted or failed before committing, and the call goes over SSE.
        #[cfg(all(feature = "responses-websocket", not(target_arch = "wasm32")))]
        let websocket_stream = match reattached {
            None if request.stream && self.websocket.wants(config, background) => {
                super::websocket_transport::open_stream(
                    endpoint,
                    &api_url,
                    &request_body,
                    &extension_headers,
                    config,
                )
                .await
            }
            _ => None,
        };
        #[cfg(any(not(feature = "responses-websocket"), target_arch = "wasm32"))]
        let websocket_stream: Option<crate::stream_reconnect::SseStream> = None;

        let first_connect = match (reattached, websocket_stream) {
            (Some((stream, _)), _) | (None, Some(stream)) => {
                Ok((stream, RetryMetadata::default(), None))
            }
            (None, None) => {
                self.connect_response(
                    endpoint,
                    &api_url,
                    &request_body,
                    &extension_headers,
                    config,
                )
                .await
            }
        };
        let first_connect = match first_connect {
            Err(error) if background && super::background::is_rejection(&error) => {
                tracing::warn!(model = %request.model, error = %error.with_causes(), "background mode rejected; retrying in foreground");
                background = false;
                super::background::mark(&mut request_body, false);
                self.connect_response(
                    endpoint,
                    &api_url,
                    &request_body,
                    &extension_headers,
                    config,
                )
                .await
            }
            other => other,
        };
        let first_connect = match first_connect {
            Err(error)
                if request.previous_response_id.is_some()
                    && self
                        .request_extension
                        .as_ref()
                        .is_none_or(|extension| extension.allow_stateless_recovery())
                    && is_missing_tool_output_continuation_error(&error) =>
            {
                // The provider lost or rejected its continuation state. The
                // rejected 400 executed no tools, so safely retry once without
                // the opaque handle and replay the locally complete transcript.
                // Full replay runs the same pair repair used by ordinary
                // stateless requests, preserving completed tool outputs without
                // re-running their side effects.
                tracing::warn!(
                    model = %request.model,
                    "stateful Responses continuation rejected for missing tool output; retrying once with repaired stateless replay"
                );
                request.previous_response_id = None;
                request.include = should_include_reasoning
                    .then(|| vec!["reasoning.encrypted_content".to_string()]);
                request.input = coalesce_configuration_updates(
                    repair_unpaired_function_call_items(full_replay_input_items),
                );
                request.prompt_cache_key = Self::build_prompt_cache_key(
                    config,
                    &request.input,
                    &request.instructions,
                    &request.tools,
                );
                request_body = self.finish_request_body(
                    &request,
                    endpoint,
                    &api_url,
                    config,
                    volatile_input_items,
                    background,
                )?;
                self.connect_response(
                    endpoint,
                    &api_url,
                    &request_body,
                    &extension_headers,
                    config,
                )
                .await
            }
            other => other,
        };
        let (event_stream, retry_metadata, provider_request_id) = match first_connect {
            Ok(connected) => connected,
            Err(error)
                if is_rejected_reasoning_replay_error(&error)
                    && strip_replayed_reasoning(&mut request.input) =>
            {
                // Replayed reasoning is opaque provider state with a lifetime
                // of its own: it expires or stops decrypting while the
                // transcript is still good. The 400 executed nothing, so retry
                // once without it; the model loses its prior chain of thought,
                // not the conversation. Later turns may hit this again, since
                // the transcript keeps the stale artifacts, and recover the
                // same way.
                tracing::warn!(
                    model = %request.model,
                    "provider rejected replayed reasoning; retrying once without it"
                );
                request.prompt_cache_key = Self::build_prompt_cache_key(
                    config,
                    &request.input,
                    &request.instructions,
                    &request.tools,
                );
                request_body = self.finish_request_body(
                    &request,
                    endpoint,
                    &api_url,
                    config,
                    volatile_input_items,
                    background,
                )?;
                self.connect_response(
                    endpoint,
                    &api_url,
                    &request_body,
                    &extension_headers,
                    config,
                )
                .await?
            }
            Err(error) => return Err(error),
        };
        // The body as finally sent (background may have been switched off
        // above), captured only when the call asked for it.
        let captured_request = config.capture_request.then(|| request_body.clone());
        let event_stream = match background_responses.filter(|_| background) {
            Some(responses) => super::background::resumable(event_stream, responses, attached_id),
            None => event_stream,
        };

        let refusal = Arc::new(Mutex::new(super::refusal::RefusalState::default()));
        let trailing_refusal = Arc::clone(&refusal);
        let model = config.model.clone();
        let input_tokens = Arc::new(Mutex::new(0u32));
        let output_tokens = Arc::new(Mutex::new(0u32));
        let cache_read_tokens = Arc::new(Mutex::new(Option::<u32>::None));
        let accumulated_tool_calls = Arc::new(Mutex::new(ToolCallStream::default()));
        let finish_reason = Arc::new(Mutex::new(Option::<String>::None));
        // Events a single SSE frame needs to emit *before* the one it maps to.
        // Only the terminal frame uses it: reconciling the response's own
        // function-call list has to reach the consumer ahead of `Done`, which
        // ends the stream for it.
        let deferred_events = Arc::new(Mutex::new(Vec::<LlmStreamEvent>::new()));
        // Share retry metadata with stream closure (only set if retries occurred)
        let shared_retry_metadata = if retry_metadata.had_retries() {
            Some(Arc::new(retry_metadata))
        } else {
            None
        };

        let plaintext_reasoning_provider = self.plaintext_reasoning_provider;
        let required_completion = self.required_completion;
        let completed = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let observed_completion = completed.clone();
        let frame_deferred_events = Arc::clone(&deferred_events);
        let converted_stream: LlmResponseStream = Box::pin(event_stream.then(move |result| {
            let refusal = Arc::clone(&refusal);
            let model = model.clone();
            let input_tokens = Arc::clone(&input_tokens);
            let output_tokens = Arc::clone(&output_tokens);
            let cache_read_tokens = Arc::clone(&cache_read_tokens);
            let accumulated_tool_calls = Arc::clone(&accumulated_tool_calls);
            let finish_reason = Arc::clone(&finish_reason);
            let deferred_events = Arc::clone(&frame_deferred_events);
            let retry_metadata_for_done = shared_retry_metadata.clone();
            let observed_completion = observed_completion.clone();

            async move {
                match result {
                    Ok(event) => {
                        let event_data = &event.data;
                        let parsed_frame = serde_json::from_str::<Value>(event_data);
                        if let Ok(frame) = &parsed_frame
                            && let Some(event) = refusal.lock().unwrap().observe(frame)
                        {
                            observed_completion.store(true, std::sync::atomic::Ordering::Relaxed);
                            return Ok(event);
                        }
                        if required_completion && let Ok(frame) = &parsed_frame {
                                if let Some(event) = super::completion_contract::terminal(frame) {
                                    observed_completion.store(true, std::sync::atomic::Ordering::Relaxed);
                                    return Ok(event);
                                }
                                if frame["type"] == "response.completed" {
                                    observed_completion.store(true, std::sync::atomic::Ordering::Relaxed);
                                }
                        }

                        // OpenAI-compatible gateways (e.g. OpenRouter) terminate the
                        // Responses SSE stream with a chat-completions-style `[DONE]`
                        // sentinel, which OpenAI's native Responses API does not send.
                        // It is not JSON, so skip it instead of surfacing a spurious
                        // "Failed to parse event" error after the real completion.
                        if event_data == "[DONE]" {
                            return Ok(LlmStreamEvent::TextDelta(String::new()));
                        }

                        // A custom tool call is not represented by the typed
                        // Responses event enum. Decode completed calls before
                        // that enum so its native metadata reaches the runtime.
                        if let Ok(json) = &parsed_frame
                            && json.get("type").and_then(Value::as_str)
                                == Some("response.output_item.done")
                            && let Some(item) = json.get("item")
                            && matches!(
                                item.get("type").and_then(Value::as_str),
                                Some("function_call" | "custom_tool_call")
                            )
                        {
                            return completed_tool_call_event(
                                item,
                                &accumulated_tool_calls,
                                &finish_reason,
                            );
                        }

                        // Hosted tool items are not in the typed enum either.
                        if let Some(event) = super::hosted_tools::hosted_call_event(event_data) {
                            return Ok(event);
                        }

                        // Try to parse as typed StreamingEvent first for type safety
                        if let Ok(streaming_event) =
                            serde_json::from_str::<StreamingEvent>(event_data)
                        {
                            if let Some(provider) = plaintext_reasoning_provider
                                && let StreamingEvent::OutputItemDone { item: Some(crate::openresponses_types::OutputItem::Reasoning { id, content, .. }), .. } = &streaming_event
                            {
                                let text = content.as_deref().unwrap_or_default().iter().filter_map(|part| match part {
                                    crate::openresponses_types::ContentPart::ReasoningText { text } => Some(text.as_str()),
                                    _ => None,
                                }).collect::<String>();
                                return Ok(LlmStreamEvent::ReasoningItem(
                                    crate::reasoning::ReasoningContentPart::opaque(provider)
                                        .with_item_id(id)
                                        .with_text(crate::reasoning::ReasoningText::Plain { text }),
                                ));
                            }
                            return Ok(handle_streaming_event(
                                streaming_event,
                                &input_tokens,
                                &output_tokens,
                                &cache_read_tokens,
                                &accumulated_tool_calls,
                                &finish_reason,
                                &deferred_events,
                                model,
                                retry_metadata_for_done,
                            ));
                        }

                        // Fallback: parse as generic JSON for backwards compatibility
                        match parsed_frame {
                            Ok(json) => {
                                let event_type = json.get("type").and_then(|t| t.as_str());

                                match event_type {
                                    Some("response.output_text.delta") => {
                                        // Text delta
                                        if let Some(delta) =
                                            json.get("delta").and_then(|d| d.as_str())
                                        {
                                            Ok(LlmStreamEvent::TextDelta(delta.to_string()))
                                        } else {
                                            Ok(LlmStreamEvent::TextDelta(String::new()))
                                        }
                                    }

                                    Some("response.function_call_arguments.delta") => {
                                        // Function call arguments delta
                                        if let (Some(item_id), Some(delta)) = (
                                            json.get("item_id").and_then(|c| c.as_str()),
                                            json.get("delta").and_then(|d| d.as_str()),
                                        ) {
                                            accumulated_tool_calls
                                                .lock()
                                                .unwrap()
                                                .observe_arguments_delta(item_id, delta);
                                        }
                                        Ok(LlmStreamEvent::TextDelta(String::new()))
                                    }

                                    Some("response.output_item.added") => {
                                        // New output item added - may be a function
                                        // call or an assistant message carrying a
                                        // native phase.
                                        let item_type = json
                                            .get("item")
                                            .and_then(|i| i.get("type"))
                                            .and_then(|t| t.as_str());
                                        if item_type == Some("function_call") {
                                            let item = json.get("item").unwrap();
                                            let field = |key: &str| {
                                                item.get(key).and_then(|v| v.as_str()).unwrap_or("")
                                            };
                                            accumulated_tool_calls.lock().unwrap().observe_item(
                                                field("id"),
                                                field("call_id"),
                                                field("name"),
                                                field("arguments"),
                                            );
                                        } else if item_type == Some("message") {
                                            // Surface the assistant item's native
                                            // phase mid-stream as a best-effort hint
                                            // (EVE-774); Done metadata stays
                                            // authoritative.
                                            if let Some(phase) = json
                                                .get("item")
                                                .and_then(|i| i.get("phase"))
                                                .and_then(|p| p.as_str())
                                                .and_then(
                                                    crate::execution_phase::ExecutionPhase::from_provider_str,
                                                )
                                            {
                                                return Ok(LlmStreamEvent::MessagePhase(phase));
                                            }
                                        }
                                        Ok(LlmStreamEvent::TextDelta(String::new()))
                                    }

                                    Some("response.output_item.done") => {
                                        // Output item completed - check if it's a function call
                                        if let Some(item) = json.get("item")
                                            && let Some((call_id, arguments)) =
                                                crate::openai_computer::computer_call_arguments(item)
                                        {
                                            // A native computer call is a client
                                            // tool call: the agent loop runs it.
                                            let mut acc = accumulated_tool_calls.lock().unwrap();
                                            acc.observe_computer_call(&call_id, &arguments);
                                            if let Some(tool_calls) = acc.take_unemitted() {
                                                *finish_reason.lock().unwrap() =
                                                    Some("tool_calls".to_string());
                                                return Ok(LlmStreamEvent::ToolCalls(tool_calls));
                                            }
                                        } else if let Some(item) = json.get("item")
                                            && let Some((id, arguments)) =
                                                super::hosted_tools::mcp_approval_call(item)
                                        {
                                            // An MCP approval pauses like a tool call.
                                            let mut acc = accumulated_tool_calls.lock().unwrap();
                                            acc.observe_approval(&id, &arguments);
                                            if let Some(tool_calls) = acc.take_unemitted() {
                                                *finish_reason.lock().unwrap() =
                                                    Some("tool_calls".to_string());
                                                return Ok(LlmStreamEvent::ToolCalls(tool_calls));
                                            }
                                        } else if let Some(item) = json.get("item")
                                            && item.get("type").and_then(|t| t.as_str())
                                                == Some("function_call")
                                        {
                                            // The done frame describes the
                                            // finished call in full, so it is the
                                            // authoritative record of it; the
                                            // accumulator only fills in what
                                            // streamed earlier.
                                            let field = |key: &str| {
                                                item.get(key).and_then(|v| v.as_str()).unwrap_or("")
                                            };
                                            let mut acc = accumulated_tool_calls.lock().unwrap();
                                            acc.observe_item(
                                                field("id"),
                                                field("call_id"),
                                                field("name"),
                                                field("arguments"),
                                            );
                                            if let Some(tool_calls) = acc.take_unemitted() {
                                                *finish_reason.lock().unwrap() =
                                                    Some("tool_calls".to_string());
                                                return Ok(LlmStreamEvent::ToolCalls(tool_calls));
                                            }
                                        }
                                        Ok(LlmStreamEvent::TextDelta(String::new()))
                                    }

                                    Some("response.completed")
                                    | Some("response.incomplete")
                                    | Some("response.done") => {
                                        // Response completed - extract usage
                                        let response_obj = json.get("response").unwrap_or(&json);

                                        // Reconcile against the response's own output list before ending
                                        // the stream. Every incremental frame is best-effort: one that is
                                        // dropped, reordered, or shaped differently by a gateway would
                                        // otherwise lose the call silently, and the finish reason below is
                                        // derived from what this driver emitted, so nothing downstream
                                        // could tell that apart from the model choosing to stop.
                                        if matches!(
                                            response_obj.get("status").and_then(Value::as_str),
                                            Some("completed" | "incomplete")
                                        ) {
                                            let mut acc =
                                                accumulated_tool_calls.lock().unwrap();
                                            acc.observe_response_json(response_obj);
                                            if let Some(tool_calls) = acc.take_unemitted() {
                                                *finish_reason.lock().unwrap() =
                                                    Some("tool_calls".to_string());
                                                deferred_events
                                                    .lock()
                                                    .unwrap()
                                                    .push(LlmStreamEvent::ToolCalls(tool_calls));
                                            }
                                        }

                                        // Authoritative per-request cost from OpenAI-compatible
                                        // gateways (e.g. OpenRouter `usage.cost`, in USD credits).
                                        let mut provider_cost_usd: Option<f64> = None;
                                        if let Some(usage) = response_obj.get("usage") {
                                            if let Some(input) =
                                                usage.get("input_tokens").and_then(|t| t.as_u64())
                                            {
                                                *input_tokens.lock().unwrap() = input as u32;
                                            }
                                            if let Some(output) =
                                                usage.get("output_tokens").and_then(|t| t.as_u64())
                                            {
                                                *output_tokens.lock().unwrap() = output as u32;
                                            }
                                            // Check for cached tokens
                                            if let Some(details) = usage.get("input_tokens_details")
                                                && let Some(cached) = details
                                                    .get("cached_tokens")
                                                    .and_then(|t| t.as_u64())
                                            {
                                                *cache_read_tokens.lock().unwrap() =
                                                    Some(cached as u32);
                                            }
                                            provider_cost_usd =
                                                usage.get("cost").and_then(|c| c.as_f64());
                                        }

                                        // Determine finish reason from status
                                        let status = response_obj
                                            .get("status")
                                            .and_then(|s| s.as_str())
                                            .unwrap_or("unknown");

                                        let (dropped, truncated_executed) = {
                                            let acc = accumulated_tool_calls.lock().unwrap();
                                            (
                                                acc.dropped(),
                                                acc.truncated_executed(status == "incomplete"),
                                            )
                                        };
                                        let reason = match status {
                                            "completed" => completed_finish_reason(
                                                finish_reason.lock().unwrap().clone(),
                                                dropped,
                                            ),
                                            "failed" => {
                                                let error_detail = response_obj
                                                    .get("error")
                                                    .map(|e| e.to_string())
                                                    .unwrap_or_else(|| "no error detail".into());
                                                tracing::warn!(
                                                    response_error = %error_detail,
                                                    "OpenResponsesDriver: response completed with 'failed' status (fallback parser)"
                                                );
                                                "error".to_string()
                                            }
                                            "incomplete" => super::completion_contract::incomplete_reason(
                                                response_obj.pointer("/incomplete_details/reason").and_then(Value::as_str),
                                            ),
                                            "cancelled" => "cancelled".to_string(),
                                            other => other.to_string(),
                                        };

                                        // Extract phase from the last assistant message in output items
                                        let phase = response_obj
                                            .get("output")
                                            .and_then(|o| o.as_array())
                                            .and_then(|items| {
                                                items.iter().rev().find_map(|item| {
                                                    if item.get("type")?.as_str()? == "message"
                                                        && item.get("role")?.as_str()?
                                                            == "assistant"
                                                    {
                                                        item.get("phase")?
                                                            .as_str()
                                                            .map(String::from)
                                                    } else {
                                                        None
                                                    }
                                                })
                                            });

                                        let input = *input_tokens.lock().unwrap();
                                        let output = *output_tokens.lock().unwrap();
                                        let cached = *cache_read_tokens.lock().unwrap();
                                        let written = response_obj.pointer("/usage/input_tokens_details/cache_write_tokens")
                                            .and_then(Value::as_u64).map(|n| n.min(u32::MAX as u64) as u32);
                                        let reasoning_used = response_obj.pointer("/usage/output_tokens_details/reasoning_tokens")
                                            .and_then(Value::as_u64).map(|n| n.min(u32::MAX as u64) as u32);

                                        Ok(LlmStreamEvent::Done(Box::new(LlmCompletionMetadata {
                                            // `input` is OpenAI's cache-inclusive prompt count;
                                            // normalize to non-cached input (disjoint convention).
                                            total_tokens: Some(input + output),
                                            prompt_tokens: Some(disjoint_prompt_tokens(input, cached).saturating_sub(written.unwrap_or(0))),
                                            completion_tokens: Some(output),
                                            cache_read_tokens: cached,
                                            cache_creation_tokens: written,
                                            cache_creation_12h_tokens: response_obj.pointer("/usage/input_tokens_details/cache_write_tokens_details/ttl_12h_tokens")
                                                .and_then(Value::as_u64).map(|n| n.min(u32::MAX as u64) as u32),
                                            reasoning_tokens: reasoning_used,
                                            provider_cost_usd,
                                            service_tier: response_obj
                                                .get("service_tier")
                                                .and_then(Value::as_str)
                                                .map(str::to_owned),
                                            model: Some(model),
                                            response_model: response_obj
                                                .get("model")
                                                .and_then(Value::as_str)
                                                .map(str::to_owned),
                                            finish_reason: Some(reason),
                                            retry_metadata: retry_metadata_for_done
                                                .map(|arc| (*arc).clone()),
                                            response_id: response_obj
                                                .get("id")
                                                .and_then(Value::as_str)
                                                .map(str::to_owned),
                                            phase,
                                            provider_finish_reason: response_obj
                                                .pointer("/incomplete_details/reason")
                                                .and_then(Value::as_str)
                                                .map(str::to_owned),
                                            tool_calls_dropped: dropped,
                                            tool_calls_truncated_executed: truncated_executed,
                                            hosted_tool_calls:
                                                super::hosted_tools::hosted_tool_calls(response_obj),
                                            web_citations: super::citations::web_citations(
                                                response_obj.get("output"),
                                            ),
                                            ..Default::default()
                                        })))
                                    }

                                    Some("error") => {
                                        // Error event (fallback JSON path)
                                        let error_code = json
                                            .get("error")
                                            .and_then(|e| e.get("code"))
                                            .and_then(|c| c.as_str())
                                            .unwrap_or("unknown");
                                        let error_msg = json
                                            .get("error")
                                            .and_then(|e| e.get("message"))
                                            .and_then(|m| m.as_str())
                                            .unwrap_or("Unknown error");
                                        tracing::warn!(
                                            error_code = error_code,
                                            error_message = error_msg,
                                            raw_error = %json.get("error").unwrap_or(&json),
                                            "OpenResponsesDriver: received streaming error event (fallback parser)"
                                        );
                                        Ok(LlmStreamEvent::Error(
                                            crate::driver_registry::LlmStreamError::provider(
                                                (error_code != "unknown")
                                                    .then_some(error_code.to_string()),
                                                None,
                                                error_msg,
                                            ),
                                        ))
                                    }

                                    _ => {
                                        // Other event types - ignore
                                        Ok(LlmStreamEvent::TextDelta(String::new()))
                                    }
                                }
                            }
                            Err(e) => Ok(LlmStreamEvent::Error(
                                format!("Failed to parse event: {}", e).into(),
                            )),
                        }
                    }
                    Err(e) => Ok(refusal.lock().unwrap().finish().unwrap_or_else(||
                        LlmStreamEvent::Error(format!("Stream error: {}", e).into())
                    )),
                }
            }
        }));

        let converted_stream: LlmResponseStream = Box::pin(
            converted_stream.chain(
                futures::stream::once(
                    async move { trailing_refusal.lock().unwrap().finish().map(Ok) },
                )
                .filter_map(futures::future::ready),
            ),
        );

        // Flush whatever the frame queued ahead of the event it mapped to. The
        // per-frame closure is 1:1 by construction, so this is the only place a
        // frame can widen into several events.
        let converted_stream: LlmResponseStream =
            Box::pin(converted_stream.flat_map(move |item| {
                let queued = std::mem::take(&mut *deferred_events.lock().unwrap());
                let mut batch: Vec<Result<LlmStreamEvent>> = queued.into_iter().map(Ok).collect();
                batch.push(item);
                futures::stream::iter(batch)
            }));

        // Strict decoding uses null to represent an omitted optional field.
        // Restore our own wire conversion before the runtime records a call or
        // binds approval to its arguments. Deferred/non-strict stubs stay intact.
        let argument_tools = config.tools.clone();
        let converted_stream: LlmResponseStream = Box::pin(converted_stream.map(move |event| {
            event.map(|mut event| {
                if let LlmStreamEvent::Done(metadata) = &mut event {
                    metadata.provider_request_id = provider_request_id.clone();
                }
                if let LlmStreamEvent::ToolCalls(calls) = &mut event {
                    crate::tool_schema_compat::restore_strict_openai_tool_calls(
                        &argument_tools,
                        calls,
                    );
                }
                event
            })
        }));

        if required_completion {
            return Ok(Box::pin(converted_stream.chain(futures::stream::once(
                async move {
                    if completed.load(std::sync::atomic::Ordering::Relaxed) {
                        Ok(LlmStreamEvent::TextDelta(String::new()))
                    } else {
                        Ok(LlmStreamEvent::Error(crate::LlmStreamError::provider(
                            Some("malformed_response".to_owned()),
                            None,
                            "The provider stream ended before response.completed.",
                        )))
                    }
                },
            ))));
        }
        Ok(crate::driver_helpers::attach_request_body(
            converted_stream,
            captured_request,
        ))
    }

    fn supports_compact(&self) -> bool {
        // Delegate to the inherent method
        OpenResponsesProtocolChatDriver::supports_compact(self)
    }

    /// The Responses API accepts the top-level `parallel_tool_calls` boolean.
    fn supports_parallel_tool_calls(&self, _model: &str) -> bool {
        true
    }

    /// Structured output goes out as `text.format`.
    fn supports_response_format(&self, _model: &str) -> bool {
        true
    }

    async fn compact(
        &self,
        endpoint: &crate::runtime_provider::ProviderEndpoint,
        request: crate::openresponses_protocol::CompactRequest,
    ) -> Result<Option<crate::openresponses_protocol::CompactResponse>> {
        // Delegate to the inherent method and wrap in Some
        Ok(Some(
            OpenResponsesProtocolChatDriver::compact(self, endpoint, request).await?,
        ))
    }
}

impl OpenResponsesProtocolChatDriver {
    /// Serialize a request into the body actually sent: provider extension
    /// fields, cache options, background marking, then validation. Recovery
    /// retries rebuild through here so they send exactly what a first attempt
    /// with the same request would.
    fn finish_request_body(
        &self,
        request: &ResponsesRequest,
        endpoint: &crate::runtime_provider::ProviderEndpoint,
        api_url: &str,
        config: &LlmCallConfig,
        volatile_input_items: usize,
        background: bool,
    ) -> Result<Value> {
        let mut body = serde_json::to_value(request)
            .map_err(|e| AgentLoopError::llm(format!("Failed to serialize request: {e}")))?;
        if let Some(extension) = &self.request_extension {
            extension.decorate(&mut body, config)?;
        }
        apply_cache_options(
            &mut body,
            config,
            self.native_prompt_cache_options,
            crate::openai_protocol::is_openai_api_url(api_url),
            volatile_input_items,
        );
        super::background::mark(&mut body, background);
        crate::openai_compat::validate_body(&body, endpoint, true)?;
        Ok(body)
    }
}
