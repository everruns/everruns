//! Construct the provider request and the policy state needed after generation.
//! A recovered partial answer can finish without opening a provider stream.
use super::*;
use std::ops::ControlFlow;

pub(super) struct PreparedModel {
    pub wire: request_messages::Prepared,
    pub llm_config: everruns_contracts::LlmCallConfig,
    pub context_messages: Vec<RuntimeMessage>,
    pub policy: ModelPolicy,
    pub output_hooks: output_hooks::OutputHooks,
    pub output_streaming: bool,
    pub resumed_message_id: Option<MessageId>,
    pub reasoning_effort: Option<everruns_contracts::ReasoningEffort>,
    pub tool_changes: tool_changes::ToolChangeReplay,
    pub context_updates: context_updates::ContextUpdates,
    pub had_tool_baseline: bool,
    pub stateful_response_continuation: bool,
    pub restored_checkpoint: Option<crate::engine::CompactionCheckpoint>,
    pub checkpoint_suffix_message_count: usize,
    pub raw_history_allowed: bool,
    pub raw_tool_result_bytes: usize,
}

impl ReasonAtom {
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn prepare_model(
        &self,
        call: ModelCall<'_>,
        harness_id: HarnessId,
        agent_id: Option<AgentId>,
        org_id: i64,
        previous_response_id: Option<String>,
        assembled: &mut AssembledTurnContext,
        prior: partial_recovery::PriorStream,
    ) -> Result<ControlFlow<Box<ReasonResult>, Box<PreparedModel>>> {
        let ModelCall {
            session_id,
            context,
            iteration,
            ..
        } = call;
        if let Some(sink) = &self.async_results {
            let replacement = if sink.compaction_ready().await {
                self.compact_async_history(call, assembled).await?
            } else {
                None
            };
            assembled.messages = sink.begin_response(replacement).await?;
            // The fenced epoch owns reduction. Never mask or cut an active
            // exchange, including retries and a recovered held wait.
            assembled.compaction_policy = None;
            assembled.message_floor = None;
        }
        let prior_usage = assembled.cumulative_usage();
        let output_streaming =
            request_controls::output_streaming(assembled, context.input_message_id);
        let mut messages =
            transcript::order_native_results(std::mem::take(&mut assembled.messages));
        let mut message_source_sequence = assembled.message_source_sequence;
        let assembled_message_floor = assembled.message_floor;
        let model_with_provider = &assembled.model;
        let provider_managed = model_with_provider
            .provider_managed_reduction_option
            .is_some();
        let supports_clear_at = facts::supports_clear_at(
            &model_with_provider.provider_type,
            &model_with_provider.model,
        );
        let resolved_model_id = &assembled.resolved_model_id;
        let compaction_policy = &assembled.compaction_policy;
        let resolved_capability_configs = &assembled.resolved_capability_configs;
        let policy = ModelPolicy::before_model(
            &self.capability_registry,
            &assembled.snapshot,
            resolved_capability_configs,
            &messages,
        );
        let reduction_telemetry = &mut assembled.reduction_telemetry;
        let turn_agent = &mut assembled.turn_agent;
        if let Some(registry) = self.session_task_registry.as_deref() {
            turn_agent
                .system_prompt
                .push_str(&active_workers::load(registry, session_id).await?);
        }
        let base_llm_config =
            crate::engine::llm_conversions::llm_call_config_from_agent(turn_agent);
        let embedder_metadata = &assembled.embedder_metadata;

        emit_capability_usage_snapshot(
            self.event_emitter.as_ref(),
            &self.capability_registry,
            session_id,
            context,
            resolved_capability_configs,
            &turn_agent.tools,
        )
        .await;

        let output_hooks =
            collect_output_hooks(&self.capability_registry, resolved_capability_configs);
        let chat_driver = Arc::clone(&model_with_provider.driver);
        let mut stateful_response_continuation =
            previous_response_id.is_some() && chat_driver.supports_stateful_responses();
        let mut restored_checkpoint: Option<crate::engine::CompactionCheckpoint> = None;
        let mut checkpoint_suffix_message_count = 0usize;
        let native_reasoning_compaction = compaction_policy.as_ref().is_none_or(|policy| {
            matches!(
                policy.settings().strategy,
                crate::engine::compaction_policy::CompactionStrategy::Native
                    | crate::engine::compaction_policy::CompactionStrategy::Auto
            ) && chat_driver.supports_compact()
        });

        // Native epochs own reduction. Portable continuity is lazy: use it for
        // local strategies or when a different provider/model owns the floor.
        let raw_history_allowed = context_plan::raw_history_allowed(
            chat_driver.as_ref(),
            &self.capability_registry,
            resolved_capability_configs,
        );
        let mut prefer_portable = false;
        if raw_history_allowed
            && !provider_managed
            && let (Some(policy), Some(store), Some(source_sequence)) = (
                compaction_policy.as_deref(),
                self.compaction_checkpoint_store.as_ref(),
                message_source_sequence,
            )
            && let Some(working_budget) = policy.working_context_tokens()
            && matches!(
                policy.settings().strategy,
                crate::compaction_policy::CompactionStrategy::Auto
                    | crate::compaction_policy::CompactionStrategy::Summarization
            )
            && policy.proactive_enabled()
        {
            let native = store
                .get_latest(
                    session_id,
                    model_with_provider.provider_type.as_str(),
                    &model_with_provider.model,
                )
                .await?;
            let native_epoch = native.as_ref().is_some_and(|c| {
                matches!(
                    c.payload,
                    crate::CompactionCheckpointPayload::ProviderOpaque { .. }
                ) && super::super::provider_checkpoint::is_restorable(
                    c,
                    chat_driver.as_ref(),
                    model_with_provider.provider_type.as_str(),
                    &model_with_provider.model,
                    false,
                    native_reasoning_compaction,
                )
            });
            let switched_epoch = native.is_none() && assembled_message_floor.is_some();
            let omitted_bootstrap = messages.iter().any(|message| {
                message.role == RuntimeMessageRole::System
                    && message
                        .content_to_llm_string()
                        .contains("earlier messages are not in this context")
            });
            // Some native formats retain large user text or wire state. Starting
            // a portable epoch is a planner decision; never prune opaque output.
            prefer_portable = policy.settings().strategy
                == crate::compaction_policy::CompactionStrategy::Auto
                && native_epoch
                && native.as_ref().is_some_and(|checkpoint| {
                    serde_json::to_vec(&checkpoint.payload)
                        .is_ok_and(|bytes| bytes.len().div_ceil(4) > working_budget)
                });
            if (!native_epoch || prefer_portable)
                && (!chat_driver.supports_compact()
                    || prefer_portable
                    || switched_epoch
                    || omitted_bootstrap
                    || policy.settings().strategy
                        == crate::compaction_policy::CompactionStrategy::Summarization)
            {
                let window = chat_driver
                    .effective_context_window(&model_with_provider.model)
                    .unwrap_or(128_000);
                let budget = working_budget
                    .min(window.saturating_sub(turn_agent.max_tokens.unwrap_or(4096) as usize) / 2)
                    .max(1024);
                context_plan::Planner {
                    store,
                    retriever: self.message_retriever.as_ref(),
                    driver: chat_driver.as_ref(),
                    policy,
                    emitter: self.event_emitter.as_ref(),
                    event_context: &EventContext::from_execution_context(context),
                    session_id,
                    provider: model_with_provider.provider_type.as_str(),
                    provider_id: model_with_provider.provider.as_str(),
                    model: &model_with_provider.model,
                    source_config: &base_llm_config,
                    reason: crate::events::CompactionReason::ProactiveBudget,
                    source_sequence,
                    budget,
                    fallback_summary_window: window,
                }
                .run()
                .await?;
            }
        }

        if let Some(restored) = restore_history::restore(restore_history::Request {
            session_id,
            input_message_id: Some(context.input_message_id),
            store: self.compaction_checkpoint_store.as_ref(),
            retriever: self.message_retriever.as_ref(),
            registry: &self.capability_registry,
            capability_configs: resolved_capability_configs,
            driver: chat_driver.as_ref(),
            provider_type: model_with_provider.provider_type.as_str(),
            model: &model_with_provider.model,
            compaction: compaction_policy.is_some() || provider_managed,
            provider_managed,
            native_reasoning_compaction,
            allow_portable: raw_history_allowed,
            prefer_portable,
            message_floor: assembled_message_floor,
        })
        .await?
        {
            messages = restored.messages;
            message_source_sequence = restored.source_sequence.or(message_source_sequence);
            checkpoint_suffix_message_count = restored.suffix_message_count;
            restored_checkpoint = restored.checkpoint;
            assembled.message_sequences = restored.sequences;
        }

        if restored_checkpoint.as_ref().is_some_and(|c| {
            c.is_portable()
                || matches!(
                    c.payload,
                    crate::CompactionCheckpointPayload::ProviderOpaque { .. }
                )
        }) {
            stateful_response_continuation = false;
        }

        let controls = controls_for_model(
            &messages,
            self.reasoning_effort_handle.as_ref(),
            model_with_provider,
        );
        let reasoning_effort = controls.reasoning_effort;
        let speed = controls.speed;
        let verbosity = controls.verbosity;
        let checkpoint_reasoning =
            super::super::provider_checkpoint::reasoning_state(restored_checkpoint.as_ref());
        let mut reasoning_replay = reasoning_updates::prepare(
            &messages,
            model_with_provider.provider_type.as_str(),
            &model_with_provider.model,
            reasoning_effort,
            self.reasoning_effort_handle
                .as_ref()
                .and_then(crate::engine::tool_context::ReasoningEffortHandle::get),
            checkpoint_reasoning,
        )
        .filter(|_| native_reasoning_compaction);
        let tool_changes = tool_changes::prepare_for(
            &messages,
            &model_with_provider.provider_type,
            &model_with_provider.model,
            turn_agent,
        );

        // 9. Recover a stream a lost attempt left open (EVE-532): finalize it
        // from persisted text, or restart the call under its message id.
        let resumed_message_id = match self
            .recover_partial_stream(
                prior,
                context,
                iteration,
                turn_agent,
                resolved_capability_configs,
                reasoning_replay.as_mut(),
            )
            .await?
        {
            partial_recovery::Recovery::Finalized(result) => return Ok(ControlFlow::Break(result)),
            partial_recovery::Recovery::Restart(message_id) => Some(message_id),
            partial_recovery::Recovery::Fresh => None,
        };

        // 10. Repair dangling tool calls (EVE-533): ensure every assistant tool_call
        // has a matching ToolResult before the LLM call. Consults durable_tool_results
        // when available to replay settled results or synthesize interrupted placeholders.
        let repair_event_context = EventContext::from_execution_context(context);
        let patched_messages = if self.native_async.is_some() || self.async_results.is_some() {
            messages.clone()
        } else {
            repair_dangling_tool_calls(
                &messages,
                self.durable_tool_result_store.as_deref(),
                self.event_emitter.as_ref(),
                session_id,
                &repair_event_context,
                &context.turn_id.to_string(),
            )
            .await
        };
        let raw_tool_result_bytes = compaction_policy
            .as_ref()
            .map(|policy| policy.total_tool_result_bytes(&patched_messages))
            .unwrap_or(0);

        // 9b. Let enabled capabilities build a prompt-facing model view from
        // lossless stored messages. Storage remains unchanged.
        let async_configs: Option<Vec<_>> = self.async_results.as_ref().map(|_| {
            resolved_capability_configs
                .iter()
                .filter(|config| config.id() != "compaction")
                .cloned()
                .collect()
        });
        let model_input_transforms = crate::engine::capabilities::collect_model_input_transforms(
            async_configs
                .as_deref()
                .unwrap_or(resolved_capability_configs),
            &self.capability_registry,
            Some(model_with_provider.model.as_str()),
        );
        let model_view_context = crate::engine::capabilities::ModelInputContext {
            session_id,
            prior_usage: prior_usage.as_ref(),
            provider_managed_reduction: provider_managed
                || restored_checkpoint.as_ref().is_some_and(|c| {
                    matches!(
                        c.payload,
                        crate::CompactionCheckpointPayload::ProviderOpaque { .. }
                    )
                }),
        };
        let mut context_messages =
            model_input_transforms.transform_model_input(patched_messages, &model_view_context);
        context_messages =
            crate::engine::tool_call_integrity::retain_complete_message_tool_exchanges(
                &context_messages,
                stateful_response_continuation
                    || restored_checkpoint.as_ref().is_some_and(|c| {
                        matches!(
                            c.payload,
                            crate::CompactionCheckpointPayload::ProviderOpaque { .. }
                        )
                    }),
            );
        context_messages = ModelPolicy::context(context_messages);

        // 9c. Dynamic facts after each answered input, then the turn-limit notice (see `facts`).
        let render_facts = |at| {
            crate::engine::capabilities::render_facts_block(
                &crate::engine::capabilities::collect_dynamic_facts(
                    resolved_capability_configs,
                    &self.capability_registry,
                    Some(model_with_provider.model.as_str()),
                    &crate::engine::capabilities::FactsContext::new(session_id).at(at),
                ),
            )
        };
        let (mut context_messages, volatile_suffix_len) = facts::turn_limit::render(
            (context_messages, render_facts, supports_clear_at),
            (iteration, turn_agent.max_iterations),
            &context.input_message_id,
        );

        // 9d. Replay reference-data changes at their recorded positions.
        let context_updates =
            context_updates::apply(&mut context_messages, turn_agent, volatile_suffix_len);

        // Materialize the current input before any request-local reduction.
        let wire = request_messages::prepare(
            self,
            request_messages::View {
                context,
                history: &context_messages,
                system_prompt: &turn_agent.system_prompt,
                model: model_with_provider,
                reasoning: reasoning_replay.as_ref(),
                tools: &tool_changes,
                external_results: stateful_response_continuation
                    || restored_checkpoint.as_ref().is_some_and(|c| {
                        matches!(
                            c.payload,
                            crate::CompactionCheckpointPayload::ProviderOpaque { .. }
                        )
                    }),
                supports_clear_at,
            },
        )
        .await;

        // 12. Build LLM call config with reasoning effort and metadata
        let mut llm_config_builder = request_config::builder(
            base_llm_config,
            embedder_metadata,
            session_id,
            harness_id,
            org_id,
            context,
        );
        if let Some(effort) = reasoning_effort {
            llm_config_builder = llm_config_builder.reasoning_effort(effort);
        }
        if let Some(speed) = speed {
            llm_config_builder = llm_config_builder.speed(speed);
        }
        if let Some(verbosity) = verbosity {
            llm_config_builder = llm_config_builder.verbosity(verbosity);
        }

        if let Some(agent_id) = agent_id {
            llm_config_builder = llm_config_builder.with_metadata("agent_id", agent_id.to_string());
        }

        // Add model_id if we have one (not available for system default model)
        if let Some(model_id) = resolved_model_id {
            llm_config_builder = llm_config_builder.with_metadata("model_id", model_id.to_string());
        }
        let mut llm_config = llm_config_builder
            .previous_response_id(previous_response_id.clone())
            .volatile_suffix_len(volatile_suffix_len)
            .capture_request(true) // stored on llm.generation (TM-LLM-039)
            .build();
        llm_config.background_call = self.background_call.clone();
        tool_changes.apply_to(&mut llm_config, &wire.llm_messages);
        if self.async_results.is_some() {
            llm_config.tool_baseline = None;
            llm_config.system_prompt_baseline = None;
            llm_config.previous_response_id = None;
        }
        let had_tool_baseline = llm_config.tool_baseline.is_some();
        if let Some(replay) = &reasoning_replay {
            llm_config.reasoning_effort = replay.state.baseline;
            llm_config.reasoning_state = Some(replay.state.clone());
            if replay.reset_continuation {
                llm_config.previous_response_id = None;
            }
        } else if messages
            .iter()
            .rev()
            .find(|message| {
                message.role == RuntimeMessageRole::Agent && !is_error_placeholder_message(message)
            })
            .and_then(|message| message.metadata.as_ref())
            .is_some_and(|metadata| metadata.contains_key(reasoning_updates::STATE_KEY))
        {
            // Leaving Astra's configuration-update mode starts a fresh provider
            // chain. Never inherit its updates in another model or protocol.
            llm_config.previous_response_id = None;
        }
        if restored_checkpoint
            .as_ref()
            .is_some_and(|c| c.is_portable())
        {
            llm_config.previous_response_id = None;
        }
        if let Some(checkpoint) = restored_checkpoint.as_ref()
            && let crate::engine::CompactionCheckpointPayload::ProviderOpaque { context } =
                &checkpoint.payload
        {
            llm_config.previous_response_id = None;
            llm_config.provider_opaque_context = Some(context.clone());
        }
        reduction_telemetry.prepare_request(provider_managed, restored_checkpoint.is_some());
        hosted_tools::ensure_hosted_tools_supported(
            &llm_config.driver_options,
            model_with_provider.provider_type.as_str(),
        )?;

        tracing::debug!(
            session_id = %session_id,
            turn_id = %context.turn_id,
            model = %&turn_agent.model,
            message_count = %wire.llm_messages.len(),
            "ReasonAtom: calling LLM"
        );

        assembled.messages = messages;
        assembled.message_source_sequence = message_source_sequence;
        Ok(ControlFlow::Continue(Box::new(PreparedModel {
            wire,
            llm_config,
            context_messages,
            policy,
            output_hooks,
            output_streaming,
            resumed_message_id,
            reasoning_effort,
            tool_changes,
            context_updates,
            had_tool_baseline,
            stateful_response_continuation,
            restored_checkpoint,
            checkpoint_suffix_message_count,
            raw_history_allowed,
            raw_tool_result_bytes,
        })))
    }
}
