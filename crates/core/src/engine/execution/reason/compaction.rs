#[path = "native_compaction.rs"]
mod native_compaction;
use everruns_contracts::error_causes::WithCauses as _;
use native_compaction::try_apply_native_compaction;

#[path = "request_budget.rs"]
mod request_budget;
pub(super) use request_budget::check_fixed_input;

use sha2::{Digest, Sha256};
use std::sync::Arc;
use uuid::Uuid;
use web_time::Instant;

use crate::engine::compact::messages_to_compact_input;
use crate::engine::driver_registry::{Message, MessageContent, MessageRole};
use crate::engine::error::{AgentLoopError, Result};
use crate::engine::event_emitter::EventEmitter;
use crate::engine::events::{
    CompactionFailStage, CompactionReason, CompactionSkipReason, CompactionStepData,
    CompactionTrigger, ContextCompactedData, ContextCompactingData, ContextCompactionFailedData,
    ContextCompactionSkippedData, EventContext, EventRequest, LlmCompactionInfo, TokenUsage,
};
use crate::engine::typed_id::SessionId;

pub(super) const CHECKPOINT_REARM_MIN_SUFFIX_MESSAGES: usize = 4;
pub(super) const PROACTIVE_RETRY_MIN_TOKEN_GROWTH: u64 = 4_096;
pub(super) const PROACTIVE_RETRY_GROWTH_DIVISOR: u64 = 20;

pub(super) fn proactive_source_fingerprint(
    provider_opaque_context: Option<&crate::engine::ProviderOpaqueContext>,
    messages: &[Message],
    tools: &[crate::engine::tool_types::ToolDefinition],
) -> [u8; 32] {
    let mut input = match provider_opaque_context {
        Some(crate::engine::ProviderOpaqueContext::OpenResponsesCompact { output, .. }) => output
            .iter()
            .map(crate::engine::CompactInputItem::from)
            .collect(),
        Some(_) | None => Vec::new(),
    };
    input.extend(messages_to_compact_input(messages));
    let bytes = serde_json::to_vec(&input).unwrap_or_default();
    let mut fingerprint = Sha256::new();
    fingerprint.update(bytes);
    for tool in tools {
        fingerprint.update(
            serde_json::json!({
                "name": tool.name(), "description": tool.description(),
                "parameters": tool.parameters_for_model(),
            })
            .to_string()
            .as_bytes(),
        );
    }
    fingerprint.finalize().into()
}

pub(super) fn materially_reduced(before: u64, after: u64) -> bool {
    const MIN_REDUCTION_UNITS: u64 = 32;
    let five_percent = before.div_ceil(20);
    let required_reduction = five_percent.max(MIN_REDUCTION_UNITS).min(before);
    after < before && before - after >= required_reduction
}

pub(super) struct ProactiveCompactionContext<'a> {
    pub(super) history_evidence_allowed: bool,
    pub(super) chat_driver: &'a dyn crate::engine::ChatDriver,
    pub(super) policy: &'a dyn crate::engine::compaction_policy::CompactionPolicy,
    pub(super) checkpoint_store: Option<&'a Arc<dyn crate::engine::CompactionCheckpointStore>>,
    pub(super) event_emitter: &'a dyn EventEmitter,
    pub(super) event_context: &'a EventContext,
    pub(super) session_id: SessionId,
    pub(super) message_source_sequence: Option<i64>,
    pub(super) provider_type: &'a str,
    pub(super) provider_id: &'a str,
    pub(super) model: &'a str,
    pub(super) system_prompt: Option<&'a str>,
    pub(super) stateful_response_continuation: bool,
    pub(super) checkpoint_suffix_message_count: usize,
    pub(super) raw_tool_result_bytes: usize,
    pub(super) prior_usage: Option<&'a TokenUsage>,
    /// The conversation the prompt was built from, in order.
    pub(super) history: &'a [crate::engine::message::RuntimeMessage],
    /// Persisted sequence of each `history` message, when known.
    pub(super) message_sequences:
        &'a std::collections::HashMap<crate::engine::typed_id::MessageId, i64>,
    /// Source sequence of the checkpoint this phase restored, if any (`None`:
    /// none restored).
    pub(super) current_floor: Option<i64>,
}

/// Classify a proactive evaluation as budget- or cost-driven.
///
/// Window pressure means the context no longer fits comfortably in the model
/// window; cost-only pressure means compacting early to keep prompts small.
pub(super) fn proactive_trigger(window_pressure: bool, cost_pressure: bool) -> CompactionTrigger {
    if cost_pressure && !window_pressure {
        CompactionTrigger::CostPressure
    } else {
        CompactionTrigger::ContextBudget
    }
}

/// First gate that blocks a native attempt, in evaluation order.
///
/// Callers only invoke this when pressure is present but no native attempt
/// runs, so the fallthrough arm unambiguously means the rearm window.
pub(super) fn proactive_skip_reason(
    native_strategy: bool,
    supports_compact: bool,
    has_checkpoint_store: bool,
) -> CompactionSkipReason {
    if !native_strategy {
        CompactionSkipReason::StrategyExcludesNative
    } else if !supports_compact {
        CompactionSkipReason::DriverUnsupported
    } else if !has_checkpoint_store {
        CompactionSkipReason::CheckpointStoreUnavailable
    } else {
        CompactionSkipReason::CooldownActive
    }
}

fn context_window(
    driver: &dyn crate::engine::ChatDriver,
    provider_type: &str,
    model: &str,
) -> usize {
    driver
        .effective_context_window(model)
        .or_else(|| {
            crate::engine::model_profiles::get_model_profile(
                &everruns_contracts::DriverId::external(provider_type),
                model,
            )
            .and_then(|profile| profile.limits.map(|limits| limits.context as usize))
        })
        .unwrap_or(128_000)
}

/// Take the request's volatile suffix (turn-limit notice, trailing facts,
/// loop warnings) out of what compaction reads, measures and rewrites.
///
/// Decision (2026-12-09): those messages describe this one request and are
/// not replayed on the next, so a summary or provider-compacted context must
/// not freeze them, and their per-call text must not count as source growth.
/// They go back on the end of the compacted request.
fn hold_volatile_suffix(
    messages: &mut Vec<Message>,
    config: &crate::engine::driver_registry::LlmCallConfig,
) -> Vec<Message> {
    let keep = messages.len().saturating_sub(config.volatile_suffix_len);
    messages.split_off(keep)
}

pub(super) async fn apply_proactive_compaction(
    context: ProactiveCompactionContext<'_>,
    messages: &mut Vec<Message>,
    config: &mut crate::engine::driver_registry::LlmCallConfig,
) -> Result<Option<LlmCompactionInfo>> {
    let held = hold_volatile_suffix(messages, config);
    let outcome = proactive_compaction(context, messages, config).await;
    messages.extend(held);
    outcome
}

async fn proactive_compaction(
    context: ProactiveCompactionContext<'_>,
    messages: &mut Vec<Message>,
    config: &mut crate::engine::driver_registry::LlmCallConfig,
) -> Result<Option<LlmCompactionInfo>> {
    use crate::engine::compaction_policy::CompactionStrategy;

    let settings = context.policy.settings();
    let context_window = context_window(context.chat_driver, context.provider_type, context.model);
    let checkpoint_rearmed = context.current_floor.is_none()
        || context.checkpoint_suffix_message_count >= CHECKPOINT_REARM_MIN_SUFFIX_MESSAGES;
    let native_strategy = matches!(
        settings.strategy,
        CompactionStrategy::Auto | CompactionStrategy::Native
    );
    let durable_source = context
        .checkpoint_store
        .zip(context.message_source_sequence);
    let projection = context.chat_driver.tool_request_projection(
        &everruns_contracts::ProviderEndpoint::default(),
        messages,
        config,
    );
    let tool_tokens = request_budget::tool_tokens_for_request(projection, config, messages);
    let budget_messages = request_budget::messages_for_request(projection, config, messages);
    let current_tool_tokens = request_budget::tools_tokens(&config.tools);
    let mut history_budget = request_budget::history_budget(
        context.policy,
        messages,
        current_tool_tokens,
        context_window,
        settings.budget_percent,
    )?;
    if let Some(working) = context.policy.working_context_tokens() {
        history_budget = history_budget
            .min(working.saturating_add(request_budget::system_tokens(context.policy, messages)));
    }
    let estimated_tokens_before = context
        .policy
        .estimate_total_tokens(&budget_messages)
        .saturating_add(tool_tokens) as u64;
    let native_attempt_rearmed = if let Some((store, source_sequence)) = durable_source {
        match store
            .get_proactive_attempt(context.session_id, context.provider_type, context.model)
            .await
        {
            Ok(attempt) => attempt.is_none_or(|attempt| {
                if source_sequence < attempt.source_sequence
                    || messages.len() < attempt.input_message_count
                {
                    return true;
                }
                let same_source_lineage = proactive_source_fingerprint(
                    config.provider_opaque_context.as_ref(),
                    &messages[..attempt.input_message_count],
                    &config.tools,
                ) == attempt.source_fingerprint;
                if !same_source_lineage {
                    return true;
                }
                if source_sequence == attempt.source_sequence {
                    return false;
                }
                let required_growth = PROACTIVE_RETRY_MIN_TOKEN_GROWTH
                    .max(attempt.estimated_input_tokens / PROACTIVE_RETRY_GROWTH_DIVISOR);
                estimated_tokens_before.saturating_sub(attempt.estimated_input_tokens)
                    >= required_growth
            }),
            Err(error) => {
                tracing::warn!(
                    session_id = %context.session_id,
                    error = %error.with_causes(),
                    "ReasonAtom: proactive compaction attempt watermark lookup failed"
                );
                true
            }
        }
    } else {
        true
    };
    let window_pressure = context.policy.should_compact_with_fixed_input(
        &budget_messages,
        context_window.saturating_sub(config.max_tokens.unwrap_or(0) as usize),
        tool_tokens,
    ) || (context.policy.proactive_enabled()
        && context.policy.working_context_tokens().is_some()
        && context.policy.estimate_total_tokens(messages) > history_budget);
    // Release an owned estimate-only prompt view before mutating history or dispatching.
    drop(budget_messages);
    let cost_pressure = context.policy.should_compact_for_cost(
        estimated_tokens_before as usize,
        context.raw_tool_result_bytes,
        context.prior_usage,
    );
    // Astra explicit compaction reconstructs the complete durable input even
    // when generation uses a response handle; it must still compact proactively.
    let local_history = !context.stateful_response_continuation || config.reasoning_state.is_some();
    let local_pressure = local_history && checkpoint_rearmed && (window_pressure || cost_pressure);
    // Masking is free and deterministic, so it does not wait for a fresh
    // checkpoint to rearm: the portable planner skips a paid summary when the
    // masked view fits, and relies on this request applying the same masking.
    let masking_pressure = local_history && (window_pressure || cost_pressure);
    let should_attempt = native_strategy
        && context.chat_driver.supports_compact()
        && durable_source.is_some()
        && native_attempt_rearmed
        && local_pressure;

    let messages_before = messages.len();
    let trigger = proactive_trigger(window_pressure, cost_pressure);
    let budget_remaining_before =
        (context_window.saturating_sub(estimated_tokens_before as usize)) as u64;
    let (cache_read_tokens, cache_creation_tokens) = context
        .prior_usage
        .map(|usage| (usage.cache_read_tokens, usage.cache_creation_tokens))
        .unwrap_or((None, None));
    let applied = if let (true, Some((store, source_sequence))) = (should_attempt, durable_source) {
        let input_message_count = messages_before;
        let source_fingerprint = proactive_source_fingerprint(
            config.provider_opaque_context.as_ref(),
            messages,
            &config.tools,
        );
        // A transient hosted attempt is a parked continuation. Do not mark
        // it as a completed proactive evaluation or the next instance would
        // skip compaction and send the original oversized context instead.
        let mark_attempt = async || {
            if let Err(error) = store
                .record_proactive_attempt(
                    context.session_id,
                    context.provider_type,
                    context.model,
                    crate::engine::ProactiveCompactionAttempt {
                        source_sequence,
                        estimated_input_tokens: estimated_tokens_before,
                        input_message_count,
                        source_fingerprint,
                    },
                )
                .await
            {
                tracing::warn!(
                    session_id = %context.session_id,
                    error = %error.with_causes(),
                    "ReasonAtom: proactive compaction attempt watermark write failed"
                );
            }
        };
        if !everruns_contracts::durable_retry::single_attempt() {
            mark_attempt().await;
        }
        let _ = context
            .event_emitter
            .emit(EventRequest::new(
                context.session_id,
                context.event_context.clone(),
                ContextCompactingData {
                    reason: CompactionReason::ProactiveBudget,
                    strategy: settings.strategy.to_string(),
                    messages_before,
                    tokens_before: Some(estimated_tokens_before),
                    bytes_before: None,
                    trigger,
                    model: context.model.to_string(),
                    provider: Some(context.provider_type.to_string()),
                    driver: None,
                    budget_remaining_tokens: Some(budget_remaining_before),
                    source_sequence: context.message_source_sequence,
                    cache_read_tokens,
                    cache_creation_tokens,
                },
            ))
            .await;

        let applied = try_apply_native_compaction(
            context.chat_driver,
            context.policy,
            context.checkpoint_store,
            context.session_id,
            context.message_source_sequence,
            context.provider_type,
            context.provider_id,
            context.event_emitter,
            context.event_context,
            context.model,
            context.system_prompt,
            false,
            messages,
            config,
        )
        .await;
        if everruns_contracts::durable_retry::single_attempt()
            && !applied
                .as_ref()
                .err()
                .is_some_and(everruns_contracts::durable_retry::is_retryable_start)
        {
            mark_attempt().await;
        }
        let applied = match applied {
            Err(error) => {
                // A failed attempt must close its lifecycle: record the
                // failure before propagating.
                let _ = context
                    .event_emitter
                    .emit(EventRequest::new(
                        context.session_id,
                        context.event_context.clone(),
                        ContextCompactionFailedData {
                            reason: CompactionReason::ProactiveBudget,
                            trigger,
                            stage: CompactionFailStage::CheckpointInstall,
                            error: error.to_string(),
                            strategy: settings.strategy.to_string(),
                            model: context.model.to_string(),
                            provider: Some(context.provider_type.to_string()),
                            driver: None,
                            tokens_before: estimated_tokens_before,
                            budget_remaining_tokens: Some(budget_remaining_before),
                            source_sequence: context.message_source_sequence,
                            messages_before,
                            checkpoint_id: None,
                        },
                    ))
                    .await;
                return Err(error);
            }
            Ok(applied) => applied,
        };

        if let Some(applied) = applied.as_ref() {
            let steps = vec![CompactionStepData {
                strategy: "native".to_string(),
                messages_after: applied.output_items_after,
                duration_ms: applied.duration_ms,
            }];
            let _ = context
                .event_emitter
                .emit(EventRequest::new(
                    context.session_id,
                    context.event_context.clone(),
                    ContextCompactedData {
                        history_evidence_allowed: context.history_evidence_allowed,
                        checkpoint_id: applied.checkpoint_id.clone(),
                        checkpoint_bytes: None,
                        replay_source: None,
                        strategy_used: "native".to_string(),
                        trigger,
                        model: context.model.to_string(),
                        provider: Some(context.provider_type.to_string()),
                        driver: None,
                        budget_remaining_tokens: applied
                            .tokens_after
                            .map(|after| {
                                context_window
                                    .saturating_sub(after as usize)
                                    .saturating_sub(current_tool_tokens)
                                    as u64
                            })
                            .or(Some(budget_remaining_before)),
                        source_sequence: context.message_source_sequence,
                        cache_read_tokens: None,
                        cache_creation_tokens: None,
                        messages_before,
                        messages_after: applied.output_items_after,
                        tokens_before: applied.tokens_before,
                        tokens_after: applied.tokens_after,
                        bytes_before: applied.bytes_before,
                        bytes_after: applied.bytes_after,
                        duration_ms: applied.duration_ms,
                        steps,
                    },
                ))
                .await;
        }
        applied
    } else {
        None
    };

    // The no-native-compaction fallback installs masking/trim without a
    // durable checkpoint. Track which strategy installed so the lifecycle
    // below closes with an install event instead of dangling.
    let mut fallback_installed_strategy: Option<&str> = None;
    if (local_pressure || masking_pressure)
        && applied.is_none()
        && config.provider_opaque_context.is_none()
    {
        // Historical schema changes are compactable too. Restart the declaration
        // epoch before trimming, so removed transitions cannot leave stale tools.
        if local_pressure && config.tool_baseline.take().is_some() {
            config.system_prompt_baseline = None;
            if tool_tokens > current_tool_tokens {
                fallback_installed_strategy = Some("tool_rebase");
            }
        }
        if matches!(
            settings.strategy,
            CompactionStrategy::Auto | CompactionStrategy::ObservationMasking
        ) {
            let conversation = if context.system_prompt.is_some() {
                &messages[1..]
            } else {
                &messages[..]
            };
            let masked = context.policy.apply_observation_masking(conversation);
            if masked.masked_count > 0
                && context.policy.estimate_total_tokens(&masked.messages)
                    < context.policy.estimate_total_tokens(conversation)
            {
                let mut model_view = Vec::new();
                if context.system_prompt.is_some() {
                    model_view.push(messages[0].clone());
                }
                model_view.extend(masked.messages);
                *messages = model_view;
                fallback_installed_strategy = Some("masking");
            }
        }
        let budget_tokens = history_budget;
        if local_pressure && context.policy.estimate_total_tokens(messages) > budget_tokens {
            fallback_installed_strategy = Some(match fallback_installed_strategy {
                // Masking may have installed just above; report the full chain.
                Some("masking") => "masking+trim",
                Some("tool_rebase") => "tool_rebase+trim",
                _ => "trim",
            });
            *messages = context.policy.aggressive_trim(
                messages,
                budget_tokens,
                context.system_prompt.is_some(),
            );
            install_trim_floor(&context, budget_tokens).await;
        }
    }

    if let Some(fallback_strategy) = fallback_installed_strategy {
        // The fallback installed compacted context: close the lifecycle it
        // opened as an install.
        let fallback_tokens_after = context
            .policy
            .estimate_total_tokens(messages)
            .saturating_add(current_tool_tokens) as u64;
        let _ = context
            .event_emitter
            .emit(EventRequest::new(
                context.session_id,
                context.event_context.clone(),
                ContextCompactedData {
                    history_evidence_allowed: context.history_evidence_allowed,
                    checkpoint_id: None,
                    checkpoint_bytes: None,
                    replay_source: None,
                    strategy_used: fallback_strategy.to_string(),
                    messages_before,
                    messages_after: messages.len(),
                    tokens_before: Some(estimated_tokens_before),
                    tokens_after: Some(fallback_tokens_after),
                    bytes_before: None,
                    bytes_after: None,
                    duration_ms: 0,
                    steps: vec![CompactionStepData {
                        strategy: fallback_strategy.to_string(),
                        messages_after: messages.len(),
                        duration_ms: 0,
                    }],
                    trigger,
                    model: context.model.to_string(),
                    provider: Some(context.provider_type.to_string()),
                    driver: None,
                    budget_remaining_tokens: Some(
                        (context_window.saturating_sub(fallback_tokens_after as usize)) as u64,
                    ),
                    source_sequence: context.message_source_sequence,
                    cache_read_tokens: None,
                    cache_creation_tokens: None,
                },
            ))
            .await;
    } else if local_pressure && applied.is_none() {
        // Nothing installed after evaluating both native compaction and its
        // fallback: close the lifecycle as skipped only now that the terminal
        // outcome is known.
        let _ = context
            .event_emitter
            .emit(EventRequest::new(
                context.session_id,
                context.event_context.clone(),
                ContextCompactionSkippedData {
                    reason: CompactionReason::ProactiveBudget,
                    trigger,
                    skip_reason: if should_attempt {
                        CompactionSkipReason::NativeReturnedNone
                    } else {
                        proactive_skip_reason(
                            native_strategy,
                            context.chat_driver.supports_compact(),
                            durable_source.is_some(),
                        )
                    },
                    strategy: settings.strategy.to_string(),
                    model: context.model.to_string(),
                    provider: Some(context.provider_type.to_string()),
                    driver: None,
                    tokens_observed: estimated_tokens_before,
                    budget_remaining_tokens: Some(budget_remaining_before),
                    source_sequence: context.message_source_sequence,
                    messages_observed: messages.len(),
                },
            ))
            .await;
    }

    Ok(applied.map(|applied| {
        LlmCompactionInfo::new(
            applied
                .tokens_before
                .and_then(|value| u32::try_from(value).ok()),
            applied
                .tokens_after
                .and_then(|value| u32::try_from(value).ok()),
            Some(applied.duration_ms),
            applied.cost_usd,
        )
        .with_estimated_cost(applied.estimated_cost_usd)
    }))
}

pub(super) struct ReactiveCompactionContext<'a> {
    pub(super) retriever: &'a dyn crate::message_retriever::MessageRetriever,
    pub(super) history: &'a [crate::message::RuntimeMessage],
    pub(super) allow_portable: bool,
    pub(super) chat_driver: &'a dyn crate::engine::ChatDriver,
    pub(super) policy: &'a dyn crate::engine::compaction_policy::CompactionPolicy,
    pub(super) checkpoint_store: Option<&'a Arc<dyn crate::engine::CompactionCheckpointStore>>,
    pub(super) event_emitter: &'a dyn EventEmitter,
    pub(super) event_context: &'a EventContext,
    pub(super) session_id: SessionId,
    pub(super) message_source_sequence: Option<i64>,
    pub(super) provider_type: &'a str,
    pub(super) provider_id: &'a str,
    pub(super) model: &'a str,
    pub(super) summarization_model_fallback: &'a str,
    pub(super) system_prompt: Option<&'a str>,
    pub(super) stateful_response_continuation: bool,
}

pub(super) struct ReactiveCompactionResult {
    pub(super) generation_info: Option<LlmCompactionInfo>,
    pub(super) runtime_messages: Option<Vec<crate::message::RuntimeMessage>>,
}

/// Apply the request-too-large recovery cascade as one state transition.
///
/// `Ok(None)` means the cascade could not materially reduce the request and
/// the original provider error must remain authoritative.
pub(super) async fn apply_reactive_compaction(
    context: ReactiveCompactionContext<'_>,
    messages: &mut Vec<Message>,
    config: &mut crate::engine::driver_registry::LlmCallConfig,
) -> Result<Option<ReactiveCompactionResult>> {
    let held = hold_volatile_suffix(messages, config);
    let outcome = reactive_compaction(context, messages, config).await;
    messages.extend(held);
    outcome
}

async fn reactive_compaction(
    context: ReactiveCompactionContext<'_>,
    messages: &mut Vec<Message>,
    config: &mut crate::engine::driver_registry::LlmCallConfig,
) -> Result<Option<ReactiveCompactionResult>> {
    use crate::engine::compaction_policy::CompactionStrategy;

    let settings = context.policy.settings();
    let tool_tokens = request_budget::tools_tokens(&config.tools);
    let history_budget = request_budget::history_budget(
        context.policy,
        messages,
        tool_tokens,
        context_window(context.chat_driver, context.provider_type, context.model),
        settings.budget_percent,
    )?;
    let messages_before = messages.len();
    tracing::info!(
        session_id = %context.session_id,
        strategy = %settings.strategy,
        messages = messages_before,
        "ReasonAtom: context too large, attempting compaction"
    );

    let tokens_before = Some(context.policy.estimate_total_tokens(messages) as u64);
    let _ = context
        .event_emitter
        .emit(EventRequest::new(
            context.session_id,
            context.event_context.clone(),
            ContextCompactingData {
                reason: CompactionReason::RequestTooLarge,
                trigger: CompactionTrigger::ContextBudget,
                model: context.model.to_string(),
                provider: Some(context.provider_type.to_string()),
                driver: None,
                budget_remaining_tokens: None,
                source_sequence: context.message_source_sequence,
                cache_read_tokens: None,
                cache_creation_tokens: None,
                strategy: settings.strategy.to_string(),
                messages_before,
                tokens_before,
                bytes_before: None,
            },
        ))
        .await;

    config.tool_baseline = None;
    config.system_prompt_baseline = None;
    let cascade_start = Instant::now();
    let mut steps = Vec::new();
    let mut strategies_used = Vec::new();
    let mut checkpoint_id = None;
    let mut generation_info = None;
    let mut measured_tokens_before = tokens_before;
    let mut tokens_after = None;
    let mut bytes_before = None;
    let mut bytes_after = None;
    let has_system_prompt = context.system_prompt.is_some();

    let run_masking = matches!(
        settings.strategy,
        CompactionStrategy::Auto | CompactionStrategy::ObservationMasking
    );
    let run_native = matches!(
        settings.strategy,
        CompactionStrategy::Auto | CompactionStrategy::Native
    ) && context.chat_driver.supports_compact();
    let run_summarization = context.chat_driver.supports_history_summarization()
        && matches!(
            settings.strategy,
            CompactionStrategy::Auto | CompactionStrategy::Summarization
        );

    if run_masking && config.provider_opaque_context.is_none() && config.reasoning_state.is_none() {
        let step_start = Instant::now();
        let conversation = if has_system_prompt {
            &messages[1..]
        } else {
            &messages[..]
        };
        let masked = context.policy.apply_observation_masking(conversation);
        if masked.masked_count > 0 {
            let mut model_view = Vec::new();
            if has_system_prompt {
                model_view.push(messages[0].clone());
            }
            model_view.extend(masked.messages);
            *messages = model_view;

            let duration_ms = step_start.elapsed().as_millis() as u64;
            strategies_used.push("observation_masking".to_string());
            steps.push(CompactionStepData {
                strategy: "observation_masking".to_string(),
                messages_after: messages.len(),
                duration_ms,
            });
            tracing::info!(
                session_id = %context.session_id,
                masked_count = masked.masked_count,
                duration_ms,
                "ReasonAtom: observation masking applied"
            );
        }
    }

    let native_applied = if run_native {
        match try_apply_native_compaction(
            context.chat_driver,
            context.policy,
            context.checkpoint_store,
            context.session_id,
            context.message_source_sequence,
            context.provider_type,
            context.provider_id,
            context.event_emitter,
            context.event_context,
            context.model,
            context.system_prompt,
            context.stateful_response_continuation,
            messages,
            config,
        )
        .await
        {
            Err(error) => {
                // A failed attempt must close its lifecycle: record the
                // failure before propagating.
                let _ = context
                    .event_emitter
                    .emit(EventRequest::new(
                        context.session_id,
                        context.event_context.clone(),
                        ContextCompactionFailedData {
                            reason: CompactionReason::RequestTooLarge,
                            trigger: CompactionTrigger::ContextBudget,
                            stage: CompactionFailStage::CheckpointInstall,
                            error: error.to_string(),
                            strategy: settings.strategy.to_string(),
                            model: context.model.to_string(),
                            provider: Some(context.provider_type.to_string()),
                            driver: None,
                            tokens_before: measured_tokens_before.unwrap_or(0),
                            budget_remaining_tokens: None,
                            source_sequence: context.message_source_sequence,
                            messages_before,
                            checkpoint_id: None,
                        },
                    ))
                    .await;
                return Err(error);
            }
            Ok(applied) => applied,
        }
    } else {
        None
    };
    if let Some(applied) = native_applied {
        generation_info = Some(
            LlmCompactionInfo::new(
                applied
                    .tokens_before
                    .and_then(|value| u32::try_from(value).ok()),
                applied
                    .tokens_after
                    .and_then(|value| u32::try_from(value).ok()),
                Some(applied.duration_ms),
                applied.cost_usd,
            )
            .with_estimated_cost(applied.estimated_cost_usd),
        );
        checkpoint_id = applied.checkpoint_id;
        measured_tokens_before = applied.tokens_before;
        tokens_after = applied.tokens_after;
        bytes_before = applied.bytes_before;
        bytes_after = applied.bytes_after;
        strategies_used.push("native".to_string());
        steps.push(CompactionStepData {
            strategy: "native".to_string(),
            messages_after: applied.output_items_after,
            duration_ms: applied.duration_ms,
        });
    }

    if (config.reasoning_state.is_some() || config.provider_opaque_context.is_some())
        && !strategies_used.iter().any(|strategy| strategy == "native")
    {
        // Summary/trim would lose native configuration and opaque context. An
        // unsuccessful explicit compaction must leave the canonical history
        // intact and surface the context error, not silently discard it.
        let _ = context
            .event_emitter
            .emit(EventRequest::new(
                context.session_id,
                context.event_context.clone(),
                ContextCompactionSkippedData {
                    reason: CompactionReason::RequestTooLarge,
                    trigger: CompactionTrigger::ContextBudget,
                    skip_reason: CompactionSkipReason::GuardRejected,
                    strategy: settings.strategy.to_string(),
                    model: context.model.to_string(),
                    provider: Some(context.provider_type.to_string()),
                    driver: None,
                    tokens_observed: measured_tokens_before.unwrap_or(0),
                    budget_remaining_tokens: None,
                    source_sequence: context.message_source_sequence,
                    messages_observed: messages.len(),
                },
            ))
            .await;
        return Ok(None);
    }
    if run_summarization
        && context.allow_portable
        && config.provider_opaque_context.is_none()
        && let (Some(store), Some(source_sequence), Some(working)) = (
            context.checkpoint_store,
            context.message_source_sequence,
            context.policy.working_context_tokens(),
        )
    {
        use crate::compaction_checkpoint::{
            PORTABLE_COMPACTION_FORMAT_VERSION as FORMAT, PORTABLE_COMPACTION_MODEL as MODEL,
            PORTABLE_COMPACTION_PROVIDER as PROVIDER,
        };
        let previous = store
            .get_latest_format(context.session_id, PROVIDER, MODEL, FORMAT)
            .await?;
        let window = context_window(context.chat_driver, context.provider_type, context.model);
        super::context_plan::Planner {
            store,
            retriever: context.retriever,
            driver: context.chat_driver,
            policy: context.policy,
            emitter: context.event_emitter,
            event_context: context.event_context,
            session_id: context.session_id,
            provider: context.provider_type,
            provider_id: context.provider_id,
            model: context.model,
            source_config: config,
            reason: CompactionReason::RequestTooLarge,
            source_sequence,
            budget: working
                .min(history_budget / 2)
                .min(context.policy.estimate_total_tokens(messages) / 2)
                .max(1024),
            fallback_summary_window: window,
        }
        .run()
        .await?;
        if let Some(checkpoint) = store
            .get_latest_format(context.session_id, PROVIDER, MODEL, FORMAT)
            .await?
            .filter(|c| c.is_portable() && previous.as_ref().is_none_or(|old| old.id != c.id))
            && let crate::compaction_checkpoint::CompactionCheckpointPayload::Portable {
                continuity,
            } = &checkpoint.payload
        {
            let mut query = crate::MessageQuery::new(context.session_id)
                .after_sequence(checkpoint.source_sequence);
            query.before_sequence = Some(source_sequence.saturating_add(1));
            let history = super::context_plan::load_suffix(context.retriever, query).await?;
            let mut runtime_messages = vec![super::context_plan::continuity_message(continuity)];
            runtime_messages.extend(history.messages.into_iter().map(|raw| {
                context
                    .history
                    .iter()
                    .find(|current| current.id == raw.id)
                    .cloned()
                    .unwrap_or(raw)
            }));
            super::context_plan::restore_input(
                &mut runtime_messages,
                context.retriever,
                context.session_id,
                context.event_context.input_message_id,
            )
            .await?;
            config.previous_response_id = None;
            config.provider_opaque_context = None;
            config.reasoning_state = None;
            return Ok(Some(ReactiveCompactionResult {
                generation_info: None,
                runtime_messages: Some(runtime_messages),
            }));
        }
        // No safe prefix could move. Preserve the original overflow instead of
        // claiming that a request-local trim is durable continuity.
        return Ok(None);
    }

    if run_summarization && !strategies_used.iter().any(|strategy| strategy == "native") {
        let step_start = Instant::now();
        let conversation = if has_system_prompt {
            &messages[1..]
        } else {
            &messages[..]
        };
        let keep_recent = 10.min(conversation.len());
        let to_summarize = &conversation[..conversation.len() - keep_recent];
        let recent = &conversation[conversation.len() - keep_recent..];

        if !to_summarize.is_empty() {
            let summary_messages = vec![
                Message {
                    native_tool_calls: Vec::new(),
                    role: MessageRole::System,
                    content: MessageContent::Text(context.policy.summarization_prompt()),
                    tool_calls: None,
                    tool_call_id: None,
                    tool_result_status: None,
                    phase: None,
                    reasoning: Vec::new(),
                    configuration_update: None,
                    tool_changes: None,
                },
                Message {
                    native_tool_calls: Vec::new(),
                    role: MessageRole::User,
                    content: MessageContent::Text(
                        context
                            .policy
                            .format_messages_for_summarization(to_summarize),
                    ),
                    tool_calls: None,
                    tool_call_id: None,
                    tool_result_status: None,
                    phase: None,
                    reasoning: Vec::new(),
                    configuration_update: None,
                    tool_changes: None,
                },
            ];
            let summary_model = settings
                .summarization_model
                .clone()
                .unwrap_or_else(|| context.summarization_model_fallback.to_string());
            let mut summary_config = context.chat_driver.history_summary_config(
                &crate::engine::ProviderEndpoint::default(),
                config,
                &summary_model,
            )?;
            // Keep only attribution identifiers; the summary policy deliberately
            // starts a separate request without arbitrary caller metadata.
            for key in [
                "session_id",
                "turn_id",
                "agent_id",
                "org_id",
                "exec_id",
                "eval_run_id",
                "eval_case_id",
                "eval_trial",
                "eval_binary",
                "github_run_id",
                "github_run_attempt",
            ] {
                if let Some(value) = config.metadata.get(key) {
                    summary_config
                        .metadata
                        .insert(key.to_owned(), value.clone());
                }
            }
            summary_config
                .metadata
                .insert("purpose".into(), "compaction_summary".into());
            // Match portable continuity: internal summaries must also work on
            // models that do not accept a temperature override.
            summary_config.max_tokens = Some(2000);

            match context
                .chat_driver
                .chat_completion_non_streaming(
                    &crate::engine::ProviderEndpoint::default(),
                    summary_messages,
                    &summary_config,
                )
                .await
            {
                Ok(response) => {
                    let usage = super::hosted_tools::completion_usage(
                        &response.metadata,
                        &everruns_contracts::DriverId::external(context.provider_type),
                        &summary_config.model,
                    );
                    context
                        .event_emitter
                        .emit(EventRequest::new(
                            context.session_id,
                            context.event_context.clone(),
                            crate::events::LlmGenerationData::success(
                                Vec::new(),
                                Vec::new(),
                                None,
                                Vec::new(),
                                summary_config.model.clone(),
                                Some(context.provider_type.to_string()),
                                usage,
                                Some(step_start.elapsed().as_millis() as u64),
                                None,
                            ),
                        ))
                        .await?;
                    let Some(summary) = super::context_plan::ValidatedSummary::new(&response)
                    else {
                        return Err(AgentLoopError::store(
                            "summary was empty, truncated, or requested tools; history was not replaced",
                        ));
                    };
                    let system_message = has_system_prompt.then(|| messages[0].clone());
                    let summary_text = crate::attachment_labels::summary_with_attachment_list(
                        summary.text(),
                        to_summarize,
                    );
                    *messages = context.policy.compose_summary_with_recent(
                        system_message,
                        &summary_text,
                        recent,
                    );
                    let duration_ms = step_start.elapsed().as_millis() as u64;
                    strategies_used.push("summarization".to_string());
                    steps.push(CompactionStepData {
                        strategy: "summarization".to_string(),
                        messages_after: messages.len(),
                        duration_ms,
                    });
                    tracing::info!(
                        session_id = %context.session_id,
                        duration_ms,
                        messages_after = messages.len(),
                        "ReasonAtom: summarization applied"
                    );
                }
                Err(error)
                    if everruns_contracts::durable_retry::single_attempt()
                        && (error.is_transient_llm_error()
                            || everruns_contracts::durable_retry::is_retryable_start(&error)) =>
                {
                    return Err(everruns_contracts::durable_retry::retryable_start(error));
                }
                Err(error) => tracing::warn!(
                    session_id = %context.session_id,
                    error = %error.with_causes(),
                    "ReasonAtom: summarization failed, continuing"
                ),
            }
        }
    }

    if strategies_used.is_empty() || messages.len() > messages_before / 2 {
        let step_start = Instant::now();
        let target = (context.policy.estimate_total_tokens(messages) / 2)
            .min(history_budget)
            .max(request_budget::system_tokens(context.policy, messages).saturating_add(1));
        let trimmed = context
            .policy
            .aggressive_trim(messages, target, has_system_prompt);
        if trimmed.len() < messages.len() {
            *messages = trimmed;
            let duration_ms = step_start.elapsed().as_millis() as u64;
            strategies_used.push("aggressive_trim".to_string());
            steps.push(CompactionStepData {
                strategy: "aggressive_trim".to_string(),
                messages_after: messages.len(),
                duration_ms,
            });
            tracing::info!(
                session_id = %context.session_id,
                messages_after = messages.len(),
                "ReasonAtom: aggressive trim applied (last resort)"
            );
        }
    }

    let duration_ms = cascade_start.elapsed().as_millis() as u64;
    let messages_after = messages.len();
    if tokens_after.is_none() {
        tokens_after = Some(context.policy.estimate_total_tokens(messages) as u64);
    }
    let effective = match (measured_tokens_before, tokens_after) {
        (Some(before), Some(after)) => materially_reduced(before, after),
        _ => match (bytes_before, bytes_after) {
            (Some(before), Some(after)) => materially_reduced(before, after),
            _ => false,
        },
    };
    if !effective {
        tracing::warn!(
            session_id = %context.session_id,
            ?measured_tokens_before,
            ?tokens_after,
            "ReasonAtom: compaction cascade made no material reduction"
        );
        let _ = context
            .event_emitter
            .emit(EventRequest::new(
                context.session_id,
                context.event_context.clone(),
                ContextCompactionSkippedData {
                    reason: CompactionReason::RequestTooLarge,
                    trigger: CompactionTrigger::ContextBudget,
                    skip_reason: CompactionSkipReason::NoMaterialReduction,
                    strategy: settings.strategy.to_string(),
                    model: context.model.to_string(),
                    provider: Some(context.provider_type.to_string()),
                    driver: None,
                    tokens_observed: measured_tokens_before.unwrap_or(0),
                    budget_remaining_tokens: None,
                    source_sequence: context.message_source_sequence,
                    messages_observed: messages.len(),
                },
            ))
            .await;
        return Ok(None);
    }

    let strategy_used = strategies_used.join("+");
    if strategies_used
        .iter()
        .any(|strategy| strategy != "observation_masking")
    {
        let _ = context
            .event_emitter
            .emit(EventRequest::new(
                context.session_id,
                context.event_context.clone(),
                ContextCompactedData {
                    history_evidence_allowed: context.allow_portable,
                    checkpoint_id,
                    checkpoint_bytes: None,
                    replay_source: None,
                    strategy_used: strategy_used.clone(),
                    trigger: CompactionTrigger::ContextBudget,
                    model: context.model.to_string(),
                    provider: Some(context.provider_type.to_string()),
                    driver: None,
                    budget_remaining_tokens: None,
                    source_sequence: context.message_source_sequence,
                    cache_read_tokens: None,
                    cache_creation_tokens: None,
                    messages_before,
                    messages_after,
                    tokens_before: measured_tokens_before,
                    tokens_after,
                    bytes_before,
                    bytes_after,
                    duration_ms,
                    steps,
                },
            ))
            .await;
    } else if !strategies_used.is_empty() {
        // Masking-only cascades install compacted context without a
        // checkpoint: close the lifecycle as an install like native ones.
        let _ = context
            .event_emitter
            .emit(EventRequest::new(
                context.session_id,
                context.event_context.clone(),
                ContextCompactedData {
                    history_evidence_allowed: context.allow_portable,
                    checkpoint_id: None,
                    checkpoint_bytes: None,
                    replay_source: None,
                    strategy_used: strategy_used.clone(),
                    messages_before,
                    messages_after,
                    tokens_before: measured_tokens_before,
                    tokens_after,
                    bytes_before,
                    bytes_after,
                    duration_ms,
                    steps: steps.clone(),
                    trigger: CompactionTrigger::ContextBudget,
                    model: context.model.to_string(),
                    provider: Some(context.provider_type.to_string()),
                    driver: None,
                    budget_remaining_tokens: None,
                    source_sequence: context.message_source_sequence,
                    cache_read_tokens: None,
                    cache_creation_tokens: None,
                },
            ))
            .await;
    }

    tracing::info!(
        session_id = %context.session_id,
        strategy = %strategy_used,
        messages_before,
        messages_after,
        duration_ms,
        "ReasonAtom: compaction cascade completed, retrying LLM call"
    );
    Ok(Some(ReactiveCompactionResult {
        generation_info,
        runtime_messages: None,
    }))
}

/// Trimmed history is kept in the prompt only up to the budget, so a session
/// that keeps trimming would otherwise reload and re-trim its whole log on
/// every turn. Once the history held in memory passes three budgets, save a
/// floor behind the newest two: later turns load only what follows it (see
/// [`CompactionCheckpointPayload::Trimmed`](crate::engine::CompactionCheckpointPayload)).
///
/// Decisions:
/// - The floor keeps twice what the trim sends, so it never hides a message
///   the trim would have kept, even if token estimates drift.
/// - It starts at a user message, so a tool call and its result stay
///   together.
/// - Waiting for three budgets before moving it costs one write every couple
///   of budgets of conversation, not one per turn.
/// - A failed write only costs the next turn a longer read.
async fn install_trim_floor(context: &ProactiveCompactionContext<'_>, budget_tokens: usize) {
    let (Some(store), false) = (
        context.checkpoint_store,
        context.message_sequences.is_empty(),
    ) else {
        return;
    };
    let Some(floor) = trim_floor(
        context.history,
        context.message_sequences,
        budget_tokens,
        context.current_floor,
    ) else {
        return;
    };
    let checkpoint = crate::engine::CompactionCheckpoint {
        id: Uuid::now_v7(),
        session_id: context.session_id,
        source_sequence: floor,
        provider_type: context.provider_type.to_string(),
        model: context.model.to_string(),
        format_version: super::super::provider_checkpoint::format_version(false),
        payload: crate::engine::CompactionCheckpointPayload::Trimmed,
    };
    if let Err(error) = store.install(checkpoint).await {
        tracing::warn!(
            session_id = %context.session_id,
            error = %error.with_causes(),
            "ReasonAtom: trim floor write failed"
        );
    }
}

/// Rough token count of a history message: its serialized content over four.
fn estimate_message_tokens(message: &crate::engine::message::RuntimeMessage) -> usize {
    serde_json::to_vec(&message.content)
        .map(|bytes| bytes.len() / 4)
        .unwrap_or(0)
        .max(1)
}

/// Where a trim floor goes, or `None` when the history is still short
/// enough or no safe boundary is known.
pub(super) fn trim_floor(
    history: &[crate::engine::message::RuntimeMessage],
    sequences: &std::collections::HashMap<crate::engine::typed_id::MessageId, i64>,
    budget_tokens: usize,
    current_floor: Option<i64>,
) -> Option<i64> {
    let total: usize = history.iter().map(estimate_message_tokens).sum();
    if total <= budget_tokens.saturating_mul(3) {
        return None;
    }
    let keep = budget_tokens.saturating_mul(2);
    let mut used = 0usize;
    let mut cut = None;
    for (index, message) in history.iter().enumerate().rev() {
        used = used.saturating_add(estimate_message_tokens(message));
        if used > keep {
            cut = Some(index + 1);
            break;
        }
    }
    let start = (cut?..history.len())
        .find(|&index| history[index].role == crate::engine::message::RuntimeMessageRole::User)?;
    let first_kept = *sequences.get(&history[start].id)?;
    // Every stored message kept must come after the floor; a reordered tool
    // result with an older sequence would otherwise be lost. Messages with no
    // stored sequence were added at load time and come back with it.
    if history[start..].iter().any(|message| {
        sequences
            .get(&message.id)
            .is_some_and(|seq| *seq < first_kept)
    }) {
        return None;
    }
    let floor = first_kept - 1;
    (floor > current_floor.unwrap_or(0)).then_some(floor)
}

#[cfg(test)]
#[path = "compaction_floor_tests.rs"]
mod trim_floor_tests;
