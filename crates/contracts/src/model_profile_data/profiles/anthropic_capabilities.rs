use crate::model_profile_data::types::{
    CLEAR_AT_PARAMETER, INLINE_TOOL_CHANGES_PARAMETER, MID_CONVERSATION_SYSTEM_PARAMETER,
    ModelProfile,
};

pub(super) fn apply(profile: &mut ModelProfile) {
    if matches!(
        profile.family.as_str(),
        "claude-fable-5-2"
            | "claude-mythos-5-2"
            | "claude-fable-5-1"
            | "claude-fable-5"
            | "claude-opus-5-6"
            | "claude-opus-5-5"
            | "claude-opus-5"
            | "claude-sonnet-5-6"
            | "claude-sonnet-5-5"
            | "claude-sonnet-5"
            | "claude-haiku-5-5"
            | "claude-opus-4-8"
    ) {
        profile.supported_parameters.push("async_tools".into());
    }

    // Opus 5.6 is left out: no fast mode on the Claude API (see `speed`).
    if matches!(
        profile.family.as_str(),
        "claude-opus-5-5" | "claude-fable-5-2" | "claude-mythos-5-2"
    ) {
        profile.speed = Some(super::speed::speed_anthropic_fast());
    }
    profile.supports_server_compaction = matches!(
        profile.family.as_str(),
        "claude-fable-5-1"
            | "claude-fable-5"
            | "claude-opus-5"
            | "claude-opus-4-8"
            | "claude-opus-4-7"
            | "claude-opus-4-6"
            | "claude-sonnet-5"
            | "claude-sonnet-4-6"
    );
    if !matches!(
        profile.family.as_str(),
        "claude-fable-5-2"
            | "claude-mythos-5-2"
            | "claude-fable-5-1"
            | "claude-fable-5"
            | "claude-opus-5-6"
            | "claude-opus-5-5"
            | "claude-opus-5"
            | "claude-opus-4-8"
            | "claude-sonnet-5-6"
            | "claude-sonnet-5-5"
            | "claude-haiku-5-5"
    ) {
        return;
    }
    let mut parameters = vec![MID_CONVERSATION_SYSTEM_PARAMETER, CLEAR_AT_PARAMETER];
    // Inline tool changes: only the families a live round trip verified (cache
    // kept across a `tool_addition`, 2026-10-06 and 2026-10-12, the latter by
    // `test_anthropic_tool_reveal_keeps_prompt_cache`; the 5.6 models 2026-12-21).
    // Sonnet 5 and Haiku 4.5 stay off: their call after a reveal wrote the prefix
    // again in at least one of two runs. Add others the same way.
    if matches!(
        profile.family.as_str(),
        "claude-opus-5-6"
            | "claude-opus-5-5"
            | "claude-sonnet-5-6"
            | "claude-sonnet-5-5"
            | "claude-fable-5-1"
            | "claude-opus-5"
            | "claude-opus-4-8"
            | "claude-haiku-5-5"
    ) {
        parameters.push(INLINE_TOOL_CHANGES_PARAMETER);
    }
    for parameter in parameters {
        if !profile.supports_parameter(parameter) {
            profile.supported_parameters.push(parameter.to_string());
        }
    }
}

/// Whether a Claude model `family` supports Anthropic's hosted tool_search
/// (the `tool_search_tool_*_20251119` server tools). Per docs.claude.com, this
/// is Sonnet 4.0+, Opus 4.0+, Haiku 4.5+, and Fable 5.x — the 3.x families do not
/// support it. Centralized by family (rather than per-literal) because the rule is a
/// clean family cutoff; contrast the OpenAI profiles, which set `tool_search`
/// per model literal.
///
/// Only families with a corresponding profile in `anthropic_profile_data_inner`
/// belong here — Anthropic docs also list Mythos 5/5.1, but this registry has no
/// profile for them, so including them would be a dead branch. Mythos 5.2 has one.
pub(super) fn supports_tool_search(family: &str) -> bool {
    matches!(
        family,
        "claude-fable-5-2"
            | "claude-mythos-5-2"
            | "claude-fable-5-1"
            | "claude-fable-5"
            | "claude-opus-5-6"
            | "claude-opus-5-5"
            | "claude-opus-5"
            | "claude-opus-4-8"
            | "claude-opus-4-7"
            | "claude-opus-4-6"
            | "claude-opus-4-5"
            | "claude-sonnet-5-6"
            | "claude-sonnet-5-5"
            | "claude-sonnet-5"
            | "claude-sonnet-4-6"
            | "claude-haiku-5-5"
            | "claude-haiku-4-5"
    )
}
