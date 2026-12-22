//! Built-in presets: shared capability data, hosted presentation and live parents.
//!
//! Base → Conversation | Worker → Coding. The tree and use cases are in
//! `docs/features/harnesses.md`; the capability data is in
//! `everruns_contracts::capability::presets`.
use crate::domains::harnesses::record::{
    BuiltInHarnessDefinition, BuiltInHarnessRole, HarnessExecution,
};
use everruns_contracts::capability::BuiltInHarnessPreset;

pub fn definition(preset: BuiltInHarnessPreset) -> BuiltInHarnessDefinition {
    let (display_name, icon, description) = match preset {
        BuiltInHarnessPreset::Base => (
            "Base",
            "square-dashed",
            "The system set only: compaction, tool search, tool-call repair, loop detection, budgets and approval guidance. Best for agents that pick every tool themselves.",
        ),
        BuiltInHarnessPreset::Conversation => (
            "Conversation",
            "message-circle",
            "Chat with structured questions and memory. No workspace and no shell. Best for assistants, support bots and Q&A.",
        ),
        BuiltInHarnessPreset::Worker => (
            "Worker",
            "box",
            "Files, memory, AGENTS.md, skills, tasks, the web and the Bashkit shell. An attached sandbox replaces the shell. Best for automation, triage and research.",
        ),
        BuiltInHarnessPreset::Coding => (
            "Coding",
            "terminal",
            "Worker plus repositories, GitHub, language servers, structural search and a repository map, on a full sandbox. Needs an Agent sandbox policy naming a container or provider.",
        ),
    };
    let system_prompt = match preset {
        BuiltInHarnessPreset::Coding => super::coding_prompt::CODING_SYSTEM_PROMPT,
        // No other preset carries a generic persona line. Prepended to an
        // agent's own prompt it contradicted it; when no layer supplies a
        // prompt, `TurnAgentBuilder::from_overlay` falls back to one.
        _ => "",
    };
    let mut definition =
        BuiltInHarnessDefinition::new(preset.name(), display_name, description, system_prompt)
            .with_icon(icon)
            .with_tags([preset.name(), "built-in"])
            .with_capabilities(preset.local_capabilities());
    if let Some(parent) = preset.parent() {
        definition = definition.with_parent_name(parent.name());
    }
    match preset {
        BuiltInHarnessPreset::Base => definition.with_roles([BuiltInHarnessRole::Base]),
        BuiltInHarnessPreset::Conversation => definition.with_roles([BuiltInHarnessRole::Default]),
        BuiltInHarnessPreset::Worker => definition,
        // Session creation rejects Coding without a full sandbox instead of
        // silently falling back to Bashkit.
        BuiltInHarnessPreset::Coding => definition
            .with_tags([preset.name(), "built-in", "environment-required"])
            .with_execution(HarnessExecution::FullSandbox),
    }
}
