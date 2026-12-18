//! Built-in harness definitions.
//!
//! Decision (2026-12-18 harness redesign): the built-ins are the four code
//! presets, Base → Conversation | Worker → Coding, provisioned per org by name.
//! Bashkit Worker, Sandbox Worker, Worker Base and Generic are retired: org
//! reconciliation moves what was bound to them onto Worker and writes any
//! capability Worker lacks into the agent (`setup::org_init`). Platform Chat is
//! a managed Agent on Worker.

mod coding_prompt;
pub mod examples;
mod levels;
pub(crate) mod localizations;

use crate::domains::harnesses::record::BuiltInHarnessDefinition;
use everruns_contracts::capability::BuiltInHarnessPreset;

pub use examples::{HarnessExampleDef, find_harness_example, harness_examples};

/// All built-in harness definitions in provisioning order (parents first).
pub fn built_in_harnesses() -> Vec<BuiltInHarnessDefinition> {
    let mut definitions: Vec<_> = BuiltInHarnessPreset::ALL
        .into_iter()
        .map(levels::definition)
        .collect();
    for definition in &mut definitions {
        definition.localizations = localizations::for_builtin(&definition.name);
    }
    definitions
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn effective_runtime_tools_match_level_boundaries() {
        use everruns_core::capabilities::{
            SystemPromptContext, collect_capabilities_with_configs, resolve_capability_configs,
        };
        let registry = crate::platform::oss_capability_registry();
        let ctx =
            SystemPromptContext::without_file_store(everruns_contracts::typed_id::SessionId::new());
        for preset in BuiltInHarnessPreset::ALL {
            let resolved =
                resolve_capability_configs(&preset.effective_capabilities(), &registry).unwrap();
            let collected = collect_capabilities_with_configs(&resolved, &registry, &ctx).await;
            let tools: Vec<_> = collected.tools.iter().map(|tool| tool.name()).collect();
            let worker = matches!(
                preset,
                BuiltInHarnessPreset::Worker | BuiltInHarnessPreset::Coding
            );
            assert_eq!(tools.contains(&"bash"), worker);
            assert_eq!(tools.contains(&"read_file"), worker);
            // Only Coding starts other agents (copies of itself); otherwise
            // Spawn agents or Threads is the agent's choice
            // (knowledge/runtime-resources/threads.md).
            assert_eq!(
                tools.contains(&"spawn_agent"),
                preset == BuiltInHarnessPreset::Coding
            );
            assert!(!tools.contains(&"start_thread"));
            assert_eq!(tools.contains(&"list_tasks"), worker);
            assert!(!tools.contains(&"secret_store"));
            assert!(
                tools.contains(&"query_history"),
                "{preset:?} must retrieve compacted history"
            );
            if preset == BuiltInHarnessPreset::Base {
                // Base brings the approval gate, retained-history retrieval
                // and the budget and tool-search tools of the system set.
                assert!(
                    !tools
                        .iter()
                        .any(|tool| tool.contains("file") || *tool == "bash"),
                    "unexpected tools: {tools:?}"
                );
            }
        }
    }

    #[test]
    fn hosted_parent_chain_matches_the_framework_presets() {
        let definitions = built_in_harnesses();
        for preset in BuiltInHarnessPreset::ALL {
            let mut chain = vec![];
            let mut current = definitions
                .iter()
                .find(|h| h.name == preset.name())
                .unwrap();
            loop {
                chain.push(current);
                match &current.parent_name {
                    Some(name) => current = definitions.iter().find(|h| &h.name == name).unwrap(),
                    None => break,
                }
            }
            let effective: Vec<_> = chain
                .into_iter()
                .rev()
                .flat_map(|h| h.capabilities.clone())
                .collect();
            assert_eq!(
                serde_json::to_value(effective).unwrap(),
                serde_json::to_value(preset.effective_capabilities()).unwrap()
            );
        }
    }
}
