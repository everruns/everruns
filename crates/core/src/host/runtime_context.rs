//! Store-backed turn-context resolution for runtime hosts.

use std::sync::Arc;

use crate::ResolvedExecutionSnapshot;
use crate::capabilities::{
    CapabilityRegistry, collect_message_filters_only, collect_message_filters_only_with_context,
    provider_managed_reduction_budget,
};
use crate::execution_loading::{AgentStore, HarnessStore, SessionStore};
use crate::message::{RuntimeMessage, RuntimeMessageRole};
use crate::message_filter::MessageQuery;
use crate::message_retriever::{MessageHistory, MessageRetriever};
use crate::provider_resolution::ProviderStore;
use crate::runtime_context::{
    AssembledTurnContext, HistoryFloor, ResolvedModelExecution, ResolvedTurnContextInput,
    TurnContextRequest, TurnContextResolver, assemble_resolved_turn_context,
    resolve_snapshot_capabilities,
};
use crate::session_files::SessionFileSystem;
use everruns_contracts::driver_registry::{ChatDriver, DriverRegistry};
use everruns_contracts::error::{AgentLoopError, Result};
use everruns_contracts::hosted_mcp::{HostedMcpDriver, HostedMcpResolver};
use everruns_contracts::model_spec::ModelSpec;
use everruns_contracts::native_web_search::NATIVE_WEB_SEARCH_OPTION;
use everruns_contracts::provider::DriverId;
use everruns_contracts::runtime::connection_services::UserConnectionResolver;
use everruns_contracts::runtime::web_search::{
    cached_web_search_settings, resolve_native_web_search,
};
use everruns_contracts::tool_types::ToolDefinition;
use everruns_contracts::typed_id::{AgentId, HarnessId, ModelId, SessionId};

use crate::host::execution_snapshot::load_execution_snapshot;

/// Store-backed resolver used by direct atom callers and custom hosts.
#[derive(Clone)]
pub struct StoreTurnContextResolver {
    harness_store: Arc<dyn HarnessStore>,
    agent_store: Arc<dyn AgentStore>,
    session_store: Arc<dyn SessionStore>,
    message_retriever: Arc<dyn MessageRetriever>,
    provider_store: Arc<dyn ProviderStore>,
    capability_registry: CapabilityRegistry,
    driver_registry: DriverRegistry,
    file_store: Option<Arc<dyn SessionFileSystem>>,
    session_storage: Option<Arc<dyn crate::session_services::SessionStorageStore>>,
    hosted_mcp: Option<Arc<dyn HostedMcpResolver>>,
    web_search_settings: Option<Arc<dyn UserConnectionResolver>>,
}

impl StoreTurnContextResolver {
    /// Construct a resolver from org-scoped runtime stores and registries.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        harness_store: Arc<dyn HarnessStore>,
        agent_store: Arc<dyn AgentStore>,
        session_store: Arc<dyn SessionStore>,
        message_retriever: Arc<dyn MessageRetriever>,
        provider_store: Arc<dyn ProviderStore>,
        capability_registry: CapabilityRegistry,
        driver_registry: DriverRegistry,
    ) -> Self {
        Self {
            harness_store,
            agent_store,
            session_store,
            message_retriever,
            provider_store,
            capability_registry,
            driver_registry,
            file_store: None,
            session_storage: None,
            hosted_mcp: None,
            web_search_settings: None,
        }
    }

    /// Supply the session filesystem used by dynamic prompt capabilities.
    pub fn with_file_store(mut self, file_store: Arc<dyn SessionFileSystem>) -> Self {
        self.file_store = Some(file_store);
        self
    }

    /// Supply the session key/value store read by prompt capabilities whose
    /// contribution is persisted session state — `channel_context` and the
    /// `ThreadContext` it renders (EVE-977).
    pub fn with_session_storage(
        mut self,
        session_storage: Arc<dyn crate::session_services::SessionStorageStore>,
    ) -> Self {
        self.session_storage = Some(session_storage);
        self
    }

    /// Resolve registered MCP servers that OpenAI calls as a hosted tool
    /// (EVE-1115). Without it such servers fail the turn with a clear error.
    pub fn with_hosted_mcp_resolver(
        mut self,
        resolver: Option<Arc<dyn HostedMcpResolver>>,
    ) -> Self {
        self.hosted_mcp = resolver;
        self
    }

    /// Read the organization's web search defaults for native search. Each
    /// turn then asks the model for its own search only while native comes
    /// first in the agent's plan under the current defaults. Without it the
    /// built-in defaults apply (Automatic, native allowed).
    pub fn with_web_search_settings(
        mut self,
        resolver: Option<Arc<dyn UserConnectionResolver>>,
    ) -> Self {
        self.web_search_settings = resolver;
        self
    }
}

#[async_trait::async_trait]
impl TurnContextResolver for StoreTurnContextResolver {
    async fn resolve_turn_context(
        &self,
        request: TurnContextRequest,
    ) -> Result<AssembledTurnContext> {
        let snapshot = load_execution_snapshot(
            self.harness_store.as_ref(),
            self.agent_store.as_ref(),
            self.session_store.as_ref(),
            request.session_id,
        )
        .await?;
        validate_requested_topology(&snapshot, request.harness_id, request.agent_id)?;
        let mut assembled = assemble_from_snapshot(
            snapshot,
            self.message_retriever.as_ref(),
            self.provider_store.as_ref(),
            &self.capability_registry,
            &self.driver_registry,
            &request.mcp_tool_definitions,
            self.file_store.clone(),
            self.session_storage.clone(),
            request.allow_provider_managed_reduction,
            AssemblyMode::RequireMessages,
            None,
        )
        .await?;
        // Native web search is decided per turn against the organization's
        // current defaults, so a changed default or Automatic order reaches
        // running sessions (cached for WEB_SEARCH_SETTINGS_TTL).
        let options = &mut assembled.turn_agent.driver_options;
        if let Some(resolver) = &self.web_search_settings
            && options.contains_key(NATIVE_WEB_SEARCH_OPTION)
        {
            let key = format!("session:{}", request.session_id);
            let org = cached_web_search_settings(resolver.as_ref(), &key, request.session_id).await;
            resolve_native_web_search(options, org.as_deref());
        }
        // Credentials join the call inside the driver, below the engine, so
        // they never reach events or the persisted config.
        if let Some(resolver) = &self.hosted_mcp {
            let driver = assembled.model.driver.clone();
            assembled.model.driver = Arc::new(HostedMcpDriver::new(driver, resolver.clone()));
        }
        Ok(assembled)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum AssemblyMode {
    RequireMessages,
    AllowEmptyMessages,
}

#[allow(clippy::too_many_arguments)]
/// Load and assemble a reason context, requiring at least one model-visible
/// message.
pub async fn assemble_turn_context(
    harness_store: &dyn HarnessStore,
    agent_store: &dyn AgentStore,
    session_store: &dyn SessionStore,
    message_retriever: &dyn MessageRetriever,
    provider_store: &dyn ProviderStore,
    capability_registry: &CapabilityRegistry,
    driver_registry: &DriverRegistry,
    session_id: SessionId,
    harness_id: HarnessId,
    agent_id: Option<AgentId>,
    mcp_tool_definitions: &[ToolDefinition],
    file_store: Option<Arc<dyn SessionFileSystem>>,
    session_storage: Option<Arc<dyn crate::session_services::SessionStorageStore>>,
) -> Result<AssembledTurnContext> {
    let snapshot =
        load_execution_snapshot(harness_store, agent_store, session_store, session_id).await?;
    validate_requested_topology(&snapshot, harness_id, agent_id)?;
    assemble_from_snapshot(
        snapshot,
        message_retriever,
        provider_store,
        capability_registry,
        driver_registry,
        mcp_tool_definitions,
        file_store,
        session_storage,
        true,
        AssemblyMode::RequireMessages,
        None,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
/// Load and assemble a context for inspection, allowing empty history.
pub async fn inspect_turn_context(
    harness_store: &dyn HarnessStore,
    agent_store: &dyn AgentStore,
    session_store: &dyn SessionStore,
    message_retriever: &dyn MessageRetriever,
    provider_store: &dyn ProviderStore,
    capability_registry: &CapabilityRegistry,
    driver_registry: &DriverRegistry,
    session_id: SessionId,
    harness_id: HarnessId,
    agent_id: Option<AgentId>,
    mcp_tool_definitions: &[ToolDefinition],
    file_store: Option<Arc<dyn SessionFileSystem>>,
    session_storage: Option<Arc<dyn crate::session_services::SessionStorageStore>>,
) -> Result<AssembledTurnContext> {
    let snapshot =
        load_execution_snapshot(harness_store, agent_store, session_store, session_id).await?;
    validate_requested_topology(&snapshot, harness_id, agent_id)?;
    assemble_from_snapshot(
        snapshot,
        message_retriever,
        provider_store,
        capability_registry,
        driver_registry,
        mcp_tool_definitions,
        file_store,
        session_storage,
        true,
        AssemblyMode::AllowEmptyMessages,
        None,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn inspect_turn_context_for_session(
    harness_store: &dyn HarnessStore,
    agent_store: &dyn AgentStore,
    session_store: &dyn SessionStore,
    message_retriever: &dyn MessageRetriever,
    provider_store: &dyn ProviderStore,
    capability_registry: &CapabilityRegistry,
    driver_registry: &DriverRegistry,
    session_id: SessionId,
    mcp_tool_definitions: &[ToolDefinition],
    file_store: Option<Arc<dyn SessionFileSystem>>,
    session_storage: Option<Arc<dyn crate::session_services::SessionStorageStore>>,
) -> Result<AssembledTurnContext> {
    let snapshot =
        load_execution_snapshot(harness_store, agent_store, session_store, session_id).await?;
    assemble_from_snapshot(
        snapshot,
        message_retriever,
        provider_store,
        capability_registry,
        driver_registry,
        mcp_tool_definitions,
        file_store,
        session_storage,
        true,
        AssemblyMode::AllowEmptyMessages,
        None,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
/// Assemble a reason context from a snapshot a host already loaded.
pub async fn assemble_turn_context_from_snapshot(
    snapshot: ResolvedExecutionSnapshot,
    message_retriever: &dyn MessageRetriever,
    provider_store: &dyn ProviderStore,
    capability_registry: &CapabilityRegistry,
    driver_registry: &DriverRegistry,
    mcp_tool_definitions: &[ToolDefinition],
    file_store: Option<Arc<dyn SessionFileSystem>>,
    session_storage: Option<Arc<dyn crate::session_services::SessionStorageStore>>,
) -> Result<AssembledTurnContext> {
    assemble_turn_context_after(
        snapshot,
        message_retriever,
        provider_store,
        capability_registry,
        driver_registry,
        mcp_tool_definitions,
        file_store,
        session_storage,
        None,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
/// [`assemble_turn_context_from_snapshot`], loading only the history after
/// `floor`, and the turn's input, when it is set.
pub(crate) async fn assemble_turn_context_after(
    snapshot: ResolvedExecutionSnapshot,
    message_retriever: &dyn MessageRetriever,
    provider_store: &dyn ProviderStore,
    capability_registry: &CapabilityRegistry,
    driver_registry: &DriverRegistry,
    mcp_tool_definitions: &[ToolDefinition],
    file_store: Option<Arc<dyn SessionFileSystem>>,
    session_storage: Option<Arc<dyn crate::session_services::SessionStorageStore>>,
    floor: Option<HistoryFloor>,
) -> Result<AssembledTurnContext> {
    assemble_from_snapshot(
        snapshot,
        message_retriever,
        provider_store,
        capability_registry,
        driver_registry,
        mcp_tool_definitions,
        file_store,
        session_storage,
        true,
        AssemblyMode::RequireMessages,
        floor,
    )
    .await
}

/// The filtered history for `query`: after `floor` when it is set, with the
/// turn's input in front when the floor covers it, otherwise all of it.
/// Returns the floor used.
///
/// Decision (2026-12-31): a checkpoint taken mid-turn covers the turn's own
/// input. Loading everything for that one message cost a 77,000-event session
/// 34 seconds before every model call for the rest of the turn.
async fn load_history(
    message_retriever: &dyn MessageRetriever,
    query: MessageQuery,
    floor: Option<HistoryFloor>,
) -> Result<(MessageHistory, Option<i64>)> {
    if let Some(floor) = floor {
        let after = query.after_sequence.map_or(floor.after_sequence, |after| {
            after.max(floor.after_sequence)
        });
        let mut history = message_retriever
            .load_filtered_history(query.clone().after_sequence(after))
            .await?;
        if !history.messages.is_empty() {
            let covered = floor
                .input_message_id
                .filter(|id| history.messages.iter().all(|message| message.id != *id));
            let Some(id) = covered else {
                return Ok((history, Some(after)));
            };
            if let Some(input) = message_retriever.get(query.session_id, id).await? {
                history.messages.insert(0, input);
                return Ok((history, Some(after)));
            }
        }
    }
    Ok((message_retriever.load_filtered_history(query).await?, None))
}

#[allow(clippy::too_many_arguments)]
async fn assemble_from_snapshot(
    snapshot: ResolvedExecutionSnapshot,
    message_retriever: &dyn MessageRetriever,
    provider_store: &dyn ProviderStore,
    capability_registry: &CapabilityRegistry,
    driver_registry: &DriverRegistry,
    mcp_tool_definitions: &[ToolDefinition],
    file_store: Option<Arc<dyn SessionFileSystem>>,
    session_storage: Option<Arc<dyn crate::session_services::SessionStorageStore>>,
    allow_provider_managed_reduction: bool,
    mode: AssemblyMode,
    floor: Option<HistoryFloor>,
) -> Result<AssembledTurnContext> {
    let resolved = resolve_snapshot_capabilities(&snapshot, capability_registry);
    let filters = collect_message_filters_only(
        &resolved.effective_overlay.capabilities,
        capability_registry,
    );
    let mut query = MessageQuery::new(snapshot.session_id);
    filters.apply_message_filters(&mut query);
    let (initial_history, mut message_floor) =
        load_history(message_retriever, query, floor).await?;
    let mut messages = initial_history.messages.clone();
    filters.apply_post_load_filters(&mut messages);
    if messages.is_empty() && mode == AssemblyMode::RequireMessages {
        return Err(AgentLoopError::NoMessages);
    }

    let controls_model_id = latest_model_override(&messages);
    let (binding, resolved_model_id) = resolve_model(
        provider_store,
        controls_model_id,
        snapshot.default_model_id,
        snapshot.model_binding.as_ref(),
    )
    .await?;
    let mut model = resolve_model_execution_for_session(
        provider_store,
        driver_registry,
        binding.spec,
        Some(snapshot.session_id),
    )
    .await?;
    model.request_defaults = binding.request_defaults;
    let provider_managed_reduction_option = allow_provider_managed_reduction
        .then(|| {
            provider_managed_reduction_budget(
                &resolved.resolved_capability_configs,
                capability_registry,
            )
        })
        .flatten()
        .and_then(|budget| {
            model.driver.provider_managed_reduction_option(
                &everruns_contracts::ProviderEndpoint::default(),
                &model.model,
                budget,
            )
        });
    model.provider_managed_reduction_option = provider_managed_reduction_option;
    if let Some((run, call_id)) = super::script_run::requested(&messages) {
        // A script run (Shell Code Mode D9) answers in place of the model, and
        // has no provider to reduce history for it.
        model.provider_managed_reduction_option = None;
        model.driver = Arc::new(super::script_run::ScriptRunDriver::new(
            run,
            call_id,
            Arc::clone(&model.driver),
        ));
    }

    let history = if model.provider_managed_reduction_option.is_some() {
        let filters = collect_message_filters_only_with_context(
            &resolved.resolved_capability_configs,
            capability_registry,
            true,
        );
        let mut query = MessageQuery::new(snapshot.session_id);
        filters.apply_message_filters(&mut query);
        let (mut history, floor_used) =
            load_history(message_retriever, query, message_floor.and(floor)).await?;
        message_floor = floor_used;
        filters.apply_post_load_filters(&mut history.messages);
        history
    } else {
        initial_history
    };
    let messages = if model.provider_managed_reduction_option.is_some() {
        history.messages.clone()
    } else {
        messages
    };

    let message_sequences = history.sequences;
    let mut assembled = assemble_resolved_turn_context(
        ResolvedTurnContextInput {
            snapshot,
            messages,
            message_source_sequence: history.source_sequence,
            model,
            resolved_model_id,
            mcp_tool_definitions: mcp_tool_definitions.to_vec(),
        },
        capability_registry,
        file_store,
        session_storage,
    )
    .await?;
    assembled.message_floor = message_floor;
    assembled.message_sequences = message_sequences;
    Ok(assembled)
}

fn validate_requested_topology(
    snapshot: &ResolvedExecutionSnapshot,
    harness_id: HarnessId,
    agent_id: Option<AgentId>,
) -> Result<()> {
    if snapshot.harness_id != harness_id || snapshot.agent_id != agent_id {
        return Err(AgentLoopError::config(format!(
            "resolved topology mismatch for session {}",
            snapshot.session_id
        )));
    }
    Ok(())
}

fn latest_model_override(messages: &[RuntimeMessage]) -> Option<ModelId> {
    messages
        .iter()
        .rev()
        .find(|message| message.role == RuntimeMessageRole::User)
        .and_then(|message| message.controls.as_ref())
        .and_then(|controls| controls.model_id)
}

async fn resolve_model(
    provider_store: &dyn ProviderStore,
    controls_model_id: Option<ModelId>,
    snapshot_model_id: Option<ModelId>,
    snapshot_binding: Option<&everruns_contracts::ModelBinding>,
) -> Result<(everruns_contracts::ModelBinding, Option<ModelId>)> {
    let mut baseline = snapshot_binding
        .cloned()
        .map(|binding| (binding, snapshot_model_id));
    if baseline.is_none()
        && let Some(model_id) = snapshot_model_id
    {
        baseline = provider_store
            .get_model_spec(model_id)
            .await?
            .map(|spec| (spec.into(), Some(model_id)));
    }
    if baseline.is_none() {
        baseline = provider_store
            .get_default_model_binding()
            .await?
            .map(|binding| (binding, None));
    }
    if let Some(model_id) = controls_model_id
        && let Some(spec) = provider_store.get_model_spec(model_id).await?
    {
        // The chat composer includes its selected model id even when unchanged.
        // Retain the baseline effort only for the exact same provider account
        // and model. A real model switch starts with provider defaults.
        let defaults = baseline
            .as_ref()
            .and_then(|(binding, _)| binding.defaults_for(&spec))
            .unwrap_or_default();
        return Ok((
            everruns_contracts::ModelBinding::from(spec).with_request_defaults(defaults),
            Some(model_id),
        ));
    }
    baseline.ok_or_else(AgentLoopError::model_not_configured)
}

/// Resolve provider construction independently from credential-free model identity.
pub(crate) async fn resolve_model_execution(
    provider_store: &dyn ProviderStore,
    driver_registry: &DriverRegistry,
    spec: ModelSpec,
) -> Result<ResolvedModelExecution> {
    resolve_model_execution_for_session(provider_store, driver_registry, spec, None).await
}

pub(crate) async fn resolve_model_execution_for_session(
    provider_store: &dyn ProviderStore,
    driver_registry: &DriverRegistry,
    spec: ModelSpec,
    session: Option<SessionId>,
) -> Result<ResolvedModelExecution> {
    let config = match session {
        Some(session) => {
            provider_store
                .get_provider_config_for_session(&spec.provider, session)
                .await?
        }
        None => provider_store.get_provider_config(&spec.provider).await?,
    }
    .unwrap_or_else(|| {
        everruns_contracts::driver_registry::ProviderConfig::for_provider(
            spec.provider.clone(),
            DriverId::external(spec.provider.as_str()),
        )
    });
    let provider_type = config.provider_type.clone();
    let driver: Arc<dyn ChatDriver> = Arc::from(driver_registry.create_chat_driver(&config)?);
    Ok(ResolvedModelExecution {
        model: spec.model,
        provider: spec.provider,
        provider_type,
        driver,
        request_defaults: everruns_contracts::ModelRequestDefaults::default(),
        provider_managed_reduction_option: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::InMemoryProviderStore;

    #[tokio::test]
    async fn message_model_selection_preserves_defaults_only_for_the_bound_account_and_model() {
        use everruns_contracts::{ModelBinding, ModelRequestDefaults, ReasoningEffort};
        let store = InMemoryProviderStore::new();
        let defaults = ModelRequestDefaults::default().with_reasoning_effort(ReasoningEffort::Low);
        let base =
            ModelBinding::from(ModelSpec::on("east", "shared")).with_request_defaults(defaults);
        store.set_default_model_binding(base.clone()).await;
        let same = ModelId::new();
        let other_account = ModelId::new();
        let other_model = ModelId::new();
        store.add_model(same, base.spec.clone()).await;
        store
            .add_model(other_account, ModelSpec::on("west", "shared"))
            .await;
        store
            .add_model(other_model, ModelSpec::on("east", "different"))
            .await;
        assert_eq!(
            resolve_model(&store, None, None, None).await.unwrap().0,
            base
        );
        assert_eq!(
            resolve_model(&store, Some(same), None, None)
                .await
                .unwrap()
                .0
                .request_defaults,
            defaults
        );
        for id in [other_account, other_model] {
            assert!(
                resolve_model(&store, Some(id), None, None)
                    .await
                    .unwrap()
                    .0
                    .request_defaults
                    .is_empty()
            );
        }
        // A configured harness/agent/session model is its own selection, even
        // when it currently happens to name the organization's default model.
        assert!(
            resolve_model(&store, None, Some(same), None)
                .await
                .unwrap()
                .0
                .request_defaults
                .is_empty()
        );
        assert_eq!(
            resolve_model(&store, Some(same), Some(same), Some(&base))
                .await
                .unwrap()
                .0
                .request_defaults,
            defaults
        );
    }

    #[tokio::test]
    async fn missing_model_resolution_returns_typed_terminal_error() {
        let store = InMemoryProviderStore::new();

        let error = resolve_model(&store, None, None, None).await.unwrap_err();

        assert!(matches!(error, AgentLoopError::ModelNotConfigured));
        assert!(error.is_non_retryable());
    }

    #[tokio::test]
    async fn explicit_model_resolution_wins_over_the_default() {
        let store = InMemoryProviderStore::with_default(ModelSpec::on("default", "fallback")).await;
        let model_id = ModelId::new();
        store
            .add_model(model_id, ModelSpec::on("explicit", "selected"))
            .await;

        let (model, resolved_id) = resolve_model(&store, Some(model_id), None, None)
            .await
            .unwrap();

        assert_eq!(model.spec.provider.as_str(), "explicit");
        assert_eq!(model.spec.model, "selected");
        assert_eq!(resolved_id, Some(model_id));
    }

    #[tokio::test]
    async fn default_model_resolution_has_no_message_override() {
        let store = InMemoryProviderStore::with_default(ModelSpec::on("default", "fallback")).await;

        let (model, resolved_id) = resolve_model(&store, None, None, None).await.unwrap();

        assert_eq!(model.spec.provider.as_str(), "default");
        assert_eq!(model.spec.model, "fallback");
        assert_eq!(resolved_id, None);
    }
}

#[cfg(test)]
#[path = "history_floor_tests.rs"]
mod history_floor_tests;
