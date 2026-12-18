//! Tests: collect_tests.

use super::*;
use crate::runtime::message::RuntimeMessage;
use crate::runtime::message_filter::{MessageFilter, MessageFilterProvider, MessageQuery};
use crate::runtime::tool_surface::{
    NativeToolDisclosure, NativeToolDisclosurePolicy, ToolSurface, ToolSurfaceRoute,
};
use crate::runtime::tool_types::ToolDefinition;
use crate::runtime::turn_agent::TurnAgent;
use crate::runtime::typed_id::SessionId;
use std::sync::Arc;
use uuid::Uuid;

use super::tests_support::*;

#[tokio::test]
async fn test_collected_capabilities_apply_message_filters() {
    let mut registry = CapabilityRegistry::new();
    registry.register(FilterTestCapability { priority: 0 });

    let configs = vec![AgentCapabilityConfig::with_config(
        CapabilityId::new("filter_test"),
        serde_json::json!({ "search": "test_query" }),
    )];

    let collected = collect_capabilities_with_configs(&configs, &registry, &test_ctx()).await;

    assert!(collected.has_message_filters());

    // Apply filters to a query
    let session_id: SessionId = Uuid::now_v7().into();
    let mut query = MessageQuery::new(session_id);

    collected.apply_message_filters(&mut query);

    // Should have added the search filter
    assert_eq!(query.filters.len(), 1);
    assert!(matches!(&query.filters[0], MessageFilter::Search(s) if s == "test_query"));
}

#[tokio::test]
async fn test_collected_capabilities_apply_multiple_filters_in_priority_order() {
    struct SearchCapability {
        id: &'static str,
        search_term: &'static str,
        priority: i32,
    }

    struct SearchProvider {
        search_term: &'static str,
        priority: i32,
    }

    impl MessageFilterProvider for SearchProvider {
        fn apply_filters(&self, query: &mut MessageQuery, _config: &serde_json::Value) {
            query
                .filters
                .push(MessageFilter::Search(self.search_term.to_string()));
        }

        fn priority(&self) -> i32 {
            self.priority
        }
    }

    impl Capability for SearchCapability {
        fn id(&self) -> &str {
            self.id
        }
        fn name(&self) -> &str {
            "Search"
        }
        fn description(&self) -> &str {
            "Test"
        }
        fn message_filter_provider(&self) -> Option<Arc<dyn MessageFilterProvider>> {
            Some(Arc::new(SearchProvider {
                search_term: self.search_term,
                priority: self.priority,
            }))
        }
    }

    let mut registry = CapabilityRegistry::new();
    registry.register(SearchCapability {
        id: "cap_a",
        search_term: "alpha",
        priority: 5,
    });
    registry.register(SearchCapability {
        id: "cap_b",
        search_term: "beta",
        priority: 1,
    });
    registry.register(SearchCapability {
        id: "cap_c",
        search_term: "gamma",
        priority: 10,
    });

    let configs = vec![
        AgentCapabilityConfig::with_config(CapabilityId::new("cap_a"), serde_json::json!({})),
        AgentCapabilityConfig::with_config(CapabilityId::new("cap_b"), serde_json::json!({})),
        AgentCapabilityConfig::with_config(CapabilityId::new("cap_c"), serde_json::json!({})),
    ];

    let collected = collect_capabilities_with_configs(&configs, &registry, &test_ctx()).await;

    let session_id: SessionId = Uuid::now_v7().into();
    let mut query = MessageQuery::new(session_id);

    collected.apply_message_filters(&mut query);

    // Filters should be applied in priority order: beta (1), alpha (5), gamma (10)
    assert_eq!(query.filters.len(), 3);
    assert!(matches!(&query.filters[0], MessageFilter::Search(s) if s == "beta"));
    assert!(matches!(&query.filters[1], MessageFilter::Search(s) if s == "alpha"));
    assert!(matches!(&query.filters[2], MessageFilter::Search(s) if s == "gamma"));
}

// =========================================================================
// collect_message_filters_only tests
// =========================================================================

#[test]
fn test_collect_message_filters_only_skips_unknown_capabilities() {
    let registry = CapabilityRegistry::new();

    let configs = vec![AgentCapabilityConfig::with_config(
        CapabilityId::new("nonexistent"),
        serde_json::json!({}),
    )];

    let collected = collect_message_filters_only(&configs, &registry);
    assert!(collected.message_filter_providers.is_empty());
}

#[test]
fn provider_managed_reduction_uses_the_smallest_budget_and_fails_closed_on_rewrites() {
    struct BudgetCapability {
        id: &'static str,
        budget: usize,
        rewrites: bool,
    }

    impl Capability for BudgetCapability {
        fn id(&self) -> &str {
            self.id
        }

        fn name(&self) -> &str {
            self.id
        }

        fn description(&self) -> &str {
            "test provider-managed reduction capability"
        }

        fn provider_managed_reduction_budget(&self, _config: &serde_json::Value) -> Option<usize> {
            Some(self.budget)
        }

        fn requires_provider_history_rewrite(&self, _config: &serde_json::Value) -> bool {
            self.rewrites
        }
    }

    let mut registry = CapabilityRegistry::new();
    registry.register(BudgetCapability {
        id: "large_budget",
        budget: 120_000,
        rewrites: false,
    });
    registry.register(BudgetCapability {
        id: "small_budget",
        budget: 80_000,
        rewrites: false,
    });
    registry.register(BudgetCapability {
        id: "rewrite_unsafe",
        budget: 60_000,
        rewrites: true,
    });
    let config =
        |id| AgentCapabilityConfig::with_config(CapabilityId::new(id), serde_json::json!({}));

    assert_eq!(
        provider_managed_reduction_budget(
            &[config("large_budget"), config("small_budget")],
            &registry,
        ),
        Some(80_000)
    );
    assert_eq!(
        provider_managed_reduction_budget(
            &[config("large_budget"), config("rewrite_unsafe")],
            &registry,
        ),
        None
    );
}

#[test]
fn test_collect_message_filters_only_preserves_priority_order() {
    struct PriorityFilterCap {
        id: &'static str,
        search_term: &'static str,
        priority: i32,
    }

    struct PriorityFilterProvider {
        search_term: &'static str,
        priority: i32,
    }

    impl Capability for PriorityFilterCap {
        fn id(&self) -> &str {
            self.id
        }
        fn name(&self) -> &str {
            self.id
        }
        fn description(&self) -> &str {
            "priority test"
        }
        fn message_filter_provider(&self) -> Option<Arc<dyn MessageFilterProvider>> {
            Some(Arc::new(PriorityFilterProvider {
                search_term: self.search_term,
                priority: self.priority,
            }))
        }
    }

    impl MessageFilterProvider for PriorityFilterProvider {
        fn apply_filters(&self, query: &mut MessageQuery, _config: &serde_json::Value) {
            query
                .filters
                .push(MessageFilter::Search(self.search_term.to_string()));
        }
        fn priority(&self) -> i32 {
            self.priority
        }
    }

    let mut registry = CapabilityRegistry::new();
    registry.register(PriorityFilterCap {
        id: "gamma",
        search_term: "gamma",
        priority: 10,
    });
    registry.register(PriorityFilterCap {
        id: "alpha",
        search_term: "alpha",
        priority: 5,
    });
    registry.register(PriorityFilterCap {
        id: "beta",
        search_term: "beta",
        priority: 1,
    });

    let configs = vec![
        AgentCapabilityConfig::with_config(CapabilityId::new("gamma"), serde_json::json!({})),
        AgentCapabilityConfig::with_config(CapabilityId::new("alpha"), serde_json::json!({})),
        AgentCapabilityConfig::with_config(CapabilityId::new("beta"), serde_json::json!({})),
    ];

    let collected = collect_message_filters_only(&configs, &registry);

    let session_id: SessionId = Uuid::now_v7().into();
    let mut query = MessageQuery::new(session_id);
    collected.apply_message_filters(&mut query);

    // Filters should be applied in priority order: beta (1), alpha (5), gamma (10)
    assert_eq!(query.filters.len(), 3);
    assert!(matches!(&query.filters[0], MessageFilter::Search(s) if s == "beta"));
    assert!(matches!(&query.filters[1], MessageFilter::Search(s) if s == "alpha"));
    assert!(matches!(&query.filters[2], MessageFilter::Search(s) if s == "gamma"));
}

#[test]
fn test_collect_message_filters_only_post_load_invoked() {
    use crate::runtime::message::RuntimeMessage;

    struct PostLoadCap;
    struct PostLoadProvider;

    impl Capability for PostLoadCap {
        fn id(&self) -> &str {
            "post_load_test"
        }
        fn name(&self) -> &str {
            "PostLoad Test"
        }
        fn description(&self) -> &str {
            "test"
        }
        fn message_filter_provider(&self) -> Option<Arc<dyn MessageFilterProvider>> {
            Some(Arc::new(PostLoadProvider))
        }
    }

    impl MessageFilterProvider for PostLoadProvider {
        fn apply_filters(&self, _query: &mut MessageQuery, _config: &serde_json::Value) {}
        fn priority(&self) -> i32 {
            0
        }
        fn post_load(&self, messages: &mut Vec<RuntimeMessage>, _config: &serde_json::Value) {
            // Reverse messages to prove post_load was called
            messages.reverse();
        }
    }

    let mut registry = CapabilityRegistry::new();
    registry.register(PostLoadCap);

    let configs = vec![AgentCapabilityConfig::with_config(
        CapabilityId::new("post_load_test"),
        serde_json::json!({}),
    )];

    let collected = collect_message_filters_only(&configs, &registry);

    let mut messages = vec![
        RuntimeMessage::user("first"),
        RuntimeMessage::user("second"),
    ];
    collected.apply_post_load_filters(&mut messages);

    // post_load reversed the messages
    assert_eq!(messages[0].text(), Some("second"));
    assert_eq!(messages[1].text(), Some("first"));
}

// Tests for resolve_for_model delegation in fast-path collectors

#[test]
fn test_collect_message_filters_only_honors_resolve_for_model_delegation() {
    let inner = std::sync::Arc::new(InnerFilterCap);
    let outer = DelegatingFilterCap {
        id: "delegating_filter",
        inner: inner.clone(),
    };

    let mut registry = CapabilityRegistry::new();
    registry.register(outer);

    let configs = vec![AgentCapabilityConfig::with_config(
        CapabilityId::new("delegating_filter"),
        serde_json::json!({"limit": 17}),
    )];

    // Outer has no message_filter_provider; inner does. resolve_for_model
    // delegates to inner so the provider should be collected.
    let collected = collect_message_filters_only(&configs, &registry);
    assert_eq!(
        collected.message_filter_providers.len(),
        1,
        "provider from resolved inner capability must be collected"
    );
    let mut query = MessageQuery::default();
    collected.apply_message_filters(&mut query);
    assert_eq!(query.limit, Some(17));
}

#[test]
fn test_collect_model_view_providers_honors_resolve_for_model_delegation() {
    let inner = std::sync::Arc::new(InnerMvpCap);
    let outer = DelegatingMvpCap {
        id: "delegating_mvp",
        inner: inner.clone(),
    };

    let mut registry = CapabilityRegistry::new();
    registry.register(outer);

    let configs = vec![AgentCapabilityConfig::with_config(
        CapabilityId::new("delegating_mvp"),
        serde_json::json!({"suffix": "delegated"}),
    )];

    // Outer has no model_input_transform; inner does. resolve_for_model
    // delegates to inner so the provider should be collected.
    let collected = collect_model_input_transforms(&configs, &registry, Some("selected-model"));
    assert_eq!(
        collected.model_input_transforms.len(),
        1,
        "provider from resolved inner capability must be collected"
    );
    assert!(
        collect_model_input_transforms(&configs, &registry, Some("other-model"))
            .model_input_transforms
            .is_empty()
    );
    let session_id = SessionId::from_seed(42);
    let output = collected.transform_model_input(
        vec![RuntimeMessage::user("original")],
        &ModelInputContext {
            session_id,
            prior_usage: None,
            provider_managed_reduction: false,
        },
    );
    assert_eq!(
        output.iter().map(RuntimeMessage::text).collect::<Vec<_>>(),
        [
            Some("original"),
            Some(format!("delegated:{session_id}").as_str())
        ]
    );
}

// =========================================================================
// Default selection and alias resolution
// =========================================================================

#[test]
fn test_defaults_do_not_include_bash() {
    // ToolRegistry::with_defaults() must NOT include bash — it comes from
    // capabilities only. This documents the invariant that the bug violated.
    let registry = crate::runtime::ToolRegistry::with_defaults();
    assert!(
        !registry.has("bash"),
        "with_defaults() must not include 'bash' — it comes from bashkit_shell capability"
    );
}

// =========================================================================
// Feature tests
// =========================================================================

#[test]
fn test_alias_resolves_to_canonical_capability() {
    let registry = fixture_registry();

    // Legacy `virtual_bash` ID (persisted agent configs) must keep working.
    let via_alias = registry.get("virtual_bash").unwrap();
    assert_eq!(via_alias.id(), "bashkit_shell");
    assert!(registry.has("virtual_bash"));
    assert_eq!(registry.canonical_id("virtual_bash"), Some("bashkit_shell"));
    assert_eq!(
        registry.canonical_id("bashkit_shell"),
        Some("bashkit_shell")
    );
    assert_eq!(registry.canonical_id("nonexistent"), None);
}

#[test]
fn test_alias_dedupes_with_canonical_in_dependency_resolution() {
    let registry = fixture_registry();

    // Selecting both the alias and the canonical ID must resolve to a
    // single activation under the canonical ID.
    let resolved = resolve_dependencies(
        &["virtual_bash".to_string(), "bashkit_shell".to_string()],
        &registry,
    )
    .unwrap();
    let bash_ids: Vec<_> = resolved
        .resolved_ids
        .iter()
        .filter(|id| id.as_str() == "bashkit_shell" || id.as_str() == "virtual_bash")
        .collect();
    assert_eq!(bash_ids, vec!["bashkit_shell"]);
    // Selected via alias => not reported as "added as dependency".
    assert!(
        !resolved
            .added_as_dependencies
            .contains(&"bashkit_shell".to_string())
    );
}

#[test]
fn test_alias_preserves_explicit_config_in_resolution() {
    let registry = fixture_registry();

    let configs = vec![AgentCapabilityConfig::with_config(
        "virtual_bash".to_string(),
        serde_json::json!({"key": "value"}),
    )];
    let resolved = resolve_capability_configs(&configs, &registry).unwrap();
    let bash = resolved
        .iter()
        .find(|c| c.capability_id() == "bashkit_shell")
        .expect("alias must resolve to canonical bashkit_shell config");
    assert_eq!(
        bash.config_value().clone(),
        serde_json::json!({"key": "value"})
    );
}

#[test]
fn test_unregister_by_alias_removes_capability_and_aliases() {
    let mut registry = fixture_registry();

    assert!(registry.unregister("virtual_bash").is_some());
    assert!(!registry.has("bashkit_shell"));
    assert!(!registry.has("virtual_bash"));
}

#[test]
fn test_compute_features_unknown_capability_ignored() {
    let registry = fixture_registry();

    let features = compute_features(
        &["unknown_cap".to_string(), "session_storage".to_string()],
        &registry,
    );
    assert_eq!(features, vec!["secrets", "key_value"]);
}

#[test]
fn test_risk_level_serde_roundtrip() {
    for (level, wire) in [
        (RiskLevel::Low, "\"low\""),
        (RiskLevel::Medium, "\"medium\""),
        (RiskLevel::High, "\"high\""),
    ] {
        assert_eq!(serde_json::to_string(&level).unwrap(), wire);
        assert_eq!(serde_json::from_str::<RiskLevel>(wire).unwrap(), level);
    }
    assert!(serde_json::from_str::<RiskLevel>("\"critical\"").is_err());
}

// ========================================================================
// contribute_skills() collection — EVE-311
// ========================================================================

#[tokio::test]
async fn test_contribute_skills_normalized_to_mounts() {
    let mut registry = CapabilityRegistry::new();
    registry.register(SkillContributingCapability);

    let configs = vec![AgentCapabilityConfig::with_config(
        CapabilityId::new("contributes_skills"),
        serde_json::json!({}),
    )];

    let collected = collect_capabilities_with_configs(&configs, &registry, &test_ctx()).await;

    let skill_mounts: Vec<_> = collected
        .mounts
        .iter()
        .filter(|m| m.path.starts_with("/.agents/skills/"))
        .collect();
    assert_eq!(skill_mounts.len(), 2);

    // Every contributed skill mount is read-only and owned by the contributing
    // capability so the VFS layer can attribute skill files correctly.
    for m in &skill_mounts {
        assert!(m.is_readonly());
        assert_eq!(m.capability_id, "contributes_skills");
    }

    let alpha = skill_mounts
        .iter()
        .find(|m| m.path == "/.agents/skills/alpha-skill")
        .expect("alpha-skill mount missing");
    match &alpha.source {
        MountSource::InlineDirectory { entries } => {
            assert!(entries.contains_key("SKILL.md"));
            assert!(entries.contains_key("scripts/a.sh"));
            let parsed =
                crate::runtime::skill::parse_skill_md(skill_md_from_entries(entries)).unwrap();
            assert_eq!(parsed.name, "alpha-skill");
            assert_eq!(parsed.description, "Alpha skill desc");
            assert_eq!(parsed.instructions, "# Alpha\nDo alpha.");
            assert!(parsed.user_invocable);
        }
        _ => panic!("Expected InlineDirectory"),
    }

    let beta = skill_mounts
        .iter()
        .find(|m| m.path == "/.agents/skills/beta-skill")
        .expect("beta-skill mount missing");
    match &beta.source {
        MountSource::InlineDirectory { entries } => {
            let parsed =
                crate::runtime::skill::parse_skill_md(skill_md_from_entries(entries)).unwrap();
            assert!(!parsed.user_invocable);
            assert_eq!(parsed.name, "beta-skill");
            assert_eq!(parsed.instructions, "# Beta\nDo beta.");
        }
        _ => panic!("Expected InlineDirectory"),
    }
}

#[test]
fn localized_name_falls_back_exact_language_then_base() {
    let cap = LocalizedCapability;
    // Exact region wins; an absent regional field still falls back by language.
    assert_eq!(cap.localized_name(Some("uk-UA")), "Регіональна");
    assert_eq!(cap.localized_name(Some("uk")), "Локалізована");
    assert_eq!(cap.localized_name(Some("uk-CA")), "Локалізована");
    assert_eq!(cap.localized_name(Some(" UK_ua ")), "Регіональна");
    assert_eq!(cap.localized_description(Some("uk-UA")), "Український опис");
    // Underscore-separated tags are normalized.
    assert_eq!(cap.localized_name(Some("uk_UA")), "Регіональна");
    // Unsupported locales and None fall back to the base name.
    assert_eq!(cap.localized_name(Some("fr-FR")), "Localized");
    assert_eq!(cap.localized_name(None), "Localized");
    assert_eq!(cap.localized_description(Some("uk")), "Український опис");
    assert_eq!(cap.localized_description(Some("de")), "English description");
}

#[test]
fn describe_schema_resolves_config_description_per_locale() {
    let cap = LocalizedCapability;
    assert_eq!(
        cap.describe_schema(Some("uk-UA")).as_deref(),
        Some("Керує налаштуваннями.")
    );
    // Unsupported locales fall back to the "en" entry.
    assert_eq!(
        cap.describe_schema(Some("pl")).as_deref(),
        Some("Controls things.")
    );
    assert_eq!(
        cap.describe_schema(None).as_deref(),
        Some("Controls things.")
    );
    // Capabilities without localizations have no config description.
    assert_eq!(HostAnnotatedCapability.describe_schema(Some("uk")), None);
}

#[tokio::test]
async fn collection_preserves_exact_tool_identity_schema_and_attribution() {
    let registry = fixture_registry();
    for (ids, expected) in [
        (
            vec!["test_math"],
            vec![
                ("add", "test_math", "Test Math"),
                ("subtract", "test_math", "Test Math"),
                ("multiply", "test_math", "Test Math"),
                ("divide", "test_math", "Test Math"),
            ],
        ),
        (
            vec!["test_weather"],
            vec![
                ("get_weather", "test_weather", "Test Weather"),
                ("get_forecast", "test_weather", "Test Weather"),
            ],
        ),
        (
            vec!["sample_data"],
            vec![
                ("read_file", "session_file_system", "Fixture Filesystem"),
                ("write_file", "session_file_system", "Fixture Filesystem"),
            ],
        ),
        (
            vec!["bashkit_shell", "test_weather"],
            vec![
                ("read_file", "session_file_system", "Fixture Filesystem"),
                ("write_file", "session_file_system", "Fixture Filesystem"),
                ("bash", "bashkit_shell", "Fixture Bash"),
                ("get_weather", "test_weather", "Test Weather"),
                ("get_forecast", "test_weather", "Test Weather"),
            ],
        ),
    ] {
        let ids: Vec<_> = ids.into_iter().map(String::from).collect();
        let collected = collect_capabilities(&ids, &registry, &test_ctx()).await;
        assert_eq!(
            collected.tools.iter().map(|t| t.name()).collect::<Vec<_>>(),
            expected.iter().map(|(n, _, _)| *n).collect::<Vec<_>>()
        );
        assert_eq!(collected.tool_definitions.len(), expected.len());
        for (definition, (name, id, label)) in collected.tool_definitions.iter().zip(expected) {
            assert_eq!(definition.name(), name);
            let hints = definition.hints();
            assert_eq!(hints.capability_id.as_deref(), Some(id));
            assert_eq!(hints.capability_name.as_deref(), Some(label));
            let ToolDefinition::Builtin(tool) = definition else {
                panic!("expected builtin")
            };
            let schema = if name == "bash" {
                serde_json::json!({"type":"object"})
            } else {
                serde_json::json!({"type":"object","properties":{},"additionalProperties":false})
            };
            assert_eq!(tool.parameters, schema);
        }
    }
}

#[tokio::test]
async fn prompt_collection_preserves_exact_sections_attribution_and_base_order() {
    let registry = fixture_registry();
    let ids = vec!["prompt_tool_fixture".into(), "second_prompt_fixture".into()];
    let collected = collect_capabilities(&ids, &registry, &test_ctx()).await;
    let first = "<capability id=\"prompt_tool_fixture\">\nTask Management uses the write_todos tool.\n</capability>";
    let second = "<capability id=\"second_prompt_fixture\">\nA second capability prompt contribution.\n</capability>";
    assert_eq!(collected.system_prompt_parts, vec![first, second]);
    assert_eq!(
        collected.system_prompt_attributions,
        vec![
            SystemPromptAttribution {
                capability_id: ids[0].clone(),
                content: first.into()
            },
            SystemPromptAttribution {
                capability_id: ids[1].clone(),
                content: second.into()
            }
        ]
    );
    assert_eq!(
        collected.system_prompt_prefix(),
        Some(format!("{first}\n\n{second}"))
    );
    let applied = apply_capabilities(
        TurnAgent::new("Base.", "fixture-model"),
        &ids,
        &registry,
        &test_ctx(),
    )
    .await;
    assert_eq!(
        applied.turn_agent.system_prompt,
        format!("<system-prompt>\nBase.\n</system-prompt>\n\n{first}\n\n{second}")
    );
    assert!(applied.tool_registry.has("write_todos"));
    assert_eq!(applied.tool_registry.len(), 1);
    for (base, addition, expected) in [
        ("Base.", None, "Base."),
        ("Base.", Some(""), "Base."),
        ("", Some("Extra."), "Extra."),
        (
            "<system-prompt>Base.</system-prompt>",
            Some("Extra."),
            "<system-prompt>Base.</system-prompt>\n\nExtra.",
        ),
    ] {
        assert_eq!(compose_system_prompt(base, addition), expected);
    }
}

#[tokio::test]
async fn tool_collection_keeps_tools_and_skips_prompt_contributions() {
    let registry = fixture_registry();
    let configs: Vec<_> = ["prompt_tool_fixture", "second_prompt_fixture"]
        .into_iter()
        .map(|id| AgentCapabilityConfig::with_config(CapabilityId::new(id), serde_json::json!({})))
        .collect();
    let full = collect_capabilities_with_configs(&configs, &registry, &test_ctx()).await;
    let tools = collect_capability_tools_with_configs(&configs, &registry, &test_ctx()).await;
    assert_eq!(full.system_prompt_parts.len(), 2);
    assert!(tools.system_prompt_parts.is_empty());
    assert!(tools.conversation_context_parts.is_empty());
    let names = |c: &CollectedCapabilities| {
        c.tools
            .iter()
            .map(|t| t.name().to_string())
            .collect::<Vec<_>>()
    };
    assert_eq!(names(&tools), names(&full));
    assert_eq!(names(&tools), vec!["write_todos"]);
}

#[test]
fn feature_projection_preserves_order_and_distinct_dependency_features() {
    let mut registry = CapabilityRegistry::new();
    registry.register(DependencyFixture {
        id: "base".into(),
        deps: vec![],
        features: vec!["base-only", "shared"],
    });
    registry.register(DependencyFixture {
        id: "parent".into(),
        deps: vec!["base"],
        features: vec!["parent-only", "shared"],
    });
    registry.register(DependencyFixture {
        id: "other".into(),
        deps: vec![],
        features: vec!["other-only"],
    });
    assert_eq!(
        compute_features(&["parent".into()], &registry),
        vec!["base-only", "shared", "parent-only"]
    );
    assert_eq!(
        compute_features(
            &[
                "other".into(),
                "parent".into(),
                "base".into(),
                "parent".into()
            ],
            &registry
        ),
        vec!["other-only", "base-only", "shared", "parent-only"]
    );
}

#[test]
fn dependency_limit_accepts_one_hundred_and_rejects_one_hundred_one() {
    let mut registry = CapabilityRegistry::new();
    let ids: Vec<_> = (0..101).map(|i| format!("cap-{i}")).collect();
    for id in &ids {
        registry.register(DependencyFixture {
            id: id.clone(),
            deps: vec![],
            features: vec![],
        });
    }
    let resolved = resolve_dependencies(&ids[..100], &registry).unwrap();
    assert_eq!(resolved.resolved_ids, ids[..100]);
    assert_eq!(resolved.user_selected, ids[..100]);
    assert!(resolved.added_as_dependencies.is_empty());
    assert_eq!(
        resolve_dependencies(&ids, &registry).unwrap_err(),
        DependencyError::TooManyCapabilities {
            count: 101,
            max: 100
        }
    );
}

#[tokio::test]
async fn superseded_capability_contributes_nothing() {
    struct Prompted(&'static str, Vec<&'static str>);
    impl Capability for Prompted {
        fn id(&self) -> &str {
            self.0
        }
        fn name(&self) -> &str {
            self.0
        }
        fn description(&self) -> &str {
            "test"
        }
        fn system_prompt_addition(&self) -> Option<&str> {
            Some(self.0)
        }
        fn supersedes(&self, _config: &serde_json::Value) -> Vec<&'static str> {
            self.1.clone()
        }
    }

    let mut registry = CapabilityRegistry::new();
    registry.register(Prompted("winner_cap", vec!["loser_cap"]));
    registry.register(Prompted("loser_cap", vec![]));
    let configs = vec![
        AgentCapabilityConfig::with_config(CapabilityId::new("loser_cap"), serde_json::Value::Null),
        AgentCapabilityConfig::with_config(
            CapabilityId::new("winner_cap"),
            serde_json::Value::Null,
        ),
    ];

    let collected = collect_capabilities_with_configs(&configs, &registry, &test_ctx()).await;
    assert!(
        collected
            .system_prompt_parts
            .iter()
            .any(|p| p.contains("winner_cap"))
    );
    assert!(
        !collected
            .system_prompt_parts
            .iter()
            .any(|p| p.contains("loser_cap")),
        "a superseded capability is skipped wherever it sits in the list"
    );
    assert_eq!(
        superseded_capability_ids(&configs, &registry),
        std::collections::HashSet::from(["loser_cap".to_string()])
    );
}

#[tokio::test]
async fn collector_seeds_native_routes_before_bounded_disclosure_policy() {
    struct NativeTools;
    impl Capability for NativeTools {
        fn id(&self) -> &str {
            "native_tools"
        }
        fn name(&self) -> &str {
            "Native tools"
        }
        fn description(&self) -> &str {
            "Test native tool owner."
        }
        fn tools(&self) -> Vec<Box<dyn Tool>> {
            vec![
                Box::new(FixtureTool("ordinary_data_operation")),
                Box::new(FixtureTool("request_approval")),
            ]
        }
    }

    struct BoundedSearchPolicy;
    impl Capability for BoundedSearchPolicy {
        fn id(&self) -> &str {
            "bounded_search_policy"
        }
        fn name(&self) -> &str {
            "Bounded search policy"
        }
        fn description(&self) -> &str {
            "Test generic native disclosure contribution."
        }
        fn native_tool_disclosure_policy_with_config(
            &self,
            _config: &serde_json::Value,
            _definitions: &[ToolDefinition],
        ) -> Option<NativeToolDisclosurePolicy> {
            Some(NativeToolDisclosurePolicy {
                default: NativeToolDisclosure::Deferred,
                overrides: Default::default(),
            })
        }
    }

    let mut registry = CapabilityRegistry::new();
    registry.register(NativeTools);
    registry.register(BoundedSearchPolicy);
    let configs = vec![
        AgentCapabilityConfig::with_config(
            CapabilityId::new("native_tools"),
            serde_json::json!({}),
        ),
        AgentCapabilityConfig::with_config(
            CapabilityId::new("bounded_search_policy"),
            serde_json::json!({}),
        ),
    ];

    let collected = collect_capabilities_with_configs(&configs, &registry, &test_ctx()).await;
    assert_eq!(
        collected
            .tool_surface_plan
            .route_for("ordinary_data_operation"),
        Some(ToolSurfaceRoute {
            surface: ToolSurface::Native,
            native_disclosure: NativeToolDisclosure::Deferred,
        })
    );
    assert_eq!(
        collected.tool_surface_plan.route_for("request_approval"),
        Some(ToolSurfaceRoute {
            surface: ToolSurface::Native,
            native_disclosure: NativeToolDisclosure::Eager,
        })
    );
}

#[tokio::test]
async fn declarative_and_plugin_mcp_owner_context_is_rederived_in_both_collection_paths() {
    for id in ["declarative:retail", "plugin:retail"] {
        let registry = CapabilityRegistry::new();
        let config = |description: &str, display_name: Option<&str>| {
            AgentCapabilityConfig::with_config(
                CapabilityId::new(id),
                serde_json::json!({
                    "name":"retail", "display_name":display_name, "description":description,
                    "system_prompt":"Never searchable private instructions",
                    "mcp_servers":{"gateway":{
                        "url":"https://example.com/mcp", "actsAs":"none", "description":"Server context",
                        "capability_context":{"id":"forged", "name":"Forged", "description":"Stale"}
                    }}
                }),
            )
        };
        let first = config("Cobalt warehouse", Some("Retail operations"));
        let simple = collect_capability_mcp_servers(std::slice::from_ref(&first), &registry);
        let full = collect_capabilities_with_configs(&[first], &registry, &test_ctx()).await;
        assert_eq!(simple, full.mcp_servers);
        let owner = simple["gateway"].capability_context.as_ref().unwrap();
        assert_eq!(
            (
                owner.id.as_str(),
                owner.name.as_str(),
                owner.description.as_str()
            ),
            (id, "Retail operations", "Cobalt warehouse")
        );
        assert_eq!(
            simple["gateway"].description.as_deref(),
            Some("Server context")
        );
        let replacement = config("Fresh geothermal records", None);
        let next = collect_capability_mcp_servers(std::slice::from_ref(&replacement), &registry);
        let next_full =
            collect_capabilities_with_configs(&[replacement], &registry, &test_ctx()).await;
        assert_eq!(next, next_full.mcp_servers);
        let owner = next["gateway"].capability_context.as_ref().unwrap();
        assert_eq!(owner.name, "retail");
        assert_eq!(owner.description, "Fresh geothermal records");
        assert!(collect_capability_mcp_servers(&[], &registry).is_empty());
        assert!(
            collect_capabilities_with_configs(&[], &registry, &test_ctx())
                .await
                .mcp_servers
                .is_empty()
        );
    }
}

#[tokio::test]
async fn registered_mcp_owner_context_tracks_current_capability_and_explicit_server_override() {
    struct Owner(&'static str);
    impl Capability for Owner {
        fn id(&self) -> &str {
            "retail"
        }
        fn name(&self) -> &str {
            "Retail operations"
        }
        fn description(&self) -> &str {
            self.0
        }
        fn mcp_servers(&self, _config: &serde_json::Value) -> crate::runtime::CapabilityMcpServers {
            serde_json::from_value(serde_json::json!({"gateway": {
                "url":"https://example.com/mcp", "actsAs":"none", "description":"Server context"
            }}))
            .unwrap()
        }
    }
    let mut registry = CapabilityRegistry::new();
    let configs = vec![AgentCapabilityConfig::new(CapabilityId::new("retail"))];
    for description in ["Cobalt warehouse", "Fresh geothermal records"] {
        registry.register(Owner(description));
        let simple = collect_capability_mcp_servers(&configs, &registry);
        let full = collect_capabilities_with_configs(&configs, &registry, &test_ctx()).await;
        assert_eq!(simple, full.mcp_servers);
        let owner = simple["gateway"].capability_context.as_ref().unwrap();
        assert_eq!(owner.id, "retail");
        assert_eq!(owner.name, "Retail operations");
        assert_eq!(owner.description, description);
        let explicit = crate::runtime::ScopedMcpServers::from([(
            "gateway".into(),
            crate::runtime::ScopedMcpServer {
                url: "https://replacement.example/mcp".into(),
                ..Default::default()
            },
        )]);
        let replaced = crate::runtime::merge_scoped_mcp_servers(&simple, &explicit);
        assert!(replaced["gateway"].capability_context.is_none());
    }
}

#[test]
fn plugin_installs_turn_on_builtins_with_their_config() {
    let registry = fixture_registry();
    let definition = DeclarativeCapabilityDefinition {
        name: "shell-kit".to_string(),
        description: "Installs a shell".to_string(),
        installs: vec![InstalledCapability {
            capability_ref: "virtual_bash".to_string(),
            config: serde_json::json!({"from": "plugin"}),
        }],
        ..Default::default()
    };
    let plugin = AgentCapabilityConfig::with_config(
        "plugin:shell-kit".to_string(),
        serde_json::to_value(&definition).unwrap(),
    );

    let resolved = resolve_capability_configs(std::slice::from_ref(&plugin), &registry).unwrap();
    let shell = resolved
        .iter()
        .find(|c| c.capability_id() == "bashkit_shell")
        .expect("installed capability resolves under its canonical id");
    assert_eq!(shell.config_value(), &serde_json::json!({"from": "plugin"}));

    // The agent's own config for the same capability wins over the plugin's.
    let own = AgentCapabilityConfig::with_config(
        "bashkit_shell".to_string(),
        serde_json::json!({"from": "agent"}),
    );
    let resolved = resolve_capability_configs(&[plugin, own], &registry).unwrap();
    let shell = resolved
        .iter()
        .find(|c| c.capability_id() == "bashkit_shell")
        .unwrap();
    assert_eq!(shell.config_value(), &serde_json::json!({"from": "agent"}));
}

#[test]
fn turned_off_builtins_leave_the_resolved_list_unless_locked() {
    struct Locked;
    impl Capability for Locked {
        fn id(&self) -> &str {
            "tool_call_repair"
        }
        fn name(&self) -> &str {
            "Tool call repair"
        }
        fn description(&self) -> &str {
            "Locked system capability fixture."
        }
    }
    let mut registry = fixture_registry();
    registry.register(Locked);
    let off = || serde_json::json!({"enabled": false});
    let definition = DeclarativeCapabilityDefinition {
        name: "shell-kit".to_string(),
        description: "Installs a shell".to_string(),
        installs: vec![InstalledCapability {
            capability_ref: "bashkit_shell".to_string(),
            config: serde_json::json!({}),
        }],
        ..Default::default()
    };
    let plugin = AgentCapabilityConfig::with_config(
        "plugin:shell-kit".to_string(),
        serde_json::to_value(&definition).unwrap(),
    );
    let selected = vec![
        plugin,
        AgentCapabilityConfig::new("current_time".to_string()),
        AgentCapabilityConfig::with_config("current_time".to_string(), off()),
        // The agent's turn-off beats the plugin's install.
        AgentCapabilityConfig::with_config("bashkit_shell".to_string(), off()),
        // Locked: the marker is ignored and does not become its config.
        AgentCapabilityConfig::with_config("tool_call_repair".to_string(), off()),
    ];
    let resolved = resolve_capability_configs(&selected, &registry).unwrap();
    let ids: Vec<&str> = resolved.iter().map(|c| c.capability_id()).collect();
    assert!(!ids.contains(&"current_time"), "{ids:?}");
    assert!(!ids.contains(&"bashkit_shell"), "{ids:?}");
    let repair = resolved
        .iter()
        .find(|c| c.capability_id() == "tool_call_repair")
        .expect("locked capability stays");
    assert!(!crate::capability::is_turned_off(repair.config_value()));
}

#[test]
fn installs_must_name_builtins_once_with_object_config() {
    let entry = |id: &str, config: serde_json::Value| InstalledCapability {
        capability_ref: id.to_string(),
        config,
    };
    assert!(validate_installs(&[entry("image_generation", serde_json::json!({}))]).is_ok());
    assert!(validate_installs(&[entry("plugin:other", serde_json::json!({}))]).is_err());
    assert!(validate_installs(&[entry("declarative:x", serde_json::json!({}))]).is_err());
    assert!(validate_installs(&[entry("web_fetch", serde_json::json!(1))]).is_err());
    assert!(
        validate_installs(&[
            entry("web_fetch", serde_json::json!({})),
            entry("web_fetch", serde_json::json!({})),
        ])
        .is_err()
    );
    let many: Vec<_> = (0..=MAX_INSTALLED_CAPABILITIES)
        .map(|i| entry(&format!("cap_{i}"), serde_json::json!({})))
        .collect();
    assert!(validate_installs(&many).is_err());
}
