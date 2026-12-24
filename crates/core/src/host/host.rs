// Shared host orchestration for embedded and durable execution hosts.
// Decision: everruns_core::host owns worker-facing turn phase execution so
// durable/server-backed hosts reuse the same input/reason/act wiring without
// depending on the application facade.

use crate::capabilities::{SystemPromptContext, collect_capability_tools_with_configs};
use crate::engine::{ActAtom, ActInput, ActResult, ReasonAtom, ReasonInput, ReasonResult};
use crate::events::{
    EventContext, EventRequest, OutputMessageCompletedData, SessionActivatedData, SessionIdledData,
    SessionModelChangedData, TurnCompletedData, TurnFailedData, TurnStartedData,
};
use crate::host::SessionMutator;
use crate::host::turn_tool_context::{
    PhaseServices, RuntimeToolCapabilityContext, runtime_tool_context_services,
};
use crate::message::{ContentPart, RuntimeMessage, RuntimeMessageRole};
use crate::message_retriever::MessageRetriever;
use crate::runtime_context::AssembledTurnContext;
use crate::session::SessionExecutionState;
use crate::session_task::SessionTaskRegistry;
use crate::{
    CapabilityRegistry, DecisionsService, DependencyBlocker, EgressService,
    ResolvedExecutionSnapshot, TokenUsage, ToolRegistry, UtilityLlmService,
    org_public_id_from_internal, resolve_runtime_capabilities,
};
use crate::{
    CompactionCheckpointStore, connection_services::ProviderCredentialStore,
    connection_services::UserConnectionResolver, delegation_services::SessionCreationAuthority,
    durability::DurableToolResultStore, durability::PartialStreamStore,
    event_emitter::EventEmitter, execution_loading::AgentStore, execution_loading::HarnessStore,
    execution_loading::SessionStore, file_services::FileResolver,
    image_services::ImageArtifactStore, image_services::ImageResolver,
    native_async_store::NativeAsyncStore, provider_resolution::ProviderStore,
    session_files::SessionFileSystem, session_services::LeasedResourceStore,
    session_services::SessionResourceRegistry, session_services::SessionScheduleStore,
    session_services::SessionStorageStore, tool_execution::BudgetChecker,
};
use async_trait::async_trait;
use everruns_contracts::CapabilityRef;
use everruns_contracts::driver_registry::DriverRegistry;
use everruns_contracts::tool_types::ToolDefinition;
use everruns_contracts::typed_id::{AgentId, HarnessId, MessageId, ModelId, SessionId, TurnId};
use everruns_contracts::user_facing_error::{ErrorDisclosure, UserFacingError};
use std::sync::Arc;
use tracing::warn;

#[path = "host/message_filter_only.rs"]
mod message_filter_only;

/// Resolved inputs loaded in one batched call for runtime host execution.
///
/// This is the narrow load/resolve contract (EVE-872): hosts return the
/// canonical [`ResolvedExecutionSnapshot`] plus the turn's message and
/// MCP tool inputs. Stored Agent/Harness/Session aggregates never cross this
/// boundary — platform projection happens inside the adapter.
#[derive(Debug, Clone)]
pub struct ResolvedTurnInputs {
    /// Canonical resolved execution value for the session.
    pub snapshot: ResolvedExecutionSnapshot,
    /// Conversation messages available to the turn.
    pub messages: Vec<RuntimeMessage>,
    /// MCP tool definitions discovered for the session's scoped servers.
    pub mcp_tool_definitions: Vec<ToolDefinition>,
}

/// Host-provided recovery.
#[derive(Clone, Default)]
pub struct RecoveryStores {
    pub native_async_store: Option<Arc<dyn NativeAsyncStore>>,
    pub compaction_checkpoint_store: Option<Arc<dyn CompactionCheckpointStore>>,
    pub durable_tool_result_store: Option<Arc<dyn DurableToolResultStore>>,
    pub partial_stream_store: Option<Arc<dyn PartialStreamStore>>,
}
/// Host-provided model services.
#[derive(Clone, Default)]
pub struct ModelServices {
    pub image_resolver: Option<Arc<dyn ImageResolver>>,
    pub file_resolver: Option<Arc<dyn FileResolver>>,
    pub provider_stall_timeout: Option<std::time::Duration>,
    pub provider_retry_config: Option<everruns_contracts::llm_retry::LlmRetryConfig>,
}
/// Host-provided tool services.
#[derive(Clone, Default)]
pub struct ToolServices {
    pub image_artifact_store: Option<Arc<dyn ImageArtifactStore>>,
    pub provider_credential_store: Option<Arc<dyn ProviderCredentialStore>>,
    pub utility_llm_service: Option<Arc<dyn UtilityLlmService>>,
    pub decisions: Option<Arc<dyn DecisionsService>>,
    pub egress_service: Option<Arc<dyn EgressService>>,
    pub subagent_delegate: Option<Arc<dyn crate::subagent_delegation::SubagentSessionDelegate>>,
    pub leased_resource_store: Option<Arc<dyn LeasedResourceStore>>,
    pub session_resource_registry: Option<Arc<dyn SessionResourceRegistry>>,
    pub schedule_store: Option<Arc<dyn SessionScheduleStore>>,
    pub session_creation_authority: Option<Arc<dyn SessionCreationAuthority>>,
    pub subagent_spawn_store: Option<Arc<dyn crate::delegation_services::SubagentSpawnStore>>,
}

/// Organization-scoped services shared by model preparation and tools.
#[derive(Clone, Default)]
pub struct SessionServices {
    pub storage: Option<Arc<dyn SessionStorageStore>>,
    pub connections: Option<Arc<dyn UserConnectionResolver>>,
    pub tasks: Option<Arc<dyn SessionTaskRegistry>>,
    pub augmentor: Option<Arc<dyn crate::host::HostToolAugmentor>>,
}

/// Derive an additional host authorization gate from live session authority,
/// including blueprint dispatch. Runs alongside the built-in email policy.
pub type SessionGate = Arc<
    dyn Fn(
            &crate::ExecutionSession,
            &[CapabilityRef],
        ) -> Option<Arc<dyn crate::tool_hooks::ToolPolicyGate>>
        + Send
        + Sync,
>;

/// Admission authorities resolved for the current organization and agent.
/// An embedded host without metering may use the default.
#[derive(Clone, Default)]
pub struct TurnPolicies {
    pub session_gate: Option<SessionGate>,
    pub budget: Option<Arc<dyn BudgetChecker>>,
    pub outbound: Option<Arc<dyn crate::tool_execution::OutboundToolRateLimiter>>,
}

/// Keep explicit cancellation distinct from loss of durable ownership.
#[derive(Clone, Default)]
pub struct TurnCancellation {
    pub ownership_or_cancel: Option<tokio::sync::watch::Receiver<bool>>,
    pub requested: Option<tokio::sync::watch::Receiver<bool>>,
}

/// The live handle is shared by model and tools. Reset it only at fresh entry.
#[derive(Clone, Default)]
pub struct ReasoningControl {
    pub live: Option<crate::tool_context::ReasoningEffortHandle>,
    pub initial: Option<everruns_contracts::ReasoningEffort>,
}

/// Resolve a host listener only for an enabled capability, scoped to its organization.
pub type HostTurnEndListener =
    Arc<dyn Fn(i64, &str) -> Option<Arc<dyn crate::capabilities::TurnEndListener>> + Send + Sync>;

/// Background events must use an emitter outside the foreground lease.
pub struct BackgroundServices {
    pub turn_end_listener: Option<HostTurnEndListener>,
    pub dreaming: Option<Arc<dyn crate::dreaming::DreamingStore>>,
    pub events: Arc<dyn EventEmitter>,
}

/// Public adapter contract for server-backed or durable runtime hosts.
///
/// `everruns_core::host` owns shared orchestration for embedded and durable execution:
/// phase execution (`input -> reason -> act`), lifecycle emission, and generic turn strategy.
///
/// Host crates implement this trait to provide persistence, session-lifecycle plumbing, event
/// delivery, and their own orchestration backend. The durable engine stays outside this crate.
#[async_trait]
pub trait RuntimeHostAdapter: Send + Sync + Clone + 'static {
    fn cancellation(&self) -> TurnCancellation {
        TurnCancellation::default()
    }

    /// Session status mutation is a host effect, separate from execution
    /// inputs: it exposes no stored Session record to the engine.
    async fn set_session_status(
        &self,
        org_id: i64,
        session_id: SessionId,
        status: SessionExecutionState,
    ) -> everruns_contracts::error::Result<()>;

    /// Load and resolve the turn's execution inputs.
    ///
    /// Implementations project their stored records into the canonical
    /// [`ResolvedExecutionSnapshot`] (via
    /// [`ResolvedExecutionSnapshot::project`]) so missing, mismatched, or
    /// inactive records fail here — during platform projection — before host
    /// execution.
    async fn load_resolved_turn(
        &self,
        org_id: i64,
        session_id: SessionId,
    ) -> everruns_contracts::error::Result<ResolvedTurnInputs>;

    async fn load_resolved_turn_for_execution(
        &self,
        org_id: i64,
        session_id: SessionId,
        _input_message_id: MessageId,
    ) -> everruns_contracts::error::Result<ResolvedTurnInputs> {
        self.load_resolved_turn(org_id, session_id).await
    }

    fn capability_registry(&self) -> CapabilityRegistry;

    fn driver_registry(&self) -> DriverRegistry;

    fn harness_store(&self, org_id: i64) -> Arc<dyn HarnessStore>;
    fn agent_store(&self, org_id: i64) -> Arc<dyn AgentStore>;
    fn session_store(&self, org_id: i64) -> Arc<dyn SessionStore>;
    fn session_mutator(&self, org_id: i64) -> Arc<dyn SessionMutator>;
    fn provider_store(&self, org_id: i64) -> Arc<dyn ProviderStore>;

    fn recovery(&self) -> RecoveryStores {
        Default::default()
    }
    fn model_services(&self, _org_id: i64) -> ModelServices {
        Default::default()
    }
    fn tool_services(&self, _org_id: i64, _session_id: SessionId) -> ToolServices {
        Default::default()
    }
    fn message_store(&self) -> Arc<dyn MessageRetriever>;

    fn event_emitter(&self) -> Arc<dyn EventEmitter>;
    fn background_services(&self) -> BackgroundServices {
        BackgroundServices {
            turn_end_listener: None,
            dreaming: None,
            events: self.event_emitter(),
        }
    }

    fn file_store(&self, org_id: i64) -> Arc<dyn SessionFileSystem>;

    /// Dispatcher supplied by the host; core carries no shell integration.
    fn bash_hook_dispatcher(
        &self,
        _org_id: i64,
    ) -> Arc<dyn crate::hook_executor::BashHookDispatcher> {
        Arc::new(crate::host::DisabledBashHookDispatcher)
    }

    fn session_services(&self, _org_id: i64) -> SessionServices {
        SessionServices::default()
    }

    fn turn_policies(&self, _org_id: i64, _agent_id: Option<AgentId>) -> TurnPolicies {
        TurnPolicies::default()
    }

    fn reasoning_control(&self, _session_id: SessionId) -> ReasoningControl {
        ReasoningControl::default()
    }

    /// Type-erased tool services supplied by layers above the host.
    fn tool_context_extensions(
        &self,
        _request: ToolContextRequest<'_>,
    ) -> crate::tool_context::ToolContextExtensions {
        Default::default()
    }

    /// MCP executor routing `mcp_*` tool calls for this session, if the host
    /// configures MCP. Default: `None`, so hosts
    /// without scoped MCP servers keep the plain tool registry unchanged.
    async fn mcp_executor(
        &self,
        _org_id: i64,
        _session_id: SessionId,
        _agent_id: Option<AgentId>,
    ) -> Option<Arc<dyn crate::McpToolInvoker>> {
        None
    }

    /// Resolves registered MCP servers OpenAI calls as a hosted tool, with the
    /// same scoping and credentials as `mcp_executor` (EVE-1115). The current
    /// input identifies the persisted speaker and responder credential authority.
    fn hosted_mcp_resolver(
        &self,
        _org_id: i64,
        _session_id: SessionId,
        _agent_id: Option<AgentId>,
        _input_message_id: MessageId,
    ) -> Option<Arc<dyn everruns_contracts::hosted_mcp::HostedMcpResolver>> {
        None
    }
}

/// What an adapter needs to build one turn's tool-context extensions.
///
/// A struct rather than a widening parameter list: an adapter may gate an
/// extension on a capability, and the next such gate should not mean another
/// parameter on a published trait.
pub struct ToolContextRequest<'a> {
    pub org_id: i64,
    pub session_id: SessionId,
    /// The session's effective capability set, after dependency expansion and
    /// alias canonicalisation — the same list the kernel builds tools from. An
    /// adapter gating on a capability reads it here rather than re-deriving
    /// one, so what it installs and what the session actually has cannot
    /// disagree. Which ids matter is the adapter's business; the host stays
    /// capability-agnostic.
    pub resolved_capabilities: &'a [CapabilityRef],
}

struct RuntimeExecutionCapabilities {
    tool_registry: ToolRegistry,
    post_tool_hooks: Vec<Arc<dyn crate::tool_hooks::AfterToolHook>>,
    pre_tool_hooks: Vec<Arc<dyn crate::tool_hooks::BeforeToolHook>>,
    tool_narration_hooks: Vec<Arc<dyn crate::ToolNarrationHook>>,
    subagent_nesting_policy: crate::delegation_services::SubagentNestingPolicy,
    resolved_capabilities: Vec<CapabilityRef>,
    tool_surface_plan: everruns_contracts::runtime::tool_surface::ToolSurfacePlan,
}

fn subagent_nesting_policy_from_configs(
    resolved_capability_configs: &[everruns_contracts::CapabilityRef],
) -> crate::delegation_services::SubagentNestingPolicy {
    // Limits live on `spawn_agents` (`max_depth`, `max_open`, `max_total`);
    // retired `subagents` configs were rewritten into it on resolve.
    let spawn_config = resolved_capability_configs.iter().find(|config| {
        config.capability_id()
            == everruns_contracts::capability::delegation::SPAWN_AGENTS_CAPABILITY_ID
    });
    let read = |key: &str| {
        spawn_config
            .and_then(|config| config.config_value().get(key))
            .and_then(|value| value.as_u64())
            .and_then(|value| u32::try_from(value).ok())
    };
    let configured_depth = read("max_depth");
    let configured_max_active = read("max_open");
    let configured_max_total = read("max_total");

    crate::delegation_services::SubagentNestingPolicy::default()
        .with_agent_override(configured_depth)
        .with_agent_task_caps_override(configured_max_active, configured_max_total)
}

/// Collect and finalize user-hook specs for a session from its resolved
/// capability configs, plus the shared bash dispatcher used to run them.
///
/// This is the single place hook specs are gathered so every firing point —
/// the act path (`load_execution_capabilities`) and the lifecycle firing
/// points (`execute_reason_activity` for `user_prompt_submit`, turn completion
/// for `turn_end`, and the server session paths) — applies identical
/// `finalize_hook_specs` semantics: `{capability_id}:` namespace stamping,
/// stable default ids, and `disabled_contributions` muting (TM-HOOK-004).
fn finalize_specs_from_configs(
    resolved_capability_configs: &[everruns_contracts::CapabilityRef],
    capability_registry: &CapabilityRegistry,
    tool_augmentor: Option<&dyn crate::host::HostToolAugmentor>,
) -> Vec<crate::user_hook_types::UserHookSpec> {
    let mut hook_contributions: Vec<(String, Vec<crate::user_hook_types::UserHookSpec>)> =
        Vec::new();
    let mut disabled_contributions: Vec<String> = Vec::new();
    // Plugins turned off or missing their environment contribute nothing,
    // hooks included: the same list collection uses.
    let kept = crate::capabilities::without_skipped_plugins(resolved_capability_configs);
    for config in kept.as_deref().unwrap_or(resolved_capability_configs) {
        let specs = if everruns_contracts::is_plugin_capability(config.capability_id()) {
            // Portable `hooks.json` handlers ride in the plugin's carried
            // definition; plugins are never in the registry.
            serde_json::from_value::<crate::capabilities::DeclarativeCapabilityDefinition>(
                config.config_value().clone(),
            )
            .map(|definition| definition.user_hook_specs(config.capability_id()))
            .unwrap_or_default()
        } else if let Some(capability) = capability_registry.get(config.capability_id()) {
            capability.user_hooks(config.config_value())
        } else {
            continue;
        };
        if !specs.is_empty() {
            hook_contributions.push((config.capability_id().to_string(), specs));
        }
        if let Some(augmentor) = tool_augmentor {
            disabled_contributions.extend(
                augmentor
                    .disabled_hook_contributions(config.capability_id(), config.config_value()),
            );
        }
    }
    crate::hook_adapter::finalize_hook_specs(hook_contributions, &disabled_contributions)
}

async fn lifecycle_configs<A: RuntimeHostAdapter>(
    adapter: &A,
    org_id: i64,
    session_id: SessionId,
    harness_id: HarnessId,
    agent_id: Option<AgentId>,
) -> everruns_contracts::error::Result<Vec<everruns_contracts::CapabilityRef>> {
    Ok(
        lifecycle_session(adapter, org_id, session_id, harness_id, agent_id)
            .await?
            .0,
    )
}

/// The session's resolved capability configs, and whether it is a root
/// session (not a subagent's child session).
async fn lifecycle_session<A: RuntimeHostAdapter>(
    adapter: &A,
    org_id: i64,
    session_id: SessionId,
    harness_id: HarnessId,
    agent_id: Option<AgentId>,
) -> everruns_contracts::error::Result<(Vec<everruns_contracts::CapabilityRef>, bool)> {
    let capability_registry = adapter.capability_registry();
    let harness = adapter
        .harness_store(org_id)
        .get_harness(harness_id)
        .await?
        .ok_or_else(|| everruns_contracts::error::AgentLoopError::harness_not_found(harness_id))?;
    let session = adapter
        .session_store(org_id)
        .get_session(session_id)
        .await?
        .ok_or_else(|| everruns_contracts::error::AgentLoopError::session_not_found(session_id))?;
    let agent = match agent_id {
        Some(agent_id) => adapter.agent_store(org_id).get_agent(agent_id).await?,
        None => None,
    };
    let resolved =
        resolve_runtime_capabilities(&harness, agent.as_ref(), &session, &capability_registry);
    Ok((
        resolved.resolved_capability_configs,
        session.parent_session_id.is_none(),
    ))
}

#[path = "host/turn_end.rs"]
mod turn_end;

/// Shared lifecycle helper for runtime-backed hosts.
/// Agent identity snapshot carried on `turn.started`.
#[derive(Debug, Default)]
struct TurnAgentIdentity {
    id: Option<AgentId>,
    name: Option<String>,
    description: Option<String>,
}

pub struct RuntimeSessionLifecycle<A: RuntimeHostAdapter> {
    pub(crate) adapter: A,
    pub(super) org_id: i64,
    pub(crate) session_id: SessionId,
    end_configs: Option<Vec<everruns_contracts::CapabilityRef>>,
}

impl<A: RuntimeHostAdapter> RuntimeSessionLifecycle<A> {
    pub fn new(adapter: A, org_id: i64, session_id: SessionId) -> Self {
        Self {
            adapter,
            org_id,
            session_id,
            end_configs: None,
        }
    }

    async fn set_session_status(
        &self,
        status: SessionExecutionState,
        _action: &'static str,
    ) -> everruns_contracts::error::Result<()> {
        self.adapter
            .set_session_status(self.org_id, self.session_id, status)
            .await
    }

    async fn emit_event(&self, request: EventRequest) -> everruns_contracts::error::Result<()> {
        self.adapter.event_emitter().emit(request).await.map(|_| ())
    }

    /// Agent identity for the turn root event, resolved best-effort: a store
    /// miss or failure yields `None` fields rather than failing the turn, since
    /// the identity only labels traces.
    async fn agent_identity(&self, agent_id: Option<AgentId>) -> TurnAgentIdentity {
        let Some(agent_id) = agent_id else {
            return TurnAgentIdentity::default();
        };
        let agent = self
            .adapter
            .agent_store(self.org_id)
            .get_agent(agent_id)
            .await
            .ok()
            .flatten();
        TurnAgentIdentity {
            id: Some(agent_id),
            // The conventions want the human-readable name; the slug is the
            // fallback when no display name was set.
            name: agent
                .as_ref()
                .map(|a| a.display_name.clone().unwrap_or_else(|| a.name.clone())),
            description: agent.and_then(|a| a.description),
        }
    }

    pub async fn emit_turn_completed(
        &self,
        input_message_id: MessageId,
        data: TurnCompletedData,
    ) -> everruns_contracts::error::Result<()> {
        let turn_id = data.turn_id;
        self.emit_event(EventRequest::new(
            self.session_id,
            EventContext::turn(turn_id, input_message_id),
            data,
        ))
        .await
    }

    pub async fn emit_session_idled(
        &self,
        turn_id: TurnId,
        input_message_id: MessageId,
        iterations: Option<u32>,
        usage: Option<TokenUsage>,
    ) -> everruns_contracts::error::Result<()> {
        self.set_session_status(SessionExecutionState::Idle, "emit_session_idled")
            .await?;

        self.emit_event(EventRequest::new(
            self.session_id,
            EventContext::turn(turn_id, input_message_id),
            SessionIdledData {
                turn_id,
                iterations,
                usage,
            },
        ))
        .await
    }

    pub async fn turn_completed(
        &self,
        turn_id: TurnId,
        input_message_id: MessageId,
        iterations: u32,
        usage: Option<TokenUsage>,
        input_content: Option<String>,
    ) -> everruns_contracts::error::Result<()> {
        self.emit_turn_completed(
            input_message_id,
            TurnCompletedData {
                termination_reason: None,
                turn_id,
                iterations,
                duration_ms: None,
                usage: usage.clone(),
                input_content,
                status: Some("completed".to_string()),
                ..Default::default()
            },
        )
        .await?;
        self.emit_session_idled(turn_id, input_message_id, Some(iterations), usage)
            .await
    }

    /// Turn was deliberately sealed (EVE-534): emit `turn.sealed` + a
    /// user-facing message + `session.idled`, and idle the session.
    ///
    /// Distinct from `turn_completed` (success) and `turn_failed` (error). The
    /// session returns to `idle` so the UI unblocks; the Sealed state is
    /// observable via the `turn.sealed` event and its `reason`.
    pub async fn turn_sealed(
        &self,
        turn_id: TurnId,
        input_message_id: MessageId,
        reason: &str,
        iterations: u32,
        usage: Option<TokenUsage>,
    ) -> everruns_contracts::error::Result<()> {
        let context = EventContext::turn(turn_id, input_message_id);

        self.emit_event(EventRequest::new(
            self.session_id,
            context.clone(),
            crate::events::TurnSealedData {
                turn_id,
                reason: reason.to_string(),
                detail: None,
                iterations: Some(iterations),
                usage: usage.clone(),
            },
        ))
        .await?;

        self.emit_session_idled(turn_id, input_message_id, Some(iterations), usage)
            .await
    }

    pub(super) async fn on_turn_finishing(
        &self,
        drive: &super::TurnDrive,
        state: &crate::engine::TurnState,
        result: &ReasonResult,
    ) -> everruns_contracts::error::Result<Option<MessageId>> {
        super::turn_completion_check::check_finishing_turn(&self.adapter, drive, state, result)
            .await
    }

    /// Abort a turn because a `user_prompt_submit` hook returned `Block`.
    /// Reuses the dependency-blocked failure shape: emit a user-facing message
    /// carrying the hook's `user_message` (or `reason`), then mark the turn
    /// failed and idle the session.
    pub async fn user_prompt_blocked(
        &self,
        turn_id: TurnId,
        input_message_id: MessageId,
        reason: &str,
        user_message: Option<&str>,
    ) -> everruns_contracts::error::Result<()> {
        let user_error =
            UserFacingError::new(everruns_contracts::user_facing_error::codes::BLOCKED_BY_HOOK);
        let shown = user_message.unwrap_or(reason);
        let mut error_message = RuntimeMessage::assistant(shown);
        let mut metadata = std::collections::HashMap::new();
        user_error.apply_to_message_metadata(&mut metadata);
        error_message.metadata = Some(metadata);

        self.emit_event(EventRequest::new(
            self.session_id,
            EventContext::turn(turn_id, input_message_id),
            OutputMessageCompletedData::new(error_message).with_user_facing_error(&user_error),
        ))
        .await?;

        self.turn_failed(turn_id, input_message_id, reason, Some(&user_error))
            .await
    }

    pub async fn turn_failed(
        &self,
        turn_id: TurnId,
        input_message_id: MessageId,
        error: &str,
        user_error: Option<&UserFacingError>,
    ) -> everruns_contracts::error::Result<()> {
        self.turn_failed_with_disclosure(turn_id, input_message_id, error, user_error, None)
            .await
    }

    /// `turn_failed` with the applied error-disclosure mode recorded on the
    /// event. `user_error` (and the `error` text shown alongside it) must
    /// already be disclosure-filtered by the caller.
    pub async fn turn_failed_with_disclosure(
        &self,
        turn_id: TurnId,
        input_message_id: MessageId,
        error: &str,
        user_error: Option<&UserFacingError>,
        disclosure: Option<ErrorDisclosure>,
    ) -> everruns_contracts::error::Result<()> {
        self.set_session_status(SessionExecutionState::Idle, "turn_failed")
            .await?;

        self.emit_event(EventRequest::new(
            self.session_id,
            EventContext::turn(turn_id, input_message_id),
            {
                let mut data = TurnFailedData {
                    turn_id,
                    error: error.to_string(),
                    error_code: None,
                    error_fields: None,
                    error_disclosure: disclosure.map(|mode| mode.as_str().to_string()),
                };
                if let Some(user_error) = user_error {
                    user_error.apply_to_event_fields(&mut data.error_code, &mut data.error_fields);
                }
                data
            },
        ))
        .await?;

        self.emit_event(EventRequest::new(
            self.session_id,
            EventContext::turn(turn_id, input_message_id),
            SessionIdledData {
                turn_id,
                iterations: None,
                usage: None,
            },
        ))
        .await
    }

    pub async fn waiting_for_tool_results(&self) -> everruns_contracts::error::Result<()> {
        self.set_session_status(
            SessionExecutionState::WaitingForToolResults,
            "waiting_for_tool_results",
        )
        .await
    }

    pub async fn dependency_blocked(
        &self,
        turn_id: TurnId,
        input_message_id: MessageId,
        blocker: DependencyBlocker,
    ) -> everruns_contracts::error::Result<()> {
        let user_error = UserFacingError::new(blocker.error_code())
            .with_field(
                "dependency",
                match blocker {
                    DependencyBlocker::HarnessArchived | DependencyBlocker::HarnessDeleted => {
                        "harness"
                    }
                    DependencyBlocker::AgentArchived | DependencyBlocker::AgentDeleted => "agent",
                },
            )
            .with_field(
                "state",
                match blocker {
                    DependencyBlocker::HarnessArchived | DependencyBlocker::AgentArchived => {
                        "archived"
                    }
                    DependencyBlocker::HarnessDeleted | DependencyBlocker::AgentDeleted => {
                        "deleted"
                    }
                },
            );
        let mut error_message = RuntimeMessage::assistant(blocker.message());
        let mut metadata = std::collections::HashMap::new();
        user_error.apply_to_message_metadata(&mut metadata);
        error_message.metadata = Some(metadata);

        self.emit_event(EventRequest::new(
            self.session_id,
            EventContext::turn(turn_id, input_message_id),
            OutputMessageCompletedData::new(error_message).with_user_facing_error(&user_error),
        ))
        .await?;

        self.turn_failed(
            turn_id,
            input_message_id,
            blocker.message(),
            Some(&user_error),
        )
        .await
    }
}

pub async fn detect_dependency_blocker<A: RuntimeHostAdapter>(
    adapter: &A,
    org_id: i64,
    harness_id: HarnessId,
    agent_id: Option<AgentId>,
) -> everruns_contracts::error::Result<Option<DependencyBlocker>> {
    let harness_store = adapter.harness_store(org_id);
    let agent_store = adapter.agent_store(org_id);
    if let Some(blocker) = harness_store.get_harness_blocker(harness_id).await? {
        return Ok(Some(blocker));
    }
    if let Some(agent_id) = agent_id
        && let Some(blocker) = agent_store.get_agent_blocker(agent_id).await?
    {
        return Ok(Some(blocker));
    }
    Ok(None)
}

/// One prompt-policy chain per admission batch. Resolve before loading any
/// provider context or automatic knowledge, and read text only for active hooks.
pub(super) struct PromptHooks {
    hooks: Vec<Arc<dyn crate::lifecycle_hooks::TurnLifecycleHook>>,
    /// Portable plugin `SessionStart` handlers; set for root sessions only.
    session_start: Vec<Arc<dyn crate::lifecycle_hooks::TurnLifecycleHook>>,
    context: crate::lifecycle_hooks::TurnHookContext,
}

impl PromptHooks {
    async fn for_reason(
        adapter: &impl RuntimeHostAdapter,
        phase: &PhaseServices,
        input: &ReasonInput,
    ) -> Option<Self> {
        let (configs, root) = lifecycle_session(adapter, phase.org_id, phase.session_id, input.harness_id, input.agent_id)
            .await.inspect_err(|error| {
                warn!(session_id = %phase.session_id, %error, "failed to resolve user_prompt_submit hooks");
            }).ok()?;
        Self::new(
            adapter,
            phase.org_id,
            phase.session_id,
            input.context.turn_id,
            input.agent_id,
            &configs,
            &phase.session,
            root,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn new(
        adapter: &impl RuntimeHostAdapter,
        org_id: i64,
        session_id: SessionId,
        turn_id: TurnId,
        agent_id: Option<AgentId>,
        configs: &[everruns_contracts::CapabilityRef],
        session: &SessionServices,
        with_session_start: bool,
    ) -> Option<Self> {
        let specs = finalize_specs_from_configs(
            configs,
            &adapter.capability_registry(),
            session.augmentor.as_deref(),
        );
        let hooks = crate::lifecycle_hooks::build_turn_lifecycle_hooks(
            &specs,
            crate::user_hook_types::HookEvent::UserPromptSubmit,
            adapter.bash_hook_dispatcher(org_id),
        );
        // User-config `session_start` hooks are advisory and fire when the
        // server creates the session. Portable ones contribute context to the
        // first model request, so they run here, at the first reason.
        let session_start = if with_session_start {
            let portable: Vec<_> = specs
                .iter()
                .filter(|spec| {
                    matches!(
                        spec.executor,
                        crate::user_hook_types::ExecutorSpec::Portable(_)
                    )
                })
                .cloned()
                .collect();
            crate::lifecycle_hooks::build_turn_lifecycle_hooks(
                &portable,
                crate::user_hook_types::HookEvent::SessionStart,
                adapter.bash_hook_dispatcher(org_id),
            )
        } else {
            Vec::new()
        };
        (!hooks.is_empty() || !session_start.is_empty()).then(|| Self {
            hooks,
            session_start,
            context: crate::lifecycle_hooks::TurnHookContext {
                session_id,
                turn_id: Some(turn_id),
                org_id: org_public_id_from_internal(org_id).parse().ok(),
                agent_id: agent_id.map(|a| a.to_string()),
            },
        })
    }

    /// Portable `SessionStart` context for the first model request.
    async fn session_start_context(&self) -> Vec<String> {
        crate::lifecycle_hooks::run_session_start_hooks(&self.session_start, &self.context).await
    }

    pub(super) async fn check(&self, text: &str) -> crate::lifecycle_hooks::UserPromptDecision {
        crate::lifecycle_hooks::run_user_prompt_submit_hooks(
            &self.hooks,
            &self.context,
            text.to_owned(),
        )
        .await
    }
}

/// Portable plugin `Stop` handlers for a root session's finishing turn, with
/// the context they run under. Empty for subagent sessions: a child's answer
/// goes back to its parent, which is the one about to stop.
pub(super) async fn portable_stop_hooks<A: RuntimeHostAdapter>(
    adapter: &A,
    drive: &super::turn_loop::TurnDrive,
) -> Option<(
    Vec<Arc<dyn crate::lifecycle_hooks::TurnLifecycleHook>>,
    crate::lifecycle_hooks::TurnHookContext,
)> {
    let (configs, root) = lifecycle_session(
        adapter,
        drive.org_id,
        drive.session_id,
        drive.harness_id,
        drive.agent_id,
    )
    .await
    .inspect_err(|error| {
        warn!(session_id = %drive.session_id, %error, "failed to resolve stop hooks");
    })
    .ok()?;
    if !root
        || !configs
            .iter()
            .any(|config| everruns_contracts::is_plugin_capability(config.capability_id()))
    {
        return None;
    }
    let phase = PhaseServices::resolve(adapter, drive.org_id, drive.session_id, drive.agent_id);
    let specs = finalize_specs_from_configs(
        &configs,
        &adapter.capability_registry(),
        phase.session.augmentor.as_deref(),
    );
    let hooks = crate::lifecycle_hooks::build_turn_lifecycle_hooks(
        &specs,
        crate::user_hook_types::HookEvent::Stop,
        adapter.bash_hook_dispatcher(drive.org_id),
    );
    (!hooks.is_empty()).then(|| {
        (
            hooks,
            crate::lifecycle_hooks::TurnHookContext {
                session_id: drive.session_id,
                turn_id: Some(drive.turn_id),
                org_id: org_public_id_from_internal(drive.org_id).parse().ok(),
                agent_id: drive.agent_id.map(|a| a.to_string()),
            },
        )
    })
}

pub async fn execute_reason_activity<A: RuntimeHostAdapter>(
    adapter: &A,
    org_id: i64,
    input: ReasonInput,
) -> everruns_contracts::error::Result<ReasonResult> {
    let prompt_message_ids = (input.iteration <= 1)
        .then_some(input.context.input_message_id)
        .into_iter()
        .collect();
    execute_reason_activity_with_prompt_messages(adapter, org_id, input, prompt_message_ids).await
}

/// A reason result for a turn that ends before the model runs.
fn blocked_reason_result(text: String, error: &str) -> ReasonResult {
    ReasonResult {
        text,
        max_iterations: crate::turn_agent::default_max_iterations(),
        error: Some(error.to_string()),
        ..Default::default()
    }
}

/// Execute a reason activity while applying `user_prompt_submit` hooks to the
/// supplied messages. Hosts that inject synthetic user messages between reason
/// iterations must include their ids here so they cross the same policy
/// boundary as the turn's original input.
pub async fn execute_reason_activity_with_prompt_messages<A: RuntimeHostAdapter>(
    adapter: &A,
    org_id: i64,
    input: ReasonInput,
    prompt_message_ids: Vec<MessageId>,
) -> everruns_contracts::error::Result<ReasonResult> {
    run_reason(
        &mut RuntimeSessionLifecycle::new(adapter.clone(), org_id, input.context.session_id),
        input,
        prompt_message_ids,
        #[cfg(not(target_arch = "wasm32"))]
        None,
    )
    .await
}

pub(super) async fn run_reason<A: RuntimeHostAdapter>(
    lifecycle: &mut RuntimeSessionLifecycle<A>,
    input: ReasonInput,
    prompt_message_ids: Vec<MessageId>,
    #[cfg(not(target_arch = "wasm32"))] step: Option<super::async_results::Step<'_>>,
) -> everruns_contracts::error::Result<ReasonResult> {
    let adapter = &lifecycle.adapter;
    let org_id = lifecycle.org_id;
    if let Some(blocker) =
        detect_dependency_blocker(adapter, org_id, input.harness_id, input.agent_id).await?
    {
        lifecycle
            .dependency_blocked(
                input.context.turn_id,
                input.context.input_message_id,
                blocker,
            )
            .await?;
        return Ok(blocked_reason_result(
            blocker.message().to_string(),
            "dependency_unavailable",
        ));
    }

    let phase = PhaseServices::resolve(adapter, org_id, input.context.session_id, input.agent_id);
    let budget_steer =
        match crate::host::budget_gate::before_reason(adapter, &phase.policies, &input).await? {
            crate::host::budget_gate::BeforeReason::Stop(stopped) => return Ok(*stopped),
            crate::host::budget_gate::BeforeReason::Go { steer } => steer,
        };

    // A `Block` aborts the turn via the `dependency_blocked` failure path. Hosts pass the
    // original input and later synthetic user messages, so every one crosses this boundary.
    let mut user_prompt_message_overrides = Vec::new();
    // Portable `additional_context` per prompt message, delivered with that
    // message on this model request only (Agent Plugins §7.3.5 leaves
    // persistence to the client; stored history keeps the original input).
    let mut prompt_hook_context: Vec<(MessageId, &'static str, Vec<String>)> = Vec::new();
    let mut prompt_hooks = None;
    if !prompt_message_ids.is_empty()
        && let Some(hooks) = PromptHooks::for_reason(adapter, &phase, &input).await
    {
        for message_id in prompt_message_ids {
            let original = adapter
                .message_store()
                .get(phase.session_id, message_id)
                .await?
                .map(|m| m.content_to_llm_string())
                .unwrap_or_default();
            match hooks.check(&original).await {
                crate::lifecycle_hooks::UserPromptDecision::Block {
                    reason,
                    user_message,
                } => {
                    lifecycle
                        .user_prompt_blocked(
                            input.context.turn_id,
                            input.context.input_message_id,
                            &reason,
                            user_message.as_deref(),
                        )
                        .await?;
                    return Ok(blocked_reason_result(
                        user_message.unwrap_or(reason),
                        "blocked_by_user_prompt_hook",
                    ));
                }
                crate::lifecycle_hooks::UserPromptDecision::Continue { message, context } => {
                    if message != original {
                        user_prompt_message_overrides.push((message_id, message));
                    }
                    if !context.is_empty() {
                        prompt_hook_context.push((message_id, "UserPromptSubmit", context));
                    }
                }
            }
        }
        prompt_hooks = Some(hooks);
    }
    // Validate the executor-side registry before ReasonAtom exposes its tool
    // definitions to the model. This catches host wiring errors as
    // configuration failures instead of late tool-call failures.
    let mut turn_inputs = adapter
        .load_resolved_turn_for_execution(
            org_id,
            input.context.session_id,
            input.context.input_message_id,
        )
        .await?;
    let validation_capabilities = load_execution_capabilities(
        adapter,
        &phase,
        execution_capabilities::Surface::Model(&turn_inputs.snapshot),
    )
    .await?;
    // Blueprint validation builds only a tool registry. It cannot supply
    // lifecycle hooks, so use the ordinary recovery lookup for that path.
    if turn_inputs.snapshot.blueprint_id.is_none() {
        lifecycle.end_configs = Some(validation_capabilities.resolved_capabilities.clone());
    }
    let query_history_allowed = validation_capabilities
        .tool_registry
        .get("query_history")
        .is_some();
    let validation_services = runtime_tool_context_services(
        adapter,
        &phase,
        Some(Arc::new(validation_capabilities.tool_registry.clone())),
        None,
        RuntimeToolCapabilityContext {
            subagent_nesting_policy: validation_capabilities.subagent_nesting_policy,
            resolved_capabilities: validation_capabilities.resolved_capabilities.clone(),
        },
    );
    validation_capabilities
        .tool_registry
        .validate_context_services(&validation_services)?;

    reason_surface::augment_reason_tools(adapter, &phase, &mut turn_inputs.mcp_tool_definitions)
        .await?;
    let hidden = reason_surface::hidden_reason_capabilities(adapter, &phase).await?;
    let reason_capability_registry =
        reason_surface::reason_capability_registry(adapter, query_history_allowed, &hidden);
    let context_resolver = crate::host::runtime_context::StoreTurnContextResolver::new(
        adapter.harness_store(org_id),
        adapter.agent_store(org_id),
        adapter.session_store(org_id),
        adapter.message_store(),
        adapter.provider_store(org_id),
        reason_capability_registry.clone(),
        adapter.driver_registry(),
    )
    .with_file_store(adapter.file_store(org_id))
    .with_hosted_mcp_resolver(adapter.hosted_mcp_resolver(
        org_id,
        input.context.session_id,
        input.agent_id,
        input.context.input_message_id,
    ))
    .with_web_search_settings(phase.session.connections.clone());
    let context_resolver = match phase.session.storage.clone() {
        Some(store) => context_resolver.with_session_storage(store),
        None => context_resolver,
    };
    let causes = causal::reason_causes(&turn_inputs.messages, input.context.input_message_id);
    let mut atom = ReasonAtom::new(
        context_resolver,
        adapter.message_store(),
        reason_capability_registry.clone(),
        adapter.event_emitter(),
    )
    .with_causal_context(causes);
    // A host without an upload store keeps attachments in the session's own
    // files; read them back from there.
    let session_attachments = || {
        Arc::new(crate::host::SessionAttachmentFiles::for_session(
            adapter.file_store(org_id),
            &input.context,
        ))
    };
    let model_services = adapter.model_services(org_id);
    let recovery = adapter.recovery();
    atom = match model_services.image_resolver {
        Some(image_resolver) => atom.with_image_resolver(image_resolver),
        None => atom.with_image_resolver(session_attachments()),
    };
    atom = match model_services.file_resolver {
        Some(file_resolver) => atom.with_file_resolver(file_resolver),
        None => atom.with_file_resolver(session_attachments()),
    };
    if let Some(timeout) = model_services.provider_stall_timeout {
        atom = atom.with_provider_stall_timeout(timeout);
    }
    if let Some(config) = model_services.provider_retry_config {
        atom = atom.with_provider_retry_config(config);
    }
    if let Some(store) = recovery.partial_stream_store {
        atom = atom.with_partial_stream_store(store);
    }
    if let Some(store) = recovery.durable_tool_result_store {
        atom = atom.with_durable_tool_result_store(store);
    }
    if let Some(registry) = phase.session.tasks.clone() {
        atom = atom.with_session_task_registry(registry);
    }
    if let Some(store) = recovery.compaction_checkpoint_store.clone() {
        atom = atom.with_compaction_checkpoint_store(store);
    }
    if let Some(handle) = phase.effort.live {
        atom = atom.with_reasoning_effort_handle(handle);
    }
    if let Some(utility_llm_service) = validation_services.utility_llm_service.clone() {
        atom = atom.with_utility_llm_service(utility_llm_service);
    }
    // Output-stage jev checks ask the source the org picked (system_decisions).
    let decisions = crate::system_decisions::for_turn(&validation_services, &input.context);
    if let Some(decisions) = decisions {
        atom = atom.with_decisions(decisions);
    }
    // Output-stage `mcp` guardrail checks call the session's scoped MCP servers,
    // scoped to the same tool definitions the act phase allows (EVE-572).
    if !turn_inputs.mcp_tool_definitions.is_empty()
        && let Some(mcp) = adapter
            .mcp_executor(org_id, input.context.session_id, input.agent_id)
            .await
    {
        atom = atom.with_mcp_invoker(Arc::new(crate::ScopedMcpToolInvoker::new(
            &turn_inputs.mcp_tool_definitions,
            mcp,
        )));
    }
    // Schedule store powers the `usage_limit_auto_continue` capability, which
    // schedules a continuation after a provider usage limit resets.
    if let Some(schedule_store) = validation_services.schedule_store.clone() {
        atom = atom.with_schedule_store(schedule_store);
    }

    // A host whose checkpoint store knows its newest checkpoint lets the
    // turn load only the history after it.
    let floor = match recovery.compaction_checkpoint_store {
        Some(store) => store
            .latest_source_sequence(input.context.session_id)
            .await?
            .map(|after_sequence| crate::HistoryFloor {
                after_sequence,
                input_message_id: Some(input.context.input_message_id),
            }),
        None => None,
    };
    let mut assembled = crate::host::runtime_context::assemble_turn_context_after(
        turn_inputs.snapshot,
        adapter.message_store().as_ref(),
        adapter.provider_store(org_id).as_ref(),
        &reason_capability_registry,
        &adapter.driver_registry(),
        &turn_inputs.mcp_tool_definitions,
        Some(adapter.file_store(org_id)),
        // Lets `channel_context` read the session's persisted ThreadContext at
        // prompt-assembly time (EVE-977). `None` when the adapter has no store;
        // the capability then contributes nothing.
        phase.session.storage.clone(),
        floor,
    )
    .await?;
    let input = ReasonInput {
        mcp_tool_definitions: turn_inputs.mcp_tool_definitions,
        ..input
    };

    if !user_prompt_message_overrides.is_empty() {
        for (message_id, message_override) in user_prompt_message_overrides {
            let message = assembled
                .messages
                .iter_mut()
                .find(|message| message.id == message_id)
                .ok_or_else(|| {
                    everruns_contracts::error::AgentLoopError::config(
                        "user_prompt_submit mutation: input message not found in assembled context",
                    )
                })?;

            // Apply enforcement mutations to provider context only, retaining
            // persisted history as an audit record of the original content.
            message
                .content
                .retain(|part| !matches!(part, ContentPart::Text(_)));
            message
                .content
                .insert(0, ContentPart::text(message_override));
        }
    }
    // Portable `SessionStart` runs once, before the first model request of a
    // root session: the first reason of a session that has no reply yet.
    if let Some(hooks) = &prompt_hooks
        && input.iteration <= 1
        && !hooks.session_start.is_empty()
        && !crate::lifecycle_hooks::has_reply(&assembled.messages)
    {
        let context = hooks.session_start_context().await;
        if !context.is_empty() {
            prompt_hook_context
                .insert(0, (input.context.input_message_id, "SessionStart", context));
        }
    }
    for (message_id, event, context) in prompt_hook_context {
        append_hook_context(&mut assembled.messages, message_id, event, &context);
    }
    // A usage policy's rate rule saw this work spending fast: tell the model
    // on this request only, on the newest message (stored history is
    // untouched; the `budget.warning` event records the note).
    if let Some(note) = budget_steer
        && let Some(last) = assembled.messages.last_mut()
    {
        last.content.push(ContentPart::text(format!(
            "<usage_check>\n{note}\n</usage_check>"
        )));
    }
    // A model switch is otherwise visible only in `llm.generation`, which is
    // diagnostic and off the reading path. Mark it here, where every host —
    // the durable worker and the in-process framework runtime alike — resolves
    // the turn's model, rather than at one API's message-create path.
    if input.iteration <= 1 {
        emit_model_change_if_switched(adapter, org_id, &input, &assembled).await;
    }

    crate::host::reason_backend::execute_reason(
        adapter,
        org_id,
        input,
        assembled,
        atom,
        #[cfg(not(target_arch = "wasm32"))]
        step,
    )
    .await
}

/// Add portable hook context to one message of the provider context. The
/// stored message is untouched; the tag names the event that supplied it.
fn append_hook_context(
    messages: &mut [RuntimeMessage],
    message_id: MessageId,
    event: &str,
    context: &[String],
) {
    let Some(message) = messages.iter_mut().find(|message| message.id == message_id) else {
        warn!(%message_id, event, "plugin hook context has no message to attach to; dropped");
        return;
    };
    message.content.push(ContentPart::text(format!(
        "<plugin_hook_context event=\"{event}\">\n{}\n</plugin_hook_context>",
        context.join("\n\n")
    )));
}

#[path = "host/act_backend.rs"]
mod act_backend;
pub use act_backend::execute_act_activity;
pub(crate) use act_backend::{ActDispatch, dispatch_act};

#[path = "host/email_policy.rs"]
mod email_policy;
#[path = "host/execution_capabilities.rs"]
mod execution_capabilities;
use execution_capabilities::load_execution_capabilities;
#[path = "host/reason_surface.rs"]
mod reason_surface;
pub(crate) use reason_surface::reason_turn_context;

#[path = "host/model_switch.rs"]
mod model_switch;
use model_switch::emit_model_change_if_switched;
#[path = "host/causal.rs"]
mod causal;
