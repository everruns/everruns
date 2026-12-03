//! Model identity, capability metadata, and the offline profile registry.
//!
//! Provider identity is a wire-id string such as `"openai"` or `"anthropic"`.
//! The [`crate::model_profiles`] adapters accept typed [`crate::DriverId`] values.
//!
//! ```
//! use everruns_contracts::model_profile_data::get_model_profile;
//! let profile = get_model_profile("anthropic", "claude-sonnet-5").expect("known model");
//! assert_eq!(profile.family, "claude-sonnet-5");
//! ```

mod decision_models;
pub use decision_models::openrouter_decision_model_id;

pub mod profiles;
mod reliable_context;
mod types;

pub use reliable_context::reliable_context_tokens;

pub use profiles::{
    CostBreakdown, ModelProfileEntry, all_profile_entries, all_profiles,
    cache_write_1h_surcharge_usd, estimate_cost_breakdown_usd, estimate_cost_usd,
    estimate_cost_usd_for_speed, get_model_profile, get_model_profile_by_key,
    get_model_profile_key, get_model_service_kind, get_model_vendor, profile_entries_for_provider,
    profiles_for_provider, provider_model_id, selected_profiles, selected_profiles_for_provider,
    vendor_qualified_ids,
};
pub use types::{
    CLEAR_AT_PARAMETER, CostTier, DecisionModelProfile, GifLimits, INLINE_TOOL_ADDITIONS_PARAMETER,
    INLINE_TOOL_CHANGES_PARAMETER, ImageModelProfile, MID_CONVERSATION_SYSTEM_PARAMETER, Modality,
    ModelCost, ModelDeprecation, ModelLimits, ModelModalities, ModelProfile, ModelVendor,
    ReasoningEffort, ReasoningEffortConfig, ReasoningEffortValue, ServiceKind, Speed, SpeedConfig,
    SpeedValue, Verbosity, VerbosityConfig, VerbosityValue,
};
