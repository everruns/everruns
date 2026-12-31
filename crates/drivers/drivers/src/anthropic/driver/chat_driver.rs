#[cfg(not(target_arch = "wasm32"))]
#[path = "batch.rs"]
mod batch;

use async_trait::async_trait;
use chrono::DateTime;
use everruns_contracts::error_causes::WithCauses as _;
use futures::StreamExt;

use super::*;

/// `speed: "fast"` when the turn asks for fast (or OpenAI's `priority`, which
/// the runtime treats as the same tier) and the model profile offers it.
/// The runtime already strips speeds a profile does not list; checking the
/// profile here keeps a direct driver caller from sending a field that
/// Anthropic rejects on models without fast mode.
pub(super) fn fast_mode(
    speed: Option<&str>,
    profile: Option<&everruns_contracts::ModelProfile>,
) -> Option<&'static str> {
    let wants_fast = matches!(speed, Some("fast" | "priority"));
    let offered = profile
        .and_then(|profile| profile.speed.as_ref())
        .is_some_and(|config| config.values.iter().any(|v| v.value.matches_tier("fast")));
    (wants_fast && offered).then_some("fast")
}

/// The served speed as the tier name cost estimation prices (`fast`); a
/// standard-speed response reports no tier, like an OpenAI `default`.
pub(super) fn served_tier(speed: Option<&str>) -> Option<String> {
    speed.filter(|speed| *speed == "fast").map(str::to_owned)
}

pub(super) struct PreparedRequest {
    pub(super) request: AnthropicRequest,
    pub(super) tool_projection: everruns_contracts::ToolRequestProjection,
    pub(super) needs_interleaved_thinking: bool,
    pub(super) wants_million_context: bool,
    pub(super) wants_cache_diagnostics: bool,
    pub(super) conversation_betas: Vec<&'static str>,
    pub(super) wants_server_compaction: bool,
    pub(super) max_tokens_from_profile: bool,
}

impl AnthropicChatDriver {
    pub(super) fn prepare_request(
        &self,
        endpoint: &everruns_contracts::ProviderEndpoint,
        messages: Vec<Message>,
        config: &LlmCallConfig,
    ) -> Result<PreparedRequest> {
        // Note: OTel instrumentation is handled via event listeners.
        // ReasonAtom emits llm.generation events, and OtelEventListener
        // creates gen-ai spans from those events.
        let prompt_cache = config.prompt_cache.as_ref().filter(|cfg| cfg.enabled);
        let prompt_cache_enabled = prompt_cache.is_some();
        let (wire_model, wants_million_context) = split_million_context(&config.model);
        crate::anthropic::prefill::reject_trailing_assistant(wire_model, &messages)?;
        let profile = everruns_contracts::get_model_profile(
            &everruns_contracts::DriverId::Anthropic,
            wire_model,
        );
        let requested_server_compaction = config
            .driver_options
            .get(SERVER_COMPACTION_OPTION)
            .and_then(|option| option.get("trigger_tokens"))
            .and_then(Value::as_u64)
            .and_then(|tokens| usize::try_from(tokens).ok());
        let wants_server_compaction = requested_server_compaction.is_some()
            && endpoint.base_url() == Some(DEFAULT_BASE_URL)
            && !server_compaction::is_rejected(endpoint, &config.model)
            && profile
                .as_ref()
                .is_some_and(|profile| profile.supports_server_compaction);
        let mut prefix_messages = match &config.provider_opaque_context {
            Some(ProviderOpaqueContext::AnthropicMessagesPrefix { messages_json }) => {
                // A driver error, not a control-plane one: a store error would
                // be retried as infrastructure (see
                // the reason step's `error_policy::returned_to_turn_driver`), and a
                // corrupt checkpoint does not heal on retry.
                serde_json::from_str::<Vec<Value>>(messages_json).map_err(|error| {
                    AgentLoopError::llm(format!(
                        "invalid Anthropic messages-prefix checkpoint: {error}"
                    ))
                })?
            }
            _ => Vec::new(),
        };
        // The explicit strategy caches only the stable prefix (tools, system):
        // no breakpoints on the conversation, so it is never written to cache.
        let message_cache_enabled = prompt_cache.is_some_and(|cfg| {
            cfg.strategy != everruns_contracts::driver_registry::PromptCacheStrategy::Explicit
        }) && !wants_server_compaction;
        // Inline tool changes need every change on a system message; when one
        // cannot be placed, the request goes out as before (see `tool_changes`).
        let allow_unmatched_tool_results = !prefix_messages.is_empty();
        let convert = |inline: bool| {
            // Inline mode sends the epoch's system prompt too; prompt text
            // added since rides in the changes' notes.
            let sent = everruns_contracts::tool_changes::with_system_prompt(
                &messages,
                config.system_prompt_baseline.as_deref().filter(|_| inline),
            );
            let prepared =
                layout::keep_later_system_messages_in_place(&sent, &config.model, inline);
            let (system, converted) = Self::convert_messages_with_options(
                &prepared.messages,
                Some(&prepared),
                message_cache_enabled,
                config.volatile_suffix_len,
                allow_unmatched_tool_results,
            );
            let placed = tool_changes::all_placed(&converted, prepared.tool_definition_count());
            (system, converted, placed)
        };
        let mut inline_tool_changes = tool_changes::eligible(
            config,
            wire_model,
            endpoint.base_url() == Some(DEFAULT_BASE_URL),
        );
        let (mut system_prompt, mut converted_messages, placed) = convert(inline_tool_changes);
        if inline_tool_changes && !placed {
            tracing::debug!(
                "AnthropicDriver: a tool change has no place; sending the current tools"
            );
            inline_tool_changes = false;
            (system_prompt, converted_messages, _) = convert(false);
        }
        let mut conversation_betas = Vec::new();
        if converted_messages
            .iter()
            .any(|message| message.clear_at.is_some())
        {
            conversation_betas.push("mid-conversation-system-clear-at-2026-08-21");
        }
        if inline_tool_changes {
            conversation_betas.push(tool_changes::INLINE_TOOLS_BETA);
        }
        for message in converted_messages {
            prefix_messages.push(serde_json::to_value(message).map_err(|error| {
                AgentLoopError::llm(format!("failed to serialize Anthropic message: {error}"))
            })?);
        }
        // Native computer toolset (EVE-1133): member calls replace `computer`.
        let computer_toolset = crate::anthropic::computer_toolset::active(config, wire_model);
        if computer_toolset {
            crate::anthropic::computer_toolset::rewrite_messages(&mut prefix_messages);
        }
        // Native browser toolset: member calls replace `browser`.
        let browser_toolset = crate::anthropic::browser_toolset::active(config, wire_model);
        if browser_toolset {
            crate::anthropic::browser_toolset::rewrite_messages(&mut prefix_messages);
        }
        // Native web search: the server tool replaces the `web_search`
        // function tool, and replayed search blocks are made acceptable to a
        // request with or without it.
        let web_search_tool = crate::anthropic::web_search::server_tool(config, wire_model);
        crate::anthropic::web_search::rewrite_messages(
            &mut prefix_messages,
            web_search_tool.is_some(),
        );
        let anthropic_messages = prefix_messages;
        let system = Self::system_prompt_for_request(system_prompt, prompt_cache_enabled);

        // `[1m]` model ids (e.g. `claude-opus-4-8[1m]`) are the gateway's
        // large-context twins of the 200K base models. Anthropic's wire `model`
        // field only accepts the bare id; the 1M window is requested via the
        // `context-1m` beta header (added in the retry loop below). Strip the
        // suffix for everything that reasons about the canonical model, and
        // keep the flag for the header.

        // Hosted tool_search (deferred tool loading) is gated on the Anthropic
        // model profile. When a hosted `ToolSearchConfig` is present and the
        // model supports it, defer tool schemas server-side via
        // `tool_search_tool_bm25_20251119` + per-tool `defer_loading`; otherwise
        // send full schemas. The config is provider-agnostic — set by the
        // `claude_tool_search` / `auto_tool_search` capability — and reaches here
        // on `config.tool_search`.
        let supports_tool_search = profile.as_ref().is_some_and(|p| p.tool_search);
        let mut tools = if inline_tool_changes {
            Some(tool_changes::tools(config, prompt_cache_enabled))
        } else if config.tools.is_empty() {
            None
        } else if let Some(ref ts_config) = config.tool_search {
            if ts_config.enabled && supports_tool_search {
                Some(Self::convert_tools_with_search(
                    &config.tools,
                    ts_config.threshold,
                    prompt_cache_enabled,
                ))
            } else {
                Some(Self::convert_tools(&config.tools, prompt_cache_enabled))
            }
        } else {
            Some(Self::convert_tools(&config.tools, prompt_cache_enabled))
        };

        if computer_toolset && let Some(entries) = tools.as_mut() {
            // The toolset stands in for the `computer` function tool, keeping
            // its prompt-cache breakpoint when it carried one.
            let position = entries.iter().position(|entry| {
                matches!(entry, AnthropicToolEntry::Function(tool)
                    if tool.name == everruns_contracts::native_computer::COMPUTER_TOOL_NAME)
            });
            if let Some(position) = position {
                let cached = matches!(&entries[position],
                    AnthropicToolEntry::Function(tool) if tool.cache_control.is_some());
                entries[position] = AnthropicToolEntry::Raw(
                    crate::anthropic::computer_toolset::toolset_entry(cached),
                );
            }
        }
        if browser_toolset && let Some(entries) = tools.as_mut() {
            // The toolset stands in for the `browser` function tool, keeping
            // its prompt-cache breakpoint when it carried one.
            let position = entries.iter().position(|entry| {
                matches!(entry, AnthropicToolEntry::Function(tool)
                    if tool.name == everruns_contracts::native_computer::BROWSER_TOOL_NAME)
            });
            if let Some(position) = position {
                let cached = matches!(&entries[position],
                    AnthropicToolEntry::Function(tool) if tool.cache_control.is_some());
                entries[position] = AnthropicToolEntry::Raw(
                    crate::anthropic::browser_toolset::toolset_entry(cached),
                );
            }
        }
        if let Some(mut server_tool) = web_search_tool
            && let Some(entries) = tools.as_mut()
        {
            // The server tool stands in for the `web_search` function tool,
            // keeping its prompt-cache breakpoint when it carried one. A
            // deferred function tool is replaced too: server tools load up
            // front.
            let position = entries.iter().position(|entry| {
                matches!(entry, AnthropicToolEntry::Function(tool)
                    if tool.name == everruns_contracts::native_web_search::WEB_SEARCH_FUNCTION_TOOL)
            });
            if let Some(position) = position {
                if matches!(&entries[position],
                    AnthropicToolEntry::Function(tool) if tool.cache_control.is_some())
                {
                    server_tool["cache_control"] = json!({ "type": "ephemeral" });
                }
                entries[position] = AnthropicToolEntry::Raw(server_tool);
            }
        }

        // Sampling parameters are removed on Fable 5.x and Opus 5.6/5.5/5/4.8/4.7 —
        // sending `temperature` returns 400 ("`temperature` is deprecated for
        // this model"). The model profile's `temperature` flag is the source
        // of truth; drop the parameter for models that reject it.
        let temperature = config.temperature.filter(|_| {
            let supported = profile.as_ref().is_none_or(|p| p.temperature);
            if !supported {
                tracing::warn!(
                    model = %config.model,
                    "AnthropicDriver: dropping temperature — not supported by this model"
                );
            }
            supported
        });

        // Build thinking config from reasoning effort.
        //
        // Recent Claude models (Fable 5.x, Opus 5.6/5.5/5/4.8/4.7, and the 4.6 family)
        // use adaptive thinking: `thinking: {type: "adaptive"}` plus
        // `output_config.effort`. On Fable 5.x and Opus 5.6/5.5/5/4.8/4.7 the budget-based
        // `thinking: {type: "enabled", budget_tokens}` form is removed and
        // returns 400, so these cases must stay separate.
        let (thinking, output_config) =
            match crate::anthropic::effort::resolve(config, wire_model, &profile) {
                Some(effort) if uses_adaptive_thinking(wire_model) => {
                    match adaptive_effort_level(effort) {
                        Some(level) => (
                            Some(AnthropicThinking::adaptive(
                                wire_model,
                                matches!(
                                    config.reasoning_effort,
                                    Some(effort) if effort != ReasoningEffort::None
                                ),
                            )),
                            Some(AnthropicOutputConfig {
                                effort: level.to_string(),
                            }),
                        ),
                        None => (None, None),
                    }
                }
                Some(effort) => (AnthropicThinking::enabled_from_effort(effort), None),
                None => (None, None),
            };

        // A caller-provided cap is a hard limit on everything generated, thinking
        // included. When thinking cannot fit underneath it, drop thinking rather
        // than overrun the cap: the whole cap then goes to the answer, which is
        // what the caller sized it for. Both forms are covered — budget-based
        // thinking against its own budget, adaptive thinking (which carries no
        // budget) against the effort-sized room it needs. Missing the adaptive
        // case would leave a 64-token cap on Opus 4.8 thinking with a 64-token
        // ceiling and returning nothing.
        let thinking_fits = {
            let budget = match thinking {
                Some(AnthropicThinking::Enabled { budget_tokens }) => Some(budget_tokens),
                _ => None,
            };
            let adaptive_effort = output_config.as_ref().map(|c| c.effort.as_str());
            config.max_tokens.is_none_or(|cap| {
                crate::anthropic::effort::thinking_fits(cap, budget, adaptive_effort)
            })
        };
        let (thinking, output_config) = if thinking_fits {
            (thinking, output_config)
        } else if crate::anthropic::effort::thinking_always_on(wire_model) {
            // Omitting `thinking` does not turn thinking off on this family: the
            // API then runs adaptive thinking at its own default effort, which
            // spends more of the cap than any explicit level. Keep the cap and
            // send the lowest effort the API accepts, the closest request to
            // "no thinking" it offers. Rejecting instead would fail every
            // ordinary agent whose `max_tokens` sits below the effort's room.
            tracing::warn!(
                model = %config.model,
                max_tokens = ?config.max_tokens,
                thinking = ?thinking,
                "AnthropicDriver: lowering effort to low; thinking cannot be disabled and does not fit the caller's cap"
            );
            (
                thinking,
                Some(AnthropicOutputConfig {
                    effort: "low".to_string(),
                }),
            )
        } else {
            tracing::warn!(
                model = %config.model,
                max_tokens = ?config.max_tokens,
                thinking = ?thinking,
                "AnthropicDriver: dropping thinking; it does not fit the caller's cap"
            );
            (None, None)
        };

        tracing::info!(
            model = %config.model,
            reasoning_effort = ?config.reasoning_effort,
            thinking = ?thinking,
            adaptive_effort = ?output_config.as_ref().map(|c| c.effort.as_str()),
            "AnthropicDriver: building request with thinking config"
        );

        let max_tokens_from_profile = config.max_tokens.is_none();
        let budget = match thinking {
            Some(AnthropicThinking::Enabled { budget_tokens }) => Some(budget_tokens),
            _ => None,
        };
        let max_tokens =
            crate::anthropic::effort::max_tokens(config.max_tokens, profile.as_ref(), budget);
        let context_management = if wants_server_compaction {
            let context_window = profile
                .as_ref()
                .and_then(|profile| profile.limits.as_ref())
                .map(|limits| limits.context.max(0) as usize)
                .unwrap_or_default();
            let maximum_trigger = context_window.saturating_sub(max_tokens as usize);
            if maximum_trigger < SERVER_COMPACTION_MIN_TOKENS {
                return Err(AgentLoopError::config(
                    "Anthropic server compaction has no valid trigger below the output budget",
                ));
            }
            let trigger_tokens = requested_server_compaction
                .unwrap_or(SERVER_COMPACTION_MIN_TOKENS)
                .max(SERVER_COMPACTION_MIN_TOKENS)
                .min(maximum_trigger);
            Some(AnthropicContextManagement {
                edits: vec![AnthropicContextEdit::Compact {
                    trigger: AnthropicCompactionTrigger {
                        r#type: "input_tokens",
                        value: trigger_tokens,
                    },
                    pause_after_compaction: false,
                }],
            })
        } else {
            None
        };

        // Budget-based thinking with tools needs the interleaved-thinking beta
        // header; adaptive thinking interleaves automatically (no header).
        let needs_interleaved_thinking =
            matches!(thinking, Some(AnthropicThinking::Enabled { .. })) && tools.is_some();

        // Map the request-level parallel preference (EVE-598) onto Anthropic's
        // `tool_choice.disable_parallel_tool_use`. `tool_choice` is only valid
        // when tools are present, so skip it for tool-less requests.
        // Computer and browser member actions are stateful and screen-dependent: never let
        // the provider batch them, so a failed action stops the turn instead of
        // letting later actions run against a stale screen.
        let parallel =
            config.resolved_parallel_tool_calls(self.supports_parallel_tool_calls(&config.model));
        let parallel = if computer_toolset || browser_toolset {
            Some(false)
        } else {
            parallel
        };
        let tool_choice = if tools.is_some() {
            AnthropicToolChoice::from_parallel_preference(parallel)
        } else {
            None
        };

        // Prompt-cache diagnostics (`cache-diagnosis` beta): opt in per request
        // and, from the second turn on, name the response the API should
        // compare this request against.
        let cache_diagnostics = config
            .cache_diagnostics
            .as_ref()
            .filter(|diagnostics| diagnostics.enabled);
        let diagnostics = cache_diagnostics.map(|diagnostics| AnthropicDiagnosticsRequest {
            previous_message_id: diagnostics.previous_message_id.clone(),
        });
        let wants_cache_diagnostics = diagnostics.is_some();

        let mut request = AnthropicRequest {
            model: wire_model.to_string(),
            messages: anthropic_messages,
            max_tokens,
            temperature,
            system,
            // Keep long decodes on SSE: the Messages API limits long-running
            // non-streamed requests. Never lower the caller's token budget.
            stream: !(config.prefer_non_streaming
                && !config.limits.needs_incremental_events()
                && max_tokens <= 8192),
            tools,
            tool_choice,
            thinking,
            output_config,
            diagnostics,
            context_management,
            cache_control: (wants_server_compaction && prompt_cache_enabled)
                .then(AnthropicCacheControl::ephemeral),
            speed: fast_mode(config.speed.as_deref(), profile.as_ref()),
        };
        async_tools::prepare(self.async_tools.as_ref(), config, &mut request)?;
        super::cache::apply_ttl(
            &mut request,
            prompt_cache.and_then(|cfg| cfg.retention.anthropic_ttl()),
        );
        Ok(PreparedRequest {
            tool_projection: if inline_tool_changes {
                everruns_contracts::ToolRequestProjection::BaselineWithChanges
            } else {
                everruns_contracts::ToolRequestProjection::Current
            },
            request,
            needs_interleaved_thinking,
            wants_million_context,
            wants_cache_diagnostics,
            conversation_betas,
            wants_server_compaction,
            max_tokens_from_profile,
        })
    }
}

#[cfg(test)]
#[path = "request_projection_tests.rs"]
mod projection_tests;

#[async_trait]
impl ChatDriver for AnthropicChatDriver {
    fn uses_async_tool_results(&self) -> bool {
        true
    }

    fn native_async_driver(
        &self,
        model: &str,
        tools: BTreeMap<String, Option<Value>>,
        continuation: Option<everruns_contracts::native_async::Delivery>,
    ) -> Option<Arc<dyn ChatDriver>> {
        if continuation.is_some() || !async_tools::supported(model) {
            return None;
        }
        let mut driver = self.clone();
        driver.async_tools = Some(tools);
        Some(Arc::new(driver))
    }

    fn tool_request_projection(
        &self,
        endpoint: &everruns_contracts::ProviderEndpoint,
        messages: &[Message],
        config: &LlmCallConfig,
    ) -> everruns_contracts::ToolRequestProjection {
        self.prepare_request(endpoint, messages.to_vec(), config)
            .map(|request| request.tool_projection)
            .unwrap_or_default()
    }

    fn supports_native_non_streaming(&self) -> bool {
        true
    }

    async fn chat_completion_non_streaming(
        &self,
        endpoint: &everruns_contracts::ProviderEndpoint,
        messages: Vec<Message>,
        config: &LlmCallConfig,
    ) -> Result<everruns_contracts::driver_registry::LlmResponse> {
        let mut config = config.clone();
        config.prefer_non_streaming = true;
        self.chat_completion(endpoint, messages, &config).await
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn batch_driver(&self) -> Option<&dyn everruns_contracts::batch::BatchDriver> {
        Some(self)
    }
    async fn chat_completion_stream(
        &self,
        endpoint: &everruns_contracts::ProviderEndpoint,
        messages: Vec<Message>,
        config: &LlmCallConfig,
    ) -> Result<LlmResponseStream> {
        let PreparedRequest {
            request,
            needs_interleaved_thinking,
            wants_million_context,
            wants_cache_diagnostics,
            conversation_betas,
            wants_server_compaction,
            max_tokens_from_profile,
            ..
        } = self.prepare_request(endpoint, messages, config)?;
        let request_messages = Arc::new(request.messages.clone());
        let thread = Arc::new(Mutex::new(message_threads::Exchange::new(
            config,
            request.context_management.is_some(),
        )));

        // Share the (possibly fallback-mutated) request across reconnect
        // attempts: the classify closure mutates it for the one-shot max_tokens
        // fallback, and reusing the Arc means a reconnect re-sends the corrected
        // request.
        let request = Arc::new(Mutex::new(request));

        // Establish the SSE stream, transparently reconnecting on a transport
        // failure that lands before the first event (the "error decoding
        // response body" flake). Header-phase retries (429/5xx, transient send
        // failures, and the max_tokens fallback) are handled inside the
        // per-attempt send.
        let send = |attempts| {
            self.send_messages_request(
                endpoint,
                Arc::clone(&request),
                SendMessagesOptions {
                    needs_interleaved_thinking,
                    wants_million_context,
                    wants_cache_diagnostics,
                    conversation_betas: &conversation_betas,
                    wants_server_compaction,
                    max_tokens_from_profile,
                    model: &config.model,
                    extra_headers: &config.extra_headers,
                },
                attempts,
                &thread,
            )
        };
        let native_json = !request
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .stream;
        let (event_stream, retry_metadata) = if native_json {
            let (response, retries) = send(0).await?;
            let message: Value = response.json().await.map_err(|error| {
                AgentLoopError::llm_kind(
                    everruns_contracts::llm_error::LlmErrorKind::MalformedResponse,
                    format!("Invalid Anthropic JSON response: {error}"),
                )
            })?;
            (non_streaming::message_frames(message)?, retries)
        } else {
            connect_sse_with_reconnect(&self.retry_config, "AnthropicDriver", send).await?
        };
        if wants_server_compaction {
            server_compaction::record_confirmation(endpoint, &config.model);
        }
        // The body of the attempt that connected, after any max_tokens
        // fallback rewrote it: the same value `send_messages_request` sent.
        let captured_request = config
            .capture_request
            .then(|| {
                let sent = thread
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .sent_body
                    .clone();
                if sent.is_null() {
                    serde_json::to_value(
                        &*request
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner),
                    )
                    .ok()
                } else {
                    Some(sent)
                }
            })
            .flatten();

        let model = config.model.clone();
        let input_tokens = Arc::new(Mutex::new(0u32));
        let output_tokens = Arc::new(Mutex::new(0u32));
        let cache_read_tokens = Arc::new(Mutex::new(Option::<u32>::None));
        let cache_creation_tokens = Arc::new(Mutex::new(Option::<u32>::None));
        let cache_creation_1h_tokens = Arc::new(Mutex::new(Option::<u32>::None));
        // `usage.speed`: the speed Anthropic says it served; prices the call.
        let served_speed = Arc::new(Mutex::new(Option::<String>::None));
        // `usage.server_tool_use.web_search_requests`: billed native searches.
        let web_search_requests = Arc::new(Mutex::new(0u32));
        let current_tool_call = Arc::new(Mutex::new(Option::<ToolCall>::None));
        // Toolset of the tool call being streamed, when it is a member call.
        let current_is_member = Arc::new(Mutex::new(Option::<Toolset>::None));
        let current_thinking = Arc::new(Mutex::new(Option::<OpenThinkingBlock>::None));
        let accumulated_tool_calls = Arc::new(Mutex::new(Vec::<ToolCall>::new()));
        let response_content = Arc::new(Mutex::new(BTreeMap::<u32, Value>::new()));
        let input_json = Arc::new(Mutex::new(BTreeMap::<u32, String>::new()));
        let finish_reason = Arc::new(Mutex::new(Option::<String>::None));
        let raw_stop_reason = Arc::new(Mutex::new(Option::<String>::None));
        let response_id = Arc::new(Mutex::new(Option::<String>::None));
        let response_model = Arc::new(Mutex::new(Option::<String>::None));
        let diagnostics_payload = Arc::new(Mutex::new(Option::<serde_json::Value>::None));
        // Share retry metadata with stream closure (only set if retries occurred)
        let shared_retry_metadata = if retry_metadata.had_retries() {
            Some(Arc::new(retry_metadata))
        } else {
            None
        };

        let converted_stream: LlmResponseStream = Box::pin(event_stream.then(move |result| {
            let model = model.clone();
            let thread = Arc::clone(&thread);
            let request_messages = Arc::clone(&request_messages);
            let input_tokens = Arc::clone(&input_tokens);
            let output_tokens = Arc::clone(&output_tokens);
            let cache_read_tokens = Arc::clone(&cache_read_tokens);
            let cache_creation_tokens = Arc::clone(&cache_creation_tokens);
            let cache_creation_1h_tokens = Arc::clone(&cache_creation_1h_tokens);
            let served_speed = Arc::clone(&served_speed);
            let web_search_requests = Arc::clone(&web_search_requests);
            let current_tool_call = Arc::clone(&current_tool_call);
            let current_is_member = Arc::clone(&current_is_member);
            let current_thinking = Arc::clone(&current_thinking);
            let accumulated_tool_calls = Arc::clone(&accumulated_tool_calls);
            let response_content = Arc::clone(&response_content);
            let input_json = Arc::clone(&input_json);
            let finish_reason = Arc::clone(&finish_reason);
            let raw_stop_reason = Arc::clone(&raw_stop_reason);
            let response_id = Arc::clone(&response_id);
            let response_model = Arc::clone(&response_model);
            let diagnostics_payload = Arc::clone(&diagnostics_payload);
            let retry_metadata_for_done = shared_retry_metadata.clone();

            async move {
                match result {
                    Ok(event) => {
                        // Anthropic uses different event types
                        match event.event.as_str() {
                            "message_start" => {
                                // Parse response identity/model, usage, and prompt-cache diagnostics.
                                if let Ok(data) =
                                    serde_json::from_str::<AnthropicMessageStart>(&event.data)
                                {
                                    if let Some(id) = data.message.id {
                                        // Following requests use this for prompt-cache diagnostics.
                                        *response_id.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(id);
                                    }
                                    let transformations = &data.message.input_transformations;
                                    layout::log_input_transformations(data.message.model.as_deref(), transformations);
                                    *response_model.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = data.message.model;
                                    if let Some(diagnostics) =
                                        data.message.diagnostics.or(data.diagnostics)
                                    {
                                        record_cache_diagnostics(
                                            &diagnostics_payload,
                                            diagnostics,
                                        );
                                    }
                                    if let Some(usage) = data.message.usage {
                                        if let Some(searches) = crate::anthropic::web_search::reported_searches(
                                            usage.server_tool_use.as_ref(),
                                        ) {
                                            *web_search_requests.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = searches;
                                        }
                                        *input_tokens.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = usage.input_tokens;
                                        if let Some(cache_read) = usage.cache_read_input_tokens {
                                            *cache_read_tokens.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(cache_read);
                                        }
                                        if let Some(cache_creation) =
                                            usage.cache_creation_input_tokens
                                        {
                                            *cache_creation_tokens.lock().unwrap_or_else(std::sync::PoisonError::into_inner) =
                                                Some(cache_creation);
                                        }
                                        if let Some(split) = usage.cache_creation {
                                            *cache_creation_1h_tokens.lock().unwrap_or_else(std::sync::PoisonError::into_inner) =
                                                split.ephemeral_1h_input_tokens;
                                        }
                                        if usage.speed.is_some() {
                                            *served_speed.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = usage.speed;
                                        }
                                    }
                                }
                                Ok(LlmStreamEvent::TextDelta(String::new()))
                            }
                            "content_block_start" => {
                                if let Ok(data) =
                                    serde_json::from_str::<AnthropicContentBlockStart>(&event.data)
                                {
                                    response_content
                                        .lock().unwrap_or_else(std::sync::PoisonError::into_inner)
                                        .insert(data.index, data.content_block.clone());
                                    // Native web search: the server call and
                                    // its result are hosted calls, never client
                                    // tool calls; the raw blocks above replay.
                                    if let Some(event) =
                                        crate::anthropic::web_search::hosted_call_at_start(
                                            &data.content_block,
                                            |id| {
                                                response_content
                                                    .lock().unwrap_or_else(std::sync::PoisonError::into_inner)
                                                    .values()
                                                    .find(|block| {
                                                        block.get("id").and_then(Value::as_str)
                                                            == Some(id)
                                                    })
                                                    .and_then(crate::anthropic::web_search::search_query)
                                            },
                                        )
                                    {
                                        return Ok(event);
                                    }
                                    let member = Toolset::of_block(
                                        &data.content_block,
                                    );
                                    let Ok(content_block) =
                                        serde_json::from_value(data.content_block)
                                    else {
                                        return Ok(LlmStreamEvent::TextDelta(String::new()));
                                    };
                                    match content_block {
                                        AnthropicContentBlockDelta::ToolUse { id, name } => {
                                            *current_is_member.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = member;
                                            let mut current = current_tool_call.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                                            *current = Some(ToolCall {
                                                id,
                                                name,
                                                arguments: json!(""),
                                            });
                                        }
                                        AnthropicContentBlockDelta::Thinking { thinking } => {
                                            // Opens a block; text arrives as
                                            // thinking_delta and the signature
                                            // as signature_delta.
                                            *current_thinking.lock().unwrap_or_else(std::sync::PoisonError::into_inner) =
                                                Some(OpenThinkingBlock {
                                                    text: thinking,
                                                    ..Default::default()
                                                });
                                        }
                                        AnthropicContentBlockDelta::RedactedThinking { data } => {
                                            *current_thinking.lock().unwrap_or_else(std::sync::PoisonError::into_inner) =
                                                Some(OpenThinkingBlock {
                                                    redacted_payload: Some(data),
                                                    ..Default::default()
                                                });
                                        }
                                        AnthropicContentBlockDelta::Compaction => {
                                            return Ok(LlmStreamEvent::ProviderCompactionStarted);
                                        }
                                        AnthropicContentBlockDelta::Text { .. }
                                        | AnthropicContentBlockDelta::Unknown => {}
                                    }
                                }
                                Ok(LlmStreamEvent::TextDelta(String::new()))
                            }
                            "content_block_delta" => {
                                if let Ok(data) = serde_json::from_str::<
                                    AnthropicContentBlockDeltaEvent,
                                >(&event.data)
                                {
                                    match data.delta {
                                        AnthropicDelta::TextDelta { text } => {
                                            append_raw_block_field(
                                                &response_content,
                                                data.index,
                                                "text",
                                                &text,
                                            );
                                            // EVE-636: do not count deltas as tokens here —
                                            // deltas != tokens, and this took a mutex on every
                                            // token. Authoritative `output_tokens` is set from
                                            // the terminal `message_delta` usage event below.
                                            return Ok(LlmStreamEvent::TextDelta(text));
                                        }
                                        AnthropicDelta::InputJsonDelta { partial_json } => {
                                            input_json
                                                .lock().unwrap_or_else(std::sync::PoisonError::into_inner)
                                                .entry(data.index)
                                                .or_default()
                                                .push_str(&partial_json);
                                            // EVE-636: accumulate tool-input JSON in place via
                                            // push_str (amortized O(total)) instead of
                                            // re-copying + re-boxing into a Value per delta
                                            // (O(n^2)). Parsed once at content_block_stop.
                                            let mut current = current_tool_call.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                                            if let Some(ref mut tc) = *current {
                                                append_tool_input_delta(tc, &partial_json);
                                            }
                                            return Ok(LlmStreamEvent::TextDelta(String::new()));
                                        }
                                        AnthropicDelta::ThinkingDelta { thinking } => {
                                            append_raw_block_field(
                                                &response_content,
                                                data.index,
                                                "thinking",
                                                &thinking,
                                            );
                                            let mut open = current_thinking.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                                            open.get_or_insert_with(OpenThinkingBlock::default)
                                                .text
                                                .push_str(&thinking);
                                            return Ok(LlmStreamEvent::ReasoningDelta {
                                                delta: thinking,
                                                summary: false,
                                            });
                                        }
                                        AnthropicDelta::SignatureDelta { signature } => {
                                            set_raw_block_field(
                                                &response_content,
                                                data.index,
                                                "signature",
                                                Value::String(signature.clone()),
                                            );
                                            // Signs the block currently open, and
                                            // only that block.
                                            tracing::debug!(
                                                signature_len = signature.len(),
                                                "AnthropicDriver: received signature_delta from API"
                                            );
                                            let mut open = current_thinking.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                                            open.get_or_insert_with(OpenThinkingBlock::default)
                                                .signature = Some(signature);
                                            return Ok(LlmStreamEvent::TextDelta(String::new()));
                                        }
                                        AnthropicDelta::CitationsDelta { citation } => {
                                            // Kept on the raw text block: web search
                                            // citations carry an `encrypted_index`
                                            // the next turn sends back.
                                            let mut blocks = response_content.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                                            if let Some(Value::Object(block)) =
                                                blocks.get_mut(&data.index)
                                            {
                                                let citations = block
                                                    .entry("citations".to_string())
                                                    .or_insert_with(|| Value::Array(Vec::new()));
                                                if !citations.is_array() {
                                                    *citations = Value::Array(Vec::new());
                                                }
                                                if let Value::Array(citations) = citations {
                                                    citations.push(citation);
                                                }
                                            }
                                            return Ok(LlmStreamEvent::TextDelta(String::new()));
                                        }
                                        AnthropicDelta::CompactionDelta {
                                            content,
                                            encrypted_content,
                                        } => {
                                            if let Some(content) = content {
                                                append_nullable_raw_block_field(
                                                    &response_content,
                                                    data.index,
                                                    "content",
                                                    &content,
                                                );
                                            }
                                            if let Some(encrypted_content) = encrypted_content {
                                                set_raw_block_field(
                                                    &response_content,
                                                    data.index,
                                                    "encrypted_content",
                                                    Value::String(encrypted_content),
                                                );
                                            }
                                            return Ok(LlmStreamEvent::TextDelta(String::new()));
                                        }
                                    }
                                }
                                Ok(LlmStreamEvent::TextDelta(String::new()))
                            }
                            "content_block_stop" => {
                                // Debug: log raw content_block_stop data
                                tracing::debug!(
                                    raw_data = %event.data,
                                    "AnthropicDriver: received content_block_stop event"
                                );

                                // Finalize current tool call if any
                                {
                                    let mut current = current_tool_call.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                                    if let Some(mut tc) = current.take() {
                                        // EVE-636: parse the accumulated JSON string exactly once.
                                        finalize_tool_arguments(&mut tc);
                                        let mut accumulated = accumulated_tool_calls.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                                        match current_is_member.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take() {
                                            Some(Toolset::Computer) => {
                                                crate::anthropic::computer_toolset::into_computer_call(
                                                    &mut tc,
                                                    &accumulated,
                                                )
                                            }
                                            Some(Toolset::Browser) => {
                                                crate::anthropic::browser_toolset::into_browser_call(
                                                    &mut tc,
                                                    &accumulated,
                                                )
                                            }
                                            None => {}
                                        }
                                        accumulated.push(tc);
                                    }
                                }

                                let stop = serde_json::from_str::<AnthropicContentBlockStop>(
                                    &event.data,
                                )
                                .ok();
                                let completed = stop.as_ref().and_then(|data| {
                                    let index = data.index;
                                    if let Some(partial_json) =
                                        input_json.lock().unwrap_or_else(std::sync::PoisonError::into_inner).remove(&index)
                                    {
                                        match serde_json::from_str(&partial_json) {
                                            Ok(input) => set_raw_block_field(
                                                &response_content,
                                                index,
                                                "input",
                                                input,
                                            ),
                                            Err(error) => tracing::warn!(
                                                error = %error.with_causes(),
                                                index,
                                                "AnthropicDriver: invalid streamed tool input"
                                            ),
                                        }
                                    }
                                    if let Some(content_block) = &data.content_block {
                                        response_content
                                            .lock().unwrap_or_else(std::sync::PoisonError::into_inner)
                                            .insert(index, content_block.clone());
                                    }
                                    response_content
                                        .lock().unwrap_or_else(std::sync::PoisonError::into_inner)
                                        .get(&index)
                                        .cloned()
                                        .and_then(|value| serde_json::from_value(value).ok())
                                });

                                // A native web search's query is complete:
                                // report it on the in-progress hosted call.
                                if let Some(index) = stop.as_ref().map(|data| data.index) {
                                    let mut blocks = response_content.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                                    if let Some(event) = blocks
                                        .get_mut(&index)
                                        .and_then(crate::anthropic::web_search::hosted_call_at_stop)
                                    {
                                        return Ok(event);
                                    }
                                }

                                let mut open = current_thinking.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                                if let Some(mut block) = open.take() {
                                    match completed {
                                        Some(AnthropicCompletedContentBlock::Thinking {
                                            thinking,
                                            signature,
                                        }) => {
                                            if !thinking.is_empty() {
                                                block.text = thinking;
                                            }
                                            block.signature = Some(signature);
                                        }
                                        Some(AnthropicCompletedContentBlock::RedactedThinking {
                                            data,
                                        }) => {
                                            block.redacted_payload = Some(data);
                                        }
                                        _ => {}
                                    }
                                    // A block without a signature cannot be
                                    // replayed: Anthropic rejects thinking it
                                    // did not sign. Drop it rather than send
                                    // an artifact that will fail verification.
                                    if block.signature.is_none()
                                        && block.redacted_payload.is_none()
                                    {
                                        tracing::warn!(
                                            thinking_len = block.text.len(),
                                            "AnthropicDriver: thinking block closed without a signature; not replayable"
                                        );
                                        return Ok(LlmStreamEvent::TextDelta(String::new()));
                                    }
                                    return Ok(LlmStreamEvent::ReasoningItem(
                                        block.into_reasoning_part(),
                                    ));
                                }
                                Ok(LlmStreamEvent::TextDelta(String::new()))
                            }
                            "message_delta" => {
                                // Check for stop_reason and output tokens
                                if let Ok(data) =
                                    serde_json::from_str::<AnthropicMessageDelta>(&event.data)
                                {
                                    if let Some(diagnostics) = data.diagnostics {
                                        record_cache_diagnostics(&diagnostics_payload, diagnostics);
                                    }
                                    if let Some(usage) = data.usage {
                                        if let Some(searches) = crate::anthropic::web_search::reported_searches(
                                            usage.server_tool_use.as_ref(),
                                        ) {
                                            *web_search_requests.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = searches;
                                        }
                                        *output_tokens.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = usage.output_tokens;
                                        // Cache tokens may also appear in delta
                                        if usage.cache_read_input_tokens.is_some() {
                                            *cache_read_tokens.lock().unwrap_or_else(std::sync::PoisonError::into_inner) =
                                                usage.cache_read_input_tokens;
                                        }
                                        if usage.cache_creation_input_tokens.is_some() {
                                            *cache_creation_tokens.lock().unwrap_or_else(std::sync::PoisonError::into_inner) =
                                                usage.cache_creation_input_tokens;
                                        }
                                        if let Some(split) = usage.cache_creation {
                                            *cache_creation_1h_tokens.lock().unwrap_or_else(std::sync::PoisonError::into_inner) =
                                                split.ephemeral_1h_input_tokens;
                                        }
                                        if usage.speed.is_some() {
                                            *served_speed.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = usage.speed;
                                        }
                                    }

                                    if let Some(stop_reason) = data.delta.stop_reason {
                                        // `pause_turn` (a long server-tool loop
                                        // paused) ends the generation as a stop:
                                        // the driver does not continue it (see
                                        // `web_search`).
                                        let normalized = match stop_reason.as_str() {
                                            "max_tokens" => "length",
                                            "tool_use" => "tool_calls",
                                            "refusal" => "refusal",
                                            _ => "stop",
                                        };
                                        *finish_reason.lock().unwrap_or_else(std::sync::PoisonError::into_inner) =
                                            Some(normalized.to_string());
                                        *raw_stop_reason.lock().unwrap_or_else(std::sync::PoisonError::into_inner) =
                                            Some(stop_reason.clone());

                                        if stop_reason == "tool_use" {
                                            let tool_calls =
                                                accumulated_tool_calls.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
                                            if !tool_calls.is_empty() {
                                                return Ok(LlmStreamEvent::ToolCalls(tool_calls));
                                            }
                                        }
                                    }
                                }
                                Ok(LlmStreamEvent::TextDelta(String::new()))
                            }
                            "message_stop" => {
                                let in_tokens = *input_tokens.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                                let out_tokens = *output_tokens.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                                let cache_read = *cache_read_tokens.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                                let cache_creation = *cache_creation_tokens.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                                let content = response_content
                                    .lock().unwrap_or_else(std::sync::PoisonError::into_inner)
                                    .values()
                                    .cloned()
                                    .collect::<Vec<_>>();
                                let checkpoint_candidate = anthropic_checkpoint_candidate(
                                    wants_server_compaction,
                                    request_messages.as_ref(),
                                    &content,
                                )?;
                                // Calls run only on a `tool_use` stop. Any other
                                // stop (`max_tokens`, `refusal`, none at all)
                                // discards what the model started: count it.
                                let stop = raw_stop_reason.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
                                thread.lock().unwrap_or_else(std::sync::PoisonError::into_inner).complete(
                                    response_id.lock().unwrap_or_else(std::sync::PoisonError::into_inner).as_deref(),
                                    stop.as_deref(),
                                    &content,
                                );
                                let tool_calls_dropped = if stop.as_deref() == Some("tool_use") {
                                    0
                                } else {
                                    let started = accumulated_tool_calls.lock().unwrap_or_else(std::sync::PoisonError::into_inner).len()
                                        + usize::from(current_tool_call.lock().unwrap_or_else(std::sync::PoisonError::into_inner).is_some());
                                    u32::try_from(started).unwrap_or(u32::MAX)
                                };
                                everruns_contracts::llm_telemetry::warn_tool_calls_dropped(
                                    "anthropic",
                                    &model,
                                    tool_calls_dropped,
                                    stop.as_deref().unwrap_or("none"),
                                );

                                let searches = crate::anthropic::web_search::search_count(
                                    *web_search_requests.lock().unwrap_or_else(std::sync::PoisonError::into_inner),
                                    &content,
                                );

                                Ok(LlmStreamEvent::Done(Box::new({
                                    let mut metadata = LlmCompletionMetadata::default();
                                    metadata.total_tokens = Some(in_tokens + out_tokens);
                                    metadata.prompt_tokens = Some(in_tokens);
                                    metadata.completion_tokens = Some(out_tokens);
                                    metadata.cache_read_tokens = cache_read;
                                    metadata.cache_creation_tokens = cache_creation;
                                    metadata.cache_creation_1h_tokens =
                                        *cache_creation_1h_tokens.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                                    metadata.service_tier = served_tier(served_speed.lock().unwrap_or_else(std::sync::PoisonError::into_inner).as_deref());
                                    metadata.model = Some(model);
                                    metadata.response_model = response_model.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
                                    // `None` when no `stop_reason` arrived: kept
                                    // distinct from an explicit stop.
                                    metadata.finish_reason =
                                        finish_reason.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
                                    metadata.provider_finish_reason = stop;
                                    metadata.tool_calls_dropped = tool_calls_dropped;
                                    metadata.retry_metadata = retry_metadata_for_done
                                        .map(|arc| (*arc).clone());
                                    metadata.response_id = response_id.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
                                    metadata.cache_diagnostics = diagnostics_payload
                                        .lock().unwrap_or_else(std::sync::PoisonError::into_inner)
                                        .clone();
                                    metadata.web_citations =
                                        crate::anthropic::web_search::citations(&content);
                                    if !content.is_empty() {
                                        metadata.provider_opaque_content =
                                            Some(ProviderOpaqueContent::new(
                                                "anthropic",
                                                Value::Array(content),
                                            ));
                                    }
                                    metadata.provider_checkpoint_candidate = checkpoint_candidate;
                                    if searches > 0 {
                                        metadata
                                            .hosted_tool_calls
                                            .insert("web_search_call".to_string(), searches);
                                    }
                                    metadata
                                })))
                            }
                            "error" => {
                                thread.lock().unwrap_or_else(std::sync::PoisonError::into_inner).invalidate();
                                Ok(LlmStreamEvent::Error(
                                    format!("Anthropic stream error: {}", event.data).into(),
                                ))
                            },
                            "ping" => {
                                // Keep-alive ping, ignore
                                Ok(LlmStreamEvent::TextDelta(String::new()))
                            }
                            _ => {
                                // Unknown event type, ignore
                                Ok(LlmStreamEvent::TextDelta(String::new()))
                            }
                        }
                    }
                    Err(e) => {
                        thread.lock().unwrap_or_else(std::sync::PoisonError::into_inner).invalidate();
                        Ok(LlmStreamEvent::Error(format!("Stream error: {}", e).into()))
                    },
                }
            }
        }));

        Ok(everruns_contracts::driver_helpers::attach_request_body(
            converted_stream,
            captured_request,
        ))
    }

    /// Anthropic maps the preference onto `tool_choice.disable_parallel_tool_use`
    /// for every tool-capable Claude model.
    fn supports_parallel_tool_calls(&self, _model: &str) -> bool {
        true
    }

    fn provider_managed_reduction_option(
        &self,
        endpoint: &everruns_contracts::ProviderEndpoint,
        model: &str,
        budget_tokens: usize,
    ) -> Option<(String, Value)> {
        if endpoint.base_url() != Some(DEFAULT_BASE_URL) {
            return None;
        }
        if server_compaction::is_rejected(endpoint, model) {
            return None;
        }
        let (wire_model, _) = split_million_context(model);
        let profile = everruns_contracts::get_model_profile(
            &everruns_contracts::DriverId::Anthropic,
            wire_model,
        )?;
        if !profile.supports_server_compaction {
            return None;
        }
        let limits = profile.limits?;
        let maximum_trigger =
            (limits.context.max(0) as usize).saturating_sub(limits.output.max(0) as usize);
        if maximum_trigger < SERVER_COMPACTION_MIN_TOKENS {
            return None;
        }
        let trigger_tokens = budget_tokens
            .max(SERVER_COMPACTION_MIN_TOKENS)
            .min(maximum_trigger);
        Some((
            SERVER_COMPACTION_OPTION.to_string(),
            json!({ "trigger_tokens": trigger_tokens }),
        ))
    }

    fn provider_managed_reduction_fallback_reason(
        &self,
        endpoint: &everruns_contracts::ProviderEndpoint,
        config: &LlmCallConfig,
    ) -> Option<&'static str> {
        if endpoint.base_url() != Some(DEFAULT_BASE_URL)
            || server_compaction::is_rejected(endpoint, &config.model)
        {
            return None;
        }
        let (wire_model, _) = split_million_context(&config.model);
        let profile = everruns_contracts::get_model_profile(
            &everruns_contracts::DriverId::Anthropic,
            wire_model,
        )?;
        if !profile.supports_server_compaction {
            return None;
        }
        let context_window = profile.limits.as_ref()?.context.max(0) as usize;
        // Mirror the request path's reservation: with a caller cap that is the
        // cap itself, so this estimate cannot disagree with what is actually
        // sent. Adaptive thinking contributes no budget here for the same reason
        // it contributes none there.
        let effort = crate::anthropic::effort::resolve(config, wire_model, &Some(profile.clone()));
        let thinking_budget = match effort {
            Some(effort) if !uses_adaptive_thinking(wire_model) => {
                match AnthropicThinking::enabled_from_effort(effort) {
                    Some(AnthropicThinking::Enabled { budget_tokens }) => Some(budget_tokens),
                    _ => None,
                }
            }
            _ => None,
        };
        let max_tokens = crate::anthropic::effort::max_tokens(
            config.max_tokens,
            Some(&profile),
            thinking_budget,
        );
        (context_window.saturating_sub(max_tokens as usize) < SERVER_COMPACTION_MIN_TOKENS)
            .then_some("configured_output_budget")
    }

    fn validate_provider_opaque_context(&self, context: &ProviderOpaqueContext) -> bool {
        match context {
            ProviderOpaqueContext::AnthropicMessagesPrefix { messages_json } => {
                serde_json::from_str::<Vec<Value>>(messages_json).is_ok()
            }
            ProviderOpaqueContext::OpenResponsesCompact { .. } => true,
        }
    }

    async fn list_models(
        &self,
        endpoint: &everruns_contracts::ProviderEndpoint,
    ) -> Result<Option<Vec<DiscoveredModel>>> {
        // Skip discovery for custom URLs (proxies, self-hosted)
        if endpoint.base_url() != Some(DEFAULT_BASE_URL) {
            return Ok(None);
        }

        let url = endpoint
            .url("models")
            .ok_or_else(|| AgentLoopError::config("Anthropic provider has no base URL"))?;
        let resolved = endpoint.resolve("GET", url, &[]).await?;
        let mut request = everruns_contracts::http_transport::streaming_request(
            reqwest::Method::GET,
            &resolved.url,
        )
        .map_err(|e| AgentLoopError::config(e.to_string()))?
        .header("anthropic-version", ANTHROPIC_VERSION);
        for (name, value) in resolved.headers {
            request = request.header(name, value);
        }
        let response = request
            .send()
            .await
            .map_err(|e| AgentLoopError::llm(format!("Failed to fetch models: {}", e)))?;

        if !response.status().is_success() {
            let status = response.status();
            let body = everruns_contracts::http_body::error_text(response).await;
            // Classified at the boundary: a rejected key is not an outage.
            return Err(AgentLoopError::llm_http(
                status.as_u16(),
                &body,
                format!("Models API returned {}: {}", status, body),
            ));
        }

        let models_response: AnthropicModelsResponse = response
            .json()
            .await
            .map_err(|e| AgentLoopError::llm(format!("Failed to parse models response: {}", e)))?;

        // All Anthropic models are chat models, no filtering needed
        let discovered: Vec<DiscoveredModel> = models_response
            .data
            .into_iter()
            .map(|m| {
                let profile = Some(m.to_discovered_profile());
                DiscoveredModel {
                    capabilities: vec!["chat".to_string()],
                    model_id: m.id,
                    display_name: Some(m.display_name),
                    created_at: m
                        .created_at
                        .and_then(|s| DateTime::parse_from_rfc3339(&s).ok())
                        .map(|dt| dt.with_timezone(&chrono::Utc)),
                    owned_by: Some("anthropic".to_string()),
                    discovered_profile: profile,
                }
            })
            .collect();

        Ok(Some(discovered))
    }
}

/// A native toolset whose member calls map back to a function tool.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Toolset {
    Computer,
    Browser,
}

impl Toolset {
    /// The toolset a raw `content_block_start` block is a member call of.
    fn of_block(block: &serde_json::Value) -> Option<Self> {
        if crate::anthropic::computer_toolset::is_member_block(block) {
            Some(Self::Computer)
        } else if crate::anthropic::browser_toolset::is_member_block(block) {
            Some(Self::Browser)
        } else {
            None
        }
    }
}
