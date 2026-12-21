mod anthropic_profiles;
// Hardcoded LLM Model Profiles
//
// This module provides model profiles based on models.dev structure.
//
// IMPORTANT: Never guess or extrapolate profile data (pricing, limits, capabilities).
// Always source from https://github.com/sst/models.dev/tree/dev/providers
// and cross-reference with official provider documentation. If a model is not
// yet listed on models.dev, wait until the data is available before adding it.
//
// The registry itself is the curated selection; there is no separate preset list.
// Data source: https://github.com/sst/models.dev/tree/dev/providers
// Cross-referenced with official Anthropic and OpenAI documentation

mod anthropic_capabilities;
mod enumeration;
mod gpt6;
mod image_profiles;
mod model_id_match;
mod realtime;
mod speed;

pub use enumeration::*;
pub use speed::estimate_cost_usd_for_speed;
use speed::{speed_flex_only, speed_flex_priority, speed_priority_only};

use crate::model_profile_data::types::{
    CostTier, Modality, ModelCost, ModelDeprecation, ModelLimits, ModelModalities, ModelProfile,
    ModelVendor, ReasoningEffort, ReasoningEffortConfig, ReasoningEffortValue, ServiceKind,
    Verbosity, VerbosityConfig, VerbosityValue,
};

// Helper functions for creating reasoning effort configurations

fn effort(value: ReasoningEffort, name: &str) -> ReasoningEffortValue {
    ReasoningEffortValue {
        value,
        name: name.into(),
    }
}

/// Standard reasoning efforts for pre-gpt-5.1 reasoning models (o3, o4-mini)
/// Default: medium, supports: low, medium, high
fn reasoning_effort_standard() -> ReasoningEffortConfig {
    ReasoningEffortConfig {
        values: vec![
            effort(ReasoningEffort::Low, "Low"),
            effort(ReasoningEffort::Medium, "Medium"),
            effort(ReasoningEffort::High, "High"),
        ],
        default: ReasoningEffort::Medium,
    }
}

/// Gemini 4 Hydrogen and Neon thinking levels: low, medium, high, xhigh.
/// Default medium, like Argon.
fn reasoning_effort_gemini_xhigh() -> ReasoningEffortConfig {
    let mut config = reasoning_effort_standard();
    config
        .values
        .push(effort(ReasoningEffort::Xhigh, "Extra High"));
    config
}

/// Reasoning effort for pro-tier reasoning models (only high)
fn reasoning_effort_high_only() -> ReasoningEffortConfig {
    ReasoningEffortConfig {
        values: vec![effort(ReasoningEffort::High, "High")],
        default: ReasoningEffort::High,
    }
}

/// On/off reasoning for models whose API takes only `none` and `high`
/// (Mistral Large 4). Default: none, matching the API, which answers without
/// thinking when the field is omitted.
fn reasoning_effort_toggle() -> ReasoningEffortConfig {
    ReasoningEffortConfig {
        values: vec![
            effort(ReasoningEffort::None, "Off"),
            effort(ReasoningEffort::High, "On"),
        ],
        default: ReasoningEffort::None,
    }
}

/// Mistral 5 Nano and Flash: reasoning is always on (`none` is a 400) and
/// the effort takes low, high and max. Default high.
fn reasoning_effort_mistral_5() -> ReasoningEffortConfig {
    ReasoningEffortConfig {
        values: vec![
            effort(ReasoningEffort::Low, "Low"),
            effort(ReasoningEffort::High, "High"),
            effort(ReasoningEffort::Max, "Max"),
        ],
        default: ReasoningEffort::High,
    }
}

/// Reasoning effort for pre-gpt-5.1 models (gpt-5, gpt-5-mini, gpt-5-nano, gpt-5-codex)
/// Default: medium, supports: low, medium, high (no none)
fn reasoning_effort_gpt5_pre51() -> ReasoningEffortConfig {
    ReasoningEffortConfig {
        values: vec![
            effort(ReasoningEffort::Low, "Low"),
            effort(ReasoningEffort::Medium, "Medium"),
            effort(ReasoningEffort::High, "High"),
        ],
        default: ReasoningEffort::Medium,
    }
}

/// Reasoning effort for gpt-5.1 models
/// Default: none, supports: none, low, medium, high
fn reasoning_effort_gpt51() -> ReasoningEffortConfig {
    ReasoningEffortConfig {
        values: vec![
            effort(ReasoningEffort::None, "None"),
            effort(ReasoningEffort::Low, "Low"),
            effort(ReasoningEffort::Medium, "Medium"),
            effort(ReasoningEffort::High, "High"),
        ],
        default: ReasoningEffort::None,
    }
}

/// Reasoning effort for models after gpt-5.1-codex-max (gpt-5.2, gpt-5.2-pro, gpt-5.2-codex)
/// Default: none, supports: none, low, medium, high, xhigh
fn reasoning_effort_gpt52() -> ReasoningEffortConfig {
    ReasoningEffortConfig {
        values: vec![
            effort(ReasoningEffort::None, "None"),
            effort(ReasoningEffort::Low, "Low"),
            effort(ReasoningEffort::Medium, "Medium"),
            effort(ReasoningEffort::High, "High"),
            effort(ReasoningEffort::Xhigh, "Extra High"),
        ],
        default: ReasoningEffort::None,
    }
}

/// Reasoning effort for gpt-5.5 and the gpt-5.6 series (Sol, Terra, Luna)
/// Default: medium, supports: none, low, medium, high, xhigh
fn reasoning_effort_gpt55() -> ReasoningEffortConfig {
    ReasoningEffortConfig {
        values: vec![
            effort(ReasoningEffort::None, "None"),
            effort(ReasoningEffort::Low, "Low"),
            effort(ReasoningEffort::Medium, "Medium"),
            effort(ReasoningEffort::High, "High"),
            effort(ReasoningEffort::Xhigh, "Extra High"),
        ],
        default: ReasoningEffort::Medium,
    }
}

/// Reasoning effort for OpenAI Realtime voice sessions.
fn reasoning_effort_realtime() -> ReasoningEffortConfig {
    ReasoningEffortConfig {
        values: vec![
            effort(ReasoningEffort::Minimal, "Minimal"),
            effort(ReasoningEffort::Low, "Low"),
            effort(ReasoningEffort::Medium, "Medium"),
            effort(ReasoningEffort::High, "High"),
            effort(ReasoningEffort::Xhigh, "Extra High"),
        ],
        default: ReasoningEffort::Low,
    }
}

/// Reasoning effort for gpt-5.2-pro
/// Default: medium, supports: medium, high, xhigh
fn reasoning_effort_gpt52_pro() -> ReasoningEffortConfig {
    ReasoningEffortConfig {
        values: vec![
            effort(ReasoningEffort::Medium, "Medium"),
            effort(ReasoningEffort::High, "High"),
            effort(ReasoningEffort::Xhigh, "Extra High"),
        ],
        default: ReasoningEffort::Medium,
    }
}

/// Extended thinking config for Anthropic Claude models
/// Maps to thinking budget_tokens: low=1024, medium=4096, high=16384, xhigh=32768
fn reasoning_effort_anthropic_extended_thinking() -> ReasoningEffortConfig {
    ReasoningEffortConfig {
        values: vec![
            effort(ReasoningEffort::Low, "Low (1K tokens)"),
            effort(ReasoningEffort::Medium, "Medium (4K tokens)"),
            effort(ReasoningEffort::High, "High (16K tokens)"),
            effort(ReasoningEffort::Xhigh, "Extra High (32K tokens)"),
        ],
        default: ReasoningEffort::Medium,
    }
}

/// Adaptive thinking config for recent Claude reasoning models
/// (Fable 5.x, Opus 5.6/5.5/5/4.x, Sonnet 5.6/5.5/5/4.6, Haiku 5.5)
/// Uses thinking.type="adaptive" with effort parameter instead of budget_tokens
/// Default: high, supports: low, medium, high, max (mapped to xhigh)
fn reasoning_effort_anthropic_adaptive_thinking() -> ReasoningEffortConfig {
    ReasoningEffortConfig {
        values: vec![
            effort(ReasoningEffort::Low, "Low"),
            effort(ReasoningEffort::Medium, "Medium"),
            effort(ReasoningEffort::High, "High"),
            effort(ReasoningEffort::Xhigh, "Max"),
        ],
        default: ReasoningEffort::High,
    }
}

fn verbosity(value: Verbosity, name: &str) -> VerbosityValue {
    VerbosityValue {
        value,
        name: name.into(),
    }
}

/// Standard low/medium/high verbosity for OpenAI models that support the
/// `verbosity` request parameter (gpt-5.5, gpt-5.6 series). Medium is the
/// provider default.
fn verbosity_standard() -> VerbosityConfig {
    VerbosityConfig {
        values: vec![
            verbosity(Verbosity::Low, "Low"),
            verbosity(Verbosity::Medium, "Medium"),
            verbosity(Verbosity::High, "High"),
        ],
        default: Verbosity::Medium,
    }
}

/// Flat registry of known models. Lookup is provider-agnostic: a model is
/// resolved by id across this whole list, then filtered by the `surfaces`
/// predicate. `vendor` is a branding tag; the profile payload lives in
/// `profile_data`, keyed by the canonical id (`ids[0]`).
struct ModelDescriptor {
    /// Accepted wire ids. `ids[0]` is the canonical id used to fetch the
    /// profile payload; the rest are aliases (e.g. vendor-prefixed gateway
    /// ids). Matched case-insensitively, by exact match or `"<id>-"` prefix
    /// (which covers dated and `-latest` suffixes).
    ids: &'static [&'static str],
    vendor: ModelVendor,
    /// Provider types (API surfaces) this model is offered under.
    surfaces: &'static [&'static str],
    /// Which provider service this model belongs to.
    /// Pickers filter on it: chat pickers never list realtime models.
    service: ServiceKind,
}

const fn md(
    ids: &'static [&'static str],
    vendor: ModelVendor,
    surfaces: &'static [&'static str],
) -> ModelDescriptor {
    ModelDescriptor {
        ids,
        vendor,
        surfaces,
        service: ServiceKind::Chat,
    }
}

const fn md_service(
    ids: &'static [&'static str],
    vendor: ModelVendor,
    surfaces: &'static [&'static str],
    service: ServiceKind,
) -> ModelDescriptor {
    ModelDescriptor {
        ids,
        vendor,
        surfaces,
        service,
    }
}

// OpenAI's own models are served by the Responses API, Azure, and the generic
// Chat Completions path. Third-party OpenAI-compatible models (NVIDIA, Qwen,
// ...) are reachable via Responses-capable gateways (e.g. OpenRouter) and the
// Chat Completions path, but never Azure.
const OPENAI: &[&str] = &["openai", "openrouter", "azure_openai", "openai_completions"];
const OPENAI_IMAGES: &[&str] = &["openai", "azure_openai", "openrouter"];
const OPENAI_COMPAT: &[&str] = &["openai", "openrouter", "openai_completions"];
const ANTHROPIC: &[&str] = &["anthropic"];
const GEMINI: &[&str] = &["gemini"];
const LLMSIM: &[&str] = &["llmsim"];
// Microsoft MAI models are served first-party by the dedicated `Mai` driver
// (Azure AI Foundry) and are also reachable through OpenAI-compatible gateways
// (e.g. OpenRouter). They are never offered through the Azure OpenAI driver,
// which targets OpenAI deployments rather than MAI deployments.
const MICROSOFT_MAI: &[&str] = &["mai", "openai", "openrouter", "openai_completions"];
// Muse is served first-party by Meta Model API and through OpenAI-compatible
// gateways, both tiers alike. The Contributor tier was listed first-party only
// on the assumption that its data-use bargain was a Meta Model API product
// term; it is not. OpenRouter serves `meta/muse-spark-1.3-contributor` and
// passes Meta's tier pricing through unchanged ($0.10/$0.002/$0.20 against the
// standard tier's $1.25/$0.15/$4.25), so the id means the same thing and buys
// the same discount on either route. Surface still gates *capabilities*: a
// gateway route loses phases and tool search, which `profile_data` handles.
const META_MUSE: &[&str] = &["meta", "openai", "openrouter", "openai_completions"];
// Mistral models are served first-party by the `mistral` driver (La Plateforme,
// Chat Completions) and through gateways. Never through the OpenAI Responses
// surface: Mistral does not implement it.
const MISTRAL: &[&str] = &["mistral", "openrouter", "openai_completions"];

static REGISTRY: &[ModelDescriptor] = &[
    // https://docs.typesafe.ai/models and https://openrouter.ai/typesafe/jev-1.16
    // Jev 1.16 is TypeSafe's first LTSafe model: supported through at least
    // 2026-12-16 + 24 months, with 12 months' notice before retirement.
    md_service(
        &["jev-1.16.0", "jev-1.16", "typesafe/jev-1.16"],
        ModelVendor::TypeSafe,
        &["typesafe", "openrouter"],
        ServiceKind::Decisions,
    ),
    md_service(
        &["jev-1.14.0", "jev-1.14", "typesafe/jev-1.14"],
        ModelVendor::TypeSafe,
        &["typesafe", "openrouter"],
        ServiceKind::Decisions,
    ),
    md_service(
        &["jev-1.13.0", "jev-1.13", "typesafe/jev-1.13"],
        ModelVendor::TypeSafe,
        &["typesafe", "openrouter"],
        ServiceKind::Decisions,
    ),
    md_service(
        &["jev-latest", "~typesafe/jev-latest", "typesafe/jev-latest"],
        ModelVendor::TypeSafe,
        &["typesafe", "openrouter"],
        ServiceKind::Decisions,
    ),
    // OpenAI's Decisions API, on GPT-6 Luna. A catalog id of its own, because
    // `gpt-6-luna` is already the chat model on the same provider; the driver
    // sends it as `gpt-6-luna`. Only the first-party API serves it.
    md_service(
        &["gpt-6-luna-decisions"],
        ModelVendor::OpenAi,
        &["openai"],
        ServiceKind::Decisions,
    ),
    // Microsoft-Decision-1 on Microsoft Foundry, over System One. Foundry
    // routes by deployment name, so `decision-1` covers the portal's short
    // default name alongside the catalog id. Only the Foundry driver serves it.
    md_service(
        &["microsoft-decision-1", "decision-1"],
        ModelVendor::Microsoft,
        &["mai"],
        ServiceKind::Decisions,
    ),
    // Gemini Decision models on the Gemini API's Decisions endpoint and through
    // OpenRouter's System One route (which reports the dated snapshot).
    md_service(
        &[
            "gemini-decision-2",
            "google/gemini-decision-2",
            "google/gemini-decision-2-20261215",
        ],
        ModelVendor::Google,
        &["gemini", "openrouter"],
        ServiceKind::Decisions,
    ),
    md_service(
        &[
            "gemini-decision-1",
            "google/gemini-decision-1",
            "google/gemini-decision-1-20261111",
        ],
        ModelVendor::Google,
        &["gemini", "openrouter"],
        ServiceKind::Decisions,
    ),
    // OpenAI
    md_service(
        &["text-embedding-3-small"],
        ModelVendor::OpenAi,
        OPENAI,
        ServiceKind::Embeddings,
    ),
    md_service(
        &["text-embedding-3-large"],
        ModelVendor::OpenAi,
        OPENAI,
        ServiceKind::Embeddings,
    ),
    md_service(
        &["gpt-realtime-2"],
        ModelVendor::OpenAi,
        OPENAI,
        ServiceKind::Realtime,
    ),
    md_service(
        &["gpt-realtime-2.1"],
        ModelVendor::OpenAi,
        OPENAI,
        ServiceKind::Realtime,
    ),
    // Image models (`ServiceKind::Images`). GPT Image is served at the
    // OpenAI-compatible Images API: first-party, Azure deployments, and
    // OpenRouter's `/api/v1/images` (which masks GIF/SVG, see
    // `image_profiles::mask_for_surface`). Never Chat Completions.
    md_service(
        &["gpt-image-2.6-flare", "openai/gpt-image-2.6-flare"],
        ModelVendor::OpenAi,
        OPENAI_IMAGES,
        ServiceKind::Images,
    ),
    md_service(
        &["gpt-image-2.6-sunburst", "openai/gpt-image-2.6-sunburst"],
        ModelVendor::OpenAi,
        OPENAI_IMAGES,
        ServiceKind::Images,
    ),
    md_service(
        &["gpt-image-2.5-flare", "openai/gpt-image-2.5-flare"],
        ModelVendor::OpenAi,
        OPENAI_IMAGES,
        ServiceKind::Images,
    ),
    md_service(
        &["gpt-image-2.5-sunburst", "openai/gpt-image-2.5-sunburst"],
        ModelVendor::OpenAi,
        OPENAI_IMAGES,
        ServiceKind::Images,
    ),
    md_service(
        &["gpt-image-2", "openai/gpt-image-2"],
        ModelVendor::OpenAi,
        OPENAI_IMAGES,
        ServiceKind::Images,
    ),
    md_service(
        &["gpt-image-1.5"],
        ModelVendor::OpenAi,
        &["openai", "azure_openai"],
        ServiceKind::Images,
    ),
    md_service(
        &["gpt-image-1-mini", "openai/gpt-image-1-mini"],
        ModelVendor::OpenAi,
        OPENAI_IMAGES,
        ServiceKind::Images,
    ),
    md_service(
        &["gpt-image-1", "openai/gpt-image-1"],
        ModelVendor::OpenAi,
        OPENAI_IMAGES,
        ServiceKind::Images,
    ),
    md_service(
        &["muse-image-2.0", "meta/muse-image-2"],
        ModelVendor::Meta,
        &["meta", "openrouter"],
        ServiceKind::Images,
    ),
    md_service(
        &["muse-image-1.0", "meta/muse-image"],
        ModelVendor::Meta,
        &["meta", "openrouter"],
        ServiceKind::Images,
    ),
    md_service(
        &["gemini-3.1-flash-image", "google/gemini-3.1-flash-image"],
        ModelVendor::Google,
        &["openrouter"],
        ServiceKind::Images,
    ),
    md_service(
        &["gemini-3-pro-image", "google/gemini-3-pro-image"],
        ModelVendor::Google,
        &["openrouter"],
        ServiceKind::Images,
    ),
    md(&["o3"], ModelVendor::OpenAi, OPENAI),
    md(&["o3-pro"], ModelVendor::OpenAi, OPENAI),
    md(&["gpt-4.1"], ModelVendor::OpenAi, OPENAI),
    md(&["gpt-4.1-mini"], ModelVendor::OpenAi, OPENAI),
    md(&["gpt-5"], ModelVendor::OpenAi, OPENAI),
    md(&["gpt-5-mini"], ModelVendor::OpenAi, OPENAI),
    md(&["gpt-5-nano"], ModelVendor::OpenAi, OPENAI),
    md(&["gpt-5-pro"], ModelVendor::OpenAi, OPENAI),
    md(&["gpt-5.1"], ModelVendor::OpenAi, OPENAI),
    md(&["gpt-5.2"], ModelVendor::OpenAi, OPENAI),
    md(&["gpt-5.2-pro"], ModelVendor::OpenAi, OPENAI),
    md(&["gpt-5.3-codex"], ModelVendor::OpenAi, OPENAI),
    md(&["gpt-5.4"], ModelVendor::OpenAi, OPENAI),
    md(&["gpt-5.4-mini"], ModelVendor::OpenAi, OPENAI),
    md(&["gpt-5.4-nano"], ModelVendor::OpenAi, OPENAI),
    md(&["gpt-5.4-pro"], ModelVendor::OpenAi, OPENAI),
    md(&["gpt-5.5"], ModelVendor::OpenAi, OPENAI),
    md(&["gpt-5.5-pro"], ModelVendor::OpenAi, OPENAI),
    // GPT-5.6 series: Sol (flagship), Terra (balanced), Luna (fast/cheap).
    // Bare `gpt-5.6` is OpenAI's alias for Sol (models.dev canonical id).
    md(&["gpt-5.6-sol", "gpt-5.6"], ModelVendor::OpenAi, OPENAI),
    md(&["gpt-5.6-terra"], ModelVendor::OpenAi, OPENAI),
    md(&["gpt-5.6-luna"], ModelVendor::OpenAi, OPENAI),
    md(&["gpt-6-astra"], ModelVendor::OpenAi, OPENAI),
    md(&["gpt-6-sol"], ModelVendor::OpenAi, OPENAI),
    md(&["gpt-6-luna"], ModelVendor::OpenAi, OPENAI),
    md(
        &["gpt-6.1-terra", "openai/gpt-6.1-terra"],
        ModelVendor::OpenAi,
        &["openai", "openrouter"],
    ),
    md(
        &["gpt-6.1-sol", "openai/gpt-6.1-sol"],
        ModelVendor::OpenAi,
        OPENAI,
    ),
    md(&["gpt-6.3-astra"], ModelVendor::OpenAi, &["openai"]),
    // GPT-6.2 supports text-only Chat Completions; tool calling requires Responses.
    // Keep pricing/limits on that surface, with capabilities masked below.
    md(
        &["gpt-6.2-astra", "openai/gpt-6.2-astra"],
        ModelVendor::OpenAi,
        &["openai", "openrouter", "vercel", "openai_completions"],
    ),
    md(
        &["gpt-6.2-sol", "openai/gpt-6.2-sol"],
        ModelVendor::OpenAi,
        &["openai", "openrouter", "vercel", "openai_completions"],
    ),
    // Anthropic
    md(&["claude-fable-5-2"], ModelVendor::Anthropic, ANTHROPIC),
    md(&["claude-mythos-5-2"], ModelVendor::Anthropic, ANTHROPIC),
    md(&["claude-fable-5-1"], ModelVendor::Anthropic, ANTHROPIC),
    md(&["claude-fable-5"], ModelVendor::Anthropic, ANTHROPIC),
    md(&["claude-opus-5-6"], ModelVendor::Anthropic, ANTHROPIC),
    md(&["claude-opus-5-5"], ModelVendor::Anthropic, ANTHROPIC),
    md(&["claude-opus-5"], ModelVendor::Anthropic, ANTHROPIC),
    md(&["claude-opus-4-8"], ModelVendor::Anthropic, ANTHROPIC),
    md(&["claude-opus-4-7"], ModelVendor::Anthropic, ANTHROPIC),
    md(&["claude-opus-4-6"], ModelVendor::Anthropic, ANTHROPIC),
    // 1M-context twins. The gateway exposes these `[1m]` ids alongside the
    // 200K base models (e.g. "Opus 4.8" vs "Opus 4.8 (1M)" in the picker); the
    // driver sends the `context-1m` beta header for them. See
    // `anthropic_1m_variant` for how their profiles are derived.
    md(&["claude-fable-5-2[1m]"], ModelVendor::Anthropic, ANTHROPIC),
    md(
        &["claude-mythos-5-2[1m]"],
        ModelVendor::Anthropic,
        ANTHROPIC,
    ),
    md(&["claude-fable-5-1[1m]"], ModelVendor::Anthropic, ANTHROPIC),
    md(&["claude-fable-5[1m]"], ModelVendor::Anthropic, ANTHROPIC),
    md(&["claude-opus-5-6[1m]"], ModelVendor::Anthropic, ANTHROPIC),
    md(&["claude-opus-5-5[1m]"], ModelVendor::Anthropic, ANTHROPIC),
    md(&["claude-opus-5[1m]"], ModelVendor::Anthropic, ANTHROPIC),
    md(&["claude-opus-4-8[1m]"], ModelVendor::Anthropic, ANTHROPIC),
    md(&["claude-opus-4-7[1m]"], ModelVendor::Anthropic, ANTHROPIC),
    md(&["claude-opus-4-6[1m]"], ModelVendor::Anthropic, ANTHROPIC),
    md(&["claude-sonnet-5-6"], ModelVendor::Anthropic, ANTHROPIC),
    md(
        &["claude-sonnet-5-6[1m]"],
        ModelVendor::Anthropic,
        ANTHROPIC,
    ),
    md(&["claude-sonnet-5-5"], ModelVendor::Anthropic, ANTHROPIC),
    md(
        &["claude-sonnet-5-5[1m]"],
        ModelVendor::Anthropic,
        ANTHROPIC,
    ),
    md(&["claude-sonnet-5"], ModelVendor::Anthropic, ANTHROPIC),
    md(&["claude-sonnet-5[1m]"], ModelVendor::Anthropic, ANTHROPIC),
    md(&["claude-sonnet-4-6"], ModelVendor::Anthropic, ANTHROPIC),
    md(&["claude-opus-4-5"], ModelVendor::Anthropic, ANTHROPIC),
    md(&["claude-haiku-5-5"], ModelVendor::Anthropic, ANTHROPIC),
    md(&["claude-haiku-5-5[1m]"], ModelVendor::Anthropic, ANTHROPIC),
    md(&["claude-haiku-4-5"], ModelVendor::Anthropic, ANTHROPIC),
    // Google Gemini
    md(&["gemini-4-neon"], ModelVendor::Google, GEMINI),
    md(&["gemini-4-hydrogen"], ModelVendor::Google, GEMINI),
    md(&["gemini-4-carbon"], ModelVendor::Google, GEMINI),
    md(&["gemini-4-argon"], ModelVendor::Google, GEMINI),
    md(&["gemini-3.1-pro-preview"], ModelVendor::Google, GEMINI),
    md(&["gemini-3.8-flash"], ModelVendor::Google, GEMINI),
    md(&["gemini-3.7-flash"], ModelVendor::Google, GEMINI),
    md(&["gemini-3.6-flash"], ModelVendor::Google, GEMINI),
    md(&["gemini-3.5-flash"], ModelVendor::Google, GEMINI),
    md(&["gemini-3.5-flash-lite"], ModelVendor::Google, GEMINI),
    md(&["gemini-3.1-flash-lite"], ModelVendor::Google, GEMINI),
    md(&["gemini-2.5-pro"], ModelVendor::Google, GEMINI),
    md(&["gemini-2.5-flash"], ModelVendor::Google, GEMINI),
    // Third-party, OpenAI-compatible
    md(
        &[
            "nemotron-3-super-120b-a12b",
            "nvidia/nemotron-3-super-120b-a12b",
        ],
        ModelVendor::Nvidia,
        OPENAI_COMPAT,
    ),
    md(
        &["qwen3.8-max", "qwen/qwen3.8-max"],
        ModelVendor::Qwen,
        OPENAI_COMPAT,
    ),
    md(
        &["qwen3.7-max", "qwen/qwen3.7-max"],
        ModelVendor::Qwen,
        OPENAI_COMPAT,
    ),
    md(
        &["mai-1-preview", "microsoft/mai-1-preview"],
        ModelVendor::Microsoft,
        MICROSOFT_MAI,
    ),
    md(
        &["mai-code-1-flash", "microsoft/mai-code-1-flash"],
        ModelVendor::Microsoft,
        MICROSOFT_MAI,
    ),
    md(
        &["muse-ember-1.1", "meta/muse-ember-1.1"],
        ModelVendor::Meta,
        META_MUSE,
    ),
    // OpenRouter's unversioned Ember alias still lists 1.0 and its rate card.
    // Wonder is also listed without the version suffix.
    md(
        &["muse-ember-1.0", "meta/muse-ember-1.0", "meta/muse-ember"],
        ModelVendor::Meta,
        META_MUSE,
    ),
    md(
        &[
            "muse-wonder-1.0",
            "meta/muse-wonder-1.0",
            "meta/muse-wonder",
        ],
        ModelVendor::Meta,
        META_MUSE,
    ),
    md(
        &["muse-spark-1.3", "meta/muse-spark-1.3"],
        ModelVendor::Meta,
        META_MUSE,
    ),
    md(
        &[
            "muse-spark-1.3-contributor",
            "meta/muse-spark-1.3-contributor",
        ],
        ModelVendor::Meta,
        META_MUSE,
    ),
    md(
        &["muse-spark-1.2", "meta/muse-spark-1.2"],
        ModelVendor::Meta,
        META_MUSE,
    ),
    md(
        &[
            "muse-spark-1.2-contributor",
            "meta/muse-spark-1.2-contributor",
        ],
        ModelVendor::Meta,
        META_MUSE,
    ),
    md(
        &["muse-spark-1.1", "meta/muse-spark-1.1"],
        ModelVendor::Meta,
        META_MUSE,
    ),
    md(
        &["muse-spark-open", "meta/muse-spark-open"],
        ModelVendor::Meta,
        OPENAI_COMPAT,
    ),
    md(
        &["muse-glimmer-30b", "meta/muse-glimmer-30b"],
        ModelVendor::Meta,
        OPENAI_COMPAT,
    ),
    md(
        &["minimax-m3", "minimax/minimax-m3"],
        ModelVendor::MiniMax,
        OPENAI_COMPAT,
    ),
    md(
        &["kimi-k2-thinking", "moonshotai/kimi-k2-thinking"],
        ModelVendor::Moonshot,
        OPENAI_COMPAT,
    ),
    md(
        &["kimi-k3", "moonshotai/kimi-k3"],
        ModelVendor::Moonshot,
        OPENAI_COMPAT,
    ),
    md(
        &[
            "mistral-large-4",
            "mistral-large-4-0",
            "mistralai/mistral-large-4-0",
            "mistralai/mistral-large-4",
            "mistral/mistral-large-4",
        ],
        ModelVendor::Mistral,
        MISTRAL,
    ),
    // Mistral serves dated ids; `-latest` currently points at these.
    md(
        &[
            "mistral-medium-2604",
            "mistral-medium-latest",
            "mistralai/mistral-medium-3-5",
        ],
        ModelVendor::Mistral,
        MISTRAL,
    ),
    md(
        &[
            "mistral-small-2603",
            "mistral-small-latest",
            "mistralai/mistral-small-2603",
        ],
        ModelVendor::Mistral,
        MISTRAL,
    ),
    // Mistral 5 Nano and Flash (public preview 2026-12-17, codename
    // NemoChonk). La Plateforme serves `mistral-5-<size>` and the versioned
    // `mistral-5-0-<size>`; OpenRouter `mistralai/`, Vercel `mistral/`.
    md(
        &[
            "mistral-5-nano",
            "mistral-5-0-nano",
            "mistralai/mistral-5-nano",
            "mistral/mistral-5-nano",
        ],
        ModelVendor::Mistral,
        MISTRAL,
    ),
    md(
        &[
            "mistral-5-flash",
            "mistral-5-0-flash",
            "mistralai/mistral-5-flash",
            "mistral/mistral-5-flash",
        ],
        ModelVendor::Mistral,
        MISTRAL,
    ),
    md(
        &["grok-4.7", "x-ai/grok-4.7", "xai/grok-4.7"],
        ModelVendor::XAi,
        OPENAI_COMPAT,
    ),
    md(
        &["grok-4.3", "x-ai/grok-4.3", "xai/grok-4.3"],
        ModelVendor::XAi,
        OPENAI_COMPAT,
    ),
    // AWS model card + models.dev, verified against Bedrock and OpenRouter.
    md(
        &[
            "ergo-1.0",
            "amazon/ergo-1.0",
            "amazon.ergo-1.0",
            "global.amazon.ergo-1.0",
            "us.amazon.ergo-1.0",
        ],
        ModelVendor::Amazon,
        &["bedrock", "openrouter", "openai_completions"],
    ),
    // Test simulator
    md(&["llmsim-default", "llmsim"], ModelVendor::LlmSim, LLMSIM),
];

/// Resolve the registry descriptor for a model id under a provider type.
/// Matching is provider-filtered (the `surfaces` predicate) and picks the
/// longest matching id so specific variants win over their prefixes (e.g.
/// `gpt-5.4-mini` over `gpt-5.4`).
fn resolve_descriptor(provider_type: &str, model_id: &str) -> Option<&'static ModelDescriptor> {
    // Match without allocating: compare bytes case-insensitively. Ids are ASCII.
    let id = model_id.as_bytes();
    let mut longest_match = 0;
    let mut best_for_surface: Option<&'static ModelDescriptor> = None;
    for descriptor in REGISTRY {
        for alias in descriptor.ids {
            let alias = alias.as_bytes();
            if !model_id_match::matches_alias(id, alias) {
                continue;
            }

            // Resolve the most specific known model identity before checking
            // its provider surface. Otherwise a shorter generic prefix can
            // swallow an exact tier/variant that is intentionally unavailable
            // on this provider (for example Muse Spark Contributor via a
            // gateway) and silently assign the wrong profile.
            if alias.len() > longest_match {
                longest_match = alias.len();
                best_for_surface = descriptor
                    .surfaces
                    .contains(&provider_type)
                    .then_some(descriptor);
            } else if alias.len() == longest_match && descriptor.surfaces.contains(&provider_type) {
                best_for_surface = Some(descriptor);
            }
        }
    }
    best_for_surface
}

/// Get a model profile by matching provider_type and model_id.
/// Returns None if the id is not in the registry or is not offered under the
/// given provider type.
pub fn get_model_profile(provider_type: &str, model_id: &str) -> Option<ModelProfile> {
    let descriptor = resolve_descriptor(provider_type, model_id)?;
    let mut profile = profile_data(descriptor.ids[0])?;
    if descriptor.ids[0] == "ergo-1.0" {
        // US cross-region inference carries a 10% premium on every token bucket.
        if provider_type == "bedrock" {
            if model_id.eq_ignore_ascii_case("us.amazon.ergo-1.0") {
                profile.cost = Some(amazon_profiles::ergo_us_cost());
            }
        } else if provider_type == "openrouter"
            && let Some(cost) = profile.cost.as_mut()
        {
            cost.cache_write = None;
        }
    }
    // Native execution phases are implemented by the first-party OpenAI and
    // Meta Responses surfaces. Gateways keep the base model profile while
    // masking provider-native request options.
    if provider_type != "openai" && provider_type != "meta" {
        profile.supports_phases = false;
    }
    // Hosted tool_search is rendered by the OpenAI Responses driver and the
    // Anthropic Messages driver. Other provider types reach the same models
    // through transports that don't implement the hosted format and must fall
    // back to client-side `tool_search` (see `auto_tool_search`):
    //   - OpenRouter: stateless `/responses` shim, no tool_search extension.
    //   - Bedrock: ConverseStream; Anthropic's server-side tool search there is
    //     only on the InvokeModel API, which this driver does not use.
    //   - OpenAI Completions / Gemini: no hosted tool_search at all.
    // So mask the flag except on the first-party surfaces that implement it.
    if provider_type != "openai" && provider_type != "anthropic" && provider_type != "meta" {
        profile.tool_search = false;
    }
    if provider_type != "anthropic" {
        profile.supports_server_compaction = false;
    }
    // Speed is a first-party billing feature: OpenAI's service tier and
    // Anthropic's fast mode. Azure has its own capacity model, Bedrock and
    // Vertex do not offer fast mode, and gateways (OpenRouter) do their own
    // routing, so only the first-party surfaces keep the selector.
    if provider_type != "openai" && provider_type != "anthropic" {
        profile.speed = None;
    }
    // Verbosity (`text.verbosity` / `verbosity`) is an OpenAI-specific request
    // parameter. Gateways that proxy these models may reject the unknown field,
    // so only the first-party OpenAI surface keeps the selector.
    if provider_type != "openai" {
        profile.verbosity = None;
    }
    if provider_type == "openai_completions"
        && matches!(profile.family.as_str(), "gpt-6.2-astra" | "gpt-6.2-sol")
    {
        profile.tool_call = false;
        profile.supported_parameters.clear();
    }
    image_profiles::mask_for_surface(provider_type, &mut profile);
    Some(profile)
}

/// Estimate the USD cost of a generation from the model's static price-table
/// profile, discounting cached-read tokens at the model's `cache_read` rate.
/// Returns `None` when there is no profile or no cost data for the model —
/// callers then have no estimate to record and fall back accordingly.
///
/// This is the price-table fallback used when a provider does not report an
/// authoritative cost inline (e.g. OpenRouter's `usage.cost`). Cost figures in
/// profiles are per million tokens.
///
/// Token buckets are disjoint by convention (drivers normalize at the boundary;
/// see the `TokenUsage` event): `input_tokens` is non-cached
/// input only, with `cache_read_tokens` / `cache_creation_tokens` additive on
/// top. Cost is therefore uniform across providers — each bucket is billed at
/// its own rate, falling back to the applicable input rate when no cache-write
/// price is known.
pub fn estimate_cost_usd(
    provider_type: &str,
    model_id: &str,
    input_tokens: u32,
    output_tokens: u32,
    cache_read_tokens: u32,
    cache_creation_tokens: u32,
) -> Option<f64> {
    estimate_cost_breakdown_usd(
        provider_type,
        model_id,
        input_tokens,
        output_tokens,
        cache_read_tokens,
        cache_creation_tokens,
    )
    .map(|breakdown| breakdown.total())
}

/// Price-table cost of one generation, split by token bucket.
///
/// Each field is the USD amount for that bucket at the rate
/// [`estimate_cost_usd`] applies; [`CostBreakdown::total`] equals it.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct CostBreakdown {
    /// Non-cached prompt tokens.
    pub uncached_input: f64,
    /// Prompt tokens read from cache.
    pub cache_read: f64,
    /// Prompt tokens written to cache.
    pub cache_write: f64,
    /// Output tokens, reasoning included.
    pub output: f64,
}

impl CostBreakdown {
    pub fn total(&self) -> f64 {
        self.uncached_input + self.cache_read + self.cache_write + self.output
    }
}

/// [`estimate_cost_usd`], split by token bucket. `None` under the same
/// conditions: no profile or no cost data for the model.
pub fn estimate_cost_breakdown_usd(
    provider_type: &str,
    model_id: &str,
    input_tokens: u32,
    output_tokens: u32,
    cache_read_tokens: u32,
    cache_creation_tokens: u32,
) -> Option<CostBreakdown> {
    let cost = get_model_profile(provider_type, model_id)?.cost?;
    let prompt_tokens = input_tokens
        .saturating_add(cache_read_tokens)
        .saturating_add(cache_creation_tokens);
    let active_tier = cost
        .cost_tiers
        .iter()
        .filter(|tier| prompt_tokens > tier.above_tokens.max(0) as u32)
        .max_by_key(|tier| tier.above_tokens);

    let input_rate = active_tier.map_or(cost.input, |tier| tier.input);
    let output_rate = active_tier.map_or(cost.output, |tier| tier.output);
    let cache_read_rate = active_tier
        .and_then(|tier| tier.cache_read)
        .or(cost.cache_read)
        .unwrap_or(input_rate);
    let cache_write_rate = match active_tier {
        Some(tier) => tier.cache_write.unwrap_or(input_rate),
        None => cost.cache_write.unwrap_or(input_rate),
    };
    let per_million = |tokens: u32, rate: f64| (tokens as f64 / 1_000_000.0) * rate;

    Some(CostBreakdown {
        uncached_input: per_million(input_tokens, input_rate),
        cache_read: per_million(cache_read_tokens, cache_read_rate),
        cache_write: per_million(cache_creation_tokens, cache_write_rate),
        output: per_million(output_tokens, output_rate),
    })
}

/// Extra cost of cache writes made with a 1 hour retention, on top of what
/// [`estimate_cost_usd`] charged for them at the model's `cache_write` rate.
///
/// Anthropic bills a 1 hour write at 2x the base input rate and a 5 minute
/// write at 1.25x; profiles carry the 5 minute rate as `cache_write`. Returns
/// `None` without cost data or when nothing was written with the long TTL.
/// `prompt_tokens` is the whole prompt (uncached + cache read + cache write),
/// which picks the long-context tier the same way `estimate_cost_usd` does.
pub fn cache_write_1h_surcharge_usd(
    provider_type: &str,
    model_id: &str,
    prompt_tokens: u32,
    one_hour_write_tokens: u32,
) -> Option<f64> {
    if one_hour_write_tokens == 0 {
        return None;
    }
    let cost = get_model_profile(provider_type, model_id)?.cost?;
    let active_tier = cost
        .cost_tiers
        .iter()
        .filter(|tier| prompt_tokens > tier.above_tokens.max(0) as u32)
        .max_by_key(|tier| tier.above_tokens);
    let input_rate = active_tier.map_or(cost.input, |tier| tier.input);
    let charged_rate = match active_tier {
        Some(tier) => tier.cache_write.unwrap_or(input_rate),
        None => cost.cache_write.unwrap_or(input_rate),
    };
    let surcharge_rate = (2.0 * input_rate - charged_rate).max(0.0);
    Some(one_hour_write_tokens as f64 / 1_000_000.0 * surcharge_rate)
}

/// Get the vendor/brand for a model id, or None if it is not in the registry
/// (or not offered under the given provider type).
pub fn get_model_vendor(provider_type: &str, model_id: &str) -> Option<ModelVendor> {
    resolve_descriptor(provider_type, model_id).map(|descriptor| descriptor.vendor)
}

/// Stable public profile key: `"{vendor}/{canonical_id}"`.
///
/// The key identifies the model's identity independent of which provider
/// serves it: `("anthropic", "claude-sonnet-4-6-20260217")` and a gateway
/// alias of the same model both map to `"anthropic/claude-sonnet-4-6"`.
pub fn get_model_profile_key(provider_type: &str, model_id: &str) -> Option<String> {
    resolve_descriptor(provider_type, model_id)
        .map(|descriptor| format!("{}/{}", descriptor.vendor.slug(), descriptor.ids[0]))
}

/// The id a provider calls a registry model by, given its stable key
/// (`"{vendor}/{canonical_id}"`): the inverse of [`get_model_profile_key`].
///
/// A model has several spellings (`gpt-6.1-sol` at OpenAI,
/// `openai/gpt-6.1-sol` at OpenRouter). Among the aliases that resolve to this
/// key on `provider_type`, a gateway that names models `vendor/model` gets the
/// vendor-qualified one, and a first-party provider the bare one. `None` when
/// the provider does not offer the model under any registered spelling.
pub fn provider_model_id(provider_type: &str, key: &str) -> Option<&'static str> {
    if provider_type == "bedrock" && key.eq_ignore_ascii_case("amazon/ergo-1.0") {
        // The base model cannot be invoked in-region.
        return Some("global.amazon.ergo-1.0");
    }
    let (vendor_slug, canonical) = key.split_once('/')?;
    let descriptor = REGISTRY.iter().find(|descriptor| {
        descriptor.vendor.slug().eq_ignore_ascii_case(vendor_slug)
            && descriptor.ids[0].eq_ignore_ascii_case(canonical)
    })?;
    let offered: Vec<&'static str> = descriptor
        .ids
        .iter()
        .copied()
        .filter(|alias| {
            resolve_descriptor(provider_type, alias)
                .is_some_and(|found| std::ptr::eq(found, descriptor))
        })
        .collect();
    let qualified = offered.iter().copied().find(|alias| alias.contains('/'));
    let bare = offered.iter().copied().find(|alias| !alias.contains('/'));
    if vendor_qualified_ids(provider_type) {
        qualified.or(bare)
    } else {
        bare.or(qualified)
    }
}

/// Gateways that call models by `vendor/model`.
pub fn vendor_qualified_ids(provider_type: &str) -> bool {
    matches!(provider_type, "openrouter" | "vercel" | "cloudflare")
}

/// Look up a profile by its stable key (`"{vendor}/{canonical_id}"`).
///
/// Key lookup is provider-independent, so the returned profile is the base
/// payload without provider-surface masking (`supports_phases`/`tool_search`
/// stay as authored). Use [`get_model_profile`] when resolving for a concrete
/// provider.
pub fn get_model_profile_by_key(key: &str) -> Option<ModelProfile> {
    let (vendor_slug, canonical) = key.split_once('/')?;
    let descriptor = REGISTRY.iter().find(|descriptor| {
        descriptor.vendor.slug().eq_ignore_ascii_case(vendor_slug)
            && descriptor.ids[0].eq_ignore_ascii_case(canonical)
    })?;
    profile_data(descriptor.ids[0])
}

/// Which provider service a model belongs to. Unknown models default to
/// [`ServiceKind::Chat`].
pub fn get_model_service_kind(provider_type: &str, model_id: &str) -> ServiceKind {
    resolve_descriptor(provider_type, model_id)
        .map(|descriptor| descriptor.service)
        .unwrap_or(ServiceKind::Chat)
}

/// Profile payload keyed by canonical model id. Pure value store: provider
/// availability and vendor tagging live in `REGISTRY`, not here. The segments
/// are grouped by author for readability only — there is no provider dispatch.
fn profile_data(canonical: &str) -> Option<ModelProfile> {
    let mut profile = authored_profile_data(canonical)?;
    profile.model_card_url = model_card_url(canonical).map(str::to_string);
    Some(profile)
}

fn authored_profile_data(canonical: &str) -> Option<ModelProfile> {
    amazon_profiles::amazon_profile_data(canonical)
        .or_else(|| jev_profile_data(canonical))
        .or_else(|| openai_profile_data(canonical))
        .or_else(|| anthropic_profile_data(canonical))
        .or_else(|| gemini_profile_data(canonical))
        .or_else(|| meta_profile_data(canonical))
        .or_else(|| third_party_profile_data(canonical))
        .or_else(|| llmsim_profile_data(canonical))
        .or_else(|| image_profiles::image_profile_data(canonical))
}

mod amazon_profiles;
mod meta_profiles;
use meta_profiles::meta_profile_data;

mod model_cards;
use model_cards::model_card_url;

mod openai_profiles;
use openai_profiles::openai_profile_data;

mod third_party_profiles;
use third_party_profiles::third_party_profile_data;

/// Derive the 1M-context variant of a base Anthropic profile.
///
/// The gateway exposes `[1m]` model ids (e.g. `claude-opus-4-8[1m]`) as
/// large-context twins of the 200K base profiles. Anthropic serves the full 1M
/// window at standard per-token rates — there is no long-context premium — so
/// the variant keeps the base profile's cost verbatim (no `cost_tiers`) and
/// only raises the context limit. The display name gains a "(1M)" suffix to
/// disambiguate the two entries in the model picker; `family` is left unchanged
/// so the pair groups together. The Anthropic driver additionally sends the
/// `context-1m` beta header for these ids.
fn anthropic_1m_variant(mut profile: ModelProfile) -> ModelProfile {
    if let Some(limits) = profile.limits.as_mut() {
        limits.context = 1_000_000;
    }
    profile.name = format!("{} (1M)", profile.name);
    profile
}

fn anthropic_profile_data(model_id: &str) -> Option<ModelProfile> {
    // Assign family capabilities centrally; match arms hold model-specific data.
    anthropic_profiles::anthropic_profile_data_inner(model_id).map(|mut profile| {
        profile.tool_search = anthropic_capabilities::supports_tool_search(&profile.family);
        anthropic_capabilities::apply(&mut profile);
        profile
    })
}

mod gemini_profiles;
use gemini_profiles::gemini_profile_data;

/// Get LlmSim model profile (simulated LLM for testing)
/// Profile is modeled close to GPT-5.2 for realistic testing
fn llmsim_profile_data(model_id: &str) -> Option<ModelProfile> {
    match model_id {
        "llmsim-default" | "llmsim" => Some(ModelProfile {
            name: "LlmSim Default".into(),
            family: "llmsim".into(),
            description: None,
            release_date: Some("2025-01-01".into()),
            last_updated: Some("2025-01-01".into()),
            attachment: true,
            reasoning: true,
            temperature: false, // Like gpt-5.2
            knowledge: Some("2025-08-31".into()),
            tool_call: true,
            structured_output: true,
            open_weights: false,
            cost: Some(ModelCost {
                input: 0.00, // Free for testing
                output: 0.00,
                cache_read: Some(0.00),
                cache_write: None,
                cost_tiers: vec![],
            }),
            limits: Some(ModelLimits {
                context: 128_000,
                input: None,
                output: 64_000,
                max_media: None,
            }),
            modalities: Some(ModelModalities {
                input: vec![Modality::Text, Modality::Image],
                output: vec![Modality::Text],
            }),
            reasoning_effort: Some(reasoning_effort_gpt52()), // Same as GPT-5.2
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
        }),
        _ => None,
    }
}

#[cfg(test)]
#[path = "profiles_claude_tests.rs"]
mod claude_tests;

#[cfg(test)]
mod tests;

fn jev_profile_data(canonical: &str) -> Option<ModelProfile> {
    if canonical == "gpt-6-luna-decisions" {
        return Some(openai_decisions_profile());
    }
    if canonical == "microsoft-decision-1" {
        return Some(microsoft_decision_profile());
    }
    if canonical == "gemini-decision-2" {
        return Some(gemini_decision_profile("Gemini Decision 2", "2026-12-15"));
    }
    if canonical == "gemini-decision-1" {
        return Some(gemini_decision_profile("Gemini Decision 1", "2026-11-11"));
    }
    let mut profile = jev_profile(match canonical {
        "jev-1.16.0" => "Jev 1.16",
        "jev-1.14.0" => "Jev 1.14",
        "jev-1.13.0" => "Jev 1.13",
        "jev-latest" => "Jev Latest",
        _ => return None,
    });
    if canonical == "jev-1.14.0" {
        profile.release_date = Some("2026-10-14".into());
    }
    if canonical == "jev-1.16.0" {
        profile.release_date = Some("2026-12-16".into());
        profile.description = Some(
            "Typed calibrated decisions over text state. Long-term support (LTSafe) \
             through at least 2028-12-16."
                .into(),
        );
        // The profile keeps the standard $0.042/M rate: TypeSafe's $0.021/M
        // introductory price ends 2026-12-31 and the profile outlives it.
    }
    Some(profile)
}

// https://docs.typesafe.ai/models: input $0.042/M, output free; default 32k
// state + one question / 64k whole request. Keep the shared profile at these
// defaults: the driver does not opt in to experimental long context or images.
// Choice and Score limits: https://docs.typesafe.ai/primitives/{choice,score}.
fn jev_profile(name: &str) -> ModelProfile {
    ModelProfile {
        name: name.into(),
        family: "jev".into(),
        description: Some("Typed calibrated decisions over text state.".into()),
        release_date: None,
        last_updated: None,
        attachment: false,
        reasoning: false,
        temperature: false,
        knowledge: None,
        tool_call: false,
        structured_output: true,
        open_weights: false,
        cost: Some(crate::model_profile_data::ModelCost::new(0.042, 0.0)),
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
        decisions: Some(crate::model_profile_data::DecisionModelProfile {
            primitives: vec!["noul".into(), "choice".into(), "score".into()],
            calibrated: true,
            max_choice_options: Some(255),
            max_score_levels: Some(10),
            state_tokens: Some(32_000),
            request_tokens: Some(64_000),
        }),
        images: None,
        deprecation: None,
    }
}

/// OpenAI's Decisions API on GPT-6 Luna: input billed at $0.10 per 1M tokens,
/// output free. Limits probed live on 2026-10-06 (ten score levels); the API
/// publishes no choice or token caps.
fn openai_decisions_profile() -> ModelProfile {
    let mut profile = jev_profile("GPT-6 Luna Decisions");
    profile.family = "gpt-6-luna".into();
    profile.description = Some("OpenAI's calibrated typed decisions over text.".into());
    profile.cost = Some(crate::model_profile_data::ModelCost::new(0.10, 0.0));
    if let Some(decisions) = profile.decisions.as_mut() {
        decisions.max_choice_options = None;
        decisions.state_tokens = None;
        decisions.request_tokens = None;
    }
    profile
}

/// Microsoft-Decision-1 (Qwen3.5-9B post-trained by Microsoft): input billed
/// at $0.042 per 1M tokens, output free. One 32,768-token window holds the
/// whole request; 2-10 score levels and 2-255 choice options were confirmed
/// live on 2026-10-09.
fn microsoft_decision_profile() -> ModelProfile {
    let mut profile = jev_profile("Microsoft Decision 1");
    profile.family = "microsoft-decision".into();
    profile.description = Some("Microsoft's calibrated typed decisions over text.".into());
    profile.release_date = Some("2026-10-09".into());
    if let Some(decisions) = profile.decisions.as_mut() {
        decisions.state_tokens = None;
        decisions.request_tokens = Some(32_768);
    }
    profile
}

/// https://aistudio.google.com/docs/models/gemini-decision-2 and
/// https://aistudio.google.com/docs/decisions-api: both versions have input
/// billed at $0.10 per 1M tokens, output free. One 262,144-token window holds
/// the input and every question. The API takes 2-255 choice options and score
/// levels; profiles keep System One's ten-level cap, which the driver enforces.
/// It also reads images, audio, video and PDFs attached to a request.
fn gemini_decision_profile(name: &str, release_date: &str) -> ModelProfile {
    use crate::model_profile_data::types::{Modality, ModelModalities};
    let mut profile = jev_profile(name);
    profile.family = "gemini-decision".into();
    profile.description = Some(
        "Google's calibrated typed decisions over text, images, audio, video and PDFs.".into(),
    );
    profile.attachment = true;
    profile.modalities = Some(ModelModalities {
        input: vec![
            Modality::Text,
            Modality::Image,
            Modality::Audio,
            Modality::Video,
            Modality::Pdf,
        ],
        output: Vec::new(),
    });
    profile.release_date = Some(release_date.into());
    profile.cost = Some(crate::model_profile_data::ModelCost::new(0.10, 0.0));
    if let Some(decisions) = profile.decisions.as_mut() {
        decisions.state_tokens = None;
        decisions.request_tokens = Some(262_144);
    }
    profile
}
