//! Curated Framework configuration values for portable capabilities.

use everruns_contracts::{CapabilityRef, CapabilitySpec, IntoCapability};

/// Strategy used when a conversation outgrows the model context.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum CompactionStrategy {
    /// Cascade through masking, provider-native compaction, and summarization.
    #[default]
    Auto,
    /// Use the provider's native compaction operation.
    Native,
    /// Replace older tool outputs with compact summaries.
    ObservationMasking,
    /// Ask the configured model to summarize older turns.
    Summarization,
}

impl CompactionStrategy {
    fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Native => "native",
            Self::ObservationMasking => "observation_masking",
            Self::Summarization => "summarization",
        }
    }
}

/// Application-facing context-compaction policy.
///
/// The default proactively compacts at 85% of the model's context budget and
/// lets the runtime select the best available strategy. Durable checkpoint
/// storage remains a host concern. This is the canonical `CompactionConfig`
/// exported from `everruns_core::builtins` and `everruns`; the expanded runtime
/// representation is named `RuntimeCompactionConfig`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CompactionConfig {
    strategy: CompactionStrategy,
    proactive: bool,
    budget_percent: f32,
    /// `None`: the runtime picks a budget from the model (see
    /// `compaction_status::model_working_budget`).
    context_budget_tokens: Option<usize>,
}

impl CompactionConfig {
    /// Start with the safe automatic policy.
    pub fn new() -> Self {
        Self::default()
    }

    /// Choose the compaction strategy.
    pub fn strategy(mut self, strategy: CompactionStrategy) -> Self {
        self.strategy = strategy;
        self
    }

    /// Enable or disable compaction before a provider rejects an oversized request.
    pub fn proactive(mut self, enabled: bool) -> Self {
        self.proactive = enabled;
        self
    }

    /// Set the working history target independently of the provider's hard window.
    pub fn context_budget_tokens(mut self, tokens: usize) -> Self {
        self.context_budget_tokens = Some(tokens);
        self
    }

    /// Set the proactive trigger as a fraction of the model context budget.
    ///
    /// The capability validator accepts values from 0.1 through 1.0.
    pub fn budget_percent(mut self, budget_percent: f32) -> Self {
        self.budget_percent = budget_percent;
        self
    }
}

impl Default for CompactionConfig {
    fn default() -> Self {
        Self {
            strategy: CompactionStrategy::Auto,
            proactive: true,
            budget_percent: 0.85,
            context_budget_tokens: None,
        }
    }
}

impl IntoCapability for CompactionConfig {
    fn into_capability(self) -> CapabilitySpec {
        let mut config = serde_json::json!({
            "strategy": self.strategy.as_str(),
            "proactive": self.proactive,
            "budget_percent": self.budget_percent,
        });
        if let Some(tokens) = self.context_budget_tokens {
            config["context_budget_tokens"] = serde_json::json!(tokens);
        }
        CapabilityRef::new(super::COMPACTION_CAPABILITY_ID)
            .config(config)
            .into()
    }
}

/// Model-adaptive deferred tool-loading configuration.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ToolSearch {
    threshold: Option<usize>,
    never_defer: Vec<String>,
}

impl ToolSearch {
    /// Select hosted tool search when the model supports it and the generic
    /// client-side implementation otherwise.
    pub fn automatic() -> Self {
        Self::default()
    }

    /// Override the minimum total tool count at which schemas are deferred.
    pub fn threshold(mut self, threshold: usize) -> Self {
        self.threshold = Some(threshold);
        self
    }

    /// Keep these tools' full schemas visible under the generic fallback.
    pub fn never_defer<I, S>(mut self, names: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.never_defer.extend(names.into_iter().map(Into::into));
        self
    }
}

impl IntoCapability for ToolSearch {
    fn into_capability(self) -> CapabilitySpec {
        let mut config = serde_json::Map::new();
        if let Some(threshold) = self.threshold {
            config.insert("threshold".to_string(), threshold.into());
        }
        if !self.never_defer.is_empty() {
            config.insert("never_defer".to_string(), self.never_defer.into());
        }
        CapabilityRef::new(super::AUTO_TOOL_SEARCH_CAPABILITY_ID)
            .config(serde_json::Value::Object(config))
            .into()
    }
}
