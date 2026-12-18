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
/// Decision: each layer answers one question. Base: what every agent needs to
/// run reliably. Conversation or Worker: does the agent get a workspace.
/// Bashkit Worker (and the hosted-only Sandbox Worker): where that workspace
/// runs. Inheritance has no subtraction, so a layer only holds what every
/// child wants; the execution environment is the last split because it is the
/// most specific choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuiltInHarnessPreset {
    /// System essentials every agent needs: context and tool-call robustness.
    Base,
    /// Simple chat: no workspace, no shell.
    Conversation,
    /// The worker kit (files, instructions, skills, delegation) with no compute.
    Worker,
    /// Worker plus the Bashkit virtual shell.
    BashkitWorker,
}

impl BuiltInHarnessPreset {
    /// Stable addressable built-in name.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Base => "base",
            Self::Conversation => "conversation",
            Self::Worker => "worker",
            Self::BashkitWorker => "bashkit-worker",
        }
    }

    /// The live parent on the hosted platform.
    pub const fn parent(self) -> Option<Self> {
        match self {
            Self::Base => None,
            Self::Conversation | Self::Worker => Some(Self::Base),
            Self::BashkitWorker => Some(Self::Worker),
        }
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
            ],
            Self::Conversation => vec![
                CapabilityRef::new("ask_user"),
                CapabilityRef::new("message_metadata"),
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
                CapabilityRef::new("tool_output_persistence"),
                CapabilityRef::new("tool_output_distillation"),
                CapabilityRef::new("skills"),
                CapabilityRef::new("auto_tool_search"),
                CapabilityRef::new("budgeting"),
                CapabilityRef::new("self_budget"),
                CapabilityRef::new("stateless_todo_list"),
                // No Spawn agents or Threads here (knowledge/runtime-resources/
                // threads.md): an agent picks one way to start other agents.
                CapabilityRef::new("session_tasks"),
                web_search(),
                // Images, animated GIFs and SVGs out of the box on the org's
                // default image model (GPT Image 2.6 Flare when unset).
                CapabilityRef::new("image_generation"),
            ],
            Self::BashkitWorker => vec![CapabilityRef::new("bashkit_shell")],
        }
    }

    /// Flatten the same parent chain for frameworks without stored harness rows.
    pub fn effective_capabilities(self) -> Vec<CapabilityRef> {
        let mut capabilities = self
            .parent()
            .map(Self::effective_capabilities)
            .unwrap_or_default();
        capabilities.extend(self.local_capabilities());
        capabilities
    }
}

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
pub const LOCKED_SYSTEM_CAPABILITIES: &[&str] = &["tool_call_repair", "error_disclosure"];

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

/// Local capabilities of the retired `worker-base` level.
///
/// The hosted row stays, deprecated, for existing bindings and the custom
/// harnesses adopted from examples before the tree changed. It keeps exactly
/// what it had under Conversation, so nothing bound to it loses a tool; web
/// search moved here when Conversation dropped it.
pub fn legacy_worker_base_capabilities() -> Vec<CapabilityRef> {
    vec![
        CapabilityRef::new("session_file_system"),
        CapabilityRef::new("bashkit_shell"),
        CapabilityRef::new("agent_instructions"),
        CapabilityRef::new("session"),
        CapabilityRef::new("tool_output_persistence"),
        CapabilityRef::new("tool_output_distillation"),
        CapabilityRef::with_config("parallel_tool_calls", serde_json::json!({"mode": "prefer"})),
        CapabilityRef::new("soft_approval"),
        web_search(),
    ]
}

/// The name built-in harnesses are addressed by.
///
/// Identifies a preset by name rather than by a deployment-specific UUID.
pub const GENERIC_HARNESS_NAME: &str = "generic";

/// Capabilities composing the `generic` harness.
///
/// Ordered as the platform declared them; the order is not semantic, but
/// keeping it makes the two sides diffable by eye.
pub fn generic_capabilities() -> Vec<CapabilityRef> {
    vec![
        CapabilityRef::new("human_intent"),
        CapabilityRef::new("session_file_system"),
        CapabilityRef::new("bashkit_shell"),
        CapabilityRef::with_config(
            "web_fetch",
            serde_json::json!({"enable_file_download": true}),
        ),
        CapabilityRef::new("session_storage"),
        CapabilityRef::new("session"),
        CapabilityRef::new("session_schedule"),
        CapabilityRef::new("btw"),
        CapabilityRef::new("agent_instructions"),
        CapabilityRef::new("skills"),
        CapabilityRef::new("auto_tool_search"),
        CapabilityRef::new("budgeting"),
        CapabilityRef::new("self_budget"),
        CapabilityRef::new("loop_detection"),
        // Batch independent reads/searches: request parallel tool calls where the
        // provider supports it; the local scheduler already runs batches
        // concurrently by class.
        CapabilityRef::with_config("parallel_tool_calls", serde_json::json!({"mode": "prefer"})),
        // Trusted, operator-facing default harness: show full provider error
        // detail so failures (bad key, quota, outage) are self-explanatory.
        CapabilityRef::with_config("error_disclosure", serde_json::json!({"mode": "detailed"})),
        CapabilityRef::new("message_metadata"),
        CapabilityRef::with_config(
            "compaction",
            serde_json::json!({
                "strategy": "auto",
                "proactive": true,
                "budget_percent": 0.85
            }),
        ),
        CapabilityRef::new("tool_output_persistence"),
        CapabilityRef::new("tool_output_distillation"),
        // Citations (knowledge/runtime-resources/citations.md). citation_retrieval attaches
        // claim-level citations to answers from any retrieval feed
        // (search_index / search_knowledge) — a no-op until a knowledge
        // capability is also enabled on the agent. citation_verification stamps
        // faithfulness verdicts; its default `heuristic` mode is deterministic
        // and adds no model call.
        CapabilityRef::new("citation_retrieval"),
        CapabilityRef::new("citation_verification"),
        // Enabled on the default chat harnesses by #3737, which landed while
        // this list was being extracted. Kept in that PR's position so the two
        // sides stay diffable by eye.
        CapabilityRef::new("ask_user"),
        // Soft approval, at the default `normal` level: this harness has a
        // shell, a file system, and the network, so an unattended agent can
        // delete or publish for real. The gate is guidance rather than a
        // permission wall, so it costs nothing on safe work and is overridden
        // per agent with `{"mode": "off"}`.
        CapabilityRef::new("soft_approval"),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_have_distinct_effective_surfaces() {
        use BuiltInHarnessPreset::*;
        for preset in [Base, Conversation, Worker, BashkitWorker] {
            let caps = preset.effective_capabilities();
            let ids: Vec<_> = caps.iter().map(CapabilityRef::capability_id).collect();
            let unique: std::collections::HashSet<_> = ids.iter().collect();
            assert_eq!(
                ids.len(),
                unique.len(),
                "{} repeats a capability",
                preset.name()
            );
            // Every level carries the system essentials.
            for essential in [
                "compaction",
                "tool_call_repair",
                "loop_detection",
                "soft_approval",
            ] {
                assert!(
                    ids.contains(&essential),
                    "{} lacks {essential}",
                    preset.name()
                );
            }
            // Only Bashkit Worker brings compute; Worker is the no-compute kit.
            assert_eq!(ids.contains(&"bashkit_shell"), preset == BashkitWorker);
            let worker_kit = matches!(preset, Worker | BashkitWorker);
            // Neither way to start agents is a base default.
            assert!(!ids.contains(&"spawn_agents") && !ids.contains(&"threads"));
            assert_eq!(ids.contains(&"session_file_system"), worker_kit);
            // Chat affordances stay on Conversation; workers do not inherit it.
            assert_eq!(ids.contains(&"ask_user"), preset == Conversation);
            // Workers search the web out of the box. Conversation stays plain
            // chat: an assistant that should search opts in on the agent.
            assert_eq!(ids.contains(&"web_search"), worker_kit);
            assert_eq!(ids.contains(&"image_generation"), worker_kit);
            for opt_in in [
                "web_fetch",
                "session_storage",
                "session_schedule",
                "citation_retrieval",
                "citation_web",
            ] {
                assert!(
                    !ids.contains(&opt_in),
                    "{opt_in} leaked into {}",
                    preset.name()
                );
            }
        }
        assert!(
            !generic_capabilities()
                .iter()
                .any(|cap| cap.capability_id() == "spawn_agents")
        );
    }

    #[test]
    fn generic_carries_no_duplicate_capability() {
        let capabilities = generic_capabilities();
        let mut ids: Vec<_> = capabilities
            .iter()
            .map(|capability| capability.capability_id().to_string())
            .collect();
        ids.sort();
        let count = ids.len();
        ids.dedup();
        assert_eq!(count, ids.len(), "a capability is listed twice");
    }

    #[test]
    fn generic_configs_are_objects() {
        // `validate_capability_config` is what the write paths enforce; a
        // preset that could not survive it would be a definition nothing can
        // actually store.
        for capability in generic_capabilities() {
            assert!(
                capability.config_value().is_object(),
                "{} carries a non-object config",
                capability.capability_id()
            );
        }
    }
}

#[cfg(all(test, feature = "runtime"))]
mod dreaming_preset_tests {
    use super::*;
    #[test]
    fn only_worker_levels_inherit_dreaming_with_valid_private_memory_defaults() {
        for preset in [
            BuiltInHarnessPreset::Base,
            BuiltInHarnessPreset::Conversation,
            BuiltInHarnessPreset::Worker,
            BuiltInHarnessPreset::BashkitWorker,
        ] {
            let capabilities = preset.effective_capabilities();
            let dreaming = capabilities
                .iter()
                .find(|c| c.capability_id() == "dreaming");
            assert_eq!(
                dreaming.is_some(),
                matches!(
                    preset,
                    BuiltInHarnessPreset::Worker | BuiltInHarnessPreset::BashkitWorker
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
