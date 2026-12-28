//! Payload for `wake.checked`: what a wake check decided.
//!
//! The control plane reads it to say in a trigger's delivery history why an
//! event started nothing, and to pass a checked message on to a channel
//! conversation (`output` travels only for that).

use serde::{Deserialize, Serialize};

pub use crate::runtime::wake_check::WakeOutcome;

#[cfg(feature = "openapi")]
use utoipa::ToSchema;

/// A wake check ran before the agent's model.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(ToSchema))]
pub struct WakeCheckedData {
    /// How the check ended.
    pub outcome: WakeOutcome,
    /// Why, in one line.
    #[cfg_attr(
        feature = "openapi",
        schema(example = "the answer scored 0.12, under 0.50")
    )]
    pub reason: String,
    /// The question that was asked, when the check got to it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(
        feature = "openapi",
        schema(example = "Does this comment ask the maintainers to do something?")
    )]
    pub question: Option<String>,
    /// The probability of yes the decision model returned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(example = 0.12))]
    pub score: Option<f64>,
    /// The probability needed to wake the agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(example = 0.5))]
    pub threshold: Option<f64>,
    /// The decision model that answered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(example = "jev-1.16"))]
    pub model: Option<String>,
    /// What the check's script printed, when the message is passed on to
    /// another conversation. Shortened, and untrusted text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
}
