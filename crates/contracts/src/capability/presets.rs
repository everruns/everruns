//! Built-in harness capability sets, as data both surfaces load.
//!
//! Shared presets keep organization provisioning and embedded applications
//! aligned on the same capability sets.
//!
//! This crate is the shared floor because it is the one both already depend
//! on: the platform re-exports [`CapabilityRef`] as `BuiltInCapabilityDefinition`
//! and the `everruns` facade re-exports it under its own name. Putting the
//! list here means an application adopting it pulls in no platform code.
//!
//! Only the capability set is shared. The base system prompt and the hosted
//! record's presentation fields (`icon`, `starters`, `intro_markdown`) stay
//! with the platform: a written world-description drifts from the world it
//! describes, and presentation has no meaning in a library.

use crate::capability::CapabilityRef;

/// Canonical presets shared by hosted provisioning and the application framework.
///
/// Decision (2026-12-18 harness redesign): a harness is a code-only preset,
/// addressed by name, picked by the kind of work. Base: what every agent needs
/// to run reliably (the system set). Conversation: chat. Worker: files, memory,
/// tasks, the web and the Bashkit shell. Coding: Worker plus repositories and
/// code navigation, on a full sandbox. Where the shell runs is not a harness
/// choice: an attached sandbox replaces the Bashkit shell.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BuiltInHarnessPreset {
    /// System essentials every agent needs: context and tool-call robustness.
    Base,
    /// Chat: Base plus structured questions and memory. No workspace.
    Conversation,
    /// The worker kit: files, memory, tasks, the web and the Bashkit shell.
    Worker,
    /// Worker plus repositories, GitHub and code navigation; needs a sandbox.
    Coding,
}

impl BuiltInHarnessPreset {
    /// Every preset, in display order.
    pub const ALL: [Self; 4] = [Self::Base, Self::Conversation, Self::Worker, Self::Coding];

    /// Stable addressable built-in name.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Base => "base",
            Self::Conversation => "conversation",
            Self::Worker => "worker",
            Self::Coding => "coding",
        }
    }

    /// Resolve a preset by name, including the retired names that now map onto
    /// a current preset (see [`RETIRED_HARNESS_NAMES`]).
    pub fn by_name(name: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|preset| preset.name() == name)
            .or_else(|| {
                RETIRED_HARNESS_NAMES
                    .iter()
                    .find(|(retired, _)| *retired == name)
                    .map(|(_, preset)| *preset)
            })
    }

    /// The live parent on the hosted platform.
    pub const fn parent(self) -> Option<Self> {
        match self {
            Self::Base => None,
            Self::Conversation | Self::Worker => Some(Self::Base),
            Self::Coding => Some(Self::Worker),
        }
    }

    /// Whether sessions on this preset need a full sandbox (real processes,
    /// packages and builds) rather than the Bashkit shell.
    pub const fn requires_sandbox(self) -> bool {
        matches!(self, Self::Coding)
    }

    /// Only this layer's additions; hosted harnesses inherit the parent live.
    pub fn local_capabilities(self) -> Vec<CapabilityRef> {
        match self {
            Self::Base => vec![
                CapabilityRef::with_config(
                    "compaction",
                    serde_json::json!({
                        "strategy": "auto", "proactive": true, "budget_percent": 0.85
                    }),
                ),
                CapabilityRef::new("error_disclosure"),
                CapabilityRef::new("tool_call_repair"),
                CapabilityRef::new("loop_detection"),
                CapabilityRef::with_config(
                    "parallel_tool_calls",
                    serde_json::json!({"mode": "prefer"}),
                ),
                // Guidance, not a wall: free on safe work, and the gate that
                // `ask_user` points destructive actions at.
                CapabilityRef::new("soft_approval"),
                // Asks a person for what the agent may not do by itself.
                CapabilityRef::new("permissions"),
                CapabilityRef::new("message_metadata"),
                CapabilityRef::new("auto_tool_search"),
                CapabilityRef::new("budgeting"),
                CapabilityRef::new("self_budget"),
            ],
            Self::Conversation => vec![
                CapabilityRef::new("ask_user"),
                // Durable memory with its card (knowledge/runtime-resources/memory.md).
                CapabilityRef::new("agent_memory"),
            ],
            Self::Worker => vec![
                CapabilityRef::new("session_file_system"),
                CapabilityRef::new("agent_memory"),
                CapabilityRef::with_config(
                    "dreaming",
                    serde_json::json!({
                        "destinations": [{"mount": "/memory/user", "path": "/learned"}]
                    }),
                ),
                CapabilityRef::new("agent_instructions"),
                CapabilityRef::new("session"),
                // `/btw`: a side question answered without touching the run.
                CapabilityRef::new("btw"),
                CapabilityRef::new("tool_output_persistence"),
                CapabilityRef::new("tool_output_distillation"),
                CapabilityRef::new("skills"),
                CapabilityRef::new("stateless_todo_list"),
                // No Spawn agents or Threads here (knowledge/runtime-resources/
                // threads.md): an agent picks one way to start other agents.
                CapabilityRef::new("session_tasks"),
                web_search(),
                CapabilityRef::new("web_fetch"),
                // Images, animated GIFs and SVGs out of the box on the org's
                // default image model (GPT Image 2.6 Flare when unset).
                CapabilityRef::new("image_generation"),
                // Light enough for every worker. An attached sandbox replaces
                // it with the sandbox's own shell.
                CapabilityRef::new("bashkit_shell"),
            ],
            // Decisions: language servers start on first use; `repositories`
            // starts empty (the agent or session lists them); pull requests
            // are allowed because a pushed branch ends in one; Spawn agents
            // with `self` hands a self-contained piece to a copy of itself.
            Self::Coding => vec![
                CapabilityRef::new("github_scout"),
                CapabilityRef::with_config("spawn_agents", serde_json::json!({ "self": true })),
                CapabilityRef::new("repositories"),
                CapabilityRef::with_config(
                    "github",
                    serde_json::json!({ "allow_pull_requests": true }),
                ),
                CapabilityRef::new("lsp"),
                CapabilityRef::new("ast_grep"),
                CapabilityRef::new("ast_edit"),
                CapabilityRef::new("repo_map"),
            ],
        }
    }

    /// Flatten the parent chain for frameworks without stored harness rows.
    pub fn effective_capabilities(self) -> Vec<CapabilityRef> {
        let mut capabilities = self
            .parent()
            .map(Self::effective_capabilities)
            .unwrap_or_default();
        capabilities.extend(self.local_capabilities());
        capabilities
    }
}

/// Retired harness names and the preset that replaced each.
///
/// Bashkit Worker, Sandbox Worker, Worker Base and Generic were where the
/// shell ran or older bundles; all of them are Worker now, and an agent that
/// relied on a capability Worker lacks carries it itself.
pub const RETIRED_HARNESS_NAMES: &[(&str, BuiltInHarnessPreset)] = &[
    ("bashkit-worker", BuiltInHarnessPreset::Worker),
    ("sandbox-worker", BuiltInHarnessPreset::Worker),
    ("worker-base", BuiltInHarnessPreset::Worker),
    ("generic", BuiltInHarnessPreset::Worker),
];

/// The system set: loop behaviour every agent runs with, kept out of the
/// capability pickers and edited only in an agent's Advanced, Runtime section.
///
/// Decision (2026-12-18 harness redesign): these come from the harness, not
/// from a person picking tools. An agent can reconfigure one or switch it off
/// (`{"enabled": false}` on the agent layer, see [`is_turned_off`]), except
/// [`LOCKED_SYSTEM_CAPABILITIES`]. [`MODEL_SYSTEM_CAPABILITIES`] follow the
/// model profile and are shown read-only.
pub const SYSTEM_CAPABILITIES: &[&str] = &[
    "compaction",
    "error_disclosure",
    "tool_call_repair",
    "permissions",
    "loop_detection",
    "parallel_tool_calls",
    "prompt_caching",
    "claude_message_threads",
    "claude_tool_search",
    "openai_tool_search",
    "tool_search",
    "auto_tool_search",
    "gemini_stateless",
    "native_async_tools",
    "tool_output_persistence",
    "tool_output_distillation",
    "output_truncation",
    "budgeting",
    "self_budget",
    "usage_limit_auto_continue",
    "message_metadata",
    "current_time",
    "channel_context",
    "human_intent",
    "automatic_session_titles",
    "agent_instructions",
    "session",
    "resource_discovery",
    "system_commands",
    "btw",
    "progress_guard",
    "openai_server_tools",
    "openrouter_server_tools",
    "plugins",
    "skills",
    "infinity_context",
];

/// System capabilities the loop cannot run without: shown, never switched off.
pub const LOCKED_SYSTEM_CAPABILITIES: &[&str] =
    &["tool_call_repair", "error_disclosure", "permissions"];

/// System capabilities that only apply to one model family; the model profile
/// decides whether they run, so the agent page shows them read-only.
pub const MODEL_SYSTEM_CAPABILITIES: &[&str] = &[
    "claude_message_threads",
    "claude_tool_search",
    "openai_tool_search",
    "gemini_stateless",
    "openai_server_tools",
    "openrouter_server_tools",
];

/// Whether `id` belongs to the hidden system set.
pub fn is_system_capability(id: &str) -> bool {
    SYSTEM_CAPABILITIES.contains(&id)
}

/// Whether `id` is a system capability an agent may not switch off.
pub fn is_locked_capability(id: &str) -> bool {
    LOCKED_SYSTEM_CAPABILITIES.contains(&id)
}

/// Whether a ref's config is the turn-off marker (`{"enabled": false}`).
///
/// A more specific layer (agent over harness, session over agent) replaces
/// the whole ref when layers merge, so the marker switches the capability off
/// for everything below it. No built-in config schema has a top-level
/// `enabled` key, so the marker cannot collide with real settings.
pub fn is_turned_off(config: &serde_json::Value) -> bool {
    config.get("enabled") == Some(&serde_json::Value::Bool(false))
}

/// Web search on the organization's default provider. With a fresh
/// organization that is Automatic: the model's own search when it has one,
/// otherwise free search, with no key and no setup.
fn web_search() -> CapabilityRef {
    CapabilityRef::with_config("web_search", serde_json::json!({"provider": "org_default"}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use BuiltInHarnessPreset::*;

    fn ids(preset: BuiltInHarnessPreset) -> Vec<String> {
        preset
            .effective_capabilities()
            .iter()
            .map(|cap| cap.capability_id().to_string())
            .collect()
    }

    #[test]
    fn presets_have_distinct_effective_surfaces() {
        for preset in BuiltInHarnessPreset::ALL {
            let all = ids(preset);
            let ids: Vec<&str> = all.iter().map(String::as_str).collect();
            let unique: std::collections::HashSet<_> = ids.iter().collect();
            assert_eq!(
                ids.len(),
                unique.len(),
                "{} repeats a capability",
                preset.name()
            );
            for essential in [
                "compaction",
                "tool_call_repair",
                "loop_detection",
                "soft_approval",
                "permissions",
                "auto_tool_search",
                "message_metadata",
            ] {
                assert!(
                    ids.contains(&essential),
                    "{} lacks {essential}",
                    preset.name()
                );
            }
            let worker_kit = matches!(preset, Worker | Coding);
            assert_eq!(ids.contains(&"session_file_system"), worker_kit);
            assert_eq!(ids.contains(&"bashkit_shell"), worker_kit);
            assert_eq!(ids.contains(&"web_search"), worker_kit);
            assert_eq!(ids.contains(&"web_fetch"), worker_kit);
            assert_eq!(ids.contains(&"ask_user"), preset == Conversation);
            assert_eq!(ids.contains(&"agent_memory"), preset != Base);
            assert_eq!(ids.contains(&"spawn_agents"), preset == Coding);
            assert_eq!(ids.contains(&"repositories"), preset == Coding);
            assert!(!ids.contains(&"threads"));
            assert_eq!(preset.requires_sandbox(), preset == Coding);
        }
    }

    #[test]
    fn base_is_only_the_system_set_plus_approval_guidance() {
        for id in ids(Base) {
            assert!(
                is_system_capability(&id) || id == "soft_approval",
                "{id} is not a system capability"
            );
        }
    }

    #[test]
    fn names_round_trip_and_retired_names_map_to_worker() {
        for preset in BuiltInHarnessPreset::ALL {
            assert_eq!(BuiltInHarnessPreset::by_name(preset.name()), Some(preset));
        }
        for (name, preset) in RETIRED_HARNESS_NAMES {
            assert_eq!(BuiltInHarnessPreset::by_name(name), Some(*preset));
            assert!(BuiltInHarnessPreset::ALL.iter().all(|p| p.name() != *name));
        }
        assert_eq!(BuiltInHarnessPreset::by_name("data-analyst"), None);
    }

    #[test]
    fn preset_configs_are_objects() {
        for preset in BuiltInHarnessPreset::ALL {
            for capability in preset.local_capabilities() {
                assert!(
                    capability.config_value().is_object(),
                    "{} carries a non-object config",
                    capability.capability_id()
                );
            }
        }
    }
}

#[cfg(all(test, feature = "runtime"))]
mod dreaming_preset_tests {
    use super::*;
    #[test]
    fn only_worker_levels_inherit_dreaming_with_valid_private_memory_defaults() {
        for preset in BuiltInHarnessPreset::ALL {
            let capabilities = preset.effective_capabilities();
            let dreaming = capabilities
                .iter()
                .find(|c| c.capability_id() == "dreaming");
            assert_eq!(
                dreaming.is_some(),
                matches!(
                    preset,
                    BuiltInHarnessPreset::Worker | BuiltInHarnessPreset::Coding
                )
            );
            if let Some(capability) = dreaming {
                let config: crate::runtime::dreaming::DreamingConfig =
                    serde_json::from_value(capability.config_value().clone()).unwrap();
                config.validate().unwrap();
                assert_eq!(config.destinations[0].mount, "/memory/user");
            }
        }
    }
}
