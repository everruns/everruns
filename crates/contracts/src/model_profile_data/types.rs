// Model-profile types (knowledge/foundations/providers.md), based on the
// models.dev structure. Profile data lives in `crate::model_profile_data::profiles`.

use serde::{Deserialize, Serialize};

#[cfg(feature = "openapi")]
use utoipa::ToSchema;
/// Model-profile parameter for messages-array system roles.
pub const MID_CONVERSATION_SYSTEM_PARAMETER: &str = "mid_conversation_system";

/// Model-profile parameter for message expiry.
pub const CLEAR_AT_PARAMETER: &str = "clear_at";

/// Model-profile parameter for tool changes sent inside the conversation
/// (`tool_addition` by full definition), so the request's `tools` stay fixed.
/// Set only after a live round trip showed the cache surviving a change.
pub const INLINE_TOOL_CHANGES_PARAMETER: &str = "inline_tool_changes";

/// Model-profile parameter for models that keep the cache when tools are
/// added inside the conversation but not when a definition is replaced (a
/// deferred stub becoming its schema). Requests with a replacement fall back
/// to sending the tools wanted now. Set only after a live round trip.
pub const INLINE_TOOL_ADDITIONS_PARAMETER: &str = "inline_tool_additions";

/// A typed service a provider driver can offer.
///
/// Drivers declare supported services in code; catalog models persist their
/// selected service. One provider account composes typed chat, decision and
/// embedding drivers over shared authentication.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum ServiceKind {
    /// Chat completion (`ChatDriver`).
    #[default]
    Chat,
    /// Typed decisions over application state.
    Decisions,
    /// Typed extraction of values from documents.
    Extractions,
    /// Text embeddings.
    Embeddings,
    /// Realtime voice sessions (server-side adapter using provider credentials).
    Realtime,
    /// Image generation.
    Images,
    /// Search-result reranking.
    Rerank,
}

impl std::fmt::Display for ServiceKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let s = match self {
            ServiceKind::Chat => "chat",
            ServiceKind::Decisions => "decisions",
            ServiceKind::Extractions => "extractions",
            ServiceKind::Embeddings => "embeddings",
            ServiceKind::Realtime => "realtime",
            ServiceKind::Images => "images",
            ServiceKind::Rerank => "rerank",
        };
        f.write_str(s)
    }
}

/// Cost information for the model (per million tokens)
// Rationale for `#[non_exhaustive]`: pricing dimensions keep arriving
// (`cache_read`, `cache_write`, `cost_tiers` were each added after the fact),
// and a new one must not break every downstream consumer. Construct with
// `ModelCost::new` and assign the optional fields.
//
// Deliberately a plain comment, not rustdoc: utoipa copies the doc comment
// into this schema's `description` in `docs/api/openapi.json`, and internal
// versioning rationale does not belong in the public API spec.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(ToSchema))]
#[non_exhaustive]
pub struct ModelCost {
    /// Input cost per million tokens (USD)
    pub input: f64,
    /// Output cost per million tokens (USD)
    pub output: f64,
    /// Cached read cost per million tokens (USD), if supported
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_read: Option<f64>,
    /// Cache write cost per million tokens (USD); absent falls back to input.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_write: Option<f64>,
    /// Tiered pricing that applies when prompt tokens exceed context thresholds.
    /// When present, the highest matching tier replaces the base rates for the
    /// whole request.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cost_tiers: Vec<CostTier>,
}

impl ModelCost {
    /// Base per-million-token rates, with every optional dimension unset.
    pub fn new(input: f64, output: f64) -> Self {
        Self {
            input,
            output,
            cache_read: None,
            cache_write: None,
            cost_tiers: Vec::new(),
        }
    }
}

/// A pricing tier that activates above a context token threshold.
/// For example, OpenAI charges higher rates for prompts exceeding 200K tokens.
// `#[non_exhaustive]` for the same reason as `ModelCost` above, and a plain
// comment for the same reason; construct with `CostTier::new`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(ToSchema))]
#[non_exhaustive]
pub struct CostTier {
    /// Context token threshold above which this tier applies
    pub above_tokens: i32,
    /// Input cost per million tokens (USD) for this tier
    pub input: f64,
    /// Output cost per million tokens (USD) for this tier
    pub output: f64,
    /// Cached read cost per million tokens (USD) for this tier, if supported
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_read: Option<f64>,
    /// Cache write cost per million tokens (USD); absent falls back to input.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_write: Option<f64>,
}

impl CostTier {
    /// Tier rates that replace the base rates above `above_tokens`.
    pub fn new(above_tokens: i32, input: f64, output: f64) -> Self {
        Self {
            above_tokens,
            input,
            output,
            cache_read: None,
            cache_write: None,
        }
    }
}

/// Token limits for the model
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(ToSchema))]
pub struct ModelLimits {
    /// Maximum context window size in tokens
    pub context: i32,
    /// Maximum input tokens (if different from context - output)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input: Option<i32>,
    /// Maximum output tokens
    pub output: i32,
    /// Maximum images or PDF pages per request
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub max_media: Option<i32>,
}

/// Modality type (text, image, audio, video)
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "openapi", derive(ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum Modality {
    Text,
    Image,
    Audio,
    Video,
    Pdf,
}

/// Model modalities for input and output
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(ToSchema))]
pub struct ModelModalities {
    /// Supported input modalities
    pub input: Vec<Modality>,
    /// Supported output modalities
    pub output: Vec<Modality>,
}

/// Reasoning effort level for models that support it
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "openapi", derive(ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum ReasoningEffort {
    /// Explicitly no reasoning. Distinct from an unset effort: the caller asked
    /// for the model's non-reasoning behavior, so drivers omit the reasoning
    /// request fields entirely rather than sending a provider default.
    None,
    Minimal,
    Low,
    Medium,
    High,
    Xhigh,
    /// Highest tier, above `Xhigh`. First offered by GPT-6 Astra
    /// (`reasoning.effort` accepts `max` there in addition to `xhigh`).
    Max,
}

impl ReasoningEffort {
    /// Wire value. Matches the serde representation and what providers accept.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Minimal => "minimal",
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::Xhigh => "xhigh",
            Self::Max => "max",
        }
    }

    /// Parse a wire value. Returns `None` for anything unrecognized so callers
    /// can decide whether to reject or ignore.
    pub fn parse(value: &str) -> Option<Self> {
        match value.to_ascii_lowercase().as_str() {
            "none" => Some(Self::None),
            "minimal" => Some(Self::Minimal),
            "low" => Some(Self::Low),
            "medium" => Some(Self::Medium),
            "high" => Some(Self::High),
            "xhigh" => Some(Self::Xhigh),
            "max" => Some(Self::Max),
            _ => None,
        }
    }

    /// Whether this effort asks the model to reason at all.
    pub fn requests_reasoning(&self) -> bool {
        !matches!(self, Self::None)
    }
}

impl std::fmt::Display for ReasoningEffort {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Named reasoning effort value for UI display
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(ToSchema))]
pub struct ReasoningEffortValue {
    /// The API value (e.g., "low", "medium")
    pub value: ReasoningEffort,
    /// Display name (e.g., "Low", "Medium")
    pub name: String,
}

/// Reasoning effort configuration for a model
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(ToSchema))]
pub struct ReasoningEffortConfig {
    /// Available reasoning effort values for this model
    pub values: Vec<ReasoningEffortValue>,
    /// Default reasoning effort for this model
    pub default: ReasoningEffort,
}

/// Speed level for models that expose a latency/price service tier.
/// Wire values map 1:1 to the OpenAI `service_tier` request parameter:
/// `flex` (slower, cheaper), `default` (standard), `priority` (faster,
/// premium), `fast` (OpenAI's current name for `priority`; the API accepts
/// both), and `ultrafast` (premium speed tier, model-gated). `auto` is
/// deliberately not offered — omitting the field preserves the provider's
/// default routing.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "openapi", derive(ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum Speed {
    Flex,
    Default,
    Priority,
    Fast,
    Ultrafast,
}

impl Speed {
    /// The `service_tier` wire value.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Flex => "flex",
            Self::Default => "default",
            Self::Priority => "priority",
            Self::Fast => "fast",
            Self::Ultrafast => "ultrafast",
        }
    }

    /// Whether a `service_tier` wire value selects this speed. OpenAI treats
    /// `fast` and `priority` as the same tier (older models echo `priority`
    /// for a `fast` request), so each matches the other.
    pub fn matches_tier(&self, tier: &str) -> bool {
        match self {
            Self::Priority | Self::Fast => matches!(tier, "priority" | "fast"),
            other => other.as_str() == tier,
        }
    }
}

/// Named speed value for UI display
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(ToSchema))]
pub struct SpeedValue {
    /// The API value (e.g., "flex", "priority")
    pub value: Speed,
    /// Display name (e.g., "Flex", "Fast")
    pub name: String,
    /// Price of this tier relative to the standard rate (e.g. `2.0` for Fast,
    /// `0.5` for Flex), applied to every token bucket. `None` when the tier's
    /// rate is not recorded; cost estimates then use the standard rate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_multiplier: Option<f64>,
}

/// Speed configuration for a model
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(ToSchema))]
pub struct SpeedConfig {
    /// Available speed values for this model
    pub values: Vec<SpeedValue>,
    /// Default speed for this model
    pub default: Speed,
}

/// Verbosity level for models that support output-length control.
/// Wire values map 1:1 to the OpenAI `verbosity` request parameter:
/// `low` (terse), `medium` (balanced, provider default), `high`
/// (comprehensive). Independent of `ReasoningEffort`, which tunes the
/// amount of reasoning rather than the length of the final answer.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "openapi", derive(ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum Verbosity {
    Low,
    Medium,
    High,
}

/// Named verbosity value for UI display
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(ToSchema))]
pub struct VerbosityValue {
    /// The API value (e.g., "low", "high")
    pub value: Verbosity,
    /// Display name (e.g., "Low", "High")
    pub name: String,
}

/// Verbosity configuration for a model
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(ToSchema))]
pub struct VerbosityConfig {
    /// Available verbosity values for this model
    pub values: Vec<VerbosityValue>,
    /// Default verbosity for this model
    pub default: Verbosity,
}

/// Vendor / brand that authored a model. Independent of the provider type
/// that serves it (the same model may be offered by several providers or
/// gateways). Primarily drives UI iconography.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(ToSchema))]
#[serde(rename_all = "lowercase")]
pub enum ModelVendor {
    Amazon,
    OpenAi,
    Anthropic,
    Google,
    Nvidia,
    Qwen,
    Microsoft,
    Meta,
    MiniMax,
    Mistral,
    Moonshot,
    TypeSafe,
    XAi,
    LlmSim,
}

impl ModelVendor {
    /// Stable lowercase slug, the first segment of a model-profile key
    /// (`"{vendor}/{canonical_id}"`). Matches the
    /// serde `lowercase` representation.
    pub fn slug(&self) -> &'static str {
        match self {
            ModelVendor::Amazon => "amazon",
            ModelVendor::OpenAi => "openai",
            ModelVendor::Anthropic => "anthropic",
            ModelVendor::Google => "google",
            ModelVendor::Nvidia => "nvidia",
            ModelVendor::Qwen => "qwen",
            ModelVendor::Microsoft => "microsoft",
            ModelVendor::Meta => "meta",
            ModelVendor::MiniMax => "minimax",
            ModelVendor::Mistral => "mistral",
            ModelVendor::Moonshot => "moonshot",
            ModelVendor::TypeSafe => "typesafe",
            ModelVendor::XAi => "xai",
            ModelVendor::LlmSim => "llmsim",
        }
    }
}

/// Typed decision semantics and serving-independent limits.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(ToSchema))]
pub struct DecisionModelProfile {
    /// Native primitive names supported by this profile (noul, choice or score).
    pub primitives: Vec<String>,
    /// Whether returned probabilities are calibrated native decision measurements.
    pub calibrated: bool,
    /// Maximum options in one choice question, when known.
    pub max_choice_options: Option<usize>,
    /// Maximum levels in one score question, when known.
    pub max_score_levels: Option<usize>,
    /// Maximum token count for the evaluated state, when known.
    pub state_tokens: Option<usize>,
    /// Maximum token count for the complete request, when known.
    pub request_tokens: Option<usize>,
}

/// What an image model can make, so tools and pickers read it instead of
/// hard-coding model ids.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(ToSchema))]
pub struct ImageModelProfile {
    /// Output formats: `png`, `jpeg`, `webp`, `gif` (animated), `svg`.
    pub formats: Vec<String>,
    /// Accepted `quality` values, `auto` included when supported.
    pub qualities: Vec<String>,
    /// Recommended sizes, `auto` included when supported.
    pub sizes: Vec<String>,
    /// Whether the model edits existing images.
    pub edits: bool,
    /// Whether edits accept a `markup` layer (drawn comments on a transparent PNG).
    pub markup: bool,
    /// Whether the model takes `complexity` (`low`, `medium`, `high`).
    pub complexity: bool,
    /// Most images one request returns.
    pub max_count: u8,
    /// Animated GIF limits, present when `formats` lists `gif`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gif: Option<GifLimits>,
}

impl ImageModelProfile {
    /// Whether the model produces `format`.
    pub fn supports_format(&self, format: &str) -> bool {
        self.formats
            .iter()
            .any(|value| value.eq_ignore_ascii_case(format))
    }
}

/// Animated GIF request limits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(ToSchema))]
pub struct GifLimits {
    /// Fewest frames per animation.
    pub min_frames: u8,
    /// Most frames per animation.
    pub max_frames: u8,
    /// Frames used when the request does not say.
    pub default_frames: u8,
    /// Shortest frame duration in milliseconds.
    pub min_frame_ms: u16,
    /// Longest frame duration in milliseconds.
    pub max_frame_ms: u16,
    /// Frame duration used when the request does not say.
    pub default_frame_ms: u16,
}

/// A vendor's announced retirement of a model that still works today.
///
/// Profiles keep a deprecated model so existing agents keep running and people can see
/// the date coming; once the vendor stops serving it, the profile is dropped from the
/// registry (see [`ModelProfile`]). Discovery fills this from the vendor's own catalog
/// where one says so (OpenRouter `expiration_date`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(ToSchema))]
pub struct ModelDeprecation {
    /// Date the vendor stops serving the model (YYYY-MM-DD), when announced.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retires_on: Option<String>,
    /// Model id the vendor recommends moving to, when it names one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replacement: Option<String>,
}

impl ModelDeprecation {
    /// A retirement on `date`. Accepts a bare date or an RFC 3339 timestamp and keeps
    /// the date part; returns `None` for a blank value.
    pub fn retiring_on(date: &str) -> Option<Self> {
        let date = date.trim();
        if date.is_empty() {
            return None;
        }
        let day = date.split(['T', ' ']).next().unwrap_or(date);
        Some(Self {
            retires_on: Some(day.to_string()),
            replacement: None,
        })
    }

    /// Name the recommended replacement model.
    pub fn with_replacement(mut self, model_id: impl Into<String>) -> Self {
        self.replacement = Some(model_id.into());
        self
    }
}

/// LLM Model Profile describing model capabilities
/// Based on models.dev structure (<https://models.dev/api.json>)
///
/// The registry of profiles lives in `crate::model_profile_data::profiles`. A model the
/// vendor has scheduled for retirement stays with [`ModelProfile::deprecation`] set; it is
/// dropped from the registry once the vendor sunsets it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(ToSchema))]
pub struct ModelProfile {
    /// Display name of the model
    pub name: String,
    /// Model family (e.g., "gpt-5.6-sol", "claude-sonnet-5")
    pub family: String,
    /// Short human-readable description of the model's strengths and intended use
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Release date (YYYY-MM-DD format)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub release_date: Option<String>,
    /// Last updated date (YYYY-MM-DD format)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_updated: Option<String>,
    /// Whether the model supports file/image attachments
    pub attachment: bool,
    /// Whether the model has reasoning/chain-of-thought capabilities
    pub reasoning: bool,
    /// Whether temperature control is supported
    pub temperature: bool,
    /// Knowledge cutoff date (YYYY-MM-DD format)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub knowledge: Option<String>,
    /// Whether the model supports tool/function calling
    pub tool_call: bool,
    /// Whether the model supports structured output (JSON mode)
    pub structured_output: bool,
    /// Whether the model has open weights
    pub open_weights: bool,
    /// Cost per million tokens
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cost: Option<ModelCost>,
    /// Token limits
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limits: Option<ModelLimits>,
    /// Supported modalities
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modalities: Option<ModelModalities>,
    /// Reasoning effort configuration (for reasoning models)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<ReasoningEffortConfig>,
    /// Speed (service tier) configuration, for models served with
    /// selectable latency/price tiers (OpenAI `service_tier`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speed: Option<SpeedConfig>,
    /// Verbosity configuration, for models that expose output-length
    /// control (OpenAI `verbosity`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verbosity: Option<VerbosityConfig>,
    /// Whether the model supports tool_search (deferred tool loading).
    /// When true, the driver can use namespaces and defer_loading to reduce
    /// token usage for large tool sets. Currently supported by GPT-5.4 and newer.
    #[serde(default)]
    pub tool_search: bool,
    /// Provider-advertised request parameters supported by this model.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub supported_parameters: Vec<String>,
    /// Whether the model supports native execution phases ("commentary" / "final_answer").
    /// When true, the driver sends the `phase` field on assistant messages in the wire format.
    /// Currently supported by GPT-5.4 and newer via OpenAI Responses API.
    #[serde(default)]
    pub supports_phases: bool,
    /// Whether the direct provider API supports threshold server-side compaction.
    ///
    /// This is an explicit rollout control. Unknown models and provider
    /// surfaces that do not opt in remain disabled.
    #[serde(default)]
    pub supports_server_compaction: bool,
    /// The vendor's model card or system card for this model: capabilities,
    /// evaluations, safety testing and known limits, in the vendor's words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_card_url: Option<String>,
    /// Typed semantics when this profile describes a decision model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decisions: Option<DecisionModelProfile>,
    /// What the model makes when this profile describes an image model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub images: Option<ImageModelProfile>,
    /// Set when the vendor has announced the model's retirement.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deprecation: Option<ModelDeprecation>,
}

impl ModelProfile {
    /// Whether the vendor has announced this model's retirement.
    pub fn is_deprecated(&self) -> bool {
        self.deprecation.is_some()
    }

    /// Whether this profile advertises a provider request parameter.
    pub fn supports_parameter(&self, parameter: &str) -> bool {
        self.supported_parameters
            .iter()
            .any(|value| value == parameter)
    }
}

impl ModelProfile {
    /// Minimal metadata for a declared service with otherwise unknown capabilities.
    pub fn minimal(name: impl Into<String>) -> Self {
        let name = name.into();
        Self {
            name: name.clone(),
            family: name.clone(),
            description: None,
            release_date: None,
            last_updated: None,
            attachment: false,
            reasoning: false,
            temperature: false,
            knowledge: None,
            tool_call: false,
            structured_output: false,
            open_weights: false,
            cost: None,
            limits: None,
            modalities: None,
            reasoning_effort: None,
            speed: None,
            verbosity: None,
            tool_search: false,
            supported_parameters: Vec::new(),
            supports_phases: false,
            supports_server_compaction: false,
            model_card_url: None,
            decisions: None,
            images: None,
            deprecation: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deprecation_keeps_the_date_part_and_rejects_blank_values() {
        let from_timestamp = ModelDeprecation::retiring_on("2026-11-30T17:00:00Z").unwrap();
        assert_eq!(from_timestamp.retires_on.as_deref(), Some("2026-11-30"));
        assert_eq!(
            ModelDeprecation::retiring_on(" 2026-12-11 ")
                .unwrap()
                .retires_on
                .as_deref(),
            Some("2026-12-11")
        );
        assert_eq!(ModelDeprecation::retiring_on("   "), None);

        let with_replacement = from_timestamp.with_replacement("claude-sonnet-5-5");
        assert_eq!(
            serde_json::to_value(&with_replacement).unwrap(),
            serde_json::json!({"retires_on": "2026-11-30", "replacement": "claude-sonnet-5-5"})
        );
    }

    #[test]
    fn profile_without_deprecation_omits_the_field() {
        let profile = ModelProfile::minimal("m");
        assert!(!profile.is_deprecated());
        let json = serde_json::to_value(&profile).unwrap();
        assert!(!json.as_object().unwrap().contains_key("deprecation"));
        let back: ModelProfile = serde_json::from_value(json).unwrap();
        assert_eq!(back.deprecation, None);
    }

    #[test]
    fn test_model_limits_input_omitted_when_none() {
        let limits = ModelLimits {
            context: 200_000,
            input: None,
            output: 64_000,
            max_media: None,
        };
        let json = serde_json::to_value(&limits).unwrap();
        assert!(!json.as_object().unwrap().contains_key("input"));
    }

    #[test]
    fn test_model_limits_deserialize_without_input() {
        let json = r#"{"context": 200000, "output": 64000}"#;
        let limits: ModelLimits = serde_json::from_str(json).unwrap();
        assert_eq!(limits.context, 200_000);
        assert!(limits.input.is_none());
        assert_eq!(limits.output, 64_000);
    }
}
