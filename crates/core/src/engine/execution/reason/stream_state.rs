use crate::engine::driver_registry::{LlmCompletionMetadata, LlmStreamError, LlmStreamEvent};
use crate::engine::event_emitter::EventEmitter;
use crate::engine::events::EventRequest;
use crate::engine::llm_retry::{RetryMetadata, is_transient_stream_error};
use crate::engine::output_guardrail::{ArmedGuardrail, TrippedGuardrail, evaluate_guardrails};
use everruns_contracts::error_causes::WithCauses as _;
use everruns_contracts::reasoning::ReasoningContentPart;
use web_time::Instant;

/// Before a retry that drops streamed text, emit the message's
/// `output.message.started` again (same id): the client should drop the text
/// it collected for the message, which matters to one that adds up deltas.
pub(super) async fn restart(emitter: &dyn EventEmitter, started: &EventRequest, text: &str) {
    if text.is_empty() {
        return;
    }
    if let Err(error) = emitter.emit(started.clone()).await {
        tracing::warn!(error = %error.with_causes(), "ReasonAtom: failed to announce a restarted stream");
    }
}

/// Persist the replacement boundary before handing a retry to another executor.
/// Without it, crash recovery would finalize the previous attempt's partial text.
pub(super) async fn restart_before_parking(
    emitter: &dyn EventEmitter,
    started: &EventRequest,
    text: &str,
) -> everruns_contracts::error::Result<()> {
    if !text.is_empty() {
        emitter.emit(started.clone()).await?;
    }
    Ok(())
}

/// Whether a batched delta is due. `last` is `None` until the first emit, so
/// the first token goes out at once instead of waiting a batch interval
/// measured from the start of the stream.
pub(super) fn batch_due(last: Option<Instant>, interval_ms: u64) -> bool {
    last.is_none_or(|at| at.elapsed().as_millis() as u64 >= interval_ms)
}

/// Whether replaying the current provider attempt can duplicate externally
/// visible output or tool side effects.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum StreamReplayState {
    /// Only replay-safe reasoning or metadata has been observed.
    #[default]
    Replayable,
    /// Answer text has streamed, but nothing with an effect: no tool call,
    /// hosted tool or compaction.
    ///
    /// Decision: such an attempt is retried like a replayable one, under the
    /// same message id, instead of keeping its cut-off text as the answer or
    /// failing the turn on a stall. Every delta carries the whole text so far,
    /// so a client that renders `accumulated` replaces the partial text; the
    /// retry also repeats `output.message.started` (`restart`), and
    /// the AG-UI projection moves a restarted message to a fresh AG-UI
    /// message instead of appending to it.
    Text,
    /// Tool calls or other effects have crossed the replay boundary.
    Committed,
}

impl StreamReplayState {
    /// Start committed when the request grants the provider tools it executes
    /// internally. Those side effects are not reported as agent tool calls, so
    /// the stream cannot prove that replay is safe.
    pub(super) fn for_request(has_provider_executed_tools: bool) -> Self {
        if has_provider_executed_tools {
            Self::Committed
        } else {
            Self::Replayable
        }
    }

    pub(super) fn observe(&mut self, event: &LlmStreamEvent) {
        if matches!(self, Self::Committed) {
            return;
        }
        if let LlmStreamEvent::TextDelta(delta) = event {
            if !delta.is_empty() {
                *self = Self::Text;
            }
            return;
        }

        if match event {
            LlmStreamEvent::ToolCalls(calls) => !calls.is_empty(),
            LlmStreamEvent::NativeToolCall(_) => true,
            LlmStreamEvent::ProviderCompactionStarted => true,
            // The provider already ran the hosted tool; reissuing repeats it.
            LlmStreamEvent::HostedToolCall(_) => true,
            LlmStreamEvent::ReasoningDelta { .. }
            | LlmStreamEvent::ReasoningItem(_)
            | LlmStreamEvent::MessagePhase(_)
            | LlmStreamEvent::Done(_)
            | LlmStreamEvent::Error(_) => false,
            // `LlmStreamEvent` is `#[non_exhaustive]`: an unrecognized event
            // is not assistant output, so it must not commit the stream.
            _ => false,
        } {
            *self = Self::Committed;
        }
    }

    pub(super) fn should_retry(
        self,
        error: &LlmStreamError,
        retry_attempts: u32,
        max_retries: u32,
    ) -> bool {
        matches!(self, Self::Replayable | Self::Text)
            && retry_attempts < max_retries
            && is_transient_stream_error(error)
    }
}

/// Terminal state of a single provider stream attempt.
///
/// Keeping this as one enum prevents completion, partial success, and
/// guardrail blocking from being represented by contradictory independent
/// flags.
pub(super) enum StreamTermination {
    Exhausted,
    /// Boxed like `LlmStreamEvent::Done`: the metadata dwarfs every other
    /// variant, so carrying it inline would size the whole enum after it.
    Completed(Box<LlmCompletionMetadata>),
    PartialSuccess,
    GuardrailBlocked(TrippedGuardrail),
}

impl StreamTermination {
    pub(super) fn into_parts(self) -> (Option<LlmCompletionMetadata>, Option<TrippedGuardrail>) {
        match self {
            Self::Completed(metadata) => (Some(*metadata), None),
            Self::GuardrailBlocked(guardrail) => (None, Some(guardrail)),
            Self::Exhausted | Self::PartialSuccess => (None, None),
        }
    }
}

pub(super) fn merge_retry_metadata(
    existing: Option<RetryMetadata>,
    additional: &RetryMetadata,
) -> Option<RetryMetadata> {
    if !additional.had_retries() {
        return existing;
    }

    let mut merged = existing.unwrap_or_default();
    merged.attempts += additional.attempts;
    merged.total_retry_wait += additional.total_retry_wait;
    if additional.last_rate_limit_info.is_some() {
        merged.last_rate_limit_info = additional.last_rate_limit_info.clone();
    }
    Some(merged)
}

/// Returns true when a stream event carries assistant output progress.
pub(super) fn advances_stall_deadline(event: &LlmStreamEvent) -> bool {
    match event {
        LlmStreamEvent::TextDelta(delta) | LlmStreamEvent::ReasoningDelta { delta, .. } => {
            !delta.is_empty()
        }
        LlmStreamEvent::ReasoningItem(item) => {
            item.has_replay_state() || item.display_text().is_some()
        }
        LlmStreamEvent::ToolCalls(calls) => !calls.is_empty(),
        LlmStreamEvent::NativeToolCall(_) => true,
        LlmStreamEvent::ProviderCompactionStarted => true,
        // A hosted call (web search) is progress while the provider runs it.
        LlmStreamEvent::HostedToolCall(_) => true,
        LlmStreamEvent::MessagePhase(_) | LlmStreamEvent::Done(_) | LlmStreamEvent::Error(_) => {
            false
        }
        // `LlmStreamEvent` is `#[non_exhaustive]`: an unrecognized event is not
        // assistant progress, so it must not hold off the stall deadline.
        _ => false,
    }
}

pub(super) fn append_guarded_thinking_delta(
    armed_guardrails: &mut [ArmedGuardrail],
    thinking: &mut String,
    pending_thinking_delta: &mut String,
    delta: &str,
) -> Option<TrippedGuardrail> {
    thinking.push_str(delta);

    if let Some(tripped) = evaluate_guardrails(armed_guardrails, thinking, delta) {
        pending_thinking_delta.clear();
        Some(tripped)
    } else {
        pending_thinking_delta.push_str(delta);
        None
    }
}

/// Inspect readable completed reasoning without feeding a provider's streamed
/// copy through stateful guardrails twice.
pub(super) fn inspect_guarded_reasoning_item(
    armed_guardrails: &mut [ArmedGuardrail],
    inspected_reasoning: &mut String,
    item: &ReasoningContentPart,
) -> Option<TrippedGuardrail> {
    let display_text = item.display_text()?;

    // Anthropic emits the completed signed block after streaming the same text
    // as deltas. Gemini signed thoughts arrive only as completed items.
    if inspected_reasoning.ends_with(&display_text) {
        return None;
    }

    inspected_reasoning.push_str(&display_text);
    evaluate_guardrails(armed_guardrails, inspected_reasoning, &display_text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reasoning_only_attempt_remains_replayable() {
        let mut state = StreamReplayState::for_request(false);
        state.observe(&LlmStreamEvent::ReasoningDelta {
            delta: "analysis".to_string(),
            summary: false,
        });
        state.observe(&LlmStreamEvent::ReasoningItem(
            everruns_contracts::reasoning::ReasoningContentPart::opaque("openai")
                .with_item_id("item")
                .with_encrypted("opaque")
                .with_tokens(1),
        ));

        let stall = LlmStreamError::new("provider stream stall: no tokens for 120s");
        assert!(state.should_retry(&stall, 0, 2));
    }

    #[test]
    fn provider_executed_tools_commit_attempt_before_stream_activity() {
        let state = StreamReplayState::for_request(true);
        let stall = LlmStreamError::new("provider stream stall: no tokens for 120s");

        assert_eq!(state, StreamReplayState::Committed);
        assert!(!state.should_retry(&stall, 0, 2));
    }

    #[test]
    fn answer_text_stays_retryable_until_a_tool_call_commits_it() {
        let stall = LlmStreamError::new("provider stream stall: no tokens for 120s");

        let mut text = StreamReplayState::default();
        text.observe(&LlmStreamEvent::TextDelta("answer".to_string()));
        assert_eq!(text, StreamReplayState::Text);
        assert!(text.should_retry(&stall, 0, 2));
        assert!(!text.should_retry(&stall, 2, 2));
        text.observe(&LlmStreamEvent::ToolCalls(vec![
            crate::engine::tool_types::ToolCall {
                id: "call".to_string(),
                name: "tool".to_string(),
                arguments: serde_json::json!({}),
            },
        ]));
        assert_eq!(text, StreamReplayState::Committed);
        assert!(!text.should_retry(&stall, 0, 2));

        let mut tools = StreamReplayState::default();
        tools.observe(&LlmStreamEvent::ToolCalls(vec![
            crate::engine::tool_types::ToolCall {
                id: "call".to_string(),
                name: "tool".to_string(),
                arguments: serde_json::json!({}),
            },
        ]));
        assert_eq!(tools, StreamReplayState::Committed);
        assert!(!tools.should_retry(&stall, 0, 2));
    }

    #[test]
    fn retry_budget_is_part_of_replay_decision() {
        let stall = LlmStreamError::new("provider stream stall: no tokens for 120s");
        assert!(StreamReplayState::Replayable.should_retry(&stall, 0, 2));
        assert!(!StreamReplayState::Replayable.should_retry(&stall, 2, 2));
    }
}
