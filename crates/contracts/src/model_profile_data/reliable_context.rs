//! How much context a model uses reliably, from published long-context
//! results. Compaction keeps a session's request under this figure even when
//! the model's window is larger.
//!
//! Decision (2026-12-03): compaction triggers at the lower of a model's
//! reliable context and 85% of its window. Long-context quality now depends on
//! the model more than on window size: in 2026 MRCR runs GPT-5.5 and Opus hold
//! most of their accuracy at 1M while others fall to about a quarter, so a
//! fixed cap would be wrong in both directions. A model listed here has a
//! published curve that bends before its window ends; a model not listed is
//! trusted with its window, as Codex and Claude Code do.

/// A model family and the context it uses reliably, in tokens.
struct ReliableContext {
    /// Lowercase substring of the provider model id.
    family: &'static str,
    tokens: usize,
}

const RELIABLE_CONTEXT: &[ReliableContext] = &[
    // DeepSeek V4 technical report: 8-needle MRCR stays above 0.82 to 256K,
    // then falls to 0.59 at 1M (V4-Pro); Flash without thinking is lower.
    ReliableContext {
        family: "deepseek-v4",
        tokens: 256_000,
    },
];

/// The context `model_id` uses reliably, when published results show it is
/// smaller than the model's window. `None`: trust the window.
pub fn reliable_context_tokens(model_id: &str) -> Option<usize> {
    let model = model_id.to_ascii_lowercase();
    RELIABLE_CONTEXT
        .iter()
        .find(|entry| model.contains(entry.family))
        .map(|entry| entry.tokens)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listed_families_match_any_provider_spelling() {
        assert_eq!(
            reliable_context_tokens("deepseek/deepseek-v4.1-flash"),
            Some(256_000)
        );
        assert_eq!(reliable_context_tokens("DeepSeek-V4-Pro"), Some(256_000));
        assert_eq!(reliable_context_tokens("gpt-6.1-sol"), None);
    }
}
