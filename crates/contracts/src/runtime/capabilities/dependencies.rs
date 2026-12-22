//! Resolving capability dependencies, configs and derived features.

//! Capabilities Module for Agent Loop
//!
//! This module provides the capabilities abstraction that allows composing
//! agent functionality through modular units. Each capability can contribute:
//! - System prompt additions
//! - Tools for the agent
//! - Behavior modifications (future)
//!
//! Design decisions:
//! - Capabilities are defined via the Capability trait for flexibility
//! - CapabilityRegistry holds all available capability implementations
//! - apply_capabilities() merges capability contributions into TurnAgent
//! - The agent-loop remains execution-focused; capabilities are applied before execution
//! - System prompt sections use XML tags for clear boundaries between components.
//!   This follows Anthropic's recommendation for multi-component prompts and reduces
//!   misattribution between capability instructions, user-provided AGENTS.md, and the
//!   agent's base system prompt.
//!
//! Each capability is in its own file with collocated tools.

use super::*;

/// Maximum number of capabilities after dependency resolution.
/// This prevents runaway dependency chains and resource exhaustion.
pub const MAX_RESOLVED_CAPABILITIES: usize = 100;

/// Error type for dependency resolution failures
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DependencyError {
    /// Circular dependency detected in the capability graph
    CircularDependency {
        /// The capability where the cycle was detected
        capability_id: String,
        /// The dependency chain leading to the cycle
        chain: Vec<String>,
    },
    /// Too many capabilities after resolution
    TooManyCapabilities {
        /// Number of capabilities requested
        count: usize,
        /// Maximum allowed
        max: usize,
    },
    /// Capabilities that share a [`Capability::exclusive_group`] were
    /// enabled together.
    ExclusiveConflict {
        /// The shared group.
        group: String,
        /// The conflicting capability IDs, in resolution order.
        capabilities: Vec<String>,
    },
}

impl std::fmt::Display for DependencyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DependencyError::CircularDependency {
                capability_id,
                chain,
            } => {
                write!(
                    f,
                    "Circular dependency detected: {} depends on itself via chain: {} -> {}",
                    capability_id,
                    chain.join(" -> "),
                    capability_id
                )
            }
            DependencyError::TooManyCapabilities { count, max } => {
                write!(
                    f,
                    "Too many capabilities after resolution: {} (max: {})",
                    count, max
                )
            }
            DependencyError::ExclusiveConflict {
                group,
                capabilities,
            } => {
                write!(
                    f,
                    "Capabilities {} cannot be enabled together: each provides the {} tool; keep one",
                    capabilities
                        .iter()
                        .map(|id| format!("'{id}'"))
                        .collect::<Vec<_>>()
                        .join(" and "),
                    group
                )
            }
        }
    }
}

impl std::error::Error for DependencyError {}

/// Result of resolving capability dependencies
#[derive(Debug, Clone)]
pub struct ResolvedCapabilities {
    /// All capability IDs after resolving dependencies (in topological order)
    /// Dependencies come before dependents.
    pub resolved_ids: Vec<String>,
    /// IDs that were added as dependencies (not in the original selection)
    pub added_as_dependencies: Vec<String>,
    /// Original user-selected capability IDs
    pub user_selected: Vec<String>,
}

/// Resolve capability dependencies, returning all required capability IDs.
///
/// This function:
/// 1. Takes the user-selected capability IDs
/// 2. Recursively collects all dependencies
/// 3. Returns them in topological order (dependencies before dependents)
/// 4. Detects circular dependencies and returns an error
/// 5. Enforces a maximum capability limit
///
/// # Arguments
///
/// * `selected_ids` - User-selected capability IDs
/// * `registry` - The capability registry to look up dependencies
///
/// # Returns
///
/// `Ok(ResolvedCapabilities)` with all required capabilities in order,
/// or `Err(DependencyError)` if circular dependencies are detected or
/// the limit is exceeded.
pub fn resolve_dependencies(
    selected_ids: &[String],
    registry: &CapabilityRegistry,
) -> Result<ResolvedCapabilities, DependencyError> {
    use std::collections::HashSet;

    // Canonicalize so capabilities selected via alias match their resolved IDs.
    let user_selected: HashSet<String> = selected_ids
        .iter()
        .map(|id| registry.canonical_id(id).unwrap_or(id).to_string())
        .collect();
    let mut resolved: Vec<String> = Vec::new();
    let mut resolved_set: HashSet<String> = HashSet::new();
    let mut added_as_dependencies: Vec<String> = Vec::new();

    // Process each selected capability and its dependencies using DFS
    for cap_id in selected_ids {
        resolve_single_capability(
            cap_id,
            registry,
            &mut resolved,
            &mut resolved_set,
            &mut added_as_dependencies,
            &user_selected,
            &mut Vec::new(), // visiting chain for cycle detection
        )?;
    }

    if let Some(conflict) = find_exclusive_conflict(&resolved, registry) {
        return Err(conflict);
    }

    // Check max limit
    if resolved.len() > MAX_RESOLVED_CAPABILITIES {
        return Err(DependencyError::TooManyCapabilities {
            count: resolved.len(),
            max: MAX_RESOLVED_CAPABILITIES,
        });
    }

    Ok(ResolvedCapabilities {
        resolved_ids: resolved,
        added_as_dependencies,
        user_selected: selected_ids.to_vec(),
    })
}

/// The first [`DependencyError::ExclusiveConflict`] among `capability_ids`
/// (aliases canonicalized; IDs outside the registry are ignored), if any.
pub fn find_exclusive_conflict<S: AsRef<str>>(
    capability_ids: &[S],
    registry: &CapabilityRegistry,
) -> Option<DependencyError> {
    let mut groups: Vec<(&'static str, Vec<String>)> = Vec::new();
    for id in capability_ids {
        let id = id.as_ref();
        let id = registry.canonical_id(id).unwrap_or(id);
        let Some(group) = registry.get(id).and_then(|cap| cap.exclusive_group()) else {
            continue;
        };
        match groups.iter_mut().find(|(name, _)| *name == group) {
            Some((_, members)) => {
                if !members.iter().any(|member| member == id) {
                    members.push(id.to_string());
                }
            }
            None => groups.push((group, vec![id.to_string()])),
        }
    }
    groups
        .into_iter()
        .find(|(_, members)| members.len() > 1)
        .map(|(group, capabilities)| DependencyError::ExclusiveConflict {
            group: group.to_string(),
            capabilities,
        })
}

/// Drop built-in refs a layer switched off (`{"enabled": false}`), except the
/// locked system capabilities. Plugin refs keep their marker: collection
/// drops turned-off plugins itself.
///
/// Hosts call this on the merged overlay so code that reads a capability's
/// config straight from the list (compaction policy, for one) sees the same
/// set the resolver does.
pub fn without_turned_off_builtins(configs: &mut Vec<AgentCapabilityConfig>) {
    configs.retain(|config| {
        let id = config.capability_id();
        carries_declarative_definition(id)
            || crate::is_plugin_capability(id)
            || !crate::capability::is_turned_off(config.config_value())
            || crate::capability::is_locked_capability(id)
    });
}

/// Resolve dependency-expanded capability configs, preserving explicit config on selected IDs.
///
/// Dependencies are inserted with empty configs. If the same capability is provided more than
/// once, the last explicit config wins.
pub fn resolve_capability_configs(
    selected_configs: &[AgentCapabilityConfig],
    registry: &CapabilityRegistry,
) -> Result<Vec<AgentCapabilityConfig>, DependencyError> {
    // Retired delegation ids (`subagents`, `agent_handoff`, `coordination`,
    // `run_conversation`) fold into the current ones before anything else.
    let canonical =
        crate::capability::delegation::canonicalize_delegation_capabilities(selected_configs);
    // A built-in ref an agent or session switched off (`{"enabled": false}`)
    // leaves the selection. Locked system capabilities ignore the marker. If
    // something else depends on a switched-off capability it still comes back
    // through dependency resolution, with its default config, because the
    // dependent cannot run without it.
    let turned_off: std::collections::HashSet<String> = canonical
        .iter()
        .filter(|config| {
            !carries_declarative_definition(config.capability_id())
                && !crate::is_plugin_capability(config.capability_id())
                && crate::capability::is_turned_off(config.config_value())
        })
        .map(|config| {
            let id = config.capability_id();
            registry.canonical_id(id).unwrap_or(id).to_string()
        })
        .filter(|id| !crate::capability::is_locked_capability(id))
        .collect();
    let canonical: Vec<AgentCapabilityConfig> = if turned_off.is_empty() {
        canonical
    } else {
        canonical
            .into_iter()
            .filter(|config| {
                let id = config.capability_id();
                !turned_off.contains(registry.canonical_id(id).unwrap_or(id))
            })
            .collect()
    };
    let selected_configs = canonical.as_slice();
    let mut selected_ids: Vec<String> = Vec::new();
    // Configs a definition (a plugin) installs with: used only when the agent
    // has no config of its own for that capability. First install wins.
    let mut installed_configs: std::collections::HashMap<String, serde_json::Value> =
        std::collections::HashMap::new();
    for config in selected_configs {
        // `declarative:`, `plugin:` and `injected:` carry a
        // `DeclarativeCapabilityDefinition` config that may declare dependencies
        // and capabilities to install.
        if carries_declarative_definition(config.capability_id())
            && let Ok(definition) = serde_json::from_value::<DeclarativeCapabilityDefinition>(
                config.config_value().clone(),
            )
        {
            selected_ids.extend(definition.dependencies);
            for installed in definition.installs {
                // Only built-in refs; a nested definition is never installed.
                if carries_declarative_definition(&installed.capability_ref) {
                    continue;
                }
                let id = registry
                    .canonical_id(&installed.capability_ref)
                    .unwrap_or(&installed.capability_ref)
                    .to_string();
                // The agent's own turn-off beats a plugin's install.
                if turned_off.contains(&id) {
                    continue;
                }
                installed_configs
                    .entry(id)
                    .or_insert_with(|| installed.config.clone());
                selected_ids.push(installed.capability_ref);
            }
        }
        selected_ids.push(config.capability_id().to_string());
    }
    let resolved = resolve_dependencies(&selected_ids, registry)?;

    // Key explicit configs by canonical ID so config supplied under an alias
    // still attaches to the (canonical) resolved capability ID.
    let explicit_configs: std::collections::HashMap<String, serde_json::Value> = selected_configs
        .iter()
        // A turn-off marker left on a built-in (a locked one) is not a config.
        // Plugins keep theirs: collection drops turned-off plugins later.
        .filter(|config| {
            crate::is_plugin_capability(config.capability_id())
                || !crate::capability::is_turned_off(config.config_value())
        })
        .map(|config| {
            let id = config.capability_id();
            let id = registry.canonical_id(id).unwrap_or(id);
            (id.to_string(), config.config_value().clone())
        })
        .collect();

    Ok(resolved
        .resolved_ids
        .into_iter()
        .map(|capability_id| {
            explicit_configs
                .get(&capability_id)
                .or_else(|| installed_configs.get(&capability_id))
                .cloned()
                .map(|config| AgentCapabilityConfig::with_config(capability_id.clone(), config))
                .unwrap_or_else(|| AgentCapabilityConfig::new(capability_id))
        })
        .collect())
}

/// Helper function to resolve a single capability and its dependencies recursively.
pub(crate) fn resolve_single_capability(
    cap_id: &str,
    registry: &CapabilityRegistry,
    resolved: &mut Vec<String>,
    resolved_set: &mut std::collections::HashSet<String>,
    added_as_dependencies: &mut Vec<String>,
    user_selected: &std::collections::HashSet<String>,
    visiting: &mut Vec<String>,
) -> Result<(), DependencyError> {
    // Normalize aliases to the canonical ID so an alias and its canonical ID
    // resolve (and dedupe) to the same capability. Unknown IDs (declarative,
    // MCP, skill refs) pass through unchanged.
    let cap_id = registry.canonical_id(cap_id).unwrap_or(cap_id);

    // Already resolved
    if resolved_set.contains(cap_id) {
        return Ok(());
    }

    // Check for circular dependency
    if visiting.contains(&cap_id.to_string()) {
        return Err(DependencyError::CircularDependency {
            capability_id: cap_id.to_string(),
            chain: visiting.clone(),
        });
    }

    // Get capability from registry
    let capability = match registry.get(cap_id) {
        Some(cap) => cap,
        None => {
            // `declarative:`, `plugin:` and `injected:` refs carry their full definition in
            // the config payload — they don't need a registry entry. Pass them
            // through so `collect_capabilities_with_configs` can process them.
            if carries_declarative_definition(cap_id) && !resolved_set.contains(cap_id) {
                resolved.push(cap_id.to_string());
                resolved_set.insert(cap_id.to_string());
                if !user_selected.contains(cap_id) {
                    added_as_dependencies.push(cap_id.to_string());
                }
            }
            return Ok(());
        }
    };

    // Mark as visiting
    visiting.push(cap_id.to_string());

    // Resolve dependencies first (depth-first)
    for dep_id in capability.dependencies() {
        resolve_single_capability(
            dep_id,
            registry,
            resolved,
            resolved_set,
            added_as_dependencies,
            user_selected,
            visiting,
        )?;
    }

    // Remove from visiting
    visiting.pop();

    // Add to resolved
    if !resolved_set.contains(cap_id) {
        resolved.push(cap_id.to_string());
        resolved_set.insert(cap_id.to_string());

        // Track if this was added as a dependency (not user-selected)
        if !user_selected.contains(cap_id) {
            added_as_dependencies.push(cap_id.to_string());
        }
    }

    Ok(())
}

/// Compute the aggregated set of UI features from a list of capability IDs.
///
/// Resolves dependencies, collects features from all resolved capabilities,
/// and returns deduplicated feature strings.
pub fn compute_features(capability_ids: &[String], registry: &CapabilityRegistry) -> Vec<String> {
    use std::collections::HashSet;

    let resolved_ids = match resolve_dependencies(capability_ids, registry) {
        Ok(resolved) => resolved.resolved_ids,
        Err(_) => capability_ids.to_vec(),
    };

    let mut seen = HashSet::new();
    let mut features = Vec::new();
    for cap_id in &resolved_ids {
        if let Some(cap) = registry.get(cap_id) {
            for feature in cap.features() {
                if seen.insert(feature) {
                    features.push(feature.to_string());
                }
            }
        }
    }
    features
}

/// Get direct dependencies for a capability ID.
/// Returns empty vec if capability not found.
pub fn get_dependencies(cap_id: &str, registry: &CapabilityRegistry) -> Vec<String> {
    registry
        .get(cap_id)
        .map(|cap| cap.dependencies().iter().map(|s| s.to_string()).collect())
        .unwrap_or_default()
}
