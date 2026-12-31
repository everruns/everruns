//! Pure turn-context transformations over host-resolved execution inputs.
//!
//! Store access, lifecycle validation, model lookup, provider configuration,
//! and driver creation belong to `everruns_core::host`. The kernel receives the
//! neutral snapshot, already-filtered messages, a credential-free model spec,
//! and an opaque ready driver.

use everruns_contracts::error_causes::WithCauses as _;
use std::collections::BTreeMap;
use std::sync::Arc;

use crate::agent_definition::AgentDefinition;
use crate::capabilities::{CapabilityRegistry, SystemPromptContext, resolve_capability_configs};
use crate::compaction_policy::CompactionPolicy;
use crate::config_layer::AgentConfigOverlay;
use crate::driver_registry::ChatDriver;
use crate::error::Result;
use crate::events::TokenUsage;
use crate::harness_definition::HarnessDefinition;
use crate::message::{RuntimeMessage, RuntimeMessageRole};
use crate::provider::DriverId;
use crate::session::ExecutionSession;
use crate::session_files::SessionFileSystem;
use crate::tool_types::ToolDefinition;
use crate::turn_agent::{TurnAgent, TurnAgentBuilder};
use crate::typed_id::{MessageId, ModelId, SessionId};
use crate::{AgentCapabilityConfig, ResolvedExecutionSnapshot};

mod reduction_telemetry;
pub use reduction_telemetry::{ReductionFallbackReason, ReductionReplaySource, ReductionTelemetry};

/// Narrow host seam used by callers that cannot preassemble a context before
/// invoking a reason atom. Implementations live outside the kernel.
#[async_trait::async_trait]
pub trait TurnContextResolver: Send + Sync {
    async fn resolve_turn_context(
        &self,
        request: TurnContextRequest,
    ) -> Result<AssembledTurnContext>;
}

#[derive(Debug, Clone)]
pub struct TurnContextRequest {
    /// Session being executed.
    pub session_id: SessionId,
    /// Harness expected by the scheduled turn.
    pub harness_id: crate::HarnessId,
    /// Agent expected by the scheduled turn, when any.
    pub agent_id: Option<crate::AgentId>,
    /// Host-discovered MCP tools available for this turn.
    pub mcp_tool_definitions: Vec<ToolDefinition>,
    /// Whether the host may select provider-managed history reduction.
    ///
    /// The engine sets this to `false` when request-level preflight or a
    /// provider capability rejection requires a legacy-history retry.
    pub allow_provider_managed_reduction: bool,
}

/// Credential-safe provider input prepared by a runtime host.
///
/// The model and provider identities are safe values. Authentication and
/// endpoint configuration are captured only inside the opaque driver.
#[derive(Clone)]
pub struct ResolvedModelExecution {
    /// Low-precedence values resolved for this exact provider/model selection.
    pub request_defaults: everruns_contracts::ModelRequestDefaults,
    /// Provider model name.
    pub model: String,
    /// Open provider account identity.
    pub provider: crate::ProviderKey,
    /// Registered driver integration kind.
    pub provider_type: DriverId,
    /// Ready provider driver. Credential-bearing construction state stays
    /// opaque and is redacted from Debug output.
    pub driver: Arc<dyn ChatDriver>,
    /// Driver-owned option selected after endpoint/model eligibility checks.
    pub provider_managed_reduction_option: Option<(String, serde_json::Value)>,
}

impl ResolvedModelExecution {
    /// Provider hard window: driver override, then model profile, then 128k.
    pub fn context_window(&self) -> usize {
        self.driver
            .effective_context_window(&self.model)
            .or_else(|| {
                everruns_contracts::model_profiles::get_model_profile(
                    &self.provider_type,
                    &self.model,
                )
                .and_then(|profile| profile.limits.map(|limits| limits.context as usize))
            })
            .unwrap_or(128_000)
    }

    /// Working-history budget an unset compaction config uses for this model:
    /// the lower of its measured reliable context and 85% of its window.
    pub fn working_budget(&self) -> usize {
        crate::compaction_status::model_working_budget(self.context_window(), &self.model)
    }
}

impl std::fmt::Debug for ResolvedModelExecution {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ResolvedModelExecution")
            .field("request_defaults", &self.request_defaults)
            .field("model", &self.model)
            .field("provider", &self.provider)
            .field("provider_type", &self.provider_type)
            .field(
                "provider_managed_reduction",
                &self.provider_managed_reduction_option.is_some(),
            )
            .field("driver", &"<opaque>")
            .finish()
    }
}

/// Host-resolved values consumed by the pure context assembler.
#[derive(Debug, Clone)]
pub struct ResolvedTurnContextInput {
    /// Effective, secret-free execution snapshot.
    pub snapshot: ResolvedExecutionSnapshot,
    /// Already-filtered model-visible history.
    pub messages: Vec<RuntimeMessage>,
    /// Highest canonical history sequence represented by `messages`.
    pub message_source_sequence: Option<i64>,
    /// Credential-safe model identity and opaque ready driver.
    pub model: ResolvedModelExecution,
    /// Configured model ID selected for this turn, when any.
    pub resolved_model_id: Option<ModelId>,
    /// Host-discovered MCP tool definitions.
    pub mcp_tool_definitions: Vec<ToolDefinition>,
}

/// Credential-safe context consumed by kernel reason execution.
#[derive(Debug, Clone)]
pub struct AssembledTurnContext {
    /// Internal observations, never provider model options.
    pub reduction_telemetry: ReductionTelemetry,
    /// Effective, secret-free execution snapshot.
    pub snapshot: ResolvedExecutionSnapshot,
    /// Capability configurations after dependency expansion.
    pub resolved_capability_configs: Vec<AgentCapabilityConfig>,
    /// Filtered conversation history visible to the model.
    pub messages: Vec<RuntimeMessage>,
    /// Highest canonical history sequence represented by `messages`.
    pub message_source_sequence: Option<i64>,
    /// `messages` hold only the history after this sequence, which a
    /// compaction checkpoint replaces (see [`HistoryFloor`]); `None` when
    /// they hold all of it.
    pub message_floor: Option<i64>,
    /// Persisted sequence of each history message, when the store reports
    /// them ([`MessageHistory::sequences`](crate::MessageHistory)).
    pub message_sequences: std::collections::HashMap<everruns_contracts::typed_id::MessageId, i64>,
    /// Fully assembled runtime agent for this turn.
    pub turn_agent: TurnAgent,
    /// Credential-safe model identity and opaque ready driver.
    pub model: ResolvedModelExecution,
    /// Configured model ID selected for this turn, when any.
    pub resolved_model_id: Option<ModelId>,
    /// Locale selected from message controls or snapshot defaults.
    pub resolved_locale: Option<String>,
    /// Capability-owned compaction policy, when configured.
    pub compaction_policy: Option<Arc<dyn CompactionPolicy>>,
    /// Effective embedder metadata folded by the host loading seam.
    pub embedder_metadata: BTreeMap<String, String>,
}

impl AssembledTurnContext {
    /// Session correlation ID without exposing a session record.
    pub fn session_id(&self) -> SessionId {
        self.snapshot.session_id
    }

    /// Cumulative usage projected into the execution snapshot.
    pub fn cumulative_usage(&self) -> Option<TokenUsage> {
        self.snapshot.cumulative_usage.clone()
    }
}

/// Capability resolution over a neutral execution snapshot.
#[derive(Debug, Clone)]
pub struct ResolvedRuntimeCapabilities {
    /// Effective configuration overlay.
    pub effective_overlay: AgentConfigOverlay,
    /// Capability configurations after dependency expansion.
    pub resolved_capability_configs: Vec<AgentCapabilityConfig>,
}

/// Build a kernel context from values already resolved by a host.
pub async fn assemble_resolved_turn_context(
    input: ResolvedTurnContextInput,
    capability_registry: &CapabilityRegistry,
    file_store: Option<Arc<dyn SessionFileSystem>>,
    session_storage: Option<Arc<dyn crate::session_services::SessionStorageStore>>,
) -> Result<AssembledTurnContext> {
    let ResolvedTurnContextInput {
        snapshot,
        messages,
        message_source_sequence,
        model,
        resolved_model_id,
        mcp_tool_definitions,
    } = input;

    let ResolvedRuntimeCapabilities {
        effective_overlay,
        resolved_capability_configs,
    } = resolve_snapshot_capabilities(&snapshot, capability_registry);

    let resolved_locale = extract_locale_override(&messages).or_else(|| snapshot.locale.clone());
    let file_store =
        file_store.map(|fs| crate::mount_fs::scoped_prompt_file_store(fs, snapshot.workspace_id));
    // Only the generic `tool_search` (a builtin) defers schemas.
    #[cfg(feature = "builtins")]
    let tool_disclosure = crate::builtins::tool_search::tool_disclosure(&messages);
    #[cfg(not(feature = "builtins"))]
    let tool_disclosure = Default::default();
    let prompt_ctx = SystemPromptContext {
        tool_disclosure,
        session_id: snapshot.session_id,
        locale: resolved_locale.clone(),
        file_store,
        model: Some(model.model.clone()),
        session_storage,
        tool_surface_plan: Default::default(),
    };
    let compaction_policy = crate::compaction_status::resolve_policy(
        &effective_overlay.capabilities,
        capability_registry,
        Some(model.working_budget()),
    );
    let mut turn_agent = build_runtime_agent(
        &snapshot,
        effective_overlay,
        capability_registry,
        &prompt_ctx,
        &mcp_tool_definitions,
        &model.model,
    )
    .await?;
    // Every path (blueprints included) honors the agent's ceiling, never above
    // what the model can emit.
    if let Some(requested) = snapshot.max_output_tokens {
        turn_agent.max_tokens = Some(clamp_max_output_tokens(
            requested,
            &model.provider_type,
            &turn_agent.model,
        ));
    }
    // State the turn budget from the first call (stable for the whole turn).
    #[cfg(feature = "engine")]
    crate::engine::state_turn_limits(&mut turn_agent);
    let mut reduction_telemetry = ReductionTelemetry::default();
    if let Some((key, value)) = &model.provider_managed_reduction_option {
        turn_agent.driver_options.insert(key.clone(), value.clone());
    } else if resolved_capability_configs
        .iter()
        .any(|config| config.capability_id() == "infinity_context")
    {
        reduction_telemetry.fallback_reason =
            Some(ReductionFallbackReason::ProviderOrModelIneligible);
    }
    let embedder_metadata = snapshot.embedder_metadata.clone();

    Ok(AssembledTurnContext {
        reduction_telemetry,
        snapshot,
        resolved_capability_configs,
        messages,
        message_source_sequence,
        message_floor: None,
        message_sequences: Default::default(),
        turn_agent,
        model,
        resolved_model_id,
        resolved_locale,
        compaction_policy,
        embedder_metadata,
    })
}

/// Where a host's newest compaction checkpoint begins, so context assembly
/// can skip the history it replaces.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HistoryFloor {
    /// Load only messages after this canonical sequence.
    pub after_sequence: i64,
    /// The turn's input message. If it is not after the floor (a checkpoint
    /// taken mid-turn covers it), assembly loads that one message as well,
    /// since the input's controls and hints are read from it.
    pub input_message_id: Option<MessageId>,
}

/// Resolve capabilities and reconstruct the effective overlay represented by
/// the already-folded snapshot.
pub fn resolve_snapshot_capabilities(
    snapshot: &ResolvedExecutionSnapshot,
    capability_registry: &CapabilityRegistry,
) -> ResolvedRuntimeCapabilities {
    let effective_overlay = AgentConfigOverlay {
        system_prompt: snapshot.instructions.clone(),
        capabilities: snapshot.capabilities.clone(),
        initial_files: snapshot.initial_files.clone(),
        network_access: snapshot.network_access.clone(),
        default_model_id: snapshot.default_model_id,
        tools: snapshot.tools.clone(),
        max_iterations: snapshot.max_iterations,
        parallel_tool_calls: snapshot.parallel_tool_calls,
        max_output_tokens: snapshot.max_output_tokens,
        communication: Some(snapshot.communication),
        mcp_servers: Default::default(),
    };
    let mut effective_overlay = effective_overlay;
    crate::capabilities::without_turned_off_builtins(&mut effective_overlay.capabilities);
    let resolved_capability_configs =
        resolve_capability_configs(&effective_overlay.capabilities, capability_registry)
            .unwrap_or_else(|error| {
                tracing::warn!(
                    error = %error.with_causes(),
                    "failed to resolve capability configs; falling back to snapshot capabilities"
                );
                effective_overlay.capabilities.clone()
            });
    ResolvedRuntimeCapabilities {
        effective_overlay,
        resolved_capability_configs,
    }
}

/// Pure overlay/capability transformation retained for callers that are
/// projecting loaded definitions at their own host boundary.
pub fn resolve_runtime_capabilities(
    harness: &HarnessDefinition,
    agent: Option<&AgentDefinition>,
    session: &ExecutionSession,
    capability_registry: &CapabilityRegistry,
) -> ResolvedRuntimeCapabilities {
    let mut effective_overlay = AgentConfigOverlay::fold(
        [AgentConfigOverlay::from(harness)]
            .into_iter()
            .chain(agent.into_iter().map(AgentConfigOverlay::from))
            .chain([AgentConfigOverlay::from(session)]),
    );
    imply_mcp_connect_tool(&mut effective_overlay, capability_registry);
    crate::capabilities::without_turned_off_builtins(&mut effective_overlay.capabilities);
    let resolved_capability_configs = resolve_capability_configs(
        &effective_overlay.capabilities,
        capability_registry,
    )
    .unwrap_or_else(|error| {
        tracing::warn!(error = %error.with_causes(), "failed to resolve capability configs");
        effective_overlay.capabilities.clone()
    });
    ResolvedRuntimeCapabilities {
        effective_overlay,
        resolved_capability_configs,
    }
}

/// Give an agent `connect_mcp_server` when one of its MCP servers can sign in
/// as the person chatting (`actsAs` `user` or `user_or_service`), so it can
/// offer the Connect card before a call fails (user MCP servers D5).
///
/// Decision: this is derived, never authored. It turns on the `user_mcp`
/// capability's `connect` setting, which with `manage` off contributes that one tool
/// and nothing else; an agent that already has `user_mcp` keeps its own settings. Hosts
/// whose registry has no `user_mcp` capability are left unchanged.
fn imply_mcp_connect_tool(overlay: &mut AgentConfigOverlay, registry: &CapabilityRegistry) {
    use crate::mcp_server::{USER_MCP_CAPABILITY_ID, USER_MCP_CONNECT_SETTING};
    if registry.get(USER_MCP_CAPABILITY_ID).is_none() {
        return;
    }
    let signs_in_as_person = overlay
        .mcp_servers
        .values()
        .chain(
            crate::capabilities::collect_capability_mcp_servers(&overlay.capabilities, registry)
                .values(),
        )
        .any(|server| server.acts_as.uses_user_grant());
    if !signs_in_as_person {
        return;
    }
    match overlay
        .capabilities
        .iter_mut()
        .find(|config| config.capability_id() == USER_MCP_CAPABILITY_ID)
    {
        Some(config) => {
            let value = config.config_mut();
            if !value.is_object() {
                *value = serde_json::json!({});
            }
            if let Some(object) = value.as_object_mut() {
                object.insert(
                    USER_MCP_CONNECT_SETTING.into(),
                    serde_json::Value::Bool(true),
                );
            }
        }
        None => overlay
            .capabilities
            .push(AgentCapabilityConfig::with_config(
                USER_MCP_CAPABILITY_ID,
                serde_json::json!({ "use": false, "manage": false, USER_MCP_CONNECT_SETTING: true }),
            )),
    }
}

async fn build_runtime_agent(
    snapshot: &ResolvedExecutionSnapshot,
    mut effective_overlay: AgentConfigOverlay,
    capability_registry: &CapabilityRegistry,
    prompt_ctx: &SystemPromptContext,
    mcp_tool_definitions: &[ToolDefinition],
    model: &str,
) -> Result<TurnAgent> {
    let mut turn_agent = if let Some(ref blueprint_id) = snapshot.blueprint_id {
        let blueprint = capability_registry.blueprint(blueprint_id).ok_or_else(|| {
            anyhow::anyhow!(
                "Unknown blueprint: \"{blueprint_id}\". Snapshot references a blueprint absent from the registry."
            )
        })?;
        let blueprint_model = match &blueprint.model {
            crate::capabilities::BlueprintModel::Fixed(model) => model.clone(),
            crate::capabilities::BlueprintModel::Default(default) => snapshot
                .blueprint_config
                .as_ref()
                .and_then(|config| config.get("model"))
                .and_then(|value| value.as_str())
                .map(str::to_owned)
                .unwrap_or_else(|| default.clone()),
            crate::capabilities::BlueprintModel::Inherit => model.to_owned(),
        };
        let mut prompt = blueprint.system_prompt.to_string();
        if let Some(ref config) = snapshot.blueprint_config {
            prompt.push_str(&format!("\n\n<config>\n{}\n</config>", config));
        }
        TurnAgentBuilder::new()
            .system_prompt(&prompt)
            .tools(blueprint.tool_definitions())
            .model(&blueprint_model)
            .max_iterations(blueprint.max_turns.unwrap_or(20))
            .network_access(effective_overlay.network_access.clone())
            .with_locale(prompt_ctx.locale.as_deref())
            .build()
    } else {
        let overlay_tools = std::mem::take(&mut effective_overlay.tools);
        TurnAgentBuilder::from_overlay(effective_overlay, capability_registry, prompt_ctx)
            .await
            .with_locale(prompt_ctx.locale.as_deref())
            .tools(
                mcp_tool_definitions
                    .iter()
                    .cloned()
                    .map(crate::mcp_deferred::normalize_deferred_mcp_server_definition),
            )
            .tools(overlay_tools)
            .model(model)
            .build()
    };
    // Blueprint agents are built without the overlay, so the agent's setting
    // is applied here for every path.
    if snapshot.communication.is_explicit() {
        turn_agent = crate::conversation::apply_explicit_communication(turn_agent);
    }
    Ok(turn_agent)
}

/// Clamp an agent's output ceiling to the model's published output limit.
/// Unknown models keep the requested value; the provider stays the authority.
fn clamp_max_output_tokens(requested: u32, provider_type: &DriverId, model: &str) -> u32 {
    crate::model_profiles::get_model_profile(provider_type, model)
        .and_then(|profile| profile.limits)
        .and_then(|limits| u32::try_from(limits.output).ok())
        .filter(|limit| *limit > 0)
        .map_or(requested, |limit| requested.min(limit))
}

fn extract_locale_override(messages: &[RuntimeMessage]) -> Option<String> {
    messages
        .iter()
        .rev()
        .find(|message| message.role == RuntimeMessageRole::User)
        .and_then(|message| message.controls.as_ref())
        .and_then(|controls| controls.locale.as_deref())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct CredentialCapturingDriver {
        _secret: String,
    }

    #[async_trait::async_trait]
    impl ChatDriver for CredentialCapturingDriver {
        async fn chat_completion_stream(
            &self,
            _endpoint: &everruns_contracts::ProviderEndpoint,
            _messages: Vec<crate::driver_registry::Message>,
            _config: &crate::LlmCallConfig,
        ) -> crate::Result<crate::LlmResponseStream> {
            unreachable!("debug-surface test never invokes the driver")
        }
    }

    #[test]
    fn resolved_model_execution_debug_is_credential_safe() {
        let secret = "credential-marker-that-must-not-leak";
        let resolved = ResolvedModelExecution {
            model: "model-name".into(),
            provider: crate::ProviderKey::new("provider-account"),
            provider_type: DriverId::OpenAI,
            driver: Arc::new(CredentialCapturingDriver {
                _secret: secret.into(),
            }),
            request_defaults: everruns_contracts::ModelRequestDefaults::default(),
            provider_managed_reduction_option: None,
        };

        let debug = format!("{resolved:?}");
        assert!(debug.contains("provider-account"));
        assert!(debug.contains("<opaque>"));
        assert!(!debug.contains(secret));
    }

    #[test]
    fn max_output_tokens_clamps_to_known_model_limit() {
        let (provider, model) = (DriverId::Anthropic, "claude-sonnet-4-6");
        let limit = crate::model_profiles::get_model_profile(&provider, model)
            .and_then(|profile| profile.limits)
            .map(|limits| limits.output as u32)
            .expect("fixture model publishes an output limit");
        assert_eq!(
            clamp_max_output_tokens(limit + 1000, &provider, model),
            limit
        );
        assert_eq!(clamp_max_output_tokens(100, &provider, model), 100);
        assert_eq!(
            clamp_max_output_tokens(9_999_999, &DriverId::OpenAI, "unknown-model-xyz"),
            9_999_999
        );
    }

    #[tokio::test]
    async fn agent_max_output_tokens_reaches_runtime_agent() {
        let harness = HarnessDefinition::new("base", "Harness prompt.");
        let agent_id = crate::AgentId::new();
        let mut agent = AgentDefinition::new(agent_id, "agent", "Agent prompt.");
        let mut session =
            ExecutionSession::with_own_workspace(SessionId::new(), crate::HarnessId::new());
        session.agent_id = Some(agent_id);
        let registry = crate::capabilities::CapabilityRegistryBuilder::new().build();
        let assemble = |agent: AgentDefinition| {
            let snapshot =
                ResolvedExecutionSnapshot::project(&harness, Some(&agent), &session).unwrap();
            assemble_resolved_turn_context(
                ResolvedTurnContextInput {
                    snapshot,
                    messages: vec![],
                    message_source_sequence: None,
                    model: ResolvedModelExecution {
                        model: "unknown-model-xyz".into(),
                        provider: crate::ProviderKey::new("provider-account"),
                        provider_type: DriverId::OpenAI,
                        driver: Arc::new(CredentialCapturingDriver {
                            _secret: String::new(),
                        }),
                        request_defaults: everruns_contracts::ModelRequestDefaults::default(),
                        provider_managed_reduction_option: None,
                    },
                    resolved_model_id: None,
                    mcp_tool_definitions: vec![],
                },
                &registry,
                None,
                None,
            )
        };
        let unset = assemble(agent.clone()).await.unwrap();
        assert_eq!(unset.turn_agent.max_tokens, None);
        agent.max_output_tokens = Some(1234);
        let set = assemble(agent).await.unwrap();
        assert_eq!(set.turn_agent.max_tokens, Some(1234));
    }

    struct UserMcpStub;
    impl crate::capabilities::Capability for UserMcpStub {
        fn id(&self) -> &str {
            crate::mcp_server::USER_MCP_CAPABILITY_ID
        }
        fn name(&self) -> &str {
            "User MCP"
        }
        fn description(&self) -> &str {
            "stub"
        }
    }

    fn overlay_with_server(acts_as: &str) -> AgentConfigOverlay {
        let server: crate::ScopedMcpServer = serde_json::from_value(
            serde_json::json!({ "url": "https://mcp.example.com/mcp", "actsAs": acts_as }),
        )
        .unwrap();
        AgentConfigOverlay {
            mcp_servers: [("example".to_string(), server)].into_iter().collect(),
            ..Default::default()
        }
    }

    fn user_mcp_config(overlay: &AgentConfigOverlay) -> Option<serde_json::Value> {
        overlay
            .capabilities
            .iter()
            .find(|config| config.capability_id() == crate::mcp_server::USER_MCP_CAPABILITY_ID)
            .map(|config| config.config_value().clone())
    }

    #[test]
    fn servers_signing_in_as_the_person_bring_the_connect_tool() {
        let registry = crate::capabilities::CapabilityRegistryBuilder::new()
            .capability(UserMcpStub)
            .build();
        for acts_as in ["user", "user_or_service"] {
            let mut overlay = overlay_with_server(acts_as);
            imply_mcp_connect_tool(&mut overlay, &registry);
            assert_eq!(
                user_mcp_config(&overlay),
                Some(serde_json::json!({ "use": false, "manage": false, "connect": true })),
                "{acts_as}"
            );
        }
        for acts_as in ["service", "none"] {
            let mut overlay = overlay_with_server(acts_as);
            imply_mcp_connect_tool(&mut overlay, &registry);
            assert_eq!(user_mcp_config(&overlay), None, "{acts_as}");
        }
    }

    #[test]
    fn an_existing_user_mcp_config_keeps_its_settings_and_gains_connect() {
        let registry = crate::capabilities::CapabilityRegistryBuilder::new()
            .capability(UserMcpStub)
            .build();
        let mut overlay = overlay_with_server("user");
        overlay
            .capabilities
            .push(AgentCapabilityConfig::with_config(
                crate::mcp_server::USER_MCP_CAPABILITY_ID,
                serde_json::json!({ "manage": true }),
            ));
        imply_mcp_connect_tool(&mut overlay, &registry);
        assert_eq!(
            user_mcp_config(&overlay),
            Some(serde_json::json!({ "manage": true, "connect": true }))
        );
        assert_eq!(overlay.capabilities.len(), 1);
    }

    #[test]
    fn hosts_without_user_mcp_are_left_unchanged() {
        let registry = crate::capabilities::CapabilityRegistryBuilder::new().build();
        let mut overlay = overlay_with_server("user");
        imply_mcp_connect_tool(&mut overlay, &registry);
        assert!(overlay.capabilities.is_empty());
    }
}
