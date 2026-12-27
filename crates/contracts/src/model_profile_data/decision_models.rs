//! Exact System One wire aliases shared by catalog sync and transport.

/// Translate supported decision model aliases without interpreting arbitrary model names.
/// Sources: https://openrouter.ai/docs/guides/community/jev and
/// https://docs.typesafe.ai/models, and https://openrouter.ai/api/v1/models?output_modalities=decisions.
/// Provider selection remains explicit.
pub fn openrouter_decision_model_id(model: &str) -> &str {
    match model {
        "jev-1.16.0" => "typesafe/jev-1.16",
        "jev-1.14.0" => "typesafe/jev-1.14",
        "jev-1.13.0" => "typesafe/jev-1.13",
        "jev-latest" | "typesafe/jev-latest" => "~typesafe/jev-latest",
        "gemini-decision-2" => "google/gemini-decision-2",
        "gemini-decision-1" => "google/gemini-decision-1",
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model_profile_data::{
        ServiceKind, get_model_profile_key, profile_entries_for_provider,
    };

    #[test]
    fn synced_decision_wire_ids_retain_their_profile_identity() {
        let entries = profile_entries_for_provider("openrouter");
        let decisions: Vec<_> = entries
            .iter()
            .filter(|entry| entry.service == ServiceKind::Decisions)
            .collect();
        let wire_ids: Vec<_> = decisions
            .iter()
            .map(|entry| openrouter_decision_model_id(&entry.model_id))
            .collect();
        assert!(wire_ids.contains(&"typesafe/jev-1.16"));
        assert!(wire_ids.contains(&"typesafe/jev-1.14"));
        assert!(wire_ids.contains(&"typesafe/jev-1.13"));
        assert!(wire_ids.contains(&"~typesafe/jev-latest"));
        assert!(wire_ids.contains(&"google/gemini-decision-1"));
        assert!(wire_ids.contains(&"google/gemini-decision-2"));
        for entry in decisions {
            let wire = openrouter_decision_model_id(&entry.model_id);
            assert_eq!(
                get_model_profile_key("openrouter", wire).as_deref(),
                Some(entry.key.as_str())
            );
        }
        for opaque in [
            "google/gemini-decision-2-20261215",
            "jev-preview",
            "other/jev-1.14.0",
            "typesafe/jev-1.14-20261014",
            "typesafe/jev-1.16-20261216",
        ] {
            assert_eq!(openrouter_decision_model_id(opaque), opaque);
        }
    }
}
