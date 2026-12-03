//! Event-to-Braintrust span conversion methods for [`BraintrustListener`].

use super::braintrust::{
    BraintrustListener, BraintrustLogEvent, BraintrustMetrics, BraintrustPayloadMode,
    BraintrustSpanAttributes, quality,
};
use crate::{
    ActCompletedData, ActStartedData, Event, ReasonCompletedData, ReasonStartedData,
    ReasonThinkingCompletedData, ReasonThinkingStartedData, ToolStartedData, TurnCancelledData,
    TurnFailedData,
};

impl BraintrustListener {
    /// Convert a turn.started event to Braintrust format (root span)
    pub(super) fn convert_turn_started(
        &self,
        event: &Event,
        data: &crate::TurnStartedData,
    ) -> BraintrustLogEvent {
        let turn_id = data.turn_id.to_string();
        let mut metadata = serde_json::json!({
            "input_message_id": data.input_message_id.to_string(),
            "turn_status": "started",
        });
        self.annotate_metadata(event, &mut metadata, Some(&turn_id));

        // Root span: span_id and root_span_id both reference self (turn_id)
        // This allows child spans to link to the root via root_span_id
        let turn_id_str = turn_id;

        let input = if self.state.config.content.record_content {
            data.input_content
                .as_ref()
                .map(|content| serde_json::json!(content))
                .or_else(|| {
                    Some(serde_json::json!({
                        "input_message_id": data.input_message_id.to_string(),
                    }))
                })
        } else {
            Some(serde_json::json!({
                "input_message_id": data.input_message_id.to_string(),
                "content_recorded": false,
                "has_input_content": data.input_content.is_some(),
            }))
        };

        // Set start time in metrics for proper timeline ordering
        let start_time = event.ts.timestamp_micros() as f64 / 1_000_000.0;
        let metrics = Some(BraintrustMetrics {
            start: Some(start_time),
            end: None, // Will be set by completed event
            prompt_tokens: None,
            completion_tokens: None,
            tokens: None,
            time_to_first_token: None,
            cache_read_tokens: None,
            cache_creation_tokens: None,
        });

        BraintrustLogEvent {
            id: turn_id_str.clone(), // Use turn_id as span ID for parent linking
            created: event.ts,
            input,
            output: None,
            error: None,
            metadata,
            metrics,
            span_attributes: BraintrustSpanAttributes {
                name: "agent turn".to_string(),
                span_type: "task".to_string(),
            },
            tags: event.tags.clone(),
            span_id: Some(turn_id_str.clone()), // Root span self-references
            root_span_id: Some(turn_id_str.clone()), // Root span self-references
            span_parents: None,                 // Root has no parents
            is_merge: None,                     // First event creates the span
        }
    }

    /// Convert a turn.completed event to Braintrust format (updates root span)
    pub(super) fn convert_turn_completed(
        &self,
        event: &Event,
        data: &crate::TurnCompletedData,
    ) -> BraintrustLogEvent {
        let turn_id = data.turn_id.to_string();
        let mut metadata = serde_json::json!({
            "iterations": data.iterations,
            "turn_status": "completed",
        });
        self.annotate_metadata(event, &mut metadata, Some(&turn_id));

        let metrics = Some(quality::terminal_metrics(
            event,
            data.duration_ms,
            data.usage.as_ref(),
            None,
        ));

        if let Some(duration_ms) = data.duration_ms {
            metadata["duration_ms"] = serde_json::json!(duration_ms);
        }

        // Root span: span_id and root_span_id both reference self (turn_id)
        let turn_id_str = turn_id;

        let input = if self.state.config.content.record_content {
            data.input_content
                .as_ref()
                .map(|content| serde_json::json!(content))
        } else {
            Some(serde_json::json!({
                "content_recorded": false,
                "has_input_content": data.input_content.is_some(),
            }))
        };

        BraintrustLogEvent {
            id: turn_id_str.clone(), // Same ID as started to update the span
            created: event.ts,
            input,
            output: Some(serde_json::json!({
                "iterations": data.iterations,
                "status": "completed",
            })),
            error: None,
            metadata,
            metrics,
            span_attributes: BraintrustSpanAttributes {
                name: "agent turn".to_string(),
                span_type: "task".to_string(),
            },
            tags: event.tags.clone(),
            span_id: Some(turn_id_str.clone()), // Root span self-references
            root_span_id: Some(turn_id_str.clone()), // Root span self-references
            span_parents: None,
            is_merge: Some(true), // Merge with turn.started event
        }
    }

    /// Convert an LLM generation event to Braintrust format (child span)
    pub(super) fn convert_llm_generation(
        &self,
        event: &Event,
        data: &crate::LlmGenerationData,
    ) -> BraintrustLogEvent {
        // Build metadata
        let mut metadata = serde_json::json!({
            "model": data.metadata.model,
            "generation_success": data.metadata.success,
        });

        if let Some(provider) = &data.metadata.provider {
            metadata["provider"] = serde_json::json!(provider);
        }
        if let Some(response_id) = &data.metadata.response_id {
            metadata["response_id"] = serde_json::json!(response_id);
        }
        if let Some(finish_reasons) = &data.metadata.finish_reasons {
            metadata["finish_reasons"] = serde_json::json!(finish_reasons);
        }
        if let Some(request_options) = &data.metadata.request_options {
            metadata["request_options"] =
                serde_json::to_value(request_options).unwrap_or_else(|_| serde_json::json!({}));
        }
        if let Some(exec_id) = &event.context.exec_id {
            metadata["exec_id"] = serde_json::json!(exec_id.to_string());
        }
        if let Some(retry) = &data.metadata.retry {
            metadata["retry"] = serde_json::json!(retry);
        }
        if let Some(compaction) = &data.metadata.compaction {
            metadata["compaction"] = serde_json::json!(compaction);
        }
        self.annotate_event_metadata(event, &mut metadata);

        let metrics = Some(quality::terminal_metrics(
            event,
            data.metadata.duration_ms,
            data.metadata.usage.as_ref(),
            data.metadata.time_to_first_token_ms,
        ));

        // Parent-child linking using OTel-style span fields from context
        let (span_id, root_span_id, span_parents) = Self::compute_child_span_linkage(event);

        BraintrustLogEvent {
            id: event.id.to_string(),
            created: event.ts,
            input: self.llm_input_payload(data),
            output: self.llm_output_payload(data),
            error: data.metadata.error.as_deref().map(|error| {
                quality::private_text(error, self.state.config.content.record_content)
            }),
            metadata,
            metrics,
            span_attributes: BraintrustSpanAttributes {
                name: format!("chat {}", data.metadata.model),
                span_type: "llm".to_string(),
            },
            tags: event.tags.clone(),
            span_id,
            root_span_id,
            span_parents,
            is_merge: None, // Single event, no merge needed
        }
    }

    /// Convert a tool.completed event to Braintrust format (child span)
    /// Uses span_id as the log ID so started/completed events merge into one span
    pub(super) fn convert_tool_call_completed(
        &self,
        event: &Event,
        data: &crate::ToolCompletedData,
    ) -> BraintrustLogEvent {
        let mut input = serde_json::json!({
            "tool_call_id": data.tool_call_id,
            "tool_name": data.tool_name,
            "success": data.success,
            "status": data.status,
        });
        // Hook-rewritten arguments, as recorded (already bounded and
        // redacted), next to the authored `arguments` from tool.started and
        // under the same `tool_args_mode`.
        let executed = data.executed_arguments.as_ref();
        if let Some(executed) = executed.and_then(|args| self.serialize_tool_arguments(args)) {
            input["executed_arguments"] = executed;
            if data.executed_arguments_truncated {
                input["executed_arguments_truncated"] = serde_json::json!(true);
            }
        }
        let mut output = serde_json::json!({
            "status": data.status,
        });
        if let Some(serialized_result) =
            self.serialize_tool_result(data.result.as_ref(), data.error.as_ref())
        {
            output["result"] = serialized_result;
        }

        let mut metadata = serde_json::json!({
            "tool_name": data.tool_name,
            "tool_call_id": data.tool_call_id,
            "success": data.success,
            "status": data.status,
        });
        if self.include_tool_call_labels() {
            if let Some(display_name) = &data.display_name {
                metadata["display_name"] = serde_json::json!(display_name);
            }
            if let Some(narration) = &data.narration {
                metadata["narration"] = serde_json::json!(narration);
            }
        }

        self.annotate_event_metadata(event, &mut metadata);

        let metrics = Some(quality::terminal_metrics(
            event,
            data.duration_ms,
            None,
            None,
        ));

        // Parent-child linking using OTel-style span fields from context
        let (span_id, root_span_id, span_parents) = Self::compute_child_span_linkage(event);

        // Use span_id as log ID so started/completed merge into one span
        let log_id = span_id.clone().unwrap_or_else(|| event.id.to_string());

        BraintrustLogEvent {
            id: log_id,
            created: event.ts,
            input: Some(input),
            output: Some(output),
            error: data.error.as_deref().map(|error| {
                quality::private_text(
                    error,
                    matches!(
                        self.state.config.content.tool_results_mode,
                        BraintrustPayloadMode::Full
                    ),
                )
            }),
            metadata,
            metrics,
            span_attributes: BraintrustSpanAttributes {
                name: format!("tool {}", data.tool_name),
                span_type: "tool".to_string(),
            },
            tags: event.tags.clone(),
            span_id,
            root_span_id,
            span_parents,
            is_merge: Some(true), // Merge with tool_call.started event
        }
    }

    /// Convert a turn.failed event to Braintrust format (updates root span with error)
    pub(super) fn convert_turn_failed(
        &self,
        event: &Event,
        data: &TurnFailedData,
    ) -> BraintrustLogEvent {
        let turn_id = data.turn_id.to_string();
        let mut metadata = serde_json::json!({
            "turn_status": "failed",
        });
        self.annotate_metadata(event, &mut metadata, Some(&turn_id));

        if let Some(error_code) = &data.error_code {
            metadata["error_code"] = serde_json::json!(error_code);
        }

        // Root span: span_id and root_span_id both reference self (turn_id)
        let turn_id_str = turn_id;

        BraintrustLogEvent {
            id: turn_id_str.clone(),
            created: event.ts,
            input: None,
            output: Some(serde_json::json!({
                "status": "failed",
            })),
            error: Some(quality::private_text(
                &data.error,
                self.state.config.content.record_content,
            )),
            metadata,
            metrics: Some(quality::terminal_metrics(event, None, None, None)),
            span_attributes: BraintrustSpanAttributes {
                name: "agent turn".to_string(),
                span_type: "task".to_string(),
            },
            tags: event.tags.clone(),
            span_id: Some(turn_id_str.clone()), // Root span self-references
            root_span_id: Some(turn_id_str.clone()), // Root span self-references
            span_parents: None,
            is_merge: Some(true), // Merge with turn.started event
        }
    }

    /// Convert a turn.cancelled event to Braintrust format (updates root span)
    pub(super) fn convert_turn_cancelled(
        &self,
        event: &Event,
        data: &TurnCancelledData,
    ) -> BraintrustLogEvent {
        let turn_id = data.turn_id.to_string();
        let mut metadata = serde_json::json!({
            "turn_status": "cancelled",
        });
        self.annotate_metadata(event, &mut metadata, Some(&turn_id));

        let metrics = Some(quality::terminal_metrics(
            event,
            None,
            data.usage.as_ref(),
            None,
        ));
        if let Some(reason) = &data.reason {
            metadata["cancellation_reason"] = serde_json::json!(quality::private_text(
                reason,
                self.state.config.content.record_content
            ));
        }

        // Root span: span_id and root_span_id both reference self (turn_id)
        let turn_id_str = turn_id;

        BraintrustLogEvent {
            id: turn_id_str.clone(),
            created: event.ts,
            input: None,
            output: Some(serde_json::json!({
                "status": "cancelled",
            })),
            error: None,
            metadata,
            metrics,
            span_attributes: BraintrustSpanAttributes {
                name: "agent turn".to_string(),
                span_type: "task".to_string(),
            },
            tags: event.tags.clone(),
            span_id: Some(turn_id_str.clone()), // Root span self-references
            root_span_id: Some(turn_id_str.clone()), // Root span self-references
            span_parents: None,
            is_merge: Some(true), // Merge with turn.started event
        }
    }

    /// Convert a reason.started event to Braintrust format (child task span)
    /// Uses span_id as the log ID so started/completed events merge into one span
    pub(super) fn convert_reason_started(
        &self,
        event: &Event,
        data: &ReasonStartedData,
    ) -> BraintrustLogEvent {
        let mut metadata = serde_json::json!({
            "agent_id": data.agent_id.map(|id| id.to_string()),
        });

        if let Some(model_meta) = &data.metadata {
            metadata["model"] = serde_json::json!(model_meta.model);
            if let Some(model_id) = &model_meta.model_id {
                metadata["model_id"] = serde_json::json!(model_id.to_string());
            }
            if let Some(provider_id) = &model_meta.provider_id {
                metadata["provider_id"] = serde_json::json!(provider_id.to_string());
            }
        }

        // Parent-child linking using OTel-style span fields from context
        let (span_id, root_span_id, span_parents) = Self::compute_child_span_linkage(event);

        if let Some(exec_id) = &event.context.exec_id {
            metadata["exec_id"] = serde_json::json!(exec_id.to_string());
        }
        self.annotate_event_metadata(event, &mut metadata);

        // Use span_id as log ID so started/completed merge into one span
        let log_id = span_id.clone().unwrap_or_else(|| event.id.to_string());

        // Set start time in metrics for proper timeline ordering
        let start_time = event.ts.timestamp_micros() as f64 / 1_000_000.0;
        let metrics = Some(BraintrustMetrics {
            start: Some(start_time),
            end: None, // Will be set by completed event
            prompt_tokens: None,
            completion_tokens: None,
            tokens: None,
            time_to_first_token: None,
            cache_read_tokens: None,
            cache_creation_tokens: None,
        });

        BraintrustLogEvent {
            id: log_id,
            created: event.ts,
            input: None,
            output: None,
            error: None,
            metadata,
            metrics,
            span_attributes: BraintrustSpanAttributes {
                name: "reason".to_string(),
                span_type: "task".to_string(),
            },
            tags: event.tags.clone(),
            span_id,
            root_span_id,
            span_parents,
            is_merge: None, // First event creates the span
        }
    }

    /// Convert a reason.completed event to Braintrust format (child task span)
    /// Uses span_id as the log ID so started/completed events merge into one span
    pub(super) fn convert_reason_completed(
        &self,
        event: &Event,
        data: &ReasonCompletedData,
    ) -> BraintrustLogEvent {
        let mut metadata = serde_json::json!({
            "success": data.success,
            "has_tool_calls": data.has_tool_calls,
            "tool_call_count": data.tool_call_count,
        });

        let output = serde_json::json!({
            "success": data.success,
            "has_tool_calls": data.has_tool_calls,
            "tool_call_count": data.tool_call_count,
            "text_preview": if self.state.config.content.record_content {
                data.text_preview.clone()
            } else {
                None
            },
        });

        let metrics = Some(quality::terminal_metrics(
            event,
            data.duration_ms,
            data.usage.as_ref(),
            None,
        ));

        // Parent-child linking using OTel-style span fields from context
        let (span_id, root_span_id, span_parents) = Self::compute_child_span_linkage(event);

        if let Some(exec_id) = &event.context.exec_id {
            metadata["exec_id"] = serde_json::json!(exec_id.to_string());
        }
        self.annotate_event_metadata(event, &mut metadata);

        // Use span_id as log ID so started/completed merge into one span
        let log_id = span_id.clone().unwrap_or_else(|| event.id.to_string());

        BraintrustLogEvent {
            id: log_id,
            created: event.ts,
            input: None,
            output: Some(output),
            error: data.error.as_deref().map(|error| {
                quality::private_text(error, self.state.config.content.record_content)
            }),
            metadata,
            metrics,
            span_attributes: BraintrustSpanAttributes {
                name: "reason".to_string(),
                span_type: "task".to_string(),
            },
            tags: event.tags.clone(),
            span_id,
            root_span_id,
            span_parents,
            is_merge: Some(true), // Merge with reason.started event
        }
    }

    /// Convert a reason.thinking.started event to Braintrust format (child task span)
    /// Used for extended thinking models like Claude with thinking enabled.
    /// Uses span_id as the log ID so started/completed events merge into one span.
    pub(super) fn convert_reason_thinking_started(
        &self,
        event: &Event,
        data: &ReasonThinkingStartedData,
    ) -> BraintrustLogEvent {
        let turn_id = data.turn_id.to_string();
        let mut metadata = serde_json::json!({
            "thinking_status": "started",
        });
        self.annotate_metadata(event, &mut metadata, Some(&turn_id));

        if let Some(model) = &data.model {
            metadata["model"] = serde_json::json!(model);
        }

        // Parent-child linking using OTel-style span fields from context
        let (span_id, root_span_id, span_parents) = self.thinking_span_linkage(event);

        if let Some(exec_id) = &event.context.exec_id {
            metadata["exec_id"] = serde_json::json!(exec_id.to_string());
        }

        // Use span_id as log ID so started/completed merge into one span
        let log_id = span_id.clone().unwrap_or_else(|| event.id.to_string());

        // Set start time in metrics for proper timeline ordering
        let start_time = event.ts.timestamp_micros() as f64 / 1_000_000.0;
        let metrics = Some(BraintrustMetrics {
            start: Some(start_time),
            end: None, // Will be set by completed event
            prompt_tokens: None,
            completion_tokens: None,
            tokens: None,
            time_to_first_token: None,
            cache_read_tokens: None,
            cache_creation_tokens: None,
        });

        BraintrustLogEvent {
            id: log_id,
            created: event.ts,
            input: None,
            output: None,
            error: None,
            metadata,
            metrics,
            span_attributes: BraintrustSpanAttributes {
                name: "thinking".to_string(),
                span_type: "task".to_string(),
            },
            tags: event.tags.clone(),
            span_id,
            root_span_id,
            span_parents,
            is_merge: None, // First event creates the span
        }
    }

    /// Convert a reason.thinking.completed event to Braintrust format (child task span)
    /// Contains the complete thinking content from extended thinking models.
    /// Uses span_id as the log ID so started/completed events merge into one span.
    pub(super) fn convert_reason_thinking_completed(
        &self,
        event: &Event,
        data: &ReasonThinkingCompletedData,
    ) -> BraintrustLogEvent {
        let turn_id = data.turn_id.to_string();
        let mut metadata = serde_json::json!({
            "thinking_length": data.thinking.len(),
        });
        self.annotate_metadata(event, &mut metadata, Some(&turn_id));

        let output = self.thinking_output_payload(&data.thinking);

        // Parent-child linking using OTel-style span fields from context
        let (span_id, root_span_id, span_parents) = self.thinking_span_linkage(event);

        // Use span_id as log ID so started/completed merge into one span
        let log_id = span_id.clone().unwrap_or_else(|| event.id.to_string());

        // Set end time in metrics
        let end_time = event.ts.timestamp_micros() as f64 / 1_000_000.0;
        let metrics = Some(BraintrustMetrics {
            start: None, // Was set by started event
            end: Some(end_time),
            prompt_tokens: None,
            completion_tokens: None,
            tokens: None,
            time_to_first_token: None,
            cache_read_tokens: None,
            cache_creation_tokens: None,
        });

        BraintrustLogEvent {
            id: log_id,
            created: event.ts,
            input: None,
            output,
            error: None,
            metadata,
            metrics,
            span_attributes: BraintrustSpanAttributes {
                name: "thinking".to_string(),
                span_type: "task".to_string(),
            },
            tags: event.tags.clone(),
            span_id,
            root_span_id,
            span_parents,
            is_merge: Some(true), // Merge with reason.thinking.started event
        }
    }

    /// Convert an act.started event to Braintrust format (child task span)
    /// Uses span_id as the log ID so started/completed events merge into one span
    pub(super) fn convert_act_started(
        &self,
        event: &Event,
        data: &ActStartedData,
    ) -> BraintrustLogEvent {
        let mut metadata = serde_json::json!({
            "tool_count": data.tool_calls.len(),
        });
        if self.include_tool_call_labels()
            && let Some(headline) = &data.headline
        {
            metadata["headline"] = serde_json::json!(headline);
        }

        let input = serde_json::json!({
            "tool_calls": data.tool_calls.iter().map(|tc| {
                serde_json::json!({
                    "id": tc.id,
                    "name": tc.name,
                    "display_name": if self.include_tool_call_labels() { tc.display_name.as_ref() } else { None },
                    "narration": if self.include_tool_call_labels() { tc.narration.as_ref() } else { None },
                })
            }).collect::<Vec<_>>(),
        });

        // Parent-child linking using OTel-style span fields from context
        let (span_id, root_span_id, span_parents) = Self::compute_child_span_linkage(event);

        if let Some(exec_id) = &event.context.exec_id {
            metadata["exec_id"] = serde_json::json!(exec_id.to_string());
        }
        self.annotate_event_metadata(event, &mut metadata);

        // Use span_id as log ID so started/completed merge into one span
        let log_id = span_id.clone().unwrap_or_else(|| event.id.to_string());

        // Set start time in metrics for proper timeline ordering
        let start_time = event.ts.timestamp_micros() as f64 / 1_000_000.0;
        let metrics = Some(BraintrustMetrics {
            start: Some(start_time),
            end: None, // Will be set by completed event
            prompt_tokens: None,
            completion_tokens: None,
            tokens: None,
            time_to_first_token: None,
            cache_read_tokens: None,
            cache_creation_tokens: None,
        });

        BraintrustLogEvent {
            id: log_id,
            created: event.ts,
            input: Some(input),
            output: None,
            error: None,
            metadata,
            metrics,
            span_attributes: BraintrustSpanAttributes {
                name: "act".to_string(),
                span_type: "task".to_string(),
            },
            tags: event.tags.clone(),
            span_id,
            root_span_id,
            span_parents,
            is_merge: None, // First event creates the span
        }
    }

    /// Convert an act.completed event to Braintrust format (child task span)
    /// Uses span_id as the log ID so started/completed events merge into one span
    pub(super) fn convert_act_completed(
        &self,
        event: &Event,
        data: &ActCompletedData,
    ) -> BraintrustLogEvent {
        let mut metadata = serde_json::json!({
            "completed": data.completed,
            "success_count": data.success_count,
            "error_count": data.error_count,
        });
        if self.include_tool_call_labels()
            && let Some(headline) = &data.headline
        {
            metadata["headline"] = serde_json::json!(headline);
        }

        let output = serde_json::json!({
            "completed": data.completed,
            "success_count": data.success_count,
            "error_count": data.error_count,
        });

        let metrics = Some(quality::terminal_metrics(
            event,
            data.duration_ms,
            None,
            None,
        ));

        // Parent-child linking using OTel-style span fields from context
        let (span_id, root_span_id, span_parents) = Self::compute_child_span_linkage(event);

        if let Some(exec_id) = &event.context.exec_id {
            metadata["exec_id"] = serde_json::json!(exec_id.to_string());
        }
        self.annotate_event_metadata(event, &mut metadata);

        // Use span_id as log ID so started/completed merge into one span
        let log_id = span_id.clone().unwrap_or_else(|| event.id.to_string());

        BraintrustLogEvent {
            id: log_id,
            created: event.ts,
            input: None,
            output: Some(output),
            error: None,
            metadata,
            metrics,
            span_attributes: BraintrustSpanAttributes {
                name: "act".to_string(),
                span_type: "task".to_string(),
            },
            tags: event.tags.clone(),
            span_id,
            root_span_id,
            span_parents,
            is_merge: Some(true), // Merge with act.started event
        }
    }

    /// Convert a tool.started event to Braintrust format (child tool span)
    /// Uses span_id as the log ID so started/completed events merge into one span
    pub(super) fn convert_tool_call_started(
        &self,
        event: &Event,
        data: &ToolStartedData,
    ) -> BraintrustLogEvent {
        let mut input = serde_json::json!({
            "tool_call_id": data.tool_call.id,
            "tool_name": data.tool_call.name,
        });
        if let Some(arguments) = self.serialize_tool_arguments(&data.tool_call.arguments) {
            input["arguments"] = arguments;
        }

        let mut metadata = serde_json::json!({
            "tool_name": data.tool_call.name,
            "tool_call_id": data.tool_call.id,
        });
        if self.include_tool_call_labels() {
            if let Some(display_name) = &data.display_name {
                metadata["display_name"] = serde_json::json!(display_name);
            }
            if let Some(narration) = &data.narration {
                metadata["narration"] = serde_json::json!(narration);
            }
        }

        self.annotate_event_metadata(event, &mut metadata);

        // Parent-child linking using OTel-style span fields from context
        let (span_id, root_span_id, span_parents) = Self::compute_child_span_linkage(event);

        // Use span_id as log ID so started/completed merge into one span
        let log_id = span_id.clone().unwrap_or_else(|| event.id.to_string());

        // Set start time in metrics for proper timeline ordering
        let start_time = event.ts.timestamp_micros() as f64 / 1_000_000.0;
        let metrics = Some(BraintrustMetrics {
            start: Some(start_time),
            end: None, // Will be set by completed event
            prompt_tokens: None,
            completion_tokens: None,
            tokens: None,
            time_to_first_token: None,
            cache_read_tokens: None,
            cache_creation_tokens: None,
        });

        BraintrustLogEvent {
            id: log_id,
            created: event.ts,
            input: Some(input),
            output: None,
            error: None,
            metadata,
            metrics,
            span_attributes: BraintrustSpanAttributes {
                name: format!("tool {}", data.tool_call.name),
                span_type: "tool".to_string(),
            },
            tags: event.tags.clone(),
            span_id,
            root_span_id,
            span_parents,
            is_merge: None, // First event creates the span
        }
    }

    pub(super) fn convert_session_lifecycle(
        &self,
        event: &Event,
        lifecycle_name: &str,
        turn_id: Option<&str>,
        payload: serde_json::Value,
    ) -> BraintrustLogEvent {
        let mut metadata = serde_json::json!({
            "session_lifecycle": lifecycle_name,
        });
        self.annotate_metadata(event, &mut metadata, turn_id);

        BraintrustLogEvent {
            id: event.id.to_string(),
            created: event.ts,
            input: None,
            output: Some(payload),
            error: None,
            metadata,
            metrics: None,
            span_attributes: BraintrustSpanAttributes {
                name: format!("session {}", lifecycle_name),
                span_type: "task".to_string(),
            },
            tags: event.tags.clone(),
            span_id: None,
            root_span_id: None,
            span_parents: None,
            is_merge: None,
        }
    }
}
