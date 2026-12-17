//! Collecting capabilities, filters, model input transforms, facts and MCP servers.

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

use crate::runtime::capability_mcp_server::capability_mcp_servers_to_scoped_with_context;
use crate::runtime::events::TokenUsage;
use crate::runtime::mcp_server::{ScopedMcpServers, merge_scoped_mcp_servers};
use crate::runtime::message::RuntimeMessage;
use crate::runtime::message_filter::MessageFilterProvider;
use crate::runtime::tool_surface::{NativeToolDisclosurePolicy, ToolSurfaceMode, ToolSurfacePlan};
use crate::runtime::tool_types::ToolDefinition;
use crate::runtime::tools::{Tool, ToolRegistry};
use crate::runtime::turn_agent::TurnAgent;
use crate::runtime::typed_id::SessionId;
use std::collections::HashMap;
use std::sync::Arc;

use super::*;

/// Context available to capability-owned model-view transforms.
pub struct ModelInputContext<'a> {
    pub session_id: SessionId,
    pub prior_usage: Option<&'a TokenUsage>,
    /// Whether the provider preserves and reduces the prior wire-level history.
    pub provider_managed_reduction: bool,
}

/// Transform prompt messages before provider serialization. Lower priorities
/// run first. Each transform receives the preceding transform's output.
pub trait ModelInputTransform: Send + Sync {
    fn transform_model_input(
        &self,
        messages: Vec<RuntimeMessage>,
        config: &serde_json::Value,
        context: &ModelInputContext<'_>,
    ) -> Vec<RuntimeMessage>;

    fn priority(&self) -> i32 {
        0
    }
}

/// Collected data from capabilities before applying to config.
///
/// This intermediate struct allows sharing the capability collection logic
/// between `apply_capabilities` and `apply_capabilities_to_builder`.
pub struct CollectedCapabilities {
    /// System prompt additions (in order)
    pub system_prompt_parts: Vec<String>,
    /// Source attribution for each system prompt addition.
    pub system_prompt_attributions: Vec<SystemPromptAttribution>,
    /// Conversation-context additions (in order). Unlike system prompt parts,
    /// these render as the leading user-role message of every turn:
    /// model-visible and re-resolved alongside the system prompt, but never
    /// folded into the cached system prompt. Untrusted workspace content
    /// (e.g. AGENTS.md hierarchies) belongs here, below harness safety
    /// instructions in the instruction hierarchy.
    pub conversation_context_parts: Vec<String>,
    /// Mutable reference data recorded as later conversation updates.
    pub conversation_context_update_parts: Vec<String>,
    /// Source attribution for each conversation-context addition.
    pub conversation_context_attributions: Vec<SystemPromptAttribution>,
    /// Tool implementations for the registry
    pub tools: Vec<Box<dyn Tool>>,
    /// Tool definitions for config
    pub tool_definitions: Vec<ToolDefinition>,
    /// Mount points from capabilities
    pub mounts: Vec<MountPoint>,
    /// Message filter providers with their configs (in priority order)
    pub message_filter_providers: Vec<(Arc<dyn MessageFilterProvider>, serde_json::Value)>,
    /// IDs of capabilities that were collected
    pub applied_ids: Vec<String>,
    /// Tool search configuration (set when openai_tool_search capability is present)
    pub tool_search: Option<crate::runtime::driver_registry::ToolSearchConfig>,
    /// Prompt caching configuration (set when prompt_caching capability is present)
    pub prompt_cache: Option<crate::runtime::driver_registry::PromptCacheConfig>,
    /// Driver-namespaced opaque per-call options (e.g. provider-executed
    /// server tools contributed by the `openrouter_server_tools` capability).
    /// First contributor wins per key.
    pub driver_options: HashMap<String, serde_json::Value>,
    /// Request-level parallel tool calls preference (set when the
    /// `parallel_tool_calls` capability is present with mode `prefer`/`avoid`).
    /// `None` when absent or mode `none`.
    pub parallel_tool_calls: Option<bool>,
    /// Hooks that transform the final runtime tool definition list.
    pub tool_definition_hooks: Vec<Arc<dyn ToolDefinitionHook>>,
    /// Read-only narration for model-produced tool calls.
    pub tool_narration_hooks: Vec<Arc<dyn ToolNarrationHook>>,
    /// Scoped remote MCP servers contributed by capabilities.
    pub mcp_servers: ScopedMcpServers,
    /// Requested tool surface resolved before prompt assembly.
    pub tool_surface_plan: ToolSurfacePlan,
    // NOTE: output guardrails are intentionally NOT collected here. They are
    // re-derived per turn in `ReasonAtom` directly from the resolved capability
    // configs + registry, because they need the assembled system prompt at
    // arming time (which only exists once the runtime agent is built). Storing
    // them here would duplicate that work for callers that don't run a stream.
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemPromptAttribution {
    pub capability_id: String,
    pub content: String,
}

impl CollectedCapabilities {
    /// Returns the combined system prompt prefix from all capabilities.
    /// Returns None if no capabilities contributed system prompt additions.
    pub fn system_prompt_prefix(&self) -> Option<String> {
        if self.system_prompt_parts.is_empty() {
            None
        } else {
            Some(self.system_prompt_parts.join("\n\n"))
        }
    }

    /// Combined conversation context from all capabilities (joined with blank
    /// lines), or `None` when no capability contributed any. Renders as the
    /// leading user-role message of every turn, never as system prompt.
    pub fn conversation_context(&self) -> Option<String> {
        if self.conversation_context_parts.is_empty() {
            None
        } else {
            Some(self.conversation_context_parts.join("\n\n"))
        }
    }

    /// Combined current reference data for append-only conversation updates.
    pub fn conversation_context_update(&self) -> Option<String> {
        (!self.conversation_context_update_parts.is_empty())
            .then(|| self.conversation_context_update_parts.join("\n\n"))
    }

    /// Apply all collected message filter providers to a query.
    ///
    /// Providers are applied in priority order (lower priority first).
    pub fn apply_message_filters(&self, query: &mut crate::runtime::message_filter::MessageQuery) {
        // Providers are already sorted by priority during collection
        for (provider, config) in &self.message_filter_providers {
            provider.apply_filters(query, config);
        }
    }

    /// Apply post-load transforms from all message filter providers.
    /// Called after messages are loaded, filtered, and injected.
    pub fn apply_post_load_filters(
        &self,
        messages: &mut Vec<crate::runtime::message::RuntimeMessage>,
    ) {
        for (provider, config) in &self.message_filter_providers {
            provider.post_load(messages, config);
        }
    }

    /// Check if any capabilities contribute message filters.
    pub fn has_message_filters(&self) -> bool {
        !self.message_filter_providers.is_empty()
    }
}

/// Compose the model-visible system prompt from the stable base prompt and
/// collected capability contributions. Keep the base prompt first so changes in
/// dynamic capabilities (for example AGENTS.md reads or environment context)
/// do not invalidate provider prefix caches for the agent's core instructions.
pub fn compose_system_prompt(base_system_prompt: &str, additions: Option<&str>) -> String {
    let Some(additions) = additions.filter(|value| !value.is_empty()) else {
        return base_system_prompt.to_string();
    };

    if base_system_prompt.is_empty() {
        return additions.to_string();
    }

    if base_system_prompt.contains("<system-prompt>") {
        format!("{base_system_prompt}\n\n{additions}")
    } else {
        format!("<system-prompt>\n{base_system_prompt}\n</system-prompt>\n\n{additions}")
    }
}

/// Lightweight result containing only message filter providers.
///
/// Used when callers only need message filtering (e.g., message loading in
/// ReasonAtom) without paying the cost of system prompt contribution or tool
/// collection. This avoids unnecessary filesystem reads (AGENTS.md) and tool
/// instantiation on the message-filter-only path.
pub struct CollectedMessageFilters {
    /// Message filter providers with their configs (in priority order)
    pub message_filter_providers: Vec<(Arc<dyn MessageFilterProvider>, serde_json::Value)>,
}

/// Lightweight result containing only model input transforms.
pub struct CollectedModelInputTransforms {
    /// Model input transforms with their configs (in priority order).
    pub model_input_transforms: Vec<(Arc<dyn ModelInputTransform>, serde_json::Value)>,
}

// Note: apply_message_filters/apply_post_load_filters mirror the same methods
// on CollectedCapabilities. The duplication is intentional — extracting a trait
// would add indirection for 3 lines of loop body, and the two structs serve
// different purposes (lightweight vs full collection).

impl CollectedMessageFilters {
    /// Apply all collected message filter providers to a query.
    pub fn apply_message_filters(&self, query: &mut crate::runtime::message_filter::MessageQuery) {
        for (provider, config) in &self.message_filter_providers {
            provider.apply_filters(query, config);
        }
    }

    /// Apply post-load transforms from all message filter providers.
    pub fn apply_post_load_filters(
        &self,
        messages: &mut Vec<crate::runtime::message::RuntimeMessage>,
    ) {
        for (provider, config) in &self.message_filter_providers {
            provider.post_load(messages, config);
        }
    }
}

impl CollectedModelInputTransforms {
    /// Apply all collected model input transforms in priority order.
    pub fn transform_model_input(
        &self,
        mut messages: Vec<RuntimeMessage>,
        context: &ModelInputContext<'_>,
    ) -> Vec<RuntimeMessage> {
        for (transform, config) in &self.model_input_transforms {
            messages = transform.transform_model_input(messages, config, context);
        }
        messages
    }
}

/// True when an available capability contributes compaction policy in this set.
///
/// Infinity context defers token-budget eviction to compaction when both are
/// enabled so that compaction's summary — not a
/// bare "hidden" notice — covers trimmed history.
pub(crate) fn compaction_is_enabled(
    capability_configs: &[AgentCapabilityConfig],
    registry: &CapabilityRegistry,
) -> bool {
    capability_configs.iter().any(|cap_config| {
        registry.get(cap_config.capability_id()).is_some_and(|cap| {
            cap.status().is_active() && cap.compaction_policy(cap_config.config_value()).is_some()
        })
    })
}

/// Collect only message filter providers from capabilities, skipping system
/// prompt contributions, tools, mounts, and other expensive work.
///
/// This is a fast path for callers that only need message filtering (e.g.,
/// the message-loading step in ReasonAtom before TurnAgent is built).
pub fn collect_message_filters_only(
    capability_configs: &[AgentCapabilityConfig],
    registry: &CapabilityRegistry,
) -> CollectedMessageFilters {
    collect_message_filters_only_with_context(capability_configs, registry, false)
}

/// Collect message filters with the resolved provider reduction mode.
pub fn collect_message_filters_only_with_context(
    capability_configs: &[AgentCapabilityConfig],
    registry: &CapabilityRegistry,
    provider_managed_reduction: bool,
) -> CollectedMessageFilters {
    let mut message_filter_providers: Vec<(Arc<dyn MessageFilterProvider>, serde_json::Value)> =
        Vec::new();
    let compaction_on = compaction_is_enabled(capability_configs, registry);

    for cap_config in capability_configs {
        let cap_id = cap_config.capability_id();
        if let Some(capability) = registry.get(cap_id) {
            if !capability.status().is_active() {
                continue;
            }
            // Resolve against None: no model is known at message-filter collection
            // time, so fall back to the model-agnostic variant if present.
            let effective: &dyn Capability = capability
                .resolve_for_model(None)
                .unwrap_or_else(|| capability.as_ref());
            if let Some(provider) = effective.message_filter_provider() {
                let config = effective.message_filter_config(
                    cap_config.config_value(),
                    compaction_on,
                    provider_managed_reduction,
                );
                message_filter_providers.push((provider, config));
            }
        }
    }

    message_filter_providers.sort_by_key(|(p, _)| p.priority());

    CollectedMessageFilters {
        message_filter_providers,
    }
}

/// Resolve the reduction budget and fail closed when an active capability
/// requires provider-visible history rewriting.
pub fn provider_managed_reduction_budget(
    capability_configs: &[AgentCapabilityConfig],
    registry: &CapabilityRegistry,
) -> Option<usize> {
    let mut budget = None;
    for cap_config in capability_configs {
        let Some(capability) = registry.get(cap_config.capability_id()) else {
            continue;
        };
        if !capability.status().is_active() {
            continue;
        }
        let config = cap_config.config_value();
        if capability.requires_provider_history_rewrite(config) {
            return None;
        }
        if let Some(candidate) = capability.provider_managed_reduction_budget(config) {
            budget = Some(budget.map_or(candidate, |current: usize| current.min(candidate)));
        }
    }
    budget
}

/// Collect only model input transforms from capabilities.
///
/// `model` should be the LLM model name when it is known at call time (e.g. the
/// ReasonAtom already holds a resolved model execution). Pass `None` only when the
/// model is genuinely unavailable so capabilities fall back to the model-agnostic
/// variant.
pub fn collect_model_input_transforms(
    capability_configs: &[AgentCapabilityConfig],
    registry: &CapabilityRegistry,
    model: Option<&str>,
) -> CollectedModelInputTransforms {
    let mut model_input_transforms: Vec<(Arc<dyn ModelInputTransform>, serde_json::Value)> =
        Vec::new();

    for cap_config in capability_configs {
        let cap_id = cap_config.capability_id();
        if let Some(capability) = registry.get(cap_id) {
            if !capability.status().is_active() {
                continue;
            }
            let effective: &dyn Capability = capability
                .resolve_for_model(model)
                .unwrap_or_else(|| capability.as_ref());
            if let Some(transform) = effective.model_input_transform() {
                model_input_transforms.push((transform, cap_config.config_value().clone()));
            }
        }
    }

    model_input_transforms.sort_by_key(|(p, _)| p.priority());

    CollectedModelInputTransforms {
        model_input_transforms,
    }
}

/// Collect [`Volatility::Dynamic`] facts from every active capability, in
/// configured order. Called by `ReasonAtom` once per request so live values
/// (e.g. the current time) are fresh, then rendered into the trailing `<facts>`
/// block. Static facts are ignored here — they already live in the cached
/// system prompt.
pub fn collect_dynamic_facts(
    capability_configs: &[AgentCapabilityConfig],
    registry: &CapabilityRegistry,
    model: Option<&str>,
    ctx: &FactsContext,
) -> Vec<Fact> {
    let mut dynamic = Vec::new();
    for cap_config in capability_configs {
        let cap_id = cap_config.capability_id();
        if let Some(capability) = registry.get(cap_id) {
            if !capability.status().is_active() {
                continue;
            }
            let effective: &dyn Capability = capability
                .resolve_for_model(model)
                .unwrap_or_else(|| capability.as_ref());
            for fact in effective.facts(cap_config.config_value(), ctx) {
                if fact.volatility == Volatility::Dynamic {
                    dynamic.push(fact);
                }
            }
        }
    }
    dynamic
}

pub fn collect_capability_mcp_servers(
    capability_configs: &[AgentCapabilityConfig],
    registry: &CapabilityRegistry,
) -> ScopedMcpServers {
    let mut servers = ScopedMcpServers::default();

    for cap_config in capability_configs {
        let cap_id = cap_config.capability_id();
        // `declarative:`, `plugin:` and `injected:` carry a serialized
        // `DeclarativeCapabilityDefinition`; handle them the same way.
        if carries_declarative_definition(cap_id) {
            if let Ok(definition) = serde_json::from_value::<DeclarativeCapabilityDefinition>(
                cap_config.config_value().clone(),
            ) {
                if !definition.status.is_active() {
                    continue;
                }
                if let Some(contributed) = definition.mcp_servers {
                    servers = merge_scoped_mcp_servers(
                        &servers,
                        &capability_mcp_servers_to_scoped_with_context(
                            &contributed,
                            cap_id,
                            definition
                                .display_name
                                .as_deref()
                                .unwrap_or(&definition.name),
                            &definition.description,
                        ),
                    );
                }
            }
            continue;
        }
        if let Some(capability) = registry.get(cap_id) {
            if !capability.status().is_active() {
                continue;
            }
            let contributed = capability.mcp_servers_with_config(cap_config.config_value());
            servers = merge_scoped_mcp_servers(
                &servers,
                &capability_mcp_servers_to_scoped_with_context(
                    &contributed,
                    cap_id,
                    capability.name(),
                    capability.description(),
                ),
            );
        }
    }

    servers
}

/// Capability ids that an enabled, active capability supersedes
/// ([`Capability::supersedes`]). Those contribute nothing to the turn.
pub fn superseded_capability_ids(
    capability_configs: &[AgentCapabilityConfig],
    registry: &CapabilityRegistry,
) -> std::collections::HashSet<String> {
    capability_configs
        .iter()
        .filter_map(|config| {
            let capability = registry.get(config.capability_id())?;
            capability
                .status()
                .is_active()
                .then(|| capability.supersedes_with_config(config.config_value()))
        })
        .flatten()
        .map(str::to_string)
        .collect()
}

// ============================================================================
// Dependency Resolution
// ============================================================================

/// Collect contributions from capabilities without applying them.
///
/// Resolves dependencies first, then calls `system_prompt_contribution()` (async)
/// on each capability, enabling dynamic content generation based on session context
/// (e.g., reading AGENTS.md, discovering skills).
///
/// Note: This function does not collect message filter providers since it doesn't
/// have access to per-agent capability configs. Use `collect_capabilities_with_configs`
/// if you need message filter providers.
///
/// # Arguments
///
/// * `capability_ids` - Ordered list of capability IDs to collect
/// * `registry` - The capability registry containing implementations
/// * `ctx` - Session context for dynamic prompt resolution
pub async fn collect_capabilities(
    capability_ids: &[String],
    registry: &CapabilityRegistry,
    ctx: &SystemPromptContext,
) -> CollectedCapabilities {
    // Resolve dependencies so that transitive capabilities (e.g. session_storage
    // via browserless) are included automatically.
    let resolved_ids = match resolve_dependencies(capability_ids, registry) {
        Ok(resolved) => resolved.resolved_ids,
        Err(e) => {
            tracing::warn!(error = %e, "Failed to resolve capability dependencies");
            capability_ids.to_vec()
        }
    };

    // Convert to AgentCapabilityConfig with empty configs
    let configs: Vec<AgentCapabilityConfig> = resolved_ids
        .iter()
        .map(|id| {
            AgentCapabilityConfig::with_config(
                CapabilityId::new(id),
                serde_json::Value::Object(serde_json::Map::new()),
            )
        })
        .collect();

    collect_capabilities_with_configs(&configs, registry, ctx).await
}

/// Collect contributions from capabilities with their per-agent configurations.
///
/// Calls `system_prompt_contribution()` (async) on each capability, enabling
/// dynamic content generation based on session context.
///
/// # Arguments
///
/// * `capability_configs` - Ordered list of capability configs (ID + per-agent config)
/// * `registry` - The capability registry containing implementations
/// * `ctx` - Session context for dynamic prompt resolution
pub async fn collect_capabilities_with_configs(
    capability_configs: &[AgentCapabilityConfig],
    registry: &CapabilityRegistry,
    ctx: &SystemPromptContext,
) -> CollectedCapabilities {
    collect(capability_configs, registry, ctx, true).await
}

/// [`collect_capabilities_with_configs`] for a caller that runs tools and never
/// builds a prompt, such as the tool executor.
///
/// Dynamic system-prompt and conversation-context contributions are skipped:
/// they can read the session's files (AGENTS.md, the skills directory) on every
/// call, and the result would be thrown away. Everything else, tools and hooks
/// included, is collected exactly as for a prompt.
pub async fn collect_capability_tools_with_configs(
    capability_configs: &[AgentCapabilityConfig],
    registry: &CapabilityRegistry,
    ctx: &SystemPromptContext,
) -> CollectedCapabilities {
    collect(capability_configs, registry, ctx, false).await
}

/// Whether a plugin ref's config is the marker a person's "turn off" leaves
/// (`{"enabled": false}`): a session-level ref that replaces the agent's when
/// the layers merge, so the plugin is left out of that conversation.
pub fn is_plugin_turned_off(config: &serde_json::Value) -> bool {
    config.get("enabled") == Some(&serde_json::Value::Bool(false))
}

/// Drop plugins turned off for this conversation, and plugin definitions that need more than the whole capability list
/// provides (their `environment`), or `None` when every one fits.
///
/// Checked here, on the merged list, because a plugin's need is about the
/// agent as a whole: the file system usually comes from the harness, the
/// plugin from the agent. A skipped plugin is logged, not an error: "all
/// approved plugins" must not break an agent because an admin approved one
/// that needs a sandbox.
pub fn without_skipped_plugins(
    capability_configs: &[AgentCapabilityConfig],
) -> Option<Vec<AgentCapabilityConfig>> {
    let turned_off = |config: &AgentCapabilityConfig| {
        crate::is_plugin_capability(config.capability_id())
            && is_plugin_turned_off(config.config_value())
    };
    let needs = |config: &AgentCapabilityConfig| {
        if !crate::is_plugin_capability(config.capability_id()) {
            return None;
        }
        config
            .config_value()
            .get("environment")
            .and_then(serde_json::Value::as_str)
            .and_then(super::PluginEnvironment::parse)
    };
    if !capability_configs
        .iter()
        .any(|config| needs(config).is_some() || turned_off(config))
    {
        return None;
    }
    let provided = super::PluginEnvironment::provided_by(
        capability_configs
            .iter()
            .map(|config| config.capability_id()),
    );
    let mut dropped = false;
    let kept = capability_configs
        .iter()
        .filter(|config| match needs(config) {
            _ if turned_off(config) => {
                dropped = true;
                false
            }
            Some(need) if !need.satisfied_by(provided) => {
                tracing::info!(
                    capability = config.capability_id(),
                    needs = %need,
                    provides = %provided,
                    "plugin skipped: the agent does not provide the environment it needs"
                );
                dropped = true;
                false
            }
            _ => true,
        })
        .cloned()
        .collect();
    dropped.then_some(kept)
}

async fn collect(
    capability_configs: &[AgentCapabilityConfig],
    registry: &CapabilityRegistry,
    ctx: &SystemPromptContext,
    dynamic_prompts: bool,
) -> CollectedCapabilities {
    // Write paths reject capabilities sharing an exclusive group, and
    // dependency resolution fails on them. Stored config that predates that
    // check can still reach here through a resolution fallback: drop every
    // member of the group rather than let the last one's tool silently win.
    let without_conflicts: Vec<AgentCapabilityConfig>;
    let capability_configs = match find_exclusive_conflict(
        &capability_configs
            .iter()
            .map(|config| config.capability_id())
            .collect::<Vec<_>>(),
        registry,
    ) {
        Some(DependencyError::ExclusiveConflict {
            group,
            capabilities,
        }) => {
            tracing::error!(
                %group,
                ?capabilities,
                "conflicting capabilities enabled together; none of them is applied"
            );
            without_conflicts = capability_configs
                .iter()
                .filter(|config| {
                    registry
                        .get(config.capability_id())
                        .and_then(|cap| cap.exclusive_group())
                        != Some(group.as_str())
                })
                .cloned()
                .collect();
            &without_conflicts[..]
        }
        _ => capability_configs,
    };
    let runnable: Vec<AgentCapabilityConfig>;
    let capability_configs = match without_skipped_plugins(capability_configs) {
        Some(kept) => {
            runnable = kept;
            &runnable[..]
        }
        None => capability_configs,
    };
    // Resolve the session-wide mode before any prompt or hook receives its
    // context. Individual definitions are previewed below; late MCP operations
    // are added by the execution host after it assembles the canonical registry.
    let surface_mode = capability_configs
        .iter()
        .filter_map(|config| {
            let cap = registry.get(config.capability_id())?;
            if !cap.status().is_active() {
                return None;
            }
            let effective = cap
                .resolve_for_model(ctx.model.as_deref())
                .unwrap_or(cap.as_ref());
            Some(effective.tool_surface_mode_with_config(config.config_value()))
        })
        .find(|mode| *mode != ToolSurfaceMode::Native)
        .unwrap_or_default();
    let mut resolved_ctx = ctx.clone();
    let mut system_prompt_parts: Vec<String> = Vec::new();
    let mut system_prompt_attributions: Vec<SystemPromptAttribution> = Vec::new();
    let mut conversation_context_parts: Vec<String> = Vec::new();
    let mut conversation_context_update_parts: Vec<String> = Vec::new();
    let mut conversation_context_attributions: Vec<SystemPromptAttribution> = Vec::new();
    let mut tools: Vec<Box<dyn Tool>> = Vec::new();
    let mut tool_definitions: Vec<ToolDefinition> = Vec::new();
    let mut mounts: Vec<MountPoint> = Vec::new();
    let mut message_filter_providers: Vec<(Arc<dyn MessageFilterProvider>, serde_json::Value)> =
        Vec::new();
    let mut applied_ids: Vec<String> = Vec::new();
    let mut tool_search: Option<crate::runtime::driver_registry::ToolSearchConfig> = None;
    let mut prompt_cache: Option<crate::runtime::driver_registry::PromptCacheConfig> = None;
    let mut driver_options: HashMap<String, serde_json::Value> = HashMap::new();
    let mut parallel_tool_calls: Option<bool> = None;
    let mut tool_definition_hooks: Vec<Arc<dyn ToolDefinitionHook>> = Vec::new();
    let mut tool_narration_hooks: Vec<Arc<dyn ToolNarrationHook>> = Vec::new();
    // Per-capability narration adapters, appended after explicit tool-call
    // hooks so model-authored narration (human_intent) keeps precedence.
    let mut narration_hooks: Vec<Arc<dyn ToolNarrationHook>> = Vec::new();
    let mut mcp_servers = ScopedMcpServers::default();
    // Facts contributed by capabilities. Static facts fold into the cached
    // system prompt below; a single note is added when any dynamic fact exists,
    // explaining the live `<facts>` block that `ReasonAtom` appends per turn.
    let mut static_facts: Vec<Fact> = Vec::new();
    let mut has_dynamic_facts = false;
    let facts_ctx = FactsContext::new(ctx.session_id);
    let compaction_on = compaction_is_enabled(capability_configs, registry);
    let mut delegation_targets: Vec<DelegationTargetProvider> = Vec::new();

    let superseded = superseded_capability_ids(capability_configs, registry);
    let sandbox_owns_files = capability_configs
        .iter()
        .filter(|config| !superseded.contains(config.capability_id()))
        .filter_map(|config| registry.get(config.capability_id()))
        .any(|capability| {
            capability.status().is_active()
                && capability
                    .features()
                    .contains(&sandbox_file_tools::MANAGED_SANDBOX_FEATURE)
        });
    let mut preview_definitions_by_capability = HashMap::new();
    let mut preview_definitions = Vec::new();
    for config in capability_configs {
        let id = config.capability_id();
        if superseded.contains(id) {
            continue;
        }
        let Some(capability) = registry.get(id) else {
            continue;
        };
        if !capability.status().is_active() {
            continue;
        }
        let effective: &dyn Capability = capability
            .resolve_for_model(ctx.model.as_deref())
            .unwrap_or(capability.as_ref());
        let yields_files =
            sandbox_owns_files && sandbox_file_tools::yields_file_tools(&effective.features());
        let definitions: Vec<_> = effective
            .tool_definitions_with_config(config.config_value())
            .into_iter()
            .filter(|definition| {
                !(yields_files && sandbox_file_tools::is_session_file_tool(definition.name()))
            })
            .map(|definition| {
                match (definition.category(), effective.category()) {
                    (None, Some(category)) => definition.with_category(category),
                    _ => definition,
                }
                .with_capability_context(
                    id,
                    Some(capability.name()),
                    capability.description(),
                )
            })
            .collect();
        preview_definitions.extend(definitions.iter().cloned());
        preview_definitions_by_capability.insert(id.to_string(), definitions);
    }
    let mut surface_plan = ToolSurfacePlan::for_mode(surface_mode);
    // Every canonical preview definition has a native route unless an active
    // adapter capability overrides it below. This lets ordinary capabilities
    // inspect their own effective route even when no adapter was selected.
    surface_plan.extend_definitions(&preview_definitions, |_| false);
    let mut native_disclosure_policy = NativeToolDisclosurePolicy::default();
    for config in capability_configs {
        let id = config.capability_id();
        if superseded.contains(id) {
            continue;
        }
        let Some(capability) = registry.get(id) else {
            continue;
        };
        let effective = capability
            .resolve_for_model(ctx.model.as_deref())
            .unwrap_or(capability.as_ref());
        if let Some(policy) = effective
            .native_tool_disclosure_policy_with_config(config.config_value(), &preview_definitions)
        {
            native_disclosure_policy.merge(policy);
        }
        let routes =
            effective.tool_surface_routes_with_config(config.config_value(), &preview_definitions);
        surface_plan.extend(routes);
    }
    surface_plan.set_native_disclosure_policy(native_disclosure_policy);
    // Capability-owned route declarations describe their preferred surfaces;
    // apply the combined schema policy to known definitions before prompts and
    // definition hooks read the effective plan.
    surface_plan.apply_native_disclosure_policy(&preview_definitions);
    resolved_ctx.tool_surface_plan = surface_plan;
    let ctx = &resolved_ctx;
    for cap_config in capability_configs {
        let cap_id = cap_config.capability_id();
        if superseded.contains(cap_id) {
            continue;
        }
        // `declarative:`, `plugin:` and `injected:` refs carry a serialized
        // `DeclarativeCapabilityDefinition` in their config and execute through
        // the same runtime path. `plugin:` is handled first (more specific
        // prefix), then `declarative:`, then the registry lookup.
        if carries_declarative_definition(cap_id) {
            match serde_json::from_value::<DeclarativeCapabilityDefinition>(
                cap_config.config_value().clone(),
            ) {
                Ok(definition) => {
                    if !definition.status.is_active() {
                        continue;
                    }

                    if let Some(prompt) = definition.system_prompt.as_deref() {
                        let contribution =
                            format!("<capability id=\"{}\">\n{}\n</capability>", cap_id, prompt);
                        system_prompt_attributions.push(SystemPromptAttribution {
                            capability_id: cap_id.to_string(),
                            content: contribution.clone(),
                        });
                        system_prompt_parts.push(contribution);
                    }

                    mounts.extend(definition.mounts(cap_id));
                    if let Some(ref servers) = definition.mcp_servers {
                        mcp_servers = merge_scoped_mcp_servers(
                            &mcp_servers,
                            &capability_mcp_servers_to_scoped_with_context(
                                servers,
                                cap_id,
                                definition
                                    .display_name
                                    .as_deref()
                                    .unwrap_or(&definition.name),
                                &definition.description,
                            ),
                        );
                    }
                    for skill in definition.skill_contributions() {
                        mounts.push(skill.to_mount(cap_id));
                    }

                    applied_ids.push(cap_id.to_string());
                }
                Err(error) => {
                    tracing::warn!(
                        capability_id = %cap_id,
                        error = %error,
                        "Skipping invalid declarative/plugin capability config"
                    );
                }
            }
            continue;
        }
        if let Some(capability) = registry.get(cap_id) {
            // Skip inert capabilities: `ComingSoon` is not implemented yet and
            // `Retired` has been removed. Both resolve to a no-op rather than an
            // error so an agent that still references one keeps running.
            if !capability.status().is_active() {
                continue;
            }

            // Model-adaptive dispatch: a capability may delegate its contributions
            // to a different underlying capability based on the agent's model
            // (e.g. `auto_tool_search` picks hosted vs client-side tool search).
            // Every contribution below is collected from `effective` (system prompt,
            // tools, hooks, tool definitions, mounts, MCP servers, skills, message
            // filters); for the common non-delegating case `effective` is just
            // `capability`. Driver preferences are also contributed through the
            // effective implementation's neutral trait methods, so a resolved
            // `auto_tool_search` behaves as whichever mechanism it became.
            // Attribution stays on the configured `cap_id`/`capability` so tools
            // surface under the capability the user actually configured.
            let effective: &dyn Capability =
                match capability.resolve_for_model(ctx.model.as_deref()) {
                    Some(inner) => inner,
                    None => capability.as_ref(),
                };
            let delegation_target =
                effective.delegation_target_with_config(cap_config.config_value());

            // A managed sandbox owns every file tool name; see sandbox_file_tools.
            let yields_files =
                sandbox_owns_files && sandbox_file_tools::yields_file_tools(&effective.features());
            let keeps_tool =
                |name: &str| !(yields_files && sandbox_file_tools::is_session_file_tool(name));

            let mut capability_tools = effective.tools_with_config(cap_config.config_value());
            let tool_count = capability_tools.len();
            capability_tools.retain(|tool| keeps_tool(tool.name()));
            // A capability left with no tools has nothing of its own to describe:
            // its prompt and definition hooks would steer the sandbox's tools.
            let all_tools_yielded = tool_count > 0 && capability_tools.is_empty();

            // Collect dynamic system prompt contribution (config-aware, may read from filesystem)
            if dynamic_prompts
                && !all_tools_yielded
                && let Some(contribution) = effective
                    .system_prompt_contribution_with_config(ctx, cap_config.config_value())
                    .await
            {
                system_prompt_attributions.push(SystemPromptAttribution {
                    capability_id: cap_id.to_string(),
                    content: contribution.clone(),
                });
                system_prompt_parts.push(contribution);
            }

            // Collect conversation-context contribution (config-aware, may read
            // from filesystem). Renders as the leading user-role message of
            // every turn, never as system prompt, so untrusted workspace
            // content cannot share privilege with harness safety instructions.
            if dynamic_prompts
                && let Some(contribution) = effective
                    .conversation_context_contribution_with_config(ctx, cap_config.config_value())
                    .await
            {
                conversation_context_attributions.push(SystemPromptAttribution {
                    capability_id: cap_id.to_string(),
                    content: contribution.clone(),
                });
                conversation_context_parts.push(contribution);
            }

            if dynamic_prompts
                && let Some(contribution) = effective
                    .conversation_context_update_contribution_with_config(
                        ctx,
                        cap_config.config_value(),
                    )
                    .await
            {
                conversation_context_attributions.push(SystemPromptAttribution {
                    capability_id: cap_id.to_string(),
                    content: contribution.clone(),
                });
                conversation_context_update_parts.push(contribution);
            }

            // Collect declared facts. Static facts fold into the cached prompt
            // below; dynamic facts are re-collected per request by `ReasonAtom`
            // and appended at the conversation tail, so here we only note their
            // presence to add the explanatory system-prompt line.
            for fact in effective.facts(cap_config.config_value(), &facts_ctx) {
                match fact.volatility {
                    Volatility::Static => static_facts.push(fact),
                    Volatility::Dynamic => has_dynamic_facts = true,
                }
            }

            // Collect tools and hooks (config-aware: capabilities can adapt based on per-agent config)
            tools.extend(capability_tools);
            if let Some(target) = delegation_target {
                delegation_targets.push(target);
            }
            if !all_tools_yielded {
                tool_definition_hooks.extend(
                    effective.tool_definition_hooks_with_context(ctx, cap_config.config_value()),
                );
            }
            tool_narration_hooks.extend(effective.tool_narration_hooks());
            // Route this capability's `narrate()` through the hook channel.
            narration_hooks.push(Arc::new(CapabilityNarrationHook(capability.clone())));
            // Output guardrails are NOT collected here — see CollectedCapabilities
            // for rationale. ReasonAtom re-derives them at stream-arming time.

            // Collect tool definitions, propagating capability category if not already set
            for def in preview_definitions_by_capability
                .remove(cap_id)
                .unwrap_or_default()
            {
                if !keeps_tool(def.name()) {
                    continue;
                }
                tool_definitions.push(def);
            }

            tool_search = effective
                .tool_search_config(cap_config.config_value())
                .or(tool_search);
            prompt_cache = effective
                .prompt_cache_config(cap_config.config_value())
                .or(prompt_cache);
            parallel_tool_calls = effective
                .parallel_tool_calls_preference(cap_config.config_value())
                .or(parallel_tool_calls);

            for (key, value) in effective.driver_options(cap_config.config_value()) {
                driver_options.entry(key).or_insert(value);
            }

            // Collect mount points
            mounts.extend(effective.mounts());

            let contributed = effective.mcp_servers_with_config(cap_config.config_value());
            mcp_servers = merge_scoped_mcp_servers(
                &mcp_servers,
                &capability_mcp_servers_to_scoped_with_context(
                    &contributed,
                    cap_id,
                    effective.name(),
                    effective.description(),
                ),
            );

            // Normalize capability-contributed skills into mount points under
            // `/.agents/skills/{name}/`. Discovery/activation stays with the
            // built-in `skills` capability — see knowledge/project/skills-registry.md.
            for skill in effective.contribute_skills() {
                mounts.push(skill.to_mount(cap_id));
            }

            // Collect message filter provider
            if let Some(provider) = effective.message_filter_provider() {
                let config = effective.message_filter_config(
                    cap_config.config_value(),
                    compaction_on,
                    false,
                );
                message_filter_providers.push((provider, config));
            }

            applied_ids.push(cap_id.to_string());
        }
    }

    // Delegation providers share one model-facing `spawn_agent` dispatcher.
    // Unknown tools with that name still win to preserve their contract.
    if !tools.iter().any(|tool| tool.name() == "spawn_agent") && !delegation_targets.is_empty() {
        let tool = UnifiedSpawnAgentTool::new(delegation_targets);
        let def = tool
            .to_definition()
            .with_category("Orchestration")
            .with_capability_attribution(
                crate::capability::delegation::SPAWN_AGENTS_CAPABILITY_ID,
                Some("Spawn agents"),
            );
        tools.push(Box::new(tool));
        tool_definitions.push(def);
    }

    // Auto-activated adapters are selected through a neutral capability hook;
    // core does not name or own the hosted implementation.
    let auto_activated: Vec<_> = registry
        .list()
        .into_iter()
        .filter(|cap| {
            !applied_ids.iter().any(|id| id == cap.id())
                && cap.status().is_active()
                && cap.auto_activates_for(&tool_definitions)
        })
        .cloned()
        .collect();
    for cap in auto_activated {
        tools.extend(cap.tools());
        let cap_category = cap.category();
        for def in cap.tool_definitions() {
            let def = match (def.category(), cap_category) {
                (None, Some(cat)) => def.with_category(cat),
                _ => def,
            }
            .with_capability_context(cap.id(), Some(cap.name()), cap.description());
            tool_definitions.push(def);
        }
        narration_hooks.push(Arc::new(CapabilityNarrationHook(cap.clone())));
        applied_ids.push(cap.id().to_string());
    }

    // Fold static facts into the cached system-prompt prefix, and add the
    // dynamic-facts note once when any capability declared a dynamic fact. Both
    // are stable across turns, so they stay in the cached prefix; the live
    // dynamic values are appended at the conversation tail per request.
    if let Some(block) = facts::render_facts_block(&static_facts) {
        system_prompt_attributions.push(SystemPromptAttribution {
            capability_id: "facts".to_string(),
            content: block.clone(),
        });
        system_prompt_parts.push(block);
    }
    if has_dynamic_facts {
        system_prompt_attributions.push(SystemPromptAttribution {
            capability_id: "facts".to_string(),
            content: FACTS_DYNAMIC_NOTE.to_string(),
        });
        system_prompt_parts.push(FACTS_DYNAMIC_NOTE.to_string());
    }

    // Append per-capability narration adapters after every explicit tool-call
    // hook so capability-owned narration is consulted only once model-authored
    // hooks (human_intent) have had their say.
    tool_narration_hooks.extend(narration_hooks);

    // Sort message filter providers by priority (lower = earlier)
    message_filter_providers.sort_by_key(|(p, _)| p.priority());

    // The registry runs the last tool registered under a name; the model must
    // see exactly that one.
    let tools = sandbox_file_tools::dedupe_tools(tools);
    let tool_definitions = sandbox_file_tools::dedupe_definitions(tool_definitions);

    CollectedCapabilities {
        system_prompt_parts,
        system_prompt_attributions,
        conversation_context_parts,
        conversation_context_update_parts,
        conversation_context_attributions,
        tools,
        tool_definitions,
        mounts,
        message_filter_providers,
        applied_ids,
        tool_search,
        prompt_cache,
        driver_options,
        parallel_tool_calls,
        tool_definition_hooks,
        tool_narration_hooks,
        mcp_servers,
        tool_surface_plan: resolved_ctx.tool_surface_plan.clone(),
    }
}

// ============================================================================
// Apply Capabilities to TurnAgent
// ============================================================================

/// Result of applying capabilities to a base runtime agent
pub struct AppliedCapabilities {
    /// The modified runtime agent with capability contributions merged
    pub turn_agent: TurnAgent,
    /// Tool registry containing all capability tools
    pub tool_registry: ToolRegistry,
    /// IDs of capabilities that were applied
    pub applied_ids: Vec<String>,
}

/// Apply capabilities to a base runtime agent configuration.
///
/// This function:
/// 1. Collects system prompt contributions from capabilities (in order)
/// 2. Appends them after the agent's base system prompt
/// 3. Collects all tools from capabilities
/// 4. Returns the modified runtime agent and a tool registry
///
/// # Arguments
///
/// * `base_runtime_agent` - The agent's base runtime configuration
/// * `capability_ids` - Ordered list of capability IDs to apply
/// * `registry` - The capability registry containing implementations
/// * `ctx` - Session context for dynamic prompt resolution
///
/// # Returns
///
/// An `AppliedCapabilities` struct containing the modified runtime agent,
/// tool registry, and list of applied capability IDs.
///
/// # Example
///
/// ```ignore
/// use everruns_contracts::runtime::capabilities::{apply_capabilities, CapabilityRegistry, SystemPromptContext};
/// use everruns_contracts::runtime::turn_agent::TurnAgent;
///
/// let registry = CapabilityRegistry::new();
/// let base_runtime_agent = TurnAgent::new("You are a helpful assistant.", "gpt-5.2");
/// let ctx = SystemPromptContext::without_file_store(SessionId::new());
///
/// let capability_ids = Vec::new();
/// let applied = apply_capabilities(base_runtime_agent, &capability_ids, &registry, &ctx).await;
///
/// assert!(applied.applied_ids.is_empty());
/// ```
pub async fn apply_capabilities(
    base_runtime_agent: TurnAgent,
    capability_ids: &[String],
    registry: &CapabilityRegistry,
    ctx: &SystemPromptContext,
) -> AppliedCapabilities {
    let collected = collect_capabilities(capability_ids, registry, ctx).await;

    // Build final system prompt: base prompt first, then capability additions.
    let final_system_prompt = compose_system_prompt(
        &base_runtime_agent.system_prompt,
        collected.system_prompt_prefix().as_deref(),
    );

    // Conversation context (e.g. hierarchical AGENTS.md) renders as the
    // leading user-role message, never as system prompt. Bound before fields
    // move out of `collected` below.
    let conversation_context = collected.conversation_context();
    let conversation_context_update = collected.conversation_context_update();
    // Build tool registry from collected tools
    let mut tool_registry = ToolRegistry::new();
    for tool in collected.tools {
        tool_registry.register_boxed(tool);
    }
    tool_registry.set_capability_contexts(&collected.tool_definitions);

    // Create modified runtime agent
    let mut turn_agent = TurnAgent {
        system_prompt: final_system_prompt,
        model: base_runtime_agent.model,
        tools: collected.tool_definitions,
        catalog_tools: base_runtime_agent.catalog_tools,
        model_tool_budget: base_runtime_agent.model_tool_budget,
        max_iterations: base_runtime_agent.max_iterations,
        temperature: base_runtime_agent.temperature,
        max_tokens: base_runtime_agent.max_tokens,
        tool_search: collected.tool_search,
        prompt_cache: collected.prompt_cache,
        driver_options: collected.driver_options,
        network_access: base_runtime_agent.network_access,
        // Explicit request-level preference (escape hatch) wins; otherwise the
        // `parallel_tool_calls` capability supplies the preference.
        parallel_tool_calls: base_runtime_agent
            .parallel_tool_calls
            .or(collected.parallel_tool_calls),
        // Conversation context (e.g. hierarchical AGENTS.md) renders as the
        // leading user-role message, never as system prompt.
        conversation_context,
        conversation_context_update,
        communication: base_runtime_agent.communication,
    };

    for hook in &collected.tool_definition_hooks {
        turn_agent.apply_definition_hook(hook.as_ref());
    }

    AppliedCapabilities {
        turn_agent,
        tool_registry,
        applied_ids: collected.applied_ids,
    }
}

// ============================================================================
// Tests
// ============================================================================

#[cfg(test)]
mod environment_tests {
    use super::*;

    fn plugin(id: &str, environment: Option<&str>) -> AgentCapabilityConfig {
        let mut config = serde_json::json!({"name": id, "description": "p"});
        if let Some(environment) = environment {
            config["environment"] = environment.into();
        }
        AgentCapabilityConfig::with_config(format!("plugin:{id}"), config)
    }

    fn ids(configs: &[AgentCapabilityConfig]) -> Vec<&str> {
        configs
            .iter()
            .map(|config| config.capability_id())
            .collect()
    }

    #[test]
    fn plugins_needing_more_than_the_whole_list_provides_are_dropped() {
        let configs = vec![
            AgentCapabilityConfig::new("session_file_system"),
            plugin("docs", Some("workspace")),
            plugin("builder", Some("sandbox")),
            plugin("old", None),
        ];
        let kept = without_skipped_plugins(&configs).expect("one plugin is dropped");
        assert_eq!(
            ids(&kept),
            ["session_file_system", "plugin:docs", "plugin:old"]
        );
    }

    #[test]
    fn a_turned_off_plugin_is_left_out() {
        let configs = vec![
            plugin("docs", Some("conversation")),
            AgentCapabilityConfig::with_config(
                "plugin:visti",
                serde_json::json!({"enabled": false}),
            ),
        ];
        let kept = without_skipped_plugins(&configs).expect("the marker is dropped");
        assert_eq!(ids(&kept), ["plugin:docs"]);
    }

    #[test]
    fn nothing_changes_when_every_plugin_fits() {
        let configs = vec![
            AgentCapabilityConfig::new("session_sandbox"),
            plugin("builder", Some("sandbox")),
        ];
        assert!(without_skipped_plugins(&configs).is_none());
        assert!(without_skipped_plugins(&[plugin("chat", Some("conversation"))]).is_none());
    }
}
