#![allow(clippy::unwrap_used)]

use everruns_contracts::model_profile_data::{
    all_profiles, profiles_for_provider, selected_profiles_for_provider,
};

#[test]
fn entries_round_trip_without_conflating_families_or_aliases() {
    use everruns_contracts::model_profile_data::{
        ServiceKind, all_profile_entries, get_model_profile_by_key,
    };
    let entries = all_profile_entries();
    assert_eq!(
        all_profiles(),
        entries
            .iter()
            .map(|entry| entry.profile.clone())
            .collect::<Vec<_>>()
    );
    let mut keys = std::collections::HashSet::new();
    for entry in &entries {
        assert!(keys.insert(&entry.key), "duplicate {}", entry.key);
        assert_eq!(
            entry.key,
            format!("{}/{}", entry.vendor.slug(), entry.model_id)
        );
        assert_eq!(
            get_model_profile_by_key(&entry.key),
            Some(entry.profile.clone())
        );
    }
    let variant = entries
        .iter()
        .find(|entry| entry.model_id == "claude-opus-5-5[1m]")
        .unwrap();
    assert_ne!(variant.model_id, variant.profile.family);
    let nemotron = entries
        .iter()
        .find(|entry| entry.model_id == "nemotron-3-super-120b-a12b")
        .unwrap();
    assert_ne!(nemotron.model_id, nemotron.profile.family);
    assert!(
        nemotron
            .aliases
            .contains(&"nvidia/nemotron-3-super-120b-a12b".into())
    );
    assert!(
        entries
            .iter()
            .any(|entry| entry.service == ServiceKind::Embeddings)
    );
    assert!(
        entries
            .iter()
            .any(|entry| entry.service == ServiceKind::Realtime)
    );
}

#[test]
fn provider_entries_match_lookup_and_selection_is_a_subset() {
    use everruns_contracts::model_profile_data::{
        all_profile_entries, get_model_profile, get_model_profile_key, get_model_service_kind,
        get_model_vendor, profile_entries_for_provider,
    };
    let all = all_profile_entries();
    for provider in [
        "openai",
        "openrouter",
        "azure_openai",
        "openai_completions",
        "anthropic",
        "gemini",
        "meta",
        "mai",
        "llmsim",
        "bedrock",
        "unknown",
    ] {
        let entries = profile_entries_for_provider(provider);
        assert_eq!(
            profiles_for_provider(provider),
            entries
                .iter()
                .map(|entry| entry.profile.clone())
                .collect::<Vec<_>>()
        );
        assert_eq!(
            selected_profiles_for_provider(provider),
            profiles_for_provider(provider)
        );
        let expected: Vec<_> = all
            .iter()
            .filter(|entry| get_model_profile(provider, &entry.model_id).is_some())
            .map(|entry| &entry.key)
            .collect();
        assert_eq!(
            entries.iter().map(|entry| &entry.key).collect::<Vec<_>>(),
            expected
        );
        for entry in entries {
            for id in std::iter::once(&entry.model_id).chain(&entry.aliases) {
                let mut expected = entry.profile.clone();
                // Cross-region routing keeps one model identity and capability
                // profile, but the US wire alias has its own published rates.
                if provider == "bedrock" && id == "us.amazon.ergo-1.0" {
                    let mut cost = everruns_contracts::model_profile_data::ModelCost::new(1.1, 3.3);
                    cost.cache_read = Some(0.033);
                    cost.cache_write = Some(1.375);
                    expected.cost = Some(cost);
                }
                assert_eq!(
                    get_model_profile(provider, id),
                    Some(expected),
                    "{provider}/{id}"
                );
                assert_eq!(get_model_profile_key(provider, id), Some(entry.key.clone()));
                assert_eq!(get_model_vendor(provider, id), Some(entry.vendor));
                assert_eq!(get_model_service_kind(provider, id), entry.service);
            }
        }
    }
}

#[test]
fn provider_masks_and_curated_models_survive_enumeration() {
    use everruns_contracts::model_profile_data::profile_entries_for_provider;
    let openai = profile_entries_for_provider("openai");
    let astra = openai
        .iter()
        .find(|entry| entry.model_id == "gpt-6-astra")
        .unwrap();
    assert!(astra.profile.supports_phases);
    assert!(astra.profile.tool_search);
    assert!(astra.profile.speed.is_some());
    assert!(astra.profile.verbosity.is_some());
    for provider in ["openrouter", "azure_openai", "openai_completions"] {
        let entries = profile_entries_for_provider(provider);
        let astra = entries
            .iter()
            .find(|entry| entry.model_id == "gpt-6-astra")
            .unwrap();
        assert!(!astra.profile.supports_phases);
        assert!(!astra.profile.tool_search);
        assert!(astra.profile.speed.is_none());
        assert!(astra.profile.verbosity.is_none());
        assert!(!astra.profile.supports_server_compaction);
    }
}

#[test]
fn public_reexports_support_an_offline_chat_menu() {
    use everruns_contracts::{
        DriverId, ServiceKind, all_profile_entries, all_profiles, profile_entries_for_provider,
        profiles_for_provider, selected_profiles, selected_profiles_for_provider,
    };
    assert_eq!(
        all_profiles(),
        everruns_contracts::model_profile_data::all_profiles()
    );
    assert_eq!(
        selected_profiles(),
        everruns_contracts::model_profile_data::selected_profiles()
    );
    assert_eq!(
        all_profile_entries(),
        everruns_contracts::model_profile_data::all_profile_entries()
    );
    for provider in [
        DriverId::OpenAI,
        DriverId::Anthropic,
        DriverId::OpenRouter,
        DriverId::Meta,
        DriverId::external("unknown"),
    ] {
        assert_eq!(
            profiles_for_provider(&provider),
            everruns_contracts::model_profile_data::profiles_for_provider(provider.as_str())
        );
        assert_eq!(
            selected_profiles_for_provider(&provider),
            profiles_for_provider(&provider)
        );
        let entries = profile_entries_for_provider(&provider);
        assert_eq!(
            entries,
            everruns_contracts::model_profile_data::profile_entries_for_provider(provider.as_str())
        );
        let menu: Vec<_> = entries
            .iter()
            .filter(|entry| entry.service == ServiceKind::Chat)
            .map(|entry| entry.model_id.as_str())
            .collect();
        if provider == DriverId::OpenAI {
            assert!(menu.contains(&"gpt-6-astra"));
            assert!(!menu.contains(&"gpt-realtime-2"));
            assert!(!menu.contains(&"text-embedding-3-small"));
        }
    }
}
