//! Provider attempts share one public message id and retry budget. Only the
//! accepted attempt crosses into post-generation checks and transcript commit.
use super::*;

pub(super) struct Streamed<'a> {
    pub text: String,
    pub thinking: String,
    pub reasoning: Vec<ReasoningContentPart>,
    pub tool_calls: Vec<ToolCall>,
    pub completion_metadata: Option<crate::engine::driver_registry::LlmCompletionMetadata>,
    pub time_to_first_token_ms: Option<u64>,
    pub pending_delta: String,
    pub tripped: Option<crate::engine::output_guardrail::TrippedGuardrail>,
    pub native_calls:
        std::collections::BTreeMap<String, everruns_contracts::native_async::NativeToolCall>,
    pub streamed_phase: Option<everruns_contracts::ExecutionPhase>,
    pub compaction_started_at: Option<Instant>,
    pub compaction_info: Option<LlmCompactionInfo>,
    pub compaction_lifecycle: provider_managed_compaction::Lifecycle<'a>,
    pub llm_start: Instant,
    pub output_message_id: MessageId,
}

impl ReasonAtom {
    pub(super) async fn stream_model<'a>(
        &'a self,
        call: ModelCall<'_>,
        assembled: &'a AssembledTurnContext,
        streaming_event_context: &'a EventContext,
        request: &mut prepare::PreparedModel,
    ) -> Result<Streamed<'a>> {
        let ModelCall {
            session_id,
            context,
            trace_id,
            reason_span_id,
            iteration,
        } = call;
        let model_with_provider = &assembled.model;
        let turn_agent = &assembled.turn_agent;
        let chat_driver = &model_with_provider.driver;
        let provider_managed = model_with_provider
            .provider_managed_reduction_option
            .is_some();
        let compaction_policy = &assembled.compaction_policy;
        let message_source_sequence = assembled.message_source_sequence;
        let prior_usage = assembled.cumulative_usage();
        let llm_config = &mut request.llm_config;
        // 13. Emit output.message.started before the call: the UI shows thinking at once.
        // An agent that talks explicitly writes working notes, never replies:
        // its assistant text is commentary from the first streamed byte, and
        // what people see arrives as `conversation.message` from send_message.
        let explicit_communication = turn_agent.communication.is_explicit();
        let notes_phase =
            explicit_communication.then_some(everruns_contracts::ExecutionPhase::Commentary);

        let mut armed_guardrails = request.output_hooks.arm(&turn_agent.system_prompt);
        // A blocking post-generation check must see the whole answer before
        // any delta can be persisted or sent to the client.
        let buffer_output_deltas = request.output_hooks.buffers_output();
        // Keep inspecting provider tokens for armed streaming guardrails and
        // native async tools; suppressing delivery must not change execution.
        llm_config.prefer_non_streaming = !request.output_streaming
            && armed_guardrails.is_empty()
            && self.native_async.is_none()
            && self.async_results.is_none();
        // Allocate the public message id before the first lifecycle event so
        // started/delta/replaced/completed can be grouped without turn-level
        // heuristics. Each reasoning iteration reaches this point separately.
        // A restarted stream keeps the id whose started event is stored.
        let output_message_id = request.resumed_message_id.unwrap_or_default();
        let started = EventRequest::new(
            session_id,
            streaming_event_context.clone(),
            OutputMessageStartedData {
                reasoning_state: llm_config.reasoning_state.clone(),
                turn_id: context.turn_id,
                message_id: output_message_id,
                model: Some(turn_agent.model.clone()),
                iteration: Some(iteration),
                // Emitted before the LLM call — phase is not yet known, so the
                // streamed hint starts `None` (treat as assistant text),
                // except for explicit agents, whose text is always notes.
                phase: notes_phase,
            },
        );
        if request.resumed_message_id.is_none()
            && let Err(e) = self.event_emitter.emit(started.clone()).await
        {
            if llm_config.reasoning_state.is_some() {
                return Err(e);
            }
            tracing::warn!(
                session_id = %session_id,
                error = %e.with_causes(),
                "ReasonAtom: failed to emit output.message.started event"
            );
        }

        let thinking_enabled = request.reasoning_effort.is_some();
        if thinking_enabled {
            tracing::debug!(
                session_id = %session_id,
                turn_id = %context.turn_id,
                "ReasonAtom: emitting reason.thinking.started event"
            );
            if let Err(e) = self
                .event_emitter
                .emit(EventRequest::new(
                    session_id,
                    streaming_event_context.clone(),
                    ReasonThinkingStartedData {
                        turn_id: context.turn_id,
                        model: Some(turn_agent.model.clone()),
                    },
                ))
                .await
            {
                tracing::warn!(
                    session_id = %session_id,
                    error = %e.with_causes(),
                    "ReasonAtom: failed to emit reason.thinking.started event"
                );
            } else {
                tracing::debug!(
                    session_id = %session_id,
                    "ReasonAtom: reason.thinking.started event emitted successfully"
                );
            }
        }

        let llm_start = Instant::now();
        let failed_generation = generation_failure::FailedGeneration {
            emitter: &self.event_emitter,
            session_id,
            context: streaming_event_context.clone(),
            trace_id,
            reason_span_id,
            agent: turn_agent,
            model: model_with_provider,
            messages: &request.wire.messages_for_event,
            request_options: observability::build_runtime_request_options(
                llm_config,
                model_with_provider.provider_type.as_str(),
                &assembled.reduction_telemetry,
            ),
            started: llm_start,
        };

        let mut compaction_info: Option<LlmCompactionInfo> = None;
        let mut llm_messages_for_call = std::mem::take(&mut request.wire.llm_messages);
        let compaction_lifecycle = provider_managed_compaction::Lifecycle::new(
            self.event_emitter.as_ref(),
            session_id,
            streaming_event_context,
            &model_with_provider.model,
            model_with_provider.provider_type.as_str(),
            llm_messages_for_call.len(),
            message_source_sequence,
            llm_config,
            request.raw_history_allowed,
        );

        if !provider_managed && let Some(policy) = compaction_policy.as_deref() {
            compaction_info = apply_proactive_compaction(
                ProactiveCompactionContext {
                    history_evidence_allowed: request.raw_history_allowed,
                    chat_driver: chat_driver.as_ref(),
                    policy,
                    checkpoint_store: self.compaction_checkpoint_store.as_ref(),
                    event_emitter: self.event_emitter.as_ref(),
                    event_context: streaming_event_context,
                    session_id,
                    message_source_sequence,
                    provider_type: model_with_provider.provider_type.as_str(),
                    provider_id: model_with_provider.provider.as_str(),
                    model: &model_with_provider.model,
                    system_prompt: request
                        .wire
                        .has_system_prompt
                        .then_some(turn_agent.system_prompt.as_str()),
                    stateful_response_continuation: request.stateful_response_continuation,
                    checkpoint_suffix_message_count: request.checkpoint_suffix_message_count,
                    raw_tool_result_bytes: request.raw_tool_result_bytes,
                    prior_usage: prior_usage.as_ref(),
                    history: &request.context_messages,
                    message_sequences: &assembled.message_sequences,
                    current_floor: request
                        .restored_checkpoint
                        .as_ref()
                        .map(|c| c.source_sequence),
                },
                &mut llm_messages_for_call,
                llm_config,
            )
            .await
            .map_err(durable_retry::retryable_start)?;
        }

        keep_input(
            &mut llm_messages_for_call,
            request.wire.input_wire.as_ref(),
            llm_config,
        );
        if let Some(policy) = compaction_policy.as_deref() {
            let projection = chat_driver.tool_request_projection(
                &crate::engine::ProviderEndpoint::default(),
                &llm_messages_for_call,
                llm_config,
            );
            failed_generation
                .result(
                    compaction::check_fixed_input(
                        policy,
                        &llm_messages_for_call,
                        llm_config,
                        request.wire.input_wire.as_ref(),
                        projection,
                        model_with_provider.context_window(),
                    ),
                    &RetryMetadata::default(),
                )
                .await?;
        }
        // 14. Process stream, batching output.message.delta every 100ms.
        const DELTA_BATCH_INTERVAL_MS: u64 = 100;
        let has_provider_executed_tools =
            hosted_tools::has_provider_executed_tools(&llm_config.driver_options);
        let (retry_config, mut stream_retry_metadata, mut retry_started_at, mut last_failure) =
            durable_retry::restore(
                &format!("{}/{}", context.turn_id, iteration),
                &self.provider_retry_config,
            )
            .await?;
        // Best-effort streamed phase hint (EVE-774). Starts `None` ("not yet
        // classified — treat as assistant text") and is refined monotonically
        // once a provider reveals a native phase mid-stream. Declared outside the
        // retry loop so it is available to the post-loop guarded delta emission.
        let mut streamed_phase: Option<everruns_contracts::ExecutionPhase> = notes_phase;
        let mut native_calls = std::collections::BTreeMap::new();
        let mut compaction_started_at: Option<Instant> = None;
        'stream_attempt: loop {
            let endpoint = crate::engine::ProviderEndpoint::default();
            let open_stream = chat_driver.chat_completion_stream(
                &endpoint,
                llm_messages_for_call.clone(),
                llm_config,
            );
            let stream_result = if retry_started_at.is_some() {
                let remaining =
                    remaining_retry_time(&retry_config, retry_started_at).unwrap_or_default();
                // A zero-duration timeout can still poll an immediately ready provider.
                let result = if remaining.is_zero() {
                    drop(open_stream);
                    None
                } else {
                    everruns_contracts::rt::timeout(remaining, open_stream)
                        .await
                        .ok()
                };
                match result {
                    Some(result) => result,
                    None => {
                        compaction_lifecycle.fail_if(provider_managed).await;
                        let error = durable_retry::budget_exhausted(
                            &stream_retry_metadata,
                            retry_started_at,
                            last_failure.as_deref(),
                        );
                        failed_generation
                            .emit(&error, None, &stream_retry_metadata)
                            .await;
                        return Err(error);
                    }
                }
            } else {
                open_stream.await
            };
            let stream_result = stream_result.map_err(|error| {
                if has_provider_executed_tools {
                    durable_retry::without_retry(error)
                } else {
                    error
                }
            });
            let mut stream = match stream_result {
                Ok(stream) => stream,
                Err(e) if e.is_request_too_large() => {
                    generation_outcome::observe_overflow(model_with_provider, &e);
                    compaction_lifecycle.fail_if(provider_managed).await;
                    if provider_managed {
                        return Err(failed_generation.error(e, &stream_retry_metadata).await);
                    }
                    let Some(policy) = compaction_policy.as_deref() else {
                        tracing::warn!(
                            session_id = %session_id,
                            turn_id = %context.turn_id,
                            "ReasonAtom: context too large and compaction capability is not enabled"
                        );
                        return Err(failed_generation.error(e, &stream_retry_metadata).await);
                    };
                    let outcome = apply_reactive_compaction(
                        ReactiveCompactionContext {
                            retriever: self.message_retriever.as_ref(),
                            history: &request.context_messages,
                            allow_portable: request.raw_history_allowed,
                            chat_driver: chat_driver.as_ref(),
                            policy,
                            checkpoint_store: self.compaction_checkpoint_store.as_ref(),
                            event_emitter: self.event_emitter.as_ref(),
                            event_context: streaming_event_context,
                            session_id,
                            message_source_sequence,
                            provider_type: model_with_provider.provider_type.as_str(),
                            provider_id: model_with_provider.provider.as_str(),
                            model: &model_with_provider.model,
                            summarization_model_fallback: &turn_agent.model,
                            system_prompt: request
                                .wire
                                .has_system_prompt
                                .then_some(turn_agent.system_prompt.as_str()),
                            stateful_response_continuation: request.stateful_response_continuation,
                        },
                        &mut llm_messages_for_call,
                        llm_config,
                    )
                    .await;
                    let outcome = failed_generation
                        .result(outcome, &stream_retry_metadata)
                        .await
                        .map_err(durable_retry::retryable_start)?;
                    let Some(outcome) = outcome else {
                        return Err(failed_generation.error(e, &stream_retry_metadata).await);
                    };
                    if let Some(runtime_messages) = outcome.runtime_messages {
                        llm_messages_for_call = self
                            .resolve_compacted_messages(
                                &runtime_messages,
                                request
                                    .wire
                                    .has_system_prompt
                                    .then_some(turn_agent.system_prompt.as_str()),
                                model_with_provider,
                            )
                            .await;
                    }
                    if outcome.generation_info.is_some() {
                        compaction_info = outcome.generation_info;
                    }
                    keep_input(
                        &mut llm_messages_for_call,
                        request.wire.input_wire.as_ref(),
                        llm_config,
                    );
                    let projection = chat_driver.tool_request_projection(
                        &crate::engine::ProviderEndpoint::default(),
                        &llm_messages_for_call,
                        llm_config,
                    );
                    failed_generation
                        .result(
                            compaction::check_fixed_input(
                                policy,
                                &llm_messages_for_call,
                                llm_config,
                                request.wire.input_wire.as_ref(),
                                projection,
                                model_with_provider.context_window(),
                            ),
                            &stream_retry_metadata,
                        )
                        .await?;
                    let stream = chat_driver
                        .chat_completion_stream(
                            &crate::engine::ProviderEndpoint::default(),
                            llm_messages_for_call.clone(),
                            llm_config,
                        )
                        .await;
                    failed_generation
                        .result(stream, &stream_retry_metadata)
                        .await
                        .map_err(|error| {
                            if has_provider_executed_tools {
                                durable_retry::without_retry(error)
                            } else {
                                durable_retry::retryable_start(error)
                            }
                        })?
                }
                Err(error)
                    if durable_retry::single_attempt()
                        && error.is_transient_llm_error()
                        && !error.llm_retry_handled()
                        && !has_provider_executed_tools =>
                {
                    return Err(durable_retry::retryable_start(error));
                }
                Err(e)
                    if e.is_transient_llm_error()
                        && !e.llm_retry_handled()
                        && !has_provider_executed_tools
                        && stream_retry_metadata.attempts < retry_config.max_retries =>
                {
                    let proposed_wait = next_retry_wait(
                        &retry_config,
                        retry_started_at,
                        stream_retry_metadata.attempts,
                        e.retry_after_secs(),
                    );
                    let Some(wait_duration) =
                        reserve_retry_wait(&retry_config, &mut retry_started_at, proposed_wait)
                    else {
                        let attempts = stream_retry_metadata.attempts;
                        generation_outcome::retry_time_exhausted(
                            model_with_provider,
                            attempts,
                            &retry_config,
                        );
                        compaction_lifecycle.fail_if(provider_managed).await;
                        let error = AgentLoopError::llm_kind(
                            e.llm_error_kind()
                                .unwrap_or(crate::engine::error::LlmErrorKind::Unavailable),
                            format!(
                                "{e}; automatic recovery time budget exhausted after {} retries; the turn is safe to resume",
                                stream_retry_metadata.attempts
                            ),
                        )
                        .with_retry_metadata(&stream_retry_metadata);
                        failed_generation
                            .emit(&error, None, &stream_retry_metadata)
                            .await;
                        return Err(error);
                    };
                    tracing::warn!(
                        session_id = %session_id,
                        turn_id = %context.turn_id,
                        attempt = stream_retry_metadata.attempts + 1,
                        max_retries = retry_config.max_retries,
                        wait_secs = wait_duration.as_secs_f64(),
                        retry_after_secs = e.retry_after_secs(),
                        error = %e.with_causes(),
                        "ReasonAtom: transient provider failure before stream, retrying"
                    );
                    stream_retry_metadata.record_retry(wait_duration, None);
                    last_failure = everruns_contracts::retry_failure::retained(&e);
                    everruns_contracts::rt::sleep(wait_duration).await;
                    continue 'stream_attempt;
                }
                Err(error) => {
                    failed_generation
                        .terminal_start_failure(&error, &stream_retry_metadata, &retry_config)
                        .await;
                    return compaction_lifecycle
                        .fail_start(error, provider_managed)
                        .await;
                }
            };

            if let Some(coordinator) = &self.native_async {
                coordinator
                    .lock()
                    .await
                    .begin_transcript_response(output_message_id.to_string())
                    .await?;
                let coordinator = coordinator.clone();
                stream = Box::pin(futures::stream::unfold(
                    Some((coordinator, stream)),
                    |state| async move {
                        let (coordinator, mut source) = state?;
                        let event = coordinator
                            .lock()
                            .await
                            .next_response_event(&mut source)
                            .await;
                        let finished = matches!(&event, Ok(LlmStreamEvent::Done(_)) | Err(_));
                        Some((event, (!finished).then_some((coordinator, source))))
                    },
                ));
            }
            let mut text = String::new();
            // Reasoning artifacts in emission order, one per provider block with its own
            // signature/id, so interleaved thinking and thought signatures survive replay.
            let mut reasoning: Vec<ReasoningContentPart> = Vec::new();
            // Live-render buffer only; the durable text lives on the artifacts.
            let mut thinking = String::new();
            let mut tool_calls = Vec::new();
            let mut termination = StreamTermination::Exhausted;
            let mut replay_state = StreamReplayState::for_request(has_provider_executed_tools);
            let (mut pending_delta, mut pending_thinking_delta) = (String::new(), String::new());
            let mut last_delta_emit: Option<Instant> = None;
            let mut last_thinking_delta_emit: Option<Instant> = None;
            let mut time_to_first_token_ms: Option<u64> = None;

            // EVE-531: stall timeout for stream liveness
            let stall_timeout = self.stream_stall_timeout(chat_driver.as_ref(), llm_config);
            let initial_stall_timeout = remaining_retry_time(&retry_config, retry_started_at)
                .map_or(stall_timeout, |remaining| remaining.min(stall_timeout));
            let mut stall_sleep = Box::pin(everruns_contracts::rt::sleep(initial_stall_timeout));

            loop {
                let event = tokio::select! {
                    biased;
                    next = stream.next() => match next {
                        Some(e) => e,
                        None => break,
                    },
                    _ = &mut stall_sleep => {
                        // EVE-806: a stream that produced no tokens within the
                        // liveness window is equivalent to a dropped connection.
                        // Route it through the same bounded transient-retry path
                        // as an in-stream provider error (everruns-contracts
                        // classifies this message as transient) instead of
                        // failing the turn immediately. Retrying re-issues the
                        // same request; a stall after text alone is retried too,
                        // all bounded by retry_config.max_retries.
                        let stall_error =
                            crate::engine::driver_registry::LlmStreamError::new(format!(
                                "provider stream stall: no tokens for {}s",
                                stall_timeout.as_secs()
                            ));
                        tracing::warn!(
                            session_id = %session_id,
                            turn_id = %context.turn_id,
                            stall_secs = stall_timeout.as_secs(),
                            "ReasonAtom: provider stream stall timeout"
                        );
                        if replay_state.should_retry(
                            &stall_error,
                            stream_retry_metadata.attempts,
                            retry_config.max_retries,
                        ) {
                            if durable_retry::single_attempt() {
                                return Err(durable_retry::retry_with_boundary(
                                    &format!("{}/{}", context.turn_id, iteration),
                                    &retry_config,
                                    AgentLoopError::llm_kind(
                                        crate::engine::error::LlmErrorKind::Unavailable,
                                        stall_error.message,
                                    ),
                                    stream_state::restart_before_parking(
                                        &self.event_emitter, &started, &text,
                                    ),
                                ).await);
                            }
                            let proposed_wait = retry_config
                                .calculate_backoff(stream_retry_metadata.attempts);
                            let Some(wait_duration) = reserve_retry_wait(
                                &retry_config,
                                &mut retry_started_at,
                                proposed_wait,
                            ) else {
                                compaction_lifecycle
                                    .fail_if(provider_managed)
                                    .await;
                                return Err(AgentLoopError::llm_kind(
                                    crate::engine::error::LlmErrorKind::Unavailable,
                                    format!(
                                        "{}; automatic recovery time budget exhausted after {} retries; the turn is safe to resume",
                                        stall_error.message,
                                        stream_retry_metadata.attempts
                                    ),
                                )
                                .with_retry_metadata(&stream_retry_metadata));
                            };
                            tracing::warn!(
                                session_id = %session_id,
                                turn_id = %context.turn_id,
                                attempt = stream_retry_metadata.attempts + 1,
                                max_retries = retry_config.max_retries,
                                wait_secs = wait_duration.as_secs_f64(),
                                "ReasonAtom: provider stream stall, retrying"
                            );
                            stream_retry_metadata.record_retry(wait_duration, None);
                            everruns_contracts::rt::sleep(wait_duration).await;
                            stream_state::restart(&self.event_emitter, &started, &text).await;
                            continue 'stream_attempt;
                        }
                        compaction_lifecycle
                            .fail_if(compaction_started_at.is_some())
                            .await;
                        return Err(AgentLoopError::llm(stall_error.message));
                    },
                };
                let event = match event {
                    Ok(event) => event,
                    Err(error) => {
                        compaction_lifecycle
                            .fail_if(compaction_started_at.is_some())
                            .await;
                        return Err(error);
                    }
                };
                replay_state.observe(&event);
                let advanced_stall_deadline = advances_stall_deadline(&event);
                if advanced_stall_deadline {
                    stall_sleep = Box::pin(everruns_contracts::rt::sleep(stall_timeout));
                }
                match event {
                    LlmStreamEvent::TextDelta(delta) => {
                        if delta.is_empty() {
                            continue;
                        }
                        // Track time-to-first-token on first non-empty delta
                        if time_to_first_token_ms.is_none() && !llm_config.prefer_non_streaming {
                            let ttft = llm_start.elapsed().as_millis() as u64;
                            time_to_first_token_ms = Some(ttft);
                            tracing::debug!(
                                session_id = %session_id,
                                time_to_first_token_ms = ttft,
                                "ReasonAtom: received first token from LLM"
                            );
                        }
                        text.push_str(&delta);
                        if request.output_streaming {
                            pending_delta.push_str(&delta);
                        }

                        // Run output guardrails on the new accumulated text.
                        // Cheap by contract — runs in the streaming hot path.
                        // On block: suppress the pending delta (the bad text
                        // never reaches the client as a delta), record the
                        // trip, and break the loop. The replacement message is
                        // emitted below after the streaming block.
                        if !armed_guardrails.is_empty()
                            && let Some(t) =
                                evaluate_guardrails(&mut armed_guardrails, &text, &delta)
                        {
                            tracing::warn!(
                                session_id = %session_id,
                                turn_id = %context.turn_id,
                                guardrail_capability_id = %t.capability_id,
                                guardrail_id = %t.guardrail_id,
                                reason_code = %t.block.reason_code,
                                "ReasonAtom: output guardrail tripped, replacing assistant message"
                            );
                            pending_delta.clear();
                            termination = StreamTermination::GuardrailBlocked(t);
                            break;
                        }

                        // Emit batched delta if interval elapsed
                        if request.output_streaming
                            && !buffer_output_deltas
                            && batch_due(last_delta_emit, DELTA_BATCH_INTERVAL_MS)
                            && !pending_delta.is_empty()
                        {
                            if let Err(e) = self
                                .event_emitter
                                .emit(EventRequest::new(
                                    session_id,
                                    streaming_event_context.clone(),
                                    OutputMessageDeltaData {
                                        turn_id: context.turn_id,
                                        message_id: output_message_id,
                                        delta: pending_delta.clone(),
                                        accumulated: text.clone(),
                                        phase: streamed_phase,
                                    },
                                ))
                                .await
                            {
                                tracing::warn!(
                                    session_id = %session_id,
                                    error = %e.with_causes(),
                                    "ReasonAtom: failed to emit output.message.delta event"
                                );
                            }
                            pending_delta.clear();
                            last_delta_emit = Some(Instant::now());
                        }
                    }
                    LlmStreamEvent::ReasoningDelta { delta, summary: _ } => {
                        if delta.is_empty() {
                            continue;
                        }
                        if let Some(t) = append_guarded_thinking_delta(
                            &mut armed_guardrails,
                            &mut thinking,
                            &mut pending_thinking_delta,
                            &delta,
                        ) {
                            tracing::warn!(
                                session_id = %session_id,
                                guardrail_capability_id = %t.capability_id,
                                guardrail_id = %t.guardrail_id,
                                "ReasonAtom: output guardrail tripped on thinking stream, replacing assistant message"
                            );
                            termination = StreamTermination::GuardrailBlocked(t);
                            break;
                        }
                        if !request.output_streaming {
                            pending_thinking_delta.clear();
                        }
                        tracing::debug!(
                            session_id = %session_id,
                            delta_len = delta.len(),
                            total_thinking_len = thinking.len(),
                            "ReasonAtom: received ThinkingDelta from LLM"
                        );

                        // Emit batched thinking delta if interval elapsed
                        if request.output_streaming
                            && batch_due(last_thinking_delta_emit, DELTA_BATCH_INTERVAL_MS)
                            && !pending_thinking_delta.is_empty()
                        {
                            if let Err(e) = self
                                .event_emitter
                                .emit(EventRequest::new(
                                    session_id,
                                    streaming_event_context.clone(),
                                    ReasonThinkingDeltaData {
                                        turn_id: context.turn_id,
                                        delta: pending_thinking_delta.clone(),
                                        accumulated: thinking.clone(),
                                    },
                                ))
                                .await
                            {
                                tracing::warn!(
                                    session_id = %session_id,
                                    error = %e.with_causes(),
                                    "ReasonAtom: failed to emit reason.thinking.delta event"
                                );
                            }
                            pending_thinking_delta.clear();
                            last_thinking_delta_emit = Some(Instant::now());
                        }
                    }
                    LlmStreamEvent::ReasoningItem(item) => {
                        if let Some(t) = inspect_guarded_reasoning_item(
                            &mut armed_guardrails,
                            &mut thinking,
                            &item,
                        ) {
                            tracing::warn!(
                                session_id = %session_id,
                                guardrail_capability_id = %t.capability_id,
                                guardrail_id = %t.guardrail_id,
                                "ReasonAtom: output guardrail tripped on completed reasoning item, replacing assistant message"
                            );
                            termination = StreamTermination::GuardrailBlocked(t);
                            break;
                        }
                        // One durable artifact per provider block, appended in
                        // order. Replay walks these; nothing is collapsed into
                        // a single per-message slot.
                        tracing::debug!(
                            session_id = %session_id,
                            provider = %item.provider,
                            item_id = ?item.item_id,
                            has_signature = item.signature.is_some(),
                            has_encrypted = item.encrypted.is_some(),
                            "ReasonAtom: captured reasoning artifact"
                        );
                        reasoning.push(item);
                    }
                    LlmStreamEvent::NativeToolCall(call) => {
                        if self.native_async.is_none() {
                            return Err(AgentLoopError::config(
                                "native async/custom tools require a configured native-call coordinator",
                            ));
                        }
                        let part =
                            crate::engine::message::ToolCallContentPart::from_native(call.clone())?;
                        if native_calls.insert(call.id().to_owned(), call).is_none() {
                            tool_calls.push(ToolCall {
                                id: part.id,
                                name: part.name,
                                arguments: part.arguments,
                            });
                        }
                    }
                    LlmStreamEvent::ToolCalls(calls) => {
                        if self.native_async.is_some() {
                            for call in &calls {
                                native_calls.entry(call.id.clone()).or_insert_with(|| {
                                    everruns_contracts::native_async::NativeToolCall::Function {
                                        call_id: call.id.clone(),
                                        name: call.name.clone(),
                                        arguments: call.arguments.to_string(),
                                        asynchronous: false,
                                    }
                                });
                            }
                            for call in calls {
                                if !tool_calls.iter().any(|existing| existing.id == call.id) {
                                    tool_calls.push(call);
                                }
                            }
                        } else {
                            tool_calls = calls;
                        }
                    }
                    LlmStreamEvent::MessagePhase(phase) => {
                        // Provider revealed a native phase for the current
                        // assistant message mid-stream. Refine the streamed hint
                        // monotonically (never flip-flop, never back to None);
                        // subsequent output.message.delta events carry it. This is
                        // a hint only — it is NOT a completion signal and does not
                        // count as stream output. The completed message's phase stays
                        // authoritative, and the hint is deliberately not derived
                        // from later tool-call presence (EVE-448 anti-pattern).
                        if !explicit_communication {
                            streamed_phase =
                                everruns_contracts::ExecutionPhase::refine_streamed_hint(
                                    streamed_phase,
                                    phase,
                                );
                        }
                    }
                    LlmStreamEvent::ProviderCompactionStarted => {
                        compaction_lifecycle.start(&mut compaction_started_at).await;
                    }
                    LlmStreamEvent::HostedToolCall(call) => {
                        let request = hosted_tools::hosted_call_event(
                            session_id,
                            streaming_event_context,
                            context.turn_id,
                            call,
                        );
                        if let Err(error) = self.event_emitter.emit(request).await {
                            tracing::warn!(%session_id, error = %error.with_causes(), "ReasonAtom: failed to emit tool.hosted_call");
                        }
                    }
                    LlmStreamEvent::Done(metadata) => {
                        // Emit any remaining pending delta before completing,
                        // unless a post-generation guardrail must first inspect
                        // the finalized assistant text.
                        if request.output_streaming
                            && !buffer_output_deltas
                            && !pending_delta.is_empty()
                            && let Err(e) = self
                                .event_emitter
                                .emit(EventRequest::new(
                                    session_id,
                                    streaming_event_context.clone(),
                                    OutputMessageDeltaData {
                                        turn_id: context.turn_id,
                                        message_id: output_message_id,
                                        delta: pending_delta.clone(),
                                        accumulated: text.clone(),
                                        phase: streamed_phase,
                                    },
                                ))
                                .await
                        {
                            tracing::warn!(
                                session_id = %session_id,
                                error = %e.with_causes(),
                                "ReasonAtom: failed to emit final output.message.delta event"
                            );
                        }

                        // Emit any remaining pending thinking delta before completing
                        if request.output_streaming
                            && !pending_thinking_delta.is_empty()
                            && let Err(e) = self
                                .event_emitter
                                .emit(EventRequest::new(
                                    session_id,
                                    streaming_event_context.clone(),
                                    ReasonThinkingDeltaData {
                                        turn_id: context.turn_id,
                                        delta: pending_thinking_delta.clone(),
                                        accumulated: thinking.clone(),
                                    },
                                ))
                                .await
                        {
                            tracing::warn!(
                                session_id = %session_id,
                                error = %e.with_causes(),
                                "ReasonAtom: failed to emit final reason.thinking.delta event"
                            );
                        }

                        // Emit reason.thinking.completed if we had any thinking content
                        if !thinking.is_empty()
                            && let Err(e) = self
                                .event_emitter
                                .emit(EventRequest::new(
                                    session_id,
                                    streaming_event_context.clone(),
                                    ReasonThinkingCompletedData {
                                        turn_id: context.turn_id,
                                        thinking: thinking.clone(),
                                    },
                                ))
                                .await
                        {
                            tracing::warn!(
                                session_id = %session_id,
                                error = %e.with_causes(),
                                "ReasonAtom: failed to emit reason.thinking.completed event"
                            );
                        }
                        termination = StreamTermination::Completed(metadata);
                        break;
                    }
                    LlmStreamEvent::Error(err) => {
                        if durable_retry::single_attempt()
                            && replay_state.should_retry(
                                &err,
                                stream_retry_metadata.attempts,
                                retry_config.max_retries,
                            )
                        {
                            // Keep status and code for the retained cause.
                            let error = err.clone().into_agent_error();
                            if text.is_empty() {
                                return Err(durable_retry::retryable_start(error));
                            }
                            let error = durable_retry::retry_with_boundary(
                                &format!("{}/{}", context.turn_id, iteration),
                                &retry_config,
                                error,
                                stream_state::restart_before_parking(
                                    &self.event_emitter,
                                    &started,
                                    &text,
                                ),
                            )
                            .await;
                            if matches!(error, AgentLoopError::Llm(_)) {
                                // No retry fits: retain the answer, as in local recovery.
                                termination = StreamTermination::PartialSuccess;
                                break;
                            }
                            return Err(error);
                        }
                        // Keep tool calls (a trailing server_error can follow them) as
                        // a partial success, and text once no retry is left.
                        let can_retry = !durable_retry::single_attempt()
                            && replay_state.should_retry(
                                &err,
                                stream_retry_metadata.attempts,
                                retry_config.max_retries,
                            );
                        let retry_wait = can_retry.then(|| {
                            let proposed =
                                retry_config.calculate_backoff(stream_retry_metadata.attempts);
                            reserve_retry_wait(&retry_config, &mut retry_started_at, proposed)
                        });
                        let has_partial_output = err.kind()
                            != crate::engine::error::LlmErrorKind::Refusal
                            && compaction_started_at.is_none()
                            && (!tool_calls.is_empty()
                                || !text.is_empty() && !matches!(retry_wait, Some(Some(_))));

                        if has_partial_output {
                            tracing::warn!(
                                session_id = %session_id,
                                error = %err.with_causes(),
                                tool_call_count = tool_calls.len(),
                                text_len = text.len(),
                                "ReasonAtom: trailing stream error after valid output — treating as partial success"
                            );
                            // Break out of the stream loop and use the output
                            // we already collected. completion_metadata will be
                            // None since we never got a Done event.
                            termination = StreamTermination::PartialSuccess;
                            break;
                        }

                        if let Some(wait) = retry_wait {
                            let Some(wait_duration) = wait else {
                                let attempts = stream_retry_metadata.attempts;
                                generation_outcome::retry_time_exhausted(
                                    model_with_provider,
                                    attempts,
                                    &retry_config,
                                );
                                return Err(AgentLoopError::llm_kind(
                                    err.kind(),
                                    format!(
                                        "{err}; automatic recovery time budget exhausted after {} retries; the turn is safe to resume",
                                        stream_retry_metadata.attempts
                                    ),
                                )
                                .with_retry_metadata(&stream_retry_metadata));
                            };
                            tracing::warn!(
                                session_id = %session_id,
                                turn_id = %context.turn_id,
                                attempt = stream_retry_metadata.attempts + 1,
                                max_retries = retry_config.max_retries,
                                wait_secs = wait_duration.as_secs_f64(),
                                error_code = err.code.as_deref().unwrap_or("none"),
                                error_status = err.status,
                                error = %err.with_causes(),
                                "ReasonAtom: transient stream error before output, retrying"
                            );
                            stream_retry_metadata.record_retry(wait_duration, None);
                            last_failure = everruns_contracts::retry_failure::retained_stream(&err);
                            everruns_contracts::rt::sleep(wait_duration).await;
                            stream_state::restart(&self.event_emitter, &started, &text).await;
                            continue 'stream_attempt;
                        }

                        let error = err.into_agent_error();
                        failed_generation
                            .emit(&error, time_to_first_token_ms, &stream_retry_metadata)
                            .await;
                        if compaction_started_at.is_some() {
                            compaction_lifecycle.fail().await;
                        }
                        return Err(error);
                    }
                    // `LlmStreamEvent` is `#[non_exhaustive]`: ignore kinds this build does
                    // not know so the turn keeps streaming (unreachable in-workspace).
                    _ => {}
                }
            }
            compaction_lifecycle
                .reject_incomplete(compaction_started_at, &termination)
                .await?;
            let (mut completion_metadata, tripped) = termination.into_parts();
            if let Some(metadata) = completion_metadata.as_mut() {
                metadata.retry_metadata =
                    merge_retry_metadata(metadata.retry_metadata.take(), &stream_retry_metadata);
            }

            return Ok(Streamed {
                text,
                thinking,
                reasoning,
                tool_calls,
                completion_metadata,
                time_to_first_token_ms,
                pending_delta,
                tripped,
                native_calls,
                streamed_phase,
                compaction_started_at,
                compaction_info,
                compaction_lifecycle,
                llm_start,
                output_message_id,
            });
        }
    }
}
