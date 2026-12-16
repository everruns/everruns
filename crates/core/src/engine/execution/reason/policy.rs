//! Model policies that have to agree on the original history and the final
//! assistant metadata. Only the resulting continuation crosses into planning.
use super::{CapabilityRegistry, RuntimeMessage, StepContinuation, send_reminder, truncation_gate};
use crate::engine::{CapabilityRef, tool_types::ToolCall};
use serde_json::Value;
use std::collections::HashMap;

pub(super) struct ModelPolicy {
    pub truncation: truncation_gate::Gate,
    reminder: send_reminder::Gate,
    review: bool,
}

impl ModelPolicy {
    pub fn before_model(
        registry: &CapabilityRegistry,
        snapshot: &crate::ResolvedExecutionSnapshot,
        configs: &[CapabilityRef],
        messages: &[RuntimeMessage],
    ) -> Self {
        let review = snapshot.completion_check.reviews_tool_free_answers()
            || snapshot.capabilities.iter().any(|config| {
                registry
                    .get(config.capability_id())
                    .is_some_and(|cap| cap.turn_completion_gate().is_some())
            });
        Self {
            truncation: truncation_gate::Gate::new(configs, messages),
            reminder: send_reminder::Gate::new(messages),
            review,
        }
    }

    pub fn context(messages: Vec<RuntimeMessage>) -> Vec<RuntimeMessage> {
        send_reminder::insert_notes(truncation_gate::insert_notes(messages))
    }

    pub fn after_model(
        &self,
        truncation: &truncation_gate::Decision,
        provider: &str,
        model: &str,
        explicit: bool,
        calls: &[ToolCall],
        metadata: &mut HashMap<String, Value>,
    ) -> super::Result<StepContinuation> {
        // Record the provider outcome, but never store a terminally cut-off answer.
        truncation.log(provider, model);
        if truncation.action == crate::output_truncation::OutputTruncationAction::Fail {
            return Err(truncation.failure());
        }
        truncation.stamp(metadata);
        Ok(if truncation.retries() {
            StepContinuation::Retry
        } else if self.reminder.due(explicit, calls, metadata) {
            StepContinuation::FollowUp
        } else if self.review {
            StepContinuation::Review
        } else {
            StepContinuation::Finish
        })
    }
}
