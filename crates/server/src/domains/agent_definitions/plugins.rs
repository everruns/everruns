//! Plugins in a declaration.
//!
//! An approved plugin is a capability whose config is its whole definition
//! (`hydrate_declarative_capability_configs`), so the declaration can carry it
//! under its `plugin:` ref and the executor applies its prompt, skills, files
//! and hooks.
//!
//! Decisions:
//! - Its MCP servers move to the agent's own. The way of a server to the data
//!   plane (sealed credentials, sign-ins looked up per call,
//!   `data_plane::mcp`) starts from the declaration's servers, and an executor
//!   binds credentials by server name there. The agent's own server of a name
//!   stays, as it does on the platform's workers.
//! - A plugin the agent cannot run (it needs a workspace or a sandbox the
//!   agent does not have) is left out here, or its servers would stay behind.
//! - So is one that is gone or not approved any more (a bare ref) and one the
//!   conversation turned off (a marker). A package refuses both.
//!
//! Until 2026-12-30 every `plugin:` ref went into the package, which refused
//! it, so an agent with an attached plugin started no session on a data plane.

use std::sync::OnceLock;

use everruns_contracts::runtime::capabilities::DeclarativeCapabilityDefinition;
use everruns_contracts::runtime::config_layer::AgentConfigOverlay;
use everruns_contracts::{CapabilityRef, is_plugin_capability};
use everruns_core::capabilities::{
    CapabilityRegistry, resolve_capability_configs, without_skipped_plugins,
};

/// Turn the plugins among `merged`'s capabilities into what a declaration
/// carries.
pub(super) fn place(merged: &mut AgentConfigOverlay) {
    let plugin = |c: &CapabilityRef| is_plugin_capability(c.capability_id());
    if !merged.capabilities.iter().any(plugin) {
        return;
    }
    let runnable = runnable(&merged.capabilities);
    let mut kept = Vec::with_capacity(merged.capabilities.len());
    for capability in std::mem::take(&mut merged.capabilities) {
        if !plugin(&capability) {
            kept.push(capability);
            continue;
        }
        let id = capability.capability_id();
        let Ok(mut definition) = serde_json::from_value::<DeclarativeCapabilityDefinition>(
            capability.config_value().clone(),
        ) else {
            continue;
        };
        if !runnable.iter().any(|have| have == id) {
            continue;
        }
        for (name, server) in definition.mcp_servers.take().unwrap_or_default() {
            merged
                .mcp_servers
                .entry(name)
                .or_insert_with(|| server.into_scoped());
        }
        let Ok(config) = serde_json::to_value(definition) else {
            continue;
        };
        kept.push(CapabilityRef::with_config(id, config));
    }
    merged.capabilities = kept;
}

/// The plugins among `capabilities` whose environment the agent has, by the
/// check the executor makes: on the list with its dependencies, since a
/// workspace often comes in as one.
fn runnable(capabilities: &[CapabilityRef]) -> Vec<String> {
    static REGISTRY: OnceLock<CapabilityRegistry> = OnceLock::new();
    let registry = REGISTRY.get_or_init(|| {
        crate::platform::oss_capability_registry_for_grade(
            everruns_core::deployment::DeploymentGrade::from_env(),
        )
    });
    let resolved = resolve_capability_configs(capabilities, registry)
        .unwrap_or_else(|_| capabilities.to_vec());
    without_skipped_plugins(&resolved)
        .unwrap_or(resolved)
        .iter()
        .map(|c| c.capability_id().to_owned())
        .filter(|id| is_plugin_capability(id))
        .collect()
}
