//! Reason phase: prepare context, stream the model response, and emit lifecycle events.
//! Provider failures are normal phase outcomes; execution remains cancellable.

use everruns_contracts::error_causes::WithCauses as _;
use futures::StreamExt;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::sync::Arc;
use uuid::Uuid;
use web_time::Instant;

use super::ExecutionContext;
use crate::engine::capabilities::CapabilityRegistry;
use crate::engine::driver_registry::{LlmStreamEvent, Message, MessageRole};
use crate::engine::error::{AgentLoopError, Result};
use crate::engine::events::{
    EventContext, EventRequest, LlmCompactionInfo, LlmGenerationData, OutputMessageCompletedData,
    OutputMessageDeltaData, OutputMessageReplacedData, OutputMessageStartedData,
    ReasonCompletedData, ReasonItemData, ReasonStartedData, ReasonThinkingCompletedData,
    ReasonThinkingDeltaData, ReasonThinkingStartedData, TokenUsage, ToolDefinitionSummary,
};
use crate::engine::llm_retry::{
    LlmRetryConfig, RetryMetadata, is_transient_error_message, next_retry_wait,
    remaining_retry_time, reserve_retry_wait,
};
use crate::engine::message::{ContentPart, RuntimeMessage, RuntimeMessageRole};
use crate::engine::message_retriever::MessageRetriever;
use crate::engine::output_guardrail::evaluate_guardrails;
use crate::engine::phase_effects::{PhaseEffectEmitter, PhaseEffectSink};
use crate::engine::runtime_context::{
    AssembledTurnContext, TurnContextRequest, TurnContextResolver,
};
use crate::engine::tool_types::{ToolCall, ToolDefinition};
use crate::engine::typed_id::{AgentId, HarnessId, MessageId, SessionId};
use crate::engine::{ErrorDisclosure, UserFacingError, UserFacingErrorContext};
use crate::engine::{
    durability::DurableToolResultStore, durability::PartialStreamStore,
    file_services::FileResolver, image_services::ImageResolver,
};
use everruns_contracts::durable_retry;
use everruns_contracts::reasoning::{ReasoningContentPart, ReasoningText};

mod active_workers;
mod async_compaction;
mod background_call;
mod builder;
mod causal;
mod compaction;
mod context_plan;
mod context_updates;
mod error_policy;
mod facts;
mod file_resolution;
mod finalized_calls;
mod generation_failure;
mod generation_outcome;
mod hosted_tools;
mod observability;
mod output_hooks;
mod partial_recovery;
mod phase;
mod policy;
mod prepare;
mod stream;
use policy::ModelPolicy;
mod provider_managed_compaction;
mod reasoning_updates;
mod request_config;
mod request_controls;
mod request_messages;
mod restore_history;
pub(super) mod send_reminder;
mod stream_state;
mod summary_outcome;
mod tool_changes;
mod transcript;
mod truncation_gate;
mod types;
mod wake_check;
use types::default_max_iterations;
pub use types::{NativeExecutionCounts, ReasonInput, ReasonResult, StepContinuation};

use compaction::{
    ProactiveCompactionContext, ReactiveCompactionContext, apply_proactive_compaction,
    apply_reactive_compaction,
};
use context_plan::keep_input;
#[cfg(feature = "turn-loop")]
pub(crate) use error_policy::turn_error_disclosure;
use error_policy::{filter_response_text, is_error_placeholder_message};
#[cfg(test)]
use observability::capability_usage_snapshot_records;
pub use observability::capability_usage_snapshot_records as capability_usage_records;
pub(crate) use observability::emit_capability_usage_snapshot;
use output_hooks::{Candidate, collect_output_hooks};
use request_controls::controls_for_model;
use stream_state::{
    StreamReplayState, StreamTermination, advances_stall_deadline, append_guarded_thinking_delta,
    batch_due, inspect_guarded_reasoning_item, merge_retry_metadata,
};
use transcript::repair_dangling_tool_calls;

// ============================================================================
// ReasonAtom
// ============================================================================

/// Prepare a model request, stream one accepted attempt, then validate and
/// commit its output. Provider recovery stays inside the same model step.
pub struct ReasonAtom {
    async_results: Option<Arc<dyn crate::engine::async_results::AsyncToolResponseSink>>,
    async_summary_driver: Option<Arc<dyn crate::engine::driver_registry::ChatDriver>>,
    causal_context: crate::causal::CausalContext,
    native_async:
        Option<Arc<tokio::sync::Mutex<crate::engine::native_async::NativeAsyncCoordinator>>>,
    context_resolver: Arc<dyn TurnContextResolver>,
    message_retriever: Arc<dyn MessageRetriever>,
    capability_registry: CapabilityRegistry,
    event_emitter: PhaseEffectEmitter<dyn PhaseEffectSink>,
    /// Optional image resolver for resolving image_file content parts
    image_resolver: Option<Arc<dyn ImageResolver>>,
    file_resolver: Option<Arc<dyn FileResolver>>,
    /// Optional heartbeater for stream-liveness signalling (EVE-531).
    /// Optional provider stall timeout (EVE-531). Default: 120s.
    provider_stall_timeout: Option<std::time::Duration>,
    /// Shared attempt/backoff/time budget for automatic provider recovery.
    provider_retry_config: LlmRetryConfig,
    /// Optional durable tool result store for transcript repair (EVE-533).
    durable_tool_result_store: Option<Arc<dyn DurableToolResultStore>>,
    /// Optional partial-stream store for ContinuePartial recovery (EVE-532).
    partial_stream_store: Option<Arc<dyn PartialStreamStore>>,
    /// Optional live reasoning-effort handle (EVE-595). When set and holding a
    /// value, it overrides the message-derived effort on every LLM step, so a
    /// tool can change effort mid-turn and have subsequent steps observe it.
    reasoning_effort_handle: Option<crate::engine::tool_context::ReasoningEffortHandle>,
    /// Optional utility LLM service (EVE-573). Powers model-backed
    /// end-of-message output guardrails (e.g. moderation). When absent, those
    /// guardrails fail open and the seam is a no-op.
    utility_llm_service: Option<Arc<dyn crate::engine::UtilityLlmService>>,
    /// Optional decisions. Powers guardrail checks that ask for a
    /// calibrated number rather than text to parse. When absent, those checks
    /// fail open exactly like the utility-model-backed ones.
    decisions: Option<Arc<dyn crate::engine::DecisionsService>>,
    /// Optional scoped MCP invoker for `mcp` checks on the output seam (EVE-572).
    mcp_invoker: Option<Arc<dyn crate::engine::McpToolInvoker>>,
    /// Optional session schedule store. Used by the `usage_limit_auto_continue`
    /// capability to schedule a one-shot continuation after a provider usage
    /// limit resets. When absent, the capability degrades to a no-op (no
    /// continuation is scheduled and the error copy makes no auto-resume
    /// promise).
    schedule_store: Option<Arc<dyn crate::engine::session_services::SessionScheduleStore>>,
    /// Optional durable store for replacement context checkpoints.
    compaction_checkpoint_store: Option<Arc<dyn crate::engine::CompactionCheckpointStore>>,
    /// Existing durable registry used to rebuild current worker identity.
    session_task_registry: Option<Arc<dyn crate::engine::session_task::SessionTaskRegistry>>,
    /// Durable re-attach journal and turn-cancel signal for background calls.
    background_call: everruns_contracts::background_call::BackgroundCallContext,
}

#[derive(Clone, Copy)]
struct ModelCall<'a> {
    session_id: SessionId,
    context: &'a ExecutionContext,
    trace_id: &'a str,
    reason_span_id: &'a str,
    iteration: u32,
}

impl ReasonAtom {
    /// Execute the actual model call.
    #[allow(clippy::too_many_arguments)]
    async fn execute_llm_call(
        &self,
        session_id: SessionId,
        harness_id: HarnessId,
        agent_id: Option<AgentId>,
        org_id: i64,
        context: &ExecutionContext,
        trace_id: &str,
        reason_span_id: &str,
        previous_response_id: Option<String>,
        iteration: u32,
        mut assembled: AssembledTurnContext,
        prior: partial_recovery::PriorStream,
    ) -> Result<ReasonResult> {
        let resolved_locale = assembled.resolved_locale.take();
        let call = ModelCall {
            session_id,
            context,
            trace_id,
            reason_span_id,
            iteration,
        };
        let mut request = match Box::pin(self.prepare_model(
            call,
            harness_id,
            agent_id,
            org_id,
            previous_response_id,
            &mut assembled,
            prior,
        ))
        .await?
        {
            std::ops::ControlFlow::Break(result) => return Ok(*result),
            std::ops::ControlFlow::Continue(request) => request,
        };
        let streaming_event_context = EventContext::from_execution_context(context);
        let stream::Streamed {
            mut text,
            mut thinking,
            mut reasoning,
            mut tool_calls,
            completion_metadata,
            time_to_first_token_ms,
            pending_delta,
            mut tripped,
            native_calls,
            streamed_phase,
            compaction_started_at,
            compaction_info,
            compaction_lifecycle,
            llm_start,
            output_message_id,
        } = Box::pin(self.stream_model(call, &assembled, &streaming_event_context, &mut request))
            .await?;
        let prepare::PreparedModel {
            wire,
            policy,
            output_hooks,
            output_streaming,
            llm_config,
            reasoning_effort,
            mut tool_changes,
            context_updates,
            had_tool_baseline,
            restored_checkpoint,
            ..
        } = *request;
        let model_with_provider = &assembled.model;
        let turn_agent = &assembled.turn_agent;
        let explicit_communication = turn_agent.communication.is_explicit();
        let buffer_output_deltas = output_hooks.buffers_output();
        let mut reduction_telemetry = assembled.reduction_telemetry.clone();
        reduction_telemetry.compaction_observed = compaction_started_at.is_some();

        let mut citation_annotations = Vec::new();
        if tripped.is_none() {
            let candidate = Candidate {
                system_prompt: &turn_agent.system_prompt,
                configs: &assembled.resolved_capability_configs,
                messages: &assembled.messages,
                thinking: &thinking,
                reasoning: &reasoning,
                web_citations: output_hooks::web_citations(&completion_metadata),
                has_tools: !tool_calls.is_empty(),
            };
            match output_hooks.after_model(self, candidate, &mut text).await {
                Ok(annotations) => citation_annotations = annotations,
                Err(block) => tripped = Some(block),
            }
        }

        // Completed reasoning metadata is withheld until every output
        // guardrail has allowed the message. Otherwise a summary could escape
        // through `reason.item` before a later assistant-text block trips.
        if tripped.is_none() {
            for item in &reasoning {
                if let Err(e) = self
                    .event_emitter
                    .emit(EventRequest::new(
                        session_id,
                        streaming_event_context.clone(),
                        ReasonItemData {
                            turn_id: context.turn_id,
                            provider: item.provider.clone(),
                            model: Some(llm_config.model.clone()),
                            item_id: item.item_id.clone().unwrap_or_default(),
                            summary: error_policy::filtered_reasoning_summary(
                                item,
                                &self.capability_registry,
                                &assembled.resolved_capability_configs,
                            ),
                            token_count: item.tokens,
                        },
                    ))
                    .await
                {
                    tracing::warn!(
                        session_id = %session_id,
                        error = %e.with_causes(),
                        "ReasonAtom: failed to emit reason.item event"
                    );
                }
            }
        }

        // Release buffered text only after post-generation guardrails allow it.
        // If they block, the replacement path below emits only sanitized text.
        if output_streaming
            && buffer_output_deltas
            && tripped.is_none()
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
                "ReasonAtom: failed to emit guarded output.message.delta event"
            );
        }

        // If a streaming output guardrail tripped, emit
        // output.message.replaced and overwrite the assistant output now so
        // every downstream event (llm.generation, output.message.completed)
        // carries the replacement instead of the model's withheld tokens.
        // The original tokens are never persisted or replayed.
        if let Some(ref t) = tripped {
            let replaced_event_context = EventContext::from_execution_context(context).with_span(
                trace_id.to_string(),
                Uuid::now_v7().to_string(),
                Some(reason_span_id.to_string()),
            );
            if let Err(e) = self
                .event_emitter
                .emit(EventRequest::new(
                    session_id,
                    replaced_event_context,
                    OutputMessageReplacedData {
                        turn_id: context.turn_id,
                        message_id: output_message_id,
                        guardrail_capability_id: t.capability_id.clone(),
                        guardrail_id: t.guardrail_id.clone(),
                        reason_code: t.block.reason_code.clone(),
                        replacement: t.block.replacement.clone(),
                    },
                ))
                .await
            {
                tracing::warn!(
                    session_id = %session_id,
                    error = %e.with_causes(),
                    "ReasonAtom: failed to emit output.message.replaced event"
                );
            }
            text = t.block.replacement.clone();
            tool_calls.clear();
            thinking.clear();
            reasoning.clear();
        }

        // Finalized tool-call policy seam. This is the smallest provider-neutral
        // point where configured capabilities can normalize a complete call
        // batch before the assistant message and downstream events are built.
        let rejected_tool_calls = if tool_calls.is_empty() {
            Vec::new()
        } else {
            finalized_calls::apply_finalized_tool_calls_hooks(
                &self.capability_registry,
                self.event_emitter.as_ref(),
                session_id,
                context,
                &assembled.resolved_capability_configs,
                &turn_agent.tools,
                &mut tool_calls,
                iteration,
            )
            .await
        };
        let finalized_tool_calls = tool_calls.clone();
        let rejected_tool_call_ids: HashSet<_> = rejected_tool_calls
            .iter()
            .map(|rejection| rejection.tool_call_id.clone())
            .collect();
        tool_calls.retain(|call| !rejected_tool_call_ids.contains(&call.id));

        let llm_duration_ms = llm_start.elapsed().as_millis() as u64;

        let response_id = completion_metadata
            .as_ref()
            .and_then(|meta| meta.response_id.clone());
        let finish_reason = completion_metadata
            .as_ref()
            .and_then(|meta| meta.finish_reason.clone());

        // 15. Convert completion metadata to TokenUsage (actual + estimated cost).
        let usage = completion_metadata.as_ref().and_then(|meta| {
            hosted_tools::completion_usage(
                meta,
                &model_with_provider.provider_type,
                &turn_agent.model,
            )
        });

        let event_context = EventContext::from_execution_context(context).with_span(
            trace_id.to_string(),
            Uuid::now_v7().to_string(),
            Some(reason_span_id.to_string()),
        );
        let tools_summary: Vec<ToolDefinitionSummary> =
            turn_agent.tools.iter().map(|t| t.into()).collect();
        let meta = completion_metadata.as_ref();
        let outcome = generation_outcome::GenerationOutcome::from_completion(
            meta,
            !finalized_tool_calls.is_empty(),
        );
        let truncation = policy.truncation.decide(&outcome);
        let mut generation_data = outcome
            .apply(LlmGenerationData::success_with_retry(
                wire.messages_for_event,
                tools_summary,
                Some(text.clone()).filter(|s| !s.is_empty()),
                finalized_tool_calls.clone(),
                turn_agent.model.clone(),
                Some(model_with_provider.provider_type.to_string()),
                usage.clone(),
                Some(llm_duration_ms),
                time_to_first_token_ms,
                Some(vec![outcome.finish_reason.clone()]),
                response_id.clone(),
                generation_outcome::retry_info(meta),
            ))
            .with_response_model(meta.and_then(|m| m.response_model.clone()))
            .with_provider_id(Some(model_with_provider.provider.to_string()))
            .with_truncation_gate(truncation.label())
            .with_tool_changes(tool_changes.record.clone());
        if let Some(info) = compaction_info {
            generation_data = generation_data.with_compaction(info);
        }

        generation_data = observability::with_completed_request_options(
            generation_data,
            &llm_config,
            model_with_provider.provider_type.as_str(),
            meta,
            &reduction_telemetry,
        );

        if let Err(e) = self
            .event_emitter
            .emit(EventRequest::new(
                session_id,
                event_context,
                generation_data,
            ))
            .await
        {
            tracing::warn!(
                session_id = %session_id,
                error = %e.with_causes(),
                "ReasonAtom: failed to emit llm.generation event"
            );
        }

        let mut metadata = generation_outcome::assistant_metadata_for(
            &turn_agent.model,
            model_with_provider,
            &llm_config,
            reasoning_effort,
            response_id.as_deref(),
        );
        let continuation = policy.after_model(
            &truncation,
            model_with_provider.provider_type.as_str(),
            &turn_agent.model,
            explicit_communication,
            &finalized_tool_calls,
            &mut metadata,
        )?;
        if had_tool_baseline && llm_config.tool_baseline.is_none() {
            tool_changes.restart_epoch(&llm_config.tools, &turn_agent.system_prompt);
        }
        tool_changes.stamp(&mut metadata);
        context_updates.stamp(&mut metadata);

        // 18. Filter and persist the assistant message with metadata and usage.
        let text = filter_response_text(
            &self.capability_registry,
            &assembled.resolved_capability_configs,
            text,
        );
        let (provider_opaque_content, provider_checkpoint_candidate) =
            provider_managed_compaction::replay_artifacts(
                completion_metadata.as_ref(),
                tripped.is_none(),
                !rejected_tool_calls.is_empty(),
            );
        let has_tool_calls = !finalized_tool_calls.is_empty();
        let mut assistant_message = if has_tool_calls {
            RuntimeMessage::assistant_with_tools(&text, finalized_tool_calls.clone())
        } else {
            RuntimeMessage::assistant(&text)
        }
        .with_id(output_message_id);
        for part in &mut assistant_message.content {
            if let crate::engine::message::ContentPart::ToolCall(call) = part {
                call.native = native_calls.get(&call.id).cloned();
            }
        }
        // Attach citation annotations produced by the annotation seam above to
        // the message's text part (see knowledge/runtime-resources/citations.md).
        if !citation_annotations.is_empty() {
            for part in assistant_message.content.iter_mut() {
                if let crate::engine::message::ContentPart::Text(t) = part {
                    t.annotations = std::mem::take(&mut citation_annotations);
                    break;
                }
            }
        }
        let provider_type_for_reasoning = model_with_provider.provider_type.to_string();
        let (phase, phase_source) = self.response_phase(
            completion_metadata.as_ref(),
            explicit_communication,
            has_tool_calls,
        );
        assistant_message.phase = Some(phase);
        assistant_message.phase_source = Some(phase_source);
        self.stamp_async_metadata(&mut metadata, context.turn_id, has_tool_calls);
        assistant_message.metadata = Some(metadata);
        // Reasoning artifacts lead the message content, preserving their order
        // among themselves. Every current provider emits reasoning ahead of the
        // text and tool calls it produced, and all three require it replayed in
        // that position, so leading is the faithful placement.
        // Providers that stream reasoning without any replayable artifact
        // (Chat Completions `reasoning_content`) would otherwise render live
        // and vanish on reload. Persist what was shown, with no replay state,
        // so every provider's readable reasoning survives uniformly.
        if reasoning.is_empty() && !thinking.is_empty() {
            reasoning.push(
                ReasoningContentPart::opaque(provider_type_for_reasoning.clone()).with_text(
                    ReasoningText::Plain {
                        text: thinking.clone(),
                    },
                ),
            );
        }
        if !reasoning.is_empty() {
            let mut content = Vec::with_capacity(reasoning.len() + assistant_message.content.len());
            content.extend(reasoning.drain(..).map(ContentPart::Reasoning));
            content.append(&mut assistant_message.content);
            assistant_message.content = content;
        }
        if let Some(content) = provider_opaque_content {
            assistant_message
                .content
                .push(ContentPart::ProviderOpaque(content));
        }
        // Emit output.message.completed event (this stores the message as an event with proper turn context)
        // Include token usage for tracking (child of reason span)
        let message_event_context = EventContext::from_execution_context(context).with_span(
            trace_id.to_string(),
            Uuid::now_v7().to_string(),
            Some(reason_span_id.to_string()),
        );
        let staged_async_message = assistant_message.clone();
        let mut output_message_data = OutputMessageCompletedData::new(assistant_message);
        if let Some(ref u) = usage {
            output_message_data = output_message_data.with_usage(u.clone());
        }
        let result = ReasonResult {
            native_counts: None,
            success: true,
            text,
            commentary: explicit_communication,
            tool_calls,
            has_tool_calls,
            tool_definitions: turn_agent.execution_tools(),
            max_iterations: turn_agent.max_iterations,
            usage,
            output_message_id: Some(output_message_id),
            time_to_first_token_ms,
            // A retry must not chain onto a cut-off response or skip the reminder note.
            response_id: response_id.filter(|_| {
                !matches!(
                    continuation,
                    StepContinuation::Retry | StepContinuation::FollowUp
                )
            }),
            finish_reason,
            continuation,
            workspace_id: Some(assembled.snapshot.workspace_id),
            blueprint_id: assembled.snapshot.blueprint_id.clone(),
            locale: resolved_locale,
            network_access: turn_agent.network_access.clone(),
            parallel_tool_calls: turn_agent.parallel_tool_calls,
            ..ReasonResult::default()
        };
        if let Some(coordinator) = &self.native_async {
            coordinator
                .lock()
                .await
                .stage_transcript_result(
                    serde_json::to_value(&result)
                        .map_err(|error| AgentLoopError::store(error.to_string()))?,
                )
                .await?;
        }
        if let Some(sink) = &self.async_results {
            sink.stage(&staged_async_message, &result).await?;
        }
        let completed_output_event = self
            .event_emitter
            .emit(EventRequest::new(
                session_id,
                message_event_context,
                output_message_data,
            ))
            .await?;
        if let Some(sink) = &self.async_results {
            self.event_emitter.wait_stored(session_id).await?;
            sink.committed(output_message_id).await?;
        }
        compaction_lifecycle
            .finish_after_output(
                self.compaction_checkpoint_store.as_deref(),
                completed_output_event.sequence,
                provider_checkpoint_candidate,
                compaction_started_at,
                restored_checkpoint.is_some(),
                completion_metadata.as_ref(),
            )
            .await;
        if let Some(coordinator) = &self.native_async {
            coordinator
                .lock()
                .await
                .transcript_committed(&output_message_id.to_string())
                .await?;
        }
        for rejection in rejected_tool_calls {
            let Some(call) = finalized_tool_calls
                .iter()
                .find(|call| call.id == rejection.tool_call_id)
            else {
                continue;
            };
            self.event_emitter
                .emit(EventRequest::new(
                    session_id,
                    EventContext::from_execution_context(context),
                    finalized_calls::rejected_call_data(
                        &self.capability_registry,
                        &assembled.resolved_capability_configs,
                        &turn_agent.tools,
                        call,
                        rejection.error,
                        result.locale.as_deref(),
                    ),
                ))
                .await?;
        }
        outcome.log_completed(
            &session_id,
            &context.turn_id,
            model_with_provider.provider_type.as_str(),
            &turn_agent.model,
            result.tool_calls.len(),
        );

        Ok(result)
    }
}

#[cfg(test)]
mod tests;
