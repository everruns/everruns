//! Models API discovery, including async-tool capability metadata.
use super::*;

// ============================================================================
// Models API Types
// ============================================================================

/// Response from Anthropic's /v1/models endpoint
#[derive(Debug, Deserialize)]
pub(super) struct AnthropicModelsResponse {
    pub(super) data: Vec<AnthropicModelInfo>,
}

/// Individual model info from Anthropic's models API
///
/// Includes structured capabilities and token limits returned by the
/// `/v1/models` endpoint, used to build `ModelProfile` at discovery time.
#[derive(Debug, Deserialize)]
pub(super) struct AnthropicModelInfo {
    /// Model identifier (e.g., "claude-opus-4-5-20251101")
    pub(super) id: String,
    /// Human-readable display name (e.g., "Claude Opus 4.5")
    pub(super) display_name: String,
    /// ISO 8601 timestamp when the model was created
    #[serde(default)]
    pub(super) created_at: Option<String>,
    /// Maximum input context window size in tokens
    #[serde(default)]
    pub(super) max_input_tokens: Option<u32>,
    /// Maximum output tokens
    #[serde(default)]
    pub(super) max_tokens: Option<u32>,
    /// Model capabilities
    #[serde(default)]
    pub(super) capabilities: Option<AnthropicModelCapabilities>,
}

/// Capability support flag from Anthropic's models API
#[derive(Debug, Deserialize, Default)]
pub(super) struct CapabilitySupport {
    #[serde(default)]
    pub(super) supported: bool,
}

/// Effort capability with per-level support
#[derive(Debug, Deserialize, Default)]
pub(super) struct EffortCapability {
    #[serde(default)]
    pub(super) supported: bool,
    #[serde(default)]
    pub(super) low: Option<CapabilitySupport>,
    #[serde(default)]
    pub(super) medium: Option<CapabilitySupport>,
    #[serde(default)]
    pub(super) high: Option<CapabilitySupport>,
    #[serde(default)]
    pub(super) max: Option<CapabilitySupport>,
}

/// Thinking capability with type configurations
#[derive(Debug, Deserialize, Default)]
pub(super) struct ThinkingCapability {
    #[serde(default)]
    pub(super) supported: bool,
    #[serde(default)]
    pub(super) types: Option<ThinkingTypes>,
}

/// Supported thinking type configurations
#[derive(Debug, Deserialize, Default)]
#[allow(dead_code)] // Fields deserialized from API; stored as metadata
pub(super) struct ThinkingTypes {
    #[serde(default)]
    pub(super) enabled: Option<CapabilitySupport>,
    #[serde(default)]
    pub(super) adaptive: Option<CapabilitySupport>,
}

/// Model capabilities from Anthropic's models API
#[derive(Debug, Deserialize, Default)]
#[allow(dead_code)] // Fields deserialized from API; not all used yet but stored as metadata
pub(super) struct AnthropicModelCapabilities {
    #[serde(default)]
    pub(super) async_tools: Option<CapabilitySupport>,
    #[serde(default)]
    pub(super) image_input: Option<CapabilitySupport>,
    #[serde(default)]
    pub(super) pdf_input: Option<CapabilitySupport>,
    #[serde(default)]
    pub(super) structured_outputs: Option<CapabilitySupport>,
    #[serde(default)]
    pub(super) thinking: Option<ThinkingCapability>,
    #[serde(default)]
    pub(super) effort: Option<EffortCapability>,
    #[serde(default)]
    pub(super) citations: Option<CapabilitySupport>,
    #[serde(default)]
    pub(super) code_execution: Option<CapabilitySupport>,
    #[serde(default)]
    pub(super) batch: Option<CapabilitySupport>,
}

/// Normalize Anthropic model ID to a family base name by stripping trailing
/// date suffix (e.g., "claude-opus-4-5-20251101" -> "claude-opus-4-5").
pub(crate) fn normalize_anthropic_id(model_id: &str) -> &str {
    // Anthropic date suffixes are always -YYYYMMDD (8 digits after a dash)
    if let Some((base, suffix)) = model_id.rsplit_once('-')
        && !base.is_empty()
        && suffix.len() == 8
        && suffix.bytes().all(|b| b.is_ascii_digit())
    {
        return base;
    }
    model_id
}

impl AnthropicModelInfo {
    /// Build an `ModelProfile` from the API-provided metadata.
    ///
    /// This profile contains limits and capability flags discovered from the API.
    /// Cost data is NOT available from the API and remains in hardcoded profiles.
    pub(super) fn to_discovered_profile(&self) -> everruns_contracts::model::ModelProfile {
        use everruns_contracts::model::*;

        let caps = self.capabilities.as_ref();

        // Build token limits from API fields
        let limits = match (self.max_input_tokens, self.max_tokens) {
            (Some(input), Some(output)) => Some(ModelLimits {
                context: i32::try_from(input).unwrap_or(i32::MAX),
                input: None,
                output: i32::try_from(output).unwrap_or(i32::MAX),
                max_media: None,
            }),
            _ => None,
        };

        // Determine if model supports image/PDF input (implies attachment support)
        let image_input = caps
            .and_then(|c| c.image_input.as_ref())
            .is_some_and(|c| c.supported);
        let pdf_input = caps
            .and_then(|c| c.pdf_input.as_ref())
            .is_some_and(|c| c.supported);
        let supports_attachments = image_input || pdf_input;

        // Build modalities from capabilities
        let modalities = {
            let mut input_mods = vec![Modality::Text];
            if image_input {
                input_mods.push(Modality::Image);
            }
            if pdf_input {
                input_mods.push(Modality::Pdf);
            }
            Some(ModelModalities {
                input: input_mods,
                output: vec![Modality::Text],
            })
        };

        // Build reasoning effort config from thinking + effort capabilities
        let reasoning = caps
            .and_then(|c| c.thinking.as_ref())
            .is_some_and(|t| t.supported);

        let reasoning_effort = reasoning
            .then(|| self.build_reasoning_effort(caps))
            .flatten();

        let structured_output = caps
            .and_then(|c| c.structured_outputs.as_ref())
            .is_some_and(|c| c.supported);

        ModelProfile {
            name: self.display_name.clone(),
            family: normalize_anthropic_id(&self.id).to_string(),
            description: None,
            release_date: self
                .created_at
                .as_ref()
                .and_then(|s| s.get(..10))
                .map(|s| s.to_string()),
            last_updated: None,
            attachment: supports_attachments,
            reasoning,
            temperature: true, // All Claude models support temperature
            knowledge: None,   // Not available from API
            tool_call: true,   // All Claude models support tool use
            structured_output,
            supported_parameters: caps
                .and_then(|c| c.async_tools.as_ref())
                .filter(|c| c.supported)
                .map(|_| vec!["async_tools".into()])
                .unwrap_or_default(),
            open_weights: false,
            cost: None, // Not available from API; hardcoded profiles provide this
            limits,
            modalities,
            reasoning_effort,
            supports_server_compaction: false, // only curated direct profiles prove it
            // Speed, verbosity, tool search, phases, cards and deprecation are curated only.
            ..ModelProfile::minimal(String::new())
        }
    }

    fn build_reasoning_effort(
        &self,
        caps: Option<&AnthropicModelCapabilities>,
    ) -> Option<everruns_contracts::model::ReasoningEffortConfig> {
        use everruns_contracts::model::*;

        let thinking = caps?.thinking.as_ref()?;
        if !thinking.supported {
            return None;
        }

        let types = thinking.types.as_ref();
        let supports_adaptive = types
            .and_then(|t| t.adaptive.as_ref())
            .is_some_and(|c| c.supported);

        // Check effort capability for supported levels
        let Some(ec) = caps?.effort.as_ref().filter(|e| e.supported) else {
            // Thinking supported but no effort levels — basic extended thinking
            return Some(ReasoningEffortConfig {
                values: vec![
                    ReasoningEffortValue {
                        value: ReasoningEffort::Low,
                        name: "Low (1K tokens)".into(),
                    },
                    ReasoningEffortValue {
                        value: ReasoningEffort::Medium,
                        name: "Medium (4K tokens)".into(),
                    },
                    ReasoningEffortValue {
                        value: ReasoningEffort::High,
                        name: "High (16K tokens)".into(),
                    },
                    ReasoningEffortValue {
                        value: ReasoningEffort::Xhigh,
                        name: "Extra High (32K tokens)".into(),
                    },
                ],
                default: ReasoningEffort::Medium,
            });
        };

        // Build effort values from per-level support flags
        let mut values = Vec::new();

        if ec.low.as_ref().is_some_and(|c| c.supported) {
            let name = if supports_adaptive {
                "Low"
            } else {
                "Low (1K tokens)"
            };
            values.push(ReasoningEffortValue {
                value: ReasoningEffort::Low,
                name: name.into(),
            });
        }
        if ec.medium.as_ref().is_some_and(|c| c.supported) {
            let name = if supports_adaptive {
                "Medium"
            } else {
                "Medium (4K tokens)"
            };
            values.push(ReasoningEffortValue {
                value: ReasoningEffort::Medium,
                name: name.into(),
            });
        }
        if ec.high.as_ref().is_some_and(|c| c.supported) {
            let name = if supports_adaptive {
                "High"
            } else {
                "High (16K tokens)"
            };
            values.push(ReasoningEffortValue {
                value: ReasoningEffort::High,
                name: name.into(),
            });
        }
        if ec.max.as_ref().is_some_and(|c| c.supported) {
            let name = if supports_adaptive {
                "Max"
            } else {
                "Extra High (32K tokens)"
            };
            values.push(ReasoningEffortValue {
                value: ReasoningEffort::Xhigh,
                name: name.into(),
            });
        }

        if values.is_empty() {
            return None;
        }

        // Prefer the usual default only when the catalog advertises it.
        let preferred = if supports_adaptive {
            ReasoningEffort::High
        } else {
            ReasoningEffort::Medium
        };
        let default = if values.iter().any(|v| v.value == preferred) {
            preferred
        } else {
            values[0].value
        };

        Some(ReasoningEffortConfig { values, default })
    }
}
