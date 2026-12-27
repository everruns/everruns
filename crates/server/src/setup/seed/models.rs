//! Built-in LLM model catalogue seeded into the default org's providers.
//!
// Split out of `seed.rs` to keep that file under its size ratchet; the
// seeding logic that consumes `SEED_MODELS` stays there.

use super::seed_ids;
use uuid::Uuid;

// New seed identities must not replace existing saved-model identities.
const GPT_6_2_SOL: Uuid = crate::platform::PLATFORM_DEFAULT_MODEL_ID;
const GPT_6_3_ASTRA: Uuid = Uuid::from_u128(0x01933b5a_0000_7000_8000_000000000231);
const GPT_6_2_ASTRA: Uuid = Uuid::from_u128(0x01933b5a_0000_7000_8000_000000000230);
const GEMINI_4_HYDROGEN: Uuid = Uuid::from_u128(0x01933b5a_0000_7000_8000_00000000060c);
const GEMINI_4_CARBON: Uuid = Uuid::from_u128(0x01933b5a_0000_7000_8000_00000000060d);
const GEMINI_4_NEON: Uuid = Uuid::from_u128(0x01933b5a_0000_7000_8000_00000000060e);

const CLAUDE_OPUS_5_6: Uuid = Uuid::from_u128(0x01933b5a_0000_7000_8000_000000000314);
const CLAUDE_SONNET_5_6: Uuid = Uuid::from_u128(0x01933b5a_0000_7000_8000_000000000315);
const CLAUDE_OPUS_5_6_1M: Uuid = Uuid::from_u128(0x01933b5a_0000_7000_8000_0000000003ae);
const CLAUDE_SONNET_5_6_1M: Uuid = Uuid::from_u128(0x01933b5a_0000_7000_8000_0000000003af);

const BEDROCK_ERGO_GLOBAL: Uuid = Uuid::from_u128(0x01933b5a_0000_7000_8000_000000000707);
const BEDROCK_ERGO_US: Uuid = Uuid::from_u128(0x01933b5a_0000_7000_8000_000000000708);
const BEDROCK_CLAUDE_OPUS_5_6: Uuid = Uuid::from_u128(0x01933b5a_0000_7000_8000_000000000709);
const BEDROCK_CLAUDE_SONNET_5_6: Uuid = Uuid::from_u128(0x01933b5a_0000_7000_8000_00000000070a);

/// Seed LLM model definition
pub(super) struct SeedModel {
    pub(super) id: Uuid,
    pub(super) provider_id: Uuid,
    pub(super) model_id: &'static str,
    pub(super) display_name: &'static str,
    pub(super) enabled: bool,
    pub(super) is_favorite: bool,
}

/// Built-in seed models
pub(super) const SEED_MODELS: &[SeedModel] = &[
    // OpenAI embeddings. Knowledge indexes require a concrete embedding model,
    // so the default catalog must contain one even before provider discovery.
    SeedModel {
        id: seed_ids::TEXT_EMBEDDING_3_SMALL,
        provider_id: seed_ids::OPENAI_PROVIDER,
        model_id: "text-embedding-3-small",
        display_name: "Text Embedding 3 Small",
        enabled: true,
        is_favorite: true,
    },
    // OpenAI Realtime series
    SeedModel {
        id: seed_ids::GPT_REALTIME_2,
        provider_id: seed_ids::OPENAI_PROVIDER,
        model_id: "gpt-realtime-2",
        display_name: "GPT Realtime 2",
        enabled: false,
        is_favorite: false,
    },
    // OpenAI GPT-5.6 series (Sol / Terra / Luna)
    SeedModel {
        id: seed_ids::GPT_5_6_SOL,
        provider_id: seed_ids::OPENAI_PROVIDER,
        model_id: "gpt-5.6-sol",
        display_name: "GPT-5.6 Sol",
        enabled: true,     // Enabled by default
        is_favorite: true, // Favorite model
    },
    SeedModel {
        id: seed_ids::GPT_5_6_TERRA,
        provider_id: seed_ids::OPENAI_PROVIDER,
        model_id: "gpt-5.6-terra",
        display_name: "GPT-5.6 Terra",
        enabled: true,     // Enabled by default
        is_favorite: true, // Favorite model
    },
    SeedModel {
        id: seed_ids::GPT_5_6_LUNA,
        provider_id: seed_ids::OPENAI_PROVIDER,
        model_id: "gpt-5.6-luna",
        display_name: "GPT-5.6 Luna",
        enabled: true, // Enabled by default
        is_favorite: false,
    },
    // Current GPT-6 recommendations; retain previous IDs for saved sessions.
    SeedModel {
        id: GPT_6_2_SOL,
        provider_id: seed_ids::OPENAI_PROVIDER,
        model_id: "gpt-6.2-sol",
        display_name: "GPT-6.2 Sol",
        enabled: true,
        is_favorite: true,
    },
    SeedModel {
        id: GPT_6_3_ASTRA,
        provider_id: seed_ids::OPENAI_PROVIDER,
        model_id: "gpt-6.3-astra",
        display_name: "GPT-6.3 Astra",
        enabled: true,
        is_favorite: true,
    },
    SeedModel {
        id: GPT_6_2_ASTRA,
        provider_id: seed_ids::OPENAI_PROVIDER,
        model_id: "gpt-6.2-astra",
        display_name: "GPT-6.2 Astra",
        enabled: true,
        is_favorite: false,
    },
    // OpenAI GPT-6 series (Astra / Sol / Luna, and the GPT-6.1 Sol refresh)
    SeedModel {
        id: seed_ids::GPT_6_1_SOL,
        provider_id: seed_ids::OPENAI_PROVIDER,
        model_id: "gpt-6.1-sol",
        display_name: "GPT-6.1 Sol",
        enabled: true,      // Enabled by default
        is_favorite: false, // Superseded by GPT-6.2 Sol
    },
    SeedModel {
        id: seed_ids::GPT_6_1_TERRA,
        provider_id: seed_ids::OPENAI_PROVIDER,
        model_id: "gpt-6.1-terra",
        display_name: "GPT-6.1 Terra",
        enabled: true,
        is_favorite: false,
    },
    SeedModel {
        // Retained for saved sessions, superseded by GPT-6.2 Astra.
        id: seed_ids::GPT_6_ASTRA,
        provider_id: seed_ids::OPENAI_PROVIDER,
        model_id: "gpt-6-astra",
        display_name: "GPT-6 Astra",
        enabled: true, // Enabled by default
        is_favorite: false,
    },
    SeedModel {
        id: seed_ids::GPT_6_SOL,
        provider_id: seed_ids::OPENAI_PROVIDER,
        model_id: "gpt-6-sol",
        display_name: "GPT-6 Sol",
        // Keep the legacy model available without recommending it over GPT-6.2 Sol.
        enabled: true,
        is_favorite: false,
    },
    SeedModel {
        id: seed_ids::GPT_6_LUNA,
        provider_id: seed_ids::OPENAI_PROVIDER,
        model_id: "gpt-6-luna",
        display_name: "GPT-6 Luna",
        enabled: true,     // Enabled by default
        is_favorite: true, // Favorite model
    },
    // OpenAI GPT-5.5 series
    SeedModel {
        id: seed_ids::GPT_5_5,
        provider_id: seed_ids::OPENAI_PROVIDER,
        model_id: "gpt-5.5",
        display_name: "GPT-5.5",
        enabled: true,     // Enabled by default
        is_favorite: true, // Favorite model
    },
    SeedModel {
        id: seed_ids::GPT_5_5_PRO,
        provider_id: seed_ids::OPENAI_PROVIDER,
        model_id: "gpt-5.5-pro",
        display_name: "GPT-5.5 Pro",
        enabled: false,
        is_favorite: true, // Favorite model
    },
    // OpenAI GPT-5.4 series
    SeedModel {
        id: seed_ids::GPT_5_4,
        provider_id: seed_ids::OPENAI_PROVIDER,
        model_id: "gpt-5.4",
        display_name: "GPT-5.4",
        enabled: true,     // Enabled by default
        is_favorite: true, // Favorite model
    },
    SeedModel {
        id: seed_ids::GPT_5_4_PRO,
        provider_id: seed_ids::OPENAI_PROVIDER,
        model_id: "gpt-5.4-pro",
        display_name: "GPT-5.4 Pro",
        enabled: false,
        is_favorite: true, // Favorite model
    },
    SeedModel {
        id: seed_ids::GPT_5_4_MINI,
        provider_id: seed_ids::OPENAI_PROVIDER,
        model_id: "gpt-5.4-mini",
        display_name: "GPT-5.4 mini",
        enabled: true,
        is_favorite: true, // Favorite model
    },
    SeedModel {
        id: seed_ids::GPT_5_4_NANO,
        provider_id: seed_ids::OPENAI_PROVIDER,
        model_id: "gpt-5.4-nano",
        display_name: "GPT-5.4 nano",
        enabled: false,
        is_favorite: false,
    },
    // OpenAI GPT-5.2 series
    SeedModel {
        id: seed_ids::GPT_5_2,
        provider_id: seed_ids::OPENAI_PROVIDER,
        model_id: "gpt-5.2",
        display_name: "GPT-5.2",
        enabled: false,
        is_favorite: true, // Favorite model
    },
    SeedModel {
        id: seed_ids::GPT_5_2_PRO,
        provider_id: seed_ids::OPENAI_PROVIDER,
        model_id: "gpt-5.2-pro",
        display_name: "GPT-5.2 Pro",
        enabled: false,
        is_favorite: true, // Favorite model
    },
    // OpenAI GPT-5.1 series
    SeedModel {
        id: seed_ids::GPT_5_1,
        provider_id: seed_ids::OPENAI_PROVIDER,
        model_id: "gpt-5.1",
        display_name: "GPT-5.1",
        enabled: false,
        is_favorite: false,
    },
    // OpenAI GPT-5 series
    SeedModel {
        id: seed_ids::GPT_5_MINI,
        provider_id: seed_ids::OPENAI_PROVIDER,
        model_id: "gpt-5-mini",
        display_name: "GPT-5 mini",
        enabled: false,
        is_favorite: false,
    },
    SeedModel {
        id: seed_ids::GPT_5,
        provider_id: seed_ids::OPENAI_PROVIDER,
        model_id: "gpt-5",
        display_name: "GPT-5",
        enabled: false,
        is_favorite: false,
    },
    SeedModel {
        id: seed_ids::GPT_5_NANO,
        provider_id: seed_ids::OPENAI_PROVIDER,
        model_id: "gpt-5-nano",
        display_name: "GPT-5 nano",
        enabled: false,
        is_favorite: false,
    },
    SeedModel {
        id: seed_ids::GPT_5_PRO,
        provider_id: seed_ids::OPENAI_PROVIDER,
        model_id: "gpt-5-pro",
        display_name: "GPT-5 Pro",
        enabled: false,
        is_favorite: false,
    },
    // OpenAI GPT-4.1 series
    SeedModel {
        id: seed_ids::GPT_4_1,
        provider_id: seed_ids::OPENAI_PROVIDER,
        model_id: "gpt-4.1",
        display_name: "GPT-4.1",
        enabled: false,
        is_favorite: false,
    },
    SeedModel {
        id: seed_ids::GPT_4_1_MINI,
        provider_id: seed_ids::OPENAI_PROVIDER,
        model_id: "gpt-4.1-mini",
        display_name: "GPT-4.1 mini",
        enabled: false,
        is_favorite: false,
    },
    // OpenAI Reasoning models (o-series)
    SeedModel {
        id: seed_ids::O3,
        provider_id: seed_ids::OPENAI_PROVIDER,
        model_id: "o3",
        display_name: "o3",
        enabled: false,
        is_favorite: false,
    },
    SeedModel {
        id: seed_ids::O3_PRO,
        provider_id: seed_ids::OPENAI_PROVIDER,
        model_id: "o3-pro",
        display_name: "o3 Pro",
        enabled: false,
        is_favorite: false,
    },
    // Anthropic current-gen (Fable 5.2, Fable 5.1, Opus 5.6, Opus 5.5, Opus 5, Sonnet 5.6, Sonnet 5.5, Sonnet 5, Opus 4.8)
    SeedModel {
        // Fable 5.2 is Anthropic's top tier above Opus (successor to Fable 5.1).
        // Priced well above Opus 5.6, so Opus 5.6 stays the recommended default
        // while Fable 5.2 is available for the hardest reasoning and long-horizon
        // agentic work. Mythos 5.2 (same model, verified orgs only) is not seeded.
        id: seed_ids::CLAUDE_FABLE_5_2,
        provider_id: seed_ids::ANTHROPIC_PROVIDER,
        model_id: "claude-fable-5-2",
        display_name: "Claude Fable 5.2",
        enabled: true,     // Enabled by default
        is_favorite: true, // Favorite model
    },
    SeedModel {
        // 1M-context twin of the 200K base above (driver sends the `context-1m`
        // beta header for `[1m]` ids).
        id: seed_ids::CLAUDE_FABLE_5_2_1M,
        provider_id: seed_ids::ANTHROPIC_PROVIDER,
        model_id: "claude-fable-5-2[1m]",
        display_name: "Claude Fable 5.2 (1M)",
        enabled: true,     // Enabled by default
        is_favorite: true, // Favorite model
    },
    SeedModel {
        // Fable 5.1 is the previous Fable release, kept enabled for existing
        // agents (Fable 5 is intentionally not seeded).
        id: seed_ids::CLAUDE_FABLE_5_1,
        provider_id: seed_ids::ANTHROPIC_PROVIDER,
        model_id: "claude-fable-5-1",
        display_name: "Claude Fable 5.1",
        enabled: true,     // Enabled by default
        is_favorite: true, // Favorite model
    },
    SeedModel {
        // 1M-context twin of the 200K base above (driver sends the `context-1m`
        // beta header for `[1m]` ids).
        id: seed_ids::CLAUDE_FABLE_5_1_1M,
        provider_id: seed_ids::ANTHROPIC_PROVIDER,
        model_id: "claude-fable-5-1[1m]",
        display_name: "Claude Fable 5.1 (1M)",
        enabled: true,     // Enabled by default
        is_favorite: true, // Favorite model
    },
    SeedModel {
        // Opus 5.6 is the current Opus flagship: the recommended Anthropic model.
        id: CLAUDE_OPUS_5_6,
        provider_id: seed_ids::ANTHROPIC_PROVIDER,
        model_id: "claude-opus-5-6",
        display_name: "Claude Opus 5.6",
        enabled: true,     // Enabled by default
        is_favorite: true, // Favorite model
    },
    SeedModel {
        // 1M-context twin (driver sends the `context-1m` beta header).
        id: CLAUDE_OPUS_5_6_1M,
        provider_id: seed_ids::ANTHROPIC_PROVIDER,
        model_id: "claude-opus-5-6[1m]",
        display_name: "Claude Opus 5.6 (1M)",
        enabled: true,     // Enabled by default
        is_favorite: true, // Favorite model
    },
    SeedModel {
        // Opus 5.5 is the previous Opus, kept enabled for existing agents and for
        // organizations on zero data retention, which Opus 5.6 rejects.
        id: seed_ids::CLAUDE_OPUS_5_5,
        provider_id: seed_ids::ANTHROPIC_PROVIDER,
        model_id: "claude-opus-5-5",
        display_name: "Claude Opus 5.5",
        enabled: true,     // Enabled by default
        is_favorite: true, // Favorite model
    },
    SeedModel {
        // 1M-context twin of the 200K base above (driver sends the `context-1m`
        // beta header for `[1m]` ids).
        id: seed_ids::CLAUDE_OPUS_5_5_1M,
        provider_id: seed_ids::ANTHROPIC_PROVIDER,
        model_id: "claude-opus-5-5[1m]",
        display_name: "Claude Opus 5.5 (1M)",
        enabled: true,     // Enabled by default
        is_favorite: true, // Favorite model
    },
    SeedModel {
        // Opus 5 is the previous Opus flagship, kept enabled for existing agents.
        id: seed_ids::CLAUDE_OPUS_5,
        provider_id: seed_ids::ANTHROPIC_PROVIDER,
        model_id: "claude-opus-5",
        display_name: "Claude Opus 5",
        enabled: true,     // Enabled by default
        is_favorite: true, // Favorite model
    },
    SeedModel {
        // 1M-context twin of the 200K base above (driver sends the `context-1m`
        // beta header for `[1m]` ids). Keeps a 1M Opus in the default picker
        // alongside the bare `claude-opus-5` 200K variant.
        id: seed_ids::CLAUDE_OPUS_5_1M,
        provider_id: seed_ids::ANTHROPIC_PROVIDER,
        model_id: "claude-opus-5[1m]",
        display_name: "Claude Opus 5 (1M)",
        enabled: true,     // Enabled by default
        is_favorite: true, // Favorite model
    },
    SeedModel {
        id: seed_ids::CLAUDE_OPUS_4_8,
        provider_id: seed_ids::ANTHROPIC_PROVIDER,
        model_id: "claude-opus-4-8",
        display_name: "Claude Opus 4.8",
        enabled: true,     // Enabled by default
        is_favorite: true, // Favorite model
    },
    SeedModel {
        // Sonnet 5.6 is the current Sonnet: the favorite everyday Anthropic model.
        id: CLAUDE_SONNET_5_6,
        provider_id: seed_ids::ANTHROPIC_PROVIDER,
        model_id: "claude-sonnet-5-6",
        display_name: "Claude Sonnet 5.6",
        enabled: true,     // Enabled by default
        is_favorite: true, // Favorite model
    },
    SeedModel {
        // 1M-context twin (driver sends the `context-1m` beta header).
        id: CLAUDE_SONNET_5_6_1M,
        provider_id: seed_ids::ANTHROPIC_PROVIDER,
        model_id: "claude-sonnet-5-6[1m]",
        display_name: "Claude Sonnet 5.6 (1M)",
        enabled: true,     // Enabled by default
        is_favorite: true, // Favorite model
    },
    SeedModel {
        // Sonnet 5.5 is the previous Sonnet, kept enabled for existing agents.
        id: seed_ids::CLAUDE_SONNET_5_5,
        provider_id: seed_ids::ANTHROPIC_PROVIDER,
        model_id: "claude-sonnet-5-5",
        display_name: "Claude Sonnet 5.5",
        enabled: true,     // Enabled by default
        is_favorite: true, // Favorite model
    },
    SeedModel {
        // 1M-context twin of the 200K base above (driver sends the `context-1m`
        // beta header for `[1m]` ids).
        id: seed_ids::CLAUDE_SONNET_5_5_1M,
        provider_id: seed_ids::ANTHROPIC_PROVIDER,
        model_id: "claude-sonnet-5-5[1m]",
        display_name: "Claude Sonnet 5.5 (1M)",
        enabled: true,     // Enabled by default
        is_favorite: true, // Favorite model
    },
    SeedModel {
        // Sonnet 5 is the previous Sonnet, kept enabled for existing agents.
        id: seed_ids::CLAUDE_SONNET_5,
        provider_id: seed_ids::ANTHROPIC_PROVIDER,
        model_id: "claude-sonnet-5",
        display_name: "Claude Sonnet 5",
        enabled: true,     // Enabled by default
        is_favorite: true, // Favorite model
    },
    SeedModel {
        // 1M-context twin of the 200K base above (driver sends the `context-1m`
        // beta header for `[1m]` ids). Keeps a 1M Sonnet in the default picker
        // now that the bare `claude-sonnet-5` profile is the 200K variant.
        id: seed_ids::CLAUDE_SONNET_5_1M,
        provider_id: seed_ids::ANTHROPIC_PROVIDER,
        model_id: "claude-sonnet-5[1m]",
        display_name: "Claude Sonnet 5 (1M)",
        enabled: true,     // Enabled by default
        is_favorite: true, // Favorite model
    },
    // Anthropic Claude 4.7 / 4.6 series
    SeedModel {
        id: seed_ids::CLAUDE_OPUS_4_7,
        provider_id: seed_ids::ANTHROPIC_PROVIDER,
        model_id: "claude-opus-4-7",
        display_name: "Claude Opus 4.7",
        enabled: true,     // Enabled by default
        is_favorite: true, // Favorite model
    },
    SeedModel {
        // 1M-context twin of the 200K base above (driver sends the `context-1m`
        // beta header for `[1m]` ids). Keeps a 1M Opus in the default picker
        // now that the bare `claude-opus-4-7` profile is the 200K variant.
        id: seed_ids::CLAUDE_OPUS_4_7_1M,
        provider_id: seed_ids::ANTHROPIC_PROVIDER,
        model_id: "claude-opus-4-7[1m]",
        display_name: "Claude Opus 4.7 (1M)",
        enabled: true,     // Enabled by default
        is_favorite: true, // Favorite model
    },
    SeedModel {
        id: seed_ids::CLAUDE_SONNET_4_6,
        provider_id: seed_ids::ANTHROPIC_PROVIDER,
        model_id: "claude-sonnet-4-6",
        display_name: "Claude Sonnet 4.6",
        enabled: false,    // Superseded by Sonnet 5
        is_favorite: true, // Favorite model
    },
    SeedModel {
        // Haiku 5.5 is the current Haiku: the fast, low-cost favorite.
        id: seed_ids::CLAUDE_HAIKU_5_5,
        provider_id: seed_ids::ANTHROPIC_PROVIDER,
        model_id: "claude-haiku-5-5",
        display_name: "Claude Haiku 5.5",
        enabled: true,     // Enabled by default
        is_favorite: true, // Favorite model
    },
    SeedModel {
        // 1M-context twin of the 200K base above (driver sends the `context-1m`
        // beta header for `[1m]` ids).
        id: seed_ids::CLAUDE_HAIKU_5_5_1M,
        provider_id: seed_ids::ANTHROPIC_PROVIDER,
        model_id: "claude-haiku-5-5[1m]",
        display_name: "Claude Haiku 5.5 (1M)",
        enabled: true,     // Enabled by default
        is_favorite: true, // Favorite model
    },
    SeedModel {
        id: seed_ids::CLAUDE_HAIKU_4_6,
        provider_id: seed_ids::ANTHROPIC_PROVIDER,
        model_id: "claude-haiku-4-6-20260301",
        display_name: "Claude Haiku 4.6",
        enabled: true,     // Enabled by default
        is_favorite: true, // Favorite model
    },
    // Anthropic Claude 4.5 series
    SeedModel {
        id: seed_ids::CLAUDE_OPUS_4_5,
        provider_id: seed_ids::ANTHROPIC_PROVIDER,
        model_id: "claude-opus-4-5",
        display_name: "Claude Opus 4.5",
        enabled: false,
        is_favorite: true, // Favorite model
    },
    SeedModel {
        id: seed_ids::CLAUDE_HAIKU_4_5,
        provider_id: seed_ids::ANTHROPIC_PROVIDER,
        model_id: "claude-haiku-4-5",
        display_name: "Claude Haiku 4.5",
        enabled: false,
        is_favorite: true, // Favorite model
    },
    // Anthropic Claude 4 series
    // Google Gemini 4 series
    SeedModel {
        id: GEMINI_4_HYDROGEN,
        provider_id: seed_ids::GEMINI_PROVIDER,
        model_id: "gemini-4-hydrogen",
        display_name: "Gemini 4 Hydrogen",
        enabled: true,
        is_favorite: true,
    },
    SeedModel {
        id: GEMINI_4_NEON,
        provider_id: seed_ids::GEMINI_PROVIDER,
        model_id: "gemini-4-neon",
        display_name: "Gemini 4 Neon",
        enabled: true,
        is_favorite: true,
    },
    SeedModel {
        id: GEMINI_4_CARBON,
        provider_id: seed_ids::GEMINI_PROVIDER,
        model_id: "gemini-4-carbon",
        display_name: "Gemini 4 Carbon",
        enabled: true,
        is_favorite: false,
    },
    SeedModel {
        id: seed_ids::GEMINI_4_ARGON,
        provider_id: seed_ids::GEMINI_PROVIDER,
        model_id: "gemini-4-argon",
        display_name: "Gemini 4 Argon",
        enabled: true,
        is_favorite: true,
    },
    // Google Gemini 3.x series
    SeedModel {
        id: seed_ids::GEMINI_38_FLASH,
        provider_id: seed_ids::GEMINI_PROVIDER,
        model_id: "gemini-3.8-flash",
        display_name: "Gemini 3.8 Flash",
        enabled: false,
        is_favorite: true, // Favorite model
    },
    SeedModel {
        id: seed_ids::GEMINI_37_FLASH,
        provider_id: seed_ids::GEMINI_PROVIDER,
        model_id: "gemini-3.7-flash",
        display_name: "Gemini 3.7 Flash",
        enabled: false,
        is_favorite: false,
    },
    SeedModel {
        id: seed_ids::GEMINI_36_FLASH,
        provider_id: seed_ids::GEMINI_PROVIDER,
        model_id: "gemini-3.6-flash",
        display_name: "Gemini 3.6 Flash",
        enabled: false,
        is_favorite: false,
    },
    SeedModel {
        id: seed_ids::GEMINI_31_PRO_PREVIEW,
        provider_id: seed_ids::GEMINI_PROVIDER,
        model_id: "gemini-3.1-pro-preview",
        display_name: "Gemini 3.1 Pro Preview",
        enabled: false,
        is_favorite: true, // Favorite model
    },
    SeedModel {
        id: seed_ids::GEMINI_35_FLASH,
        provider_id: seed_ids::GEMINI_PROVIDER,
        model_id: "gemini-3.5-flash",
        display_name: "Gemini 3.5 Flash",
        enabled: false,
        is_favorite: true, // Favorite model
    },
    SeedModel {
        id: seed_ids::GEMINI_35_FLASH_LITE,
        provider_id: seed_ids::GEMINI_PROVIDER,
        model_id: "gemini-3.5-flash-lite",
        display_name: "Gemini 3.5 Flash Lite",
        enabled: false,
        is_favorite: false,
    },
    SeedModel {
        id: seed_ids::GEMINI_31_FLASH_LITE,
        provider_id: seed_ids::GEMINI_PROVIDER,
        model_id: "gemini-3.1-flash-lite",
        display_name: "Gemini 3.1 Flash Lite",
        enabled: false,
        is_favorite: false,
    },
    // Google Gemini 2.x series (superseded)
    SeedModel {
        id: seed_ids::GEMINI_25_PRO,
        provider_id: seed_ids::GEMINI_PROVIDER,
        model_id: "gemini-2.5-pro",
        display_name: "Gemini 2.5 Pro",
        enabled: false,
        is_favorite: false,
    },
    SeedModel {
        id: seed_ids::GEMINI_25_FLASH,
        provider_id: seed_ids::GEMINI_PROVIDER,
        model_id: "gemini-2.5-flash",
        display_name: "Gemini 2.5 Flash",
        enabled: false,
        is_favorite: false,
    },
    // AWS Bedrock (ConverseStream API).
    SeedModel {
        id: BEDROCK_ERGO_GLOBAL,
        provider_id: seed_ids::BEDROCK_PROVIDER,
        model_id: "global.amazon.ergo-1.0",
        display_name: "Amazon Ergo 1.0 (Global)",
        enabled: false,
        is_favorite: false,
    },
    SeedModel {
        id: BEDROCK_ERGO_US,
        provider_id: seed_ids::BEDROCK_PROVIDER,
        model_id: "us.amazon.ergo-1.0",
        display_name: "Amazon Ergo 1.0 (US)",
        enabled: false,
        is_favorite: false,
    },
    //
    // Current Claude models have no in-region Bedrock availability at all — only
    // the geo (`us.`/`eu.`/`au.`) and global cross-region inference profiles — so
    // the bare `anthropic.claude-*` ids would fail everywhere. `global.` is the
    // one prefix offered in every commercial region, which makes it the only
    // sound default for a seed. Accounts with data-residency requirements (or on
    // GovCloud, where global is unavailable) should add the matching geo id
    // instead.
    SeedModel {
        id: BEDROCK_CLAUDE_OPUS_5_6,
        provider_id: seed_ids::BEDROCK_PROVIDER,
        model_id: "global.anthropic.claude-opus-5-6",
        display_name: "Claude Opus 5.6 (Bedrock)",
        enabled: false,
        is_favorite: false,
    },
    SeedModel {
        id: BEDROCK_CLAUDE_SONNET_5_6,
        provider_id: seed_ids::BEDROCK_PROVIDER,
        model_id: "global.anthropic.claude-sonnet-5-6",
        display_name: "Claude Sonnet 5.6 (Bedrock)",
        enabled: false,
        is_favorite: false,
    },
    SeedModel {
        id: seed_ids::BEDROCK_CLAUDE_OPUS_5_5,
        provider_id: seed_ids::BEDROCK_PROVIDER,
        model_id: "global.anthropic.claude-opus-5-5",
        display_name: "Claude Opus 5.5 (Bedrock)",
        enabled: false,
        is_favorite: false,
    },
    SeedModel {
        id: seed_ids::BEDROCK_CLAUDE_OPUS_5,
        provider_id: seed_ids::BEDROCK_PROVIDER,
        model_id: "global.anthropic.claude-opus-5",
        display_name: "Claude Opus 5 (Bedrock)",
        enabled: false,
        is_favorite: false,
    },
    SeedModel {
        id: seed_ids::BEDROCK_CLAUDE_SONNET_5_5,
        provider_id: seed_ids::BEDROCK_PROVIDER,
        model_id: "global.anthropic.claude-sonnet-5-5",
        display_name: "Claude Sonnet 5.5 (Bedrock)",
        enabled: false,
        is_favorite: false,
    },
    SeedModel {
        id: seed_ids::BEDROCK_CLAUDE_SONNET_5,
        provider_id: seed_ids::BEDROCK_PROVIDER,
        model_id: "global.anthropic.claude-sonnet-5",
        display_name: "Claude Sonnet 5 (Bedrock)",
        enabled: false,
        is_favorite: false,
    },
    // LlmSim (simulated LLM for testing)
    SeedModel {
        id: seed_ids::LLMSIM_DEFAULT,
        provider_id: seed_ids::LLMSIM_PROVIDER,
        model_id: "llmsim-default",
        display_name: "LlmSim Default",
        enabled: false,
        is_favorite: false,
    },
    SeedModel {
        id: seed_ids::LLMSIM_LATENCY,
        provider_id: seed_ids::LLMSIM_PROVIDER,
        model_id: "llmsim-latency",
        display_name: "LlmSim Latency",
        enabled: false,
        is_favorite: false,
    },
    SeedModel {
        id: seed_ids::LLMSIM_REALISTIC,
        provider_id: seed_ids::LLMSIM_PROVIDER,
        model_id: "llmsim-realistic",
        display_name: "LlmSim Realistic",
        enabled: false,
        is_favorite: false,
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gpt_6_refresh_preserves_model_identities_and_luna_default() {
        let mut ids = std::collections::HashSet::new();
        for model in SEED_MODELS {
            assert!(
                ids.insert(model.id),
                "duplicate seed id: {}",
                model.model_id
            );
        }
        let openai = |id| {
            SEED_MODELS
                .iter()
                .find(|model| {
                    model.provider_id == seed_ids::OPENAI_PROVIDER && model.model_id == id
                })
                .expect("seed model exists")
        };
        for id in ["gpt-6.2-sol", "gpt-6.3-astra", "gpt-6-luna"] {
            assert!(openai(id).enabled);
            assert!(openai(id).is_favorite);
        }
        for (id, seed_id) in [
            ("gpt-6.1-sol", seed_ids::GPT_6_1_SOL),
            ("gpt-6.2-astra", GPT_6_2_ASTRA),
            ("gpt-6-astra", seed_ids::GPT_6_ASTRA),
        ] {
            assert_eq!(openai(id).id, seed_id);
            assert!(openai(id).enabled);
            assert!(!openai(id).is_favorite);
        }
    }
}
