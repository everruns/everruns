use crate::engine::capabilities::CapabilityRegistry;
use crate::engine::error::AgentLoopError;
use crate::engine::message::{RuntimeMessage, RuntimeMessageRole};
use crate::engine::{ErrorDisclosure, user_facing_error_codes};
use everruns_contracts::error_causes::WithCauses as _;

use super::ExecutionContext;

const ERROR_PLACEHOLDER_MESSAGES: &[&str] = &[
    "I encountered an error while processing your request. Please try again later.",
    "The AI provider is experiencing issues. Please try again shortly.",
    "Rate limited by the AI provider. Please wait a moment.",
    "The conversation has become too long for the model to process. Please start a new session or reduce the context size.",
    "The AI provider is not set up correctly. Ask an administrator to check the provider in Models.",
    // Older sessions carry the previous wording in their history.
    "There is a misconfiguration with the AI provider. Please contact support.",
    "No model is configured for this chat. Choose a model or configure a default model, then try again.",
    "The AI provider account is out of credits or quota. Add credits or raise the provider account limits to continue.",
];

/// Errors the reason step returns to the turn driver instead of reporting
/// them as the model's failure (an error message and a failed turn):
///
/// - the session was deleted mid-call (EVE-1235): there is nothing to report
///   to;
/// - a control-plane read or write failed and a retry can clear it (chaos
///   harness: a pool timeout loading the compaction checkpoint failed the turn
///   as "LLM call failed" for good). The model never failed: the turn driver
///   retries the turn (the actor's lease expires and the next holder resumes
///   from the log). A store error that names missing data is permanent and
///   is still reported.
pub(super) fn returned_to_turn_driver(error: &AgentLoopError, context: &ExecutionContext) -> bool {
    match error {
        AgentLoopError::SessionNotFound(_) => true,
        AgentLoopError::MessageStore(_) | AgentLoopError::EventEmission(_)
            if !error.is_non_retryable() =>
        {
            tracing::warn!(
                session_id = %context.session_id,
                turn_id = %context.turn_id,
                error = %error.with_causes(),
                "ReasonAtom: control-plane failure; the turn will be retried"
            );
            true
        }
        _ => false,
    }
}

pub(super) fn is_error_placeholder_message(msg: &RuntimeMessage) -> bool {
    if msg.role != RuntimeMessageRole::Agent {
        return false;
    }
    // Must have no tool calls (pure text-only error message)
    if msg.has_tool_calls() {
        return false;
    }
    if let Some(metadata) = &msg.metadata
        && let Some(serde_json::Value::String(code)) = metadata.get("error_code")
    {
        return matches!(
            code.as_str(),
            user_facing_error_codes::BUDGET_EXHAUSTED
                | user_facing_error_codes::BUDGET_PAUSED
                | user_facing_error_codes::MODEL_UNAVAILABLE
                | user_facing_error_codes::MODEL_NOT_CONFIGURED
                | user_facing_error_codes::REQUEST_TOO_LARGE
                | user_facing_error_codes::PROVIDER_RATE_LIMITED
                | user_facing_error_codes::PROVIDER_USAGE_LIMIT_REACHED
                | user_facing_error_codes::PROVIDER_MISCONFIGURED
                | user_facing_error_codes::PROVIDER_QUOTA_EXHAUSTED
                | user_facing_error_codes::PROVIDER_UNAVAILABLE
                | user_facing_error_codes::PROVIDER_SESSION_UNAVAILABLE
                | user_facing_error_codes::DEPENDENCY_UNAVAILABLE
                | user_facing_error_codes::STORAGE_UNAVAILABLE
                | user_facing_error_codes::PROVIDER_REQUEST_REJECTED
                | user_facing_error_codes::PROVIDER_RESPONSE_INVALID
                | user_facing_error_codes::PROCESSING_ERROR
        );
    }
    let text = msg.text().unwrap_or("");
    ERROR_PLACEHOLDER_MESSAGES.contains(&text) || is_dynamic_error_placeholder(text)
}

/// Per-message error-disclosure override from the most recent user message's
/// controls (mirrors how reasoning effort is resolved). The value is clamped
/// against the capability-configured ceiling in `resolve_error_disclosure`.
pub(super) fn error_disclosure_override(messages: &[RuntimeMessage]) -> Option<String> {
    messages
        .iter()
        .rev()
        .find(|m| m.role == RuntimeMessageRole::User)?
        .controls
        .as_ref()?
        .error_disclosure
        .clone()
}

/// How much of an error the turn `assembled` belongs to may show.
#[cfg(feature = "turn-loop")]
pub(crate) fn turn_error_disclosure(
    registry: &CapabilityRegistry,
    assembled: &crate::runtime_context::AssembledTurnContext,
) -> ErrorDisclosure {
    resolve_error_disclosure(
        registry,
        &assembled.resolved_capability_configs,
        error_disclosure_override(&assembled.messages).as_deref(),
    )
}

/// Resolve the message-requested disclosure against the ceiling contributed
/// by the active capability set. The engine consumes the contribution through
/// the neutral `Capability` contract and does not know the implementation ID.
pub(super) fn resolve_error_disclosure(
    registry: &CapabilityRegistry,
    configs: &[crate::engine::CapabilityRef],
    requested: Option<&str>,
) -> ErrorDisclosure {
    let ceiling = configs
        .iter()
        .find_map(|config| {
            registry
                .get(config.capability_id())?
                .error_disclosure(config.config_value())
        })
        .unwrap_or_default();

    // THREAT[TM-LLM-024]: client controls may narrow disclosure but never
    // widen it beyond the operator-selected capability ceiling.
    requested
        .and_then(ErrorDisclosure::parse)
        .map_or(ceiling, |requested| requested.min(ceiling))
}

pub(super) fn filter_response_text(
    registry: &CapabilityRegistry,
    configs: &[crate::engine::CapabilityRef],
    mut text: String,
) -> String {
    for config in configs {
        if let Some(capability) = registry.get(config.capability_id()) {
            text = capability.filter_response_text(text, config.config_value());
        }
    }
    text
}

/// Curated reasoning summary for `reason.item`, after capability-owned response
/// filters (e.g. stripping echoed `[time …]` / `<facts>` / degenerate time
/// lines). Plain chain-of-thought text is never published here.
pub(super) fn filtered_reasoning_summary(
    item: &everruns_contracts::reasoning::ReasoningContentPart,
    registry: &CapabilityRegistry,
    configs: &[crate::engine::CapabilityRef],
) -> Vec<String> {
    item.display_text()
        .filter(|_| {
            !matches!(
                item.text,
                Some(everruns_contracts::reasoning::ReasoningText::Plain { .. })
            )
        })
        .map(|text| filter_response_text(registry, configs, text))
        .filter(|text| !text.trim().is_empty())
        .into_iter()
        .collect()
}

fn is_dynamic_error_placeholder(text: &str) -> bool {
    // Usage policy wording first; the "Budget ..." forms are what older
    // histories carry.
    (text.starts_with("Usage limit reached.") && text.ends_with("raise its limit to continue."))
        || (text.starts_with("Usage policy asks before continuing")
            && text.ends_with("Continue this turn or raise the limit."))
        || (text.starts_with("Budget exhausted.")
            && text.ends_with("Increase the budget to continue."))
        || (text.starts_with("Budget paused.")
            && text.ends_with("Increase or resume the budget to continue."))
        || (text.starts_with("Budget paused with ")
            && text.ends_with("Increase or resume the budget to continue."))
        || (text.starts_with("Soft limit reached.") && text.ends_with("soft limit."))
        || (text.starts_with("The model `") && text.ends_with("Please select a different model."))
}

// Moved out of `reason.rs` (size ratchet).
impl super::ReasonAtom {
    /// Collect the [`LlmErrorHook`]s contributed by the active capabilities,
    /// paired with each capability's per-agent config. Hooks are invoked
    /// generically on the terminal-error path; the reason atom has no knowledge
    /// of any specific capability's behavior. Capabilities that contribute no
    /// hook — the common case — are skipped. The platform's own
    /// rate-limit retry hook is always appended: it needs no configuration.
    pub(super) fn collect_llm_error_hooks(
        &self,
        resolved_capability_configs: &[crate::engine::CapabilityRef],
    ) -> Vec<(
        std::sync::Arc<dyn crate::engine::llm_error_hook::LlmErrorHook>,
        serde_json::Value,
    )> {
        resolved_capability_configs
            .iter()
            .filter_map(|cfg| {
                let cap = self.capability_registry.get(cfg.capability_id())?;
                let hook = cap.llm_error_hook()?;
                Some((hook, cfg.config_value().clone()))
            })
            .chain(std::iter::once((
                std::sync::Arc::new(crate::engine::rate_limit_auto_retry::RateLimitAutoRetryHook)
                    as std::sync::Arc<dyn crate::engine::llm_error_hook::LlmErrorHook>,
                serde_json::Value::Null,
            )))
            .collect()
    }
}
