//! Pure Gemini request policy, independent of conversation handles.
use everruns_contracts::{LlmCallConfig, Result};
use serde_json::json;

pub(super) fn summary_config(source: &LlmCallConfig, model: &str) -> Result<LlmCallConfig> {
    use crate::gemini::options::{GEMINI_INTERACTIONS_OPTION_KEY, GeminiInteractionOptions};
    let mut summary = source.for_history_summary(model);
    if source.model == model
        && source
            .driver_options
            .contains_key(GEMINI_INTERACTIONS_OPTION_KEY)
    {
        let storage = GeminiInteractionOptions::for_call(source)?;
        // Conversation storage policy is independent of interaction IDs.
        // Select the supported boolean, never other per-call options.
        summary.driver_options.insert(
            GEMINI_INTERACTIONS_OPTION_KEY.into(),
            json!({"store": storage.store}),
        );
    }
    Ok(summary)
}

/// Gemini 4 models share long decode, thinking levels and implicit-only caching.
pub(super) fn is_gemini_4(model: &str) -> bool {
    model
        .rsplit('/')
        .next()
        .is_some_and(|id| id.starts_with("gemini-4-"))
}
