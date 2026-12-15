// Runtime-host adapter bridge for the control plane's server-backed activities.
// Decision: the worker runtime exposes first-party adapters from WorkerAdapters to
// the neutral core host execution contract.

use crate::worker_runtime::core::tool_context::ToolContextExtensions;
use crate::worker_runtime::core::{
    CapabilityRegistry, EgressService, ResolvedExecutionSnapshot, SessionExecutionState,
    UtilityLlmService,
};
use crate::worker_runtime::core::{
    connection_services::ProviderCredentialStore, delegation_services::SessionCreationAuthority,
    event_emitter::EventEmitter, execution_loading::AgentStore, execution_loading::HarnessStore,
    execution_loading::SessionStore, file_services::FileResolver,
    image_services::ImageArtifactStore, image_services::ImageResolver,
    provider_resolution::ProviderStore, session_files::SessionFileSystem,
};
use crate::worker_runtime::host::{ResolvedTurnInputs, RuntimeHostAdapter, ToolContextRequest};
use crate::worker_runtime::mcp::{
    McpClient, McpConnection, McpConnectionResolver, McpEndpoint, McpExecutor, NoAuthProvider,
};
use async_trait::async_trait;
use everruns_capabilities::SessionMutator;
use everruns_capabilities::capabilities::PLATFORM_CAPABILITY_ID;
use everruns_capabilities::{
    DurableToolResultStoreExt, KnowledgeIndexSearchExt, KnowledgeStoreExt, PlatformStoreExt,
    PlatformStoreSubagentDelegate, PlatformToolAugmentor, SandboxCheckpointStoreExt,
    SandboxStateStoreExt, SessionSqlDbStoreExt,
};
use everruns_contracts::driver_registry::DriverRegistry;
use everruns_contracts::error::Result;
use everruns_contracts::tool_types::{ConnectionRequired, ConnectionRequiredSubject};
use everruns_contracts::typed_id::{AgentId, MessageId, SessionId};
use std::sync::Arc;
use uuid::Uuid;

use crate::worker_runtime::phase_reads::PhaseReads;
use crate::worker_runtime::worker_adapters::{OrgAdapter, SessionAdapter, WorkerAdapters};
use crate::worker_runtime::write_behind::WriteBehind;

/// GitHub's MCP server feature switches; see the form-deferral decision in
/// `WorkerMcpResolver::resolve`.
const GITHUB_MCP_FEATURES_HEADER: &str = "X-MCP-Features";
const GITHUB_MCP_NO_FORM_DEFERRAL: &str = "mcp_apps_disable_form_deferral";

/// GitHub's hosted MCP server, the only one that reads these switches.
fn is_github_mcp(url: &str) -> bool {
    reqwest::Url::parse(url)
        .ok()
        .and_then(|url| url.host_str().map(|host| host == "api.githubcopilot.com"))
        .unwrap_or(false)
}

/// Resolves an `mcp_*` server prefix to a connection by asking the control
/// plane over gRPC (`get_mcp_server_by_prefix`). The control plane returns a
/// fully resolved descriptor.
///
/// Credential handling:
/// - **API-key** servers carry the decrypted key, which we bake in as a
///   `Bearer` Authorization header.
/// - **OAuth** servers resolve the session's connection token for
///   `oauth_provider_id` via the host's `UserConnectionResolver` and bake it in
///   as a `Bearer` header. Which lookup is used depends on the attachment:
///   - An attachment declaring an acting identity (`actsAs` of `service` or
///     `user`) uses `get_mcp_connection_credential`, which reads exactly one
///     connection store and never falls back to another (EVE-1029).
///   - `user_or_service` reads the person's grant, then the agent's, and the
///     connection carries which one answered so the call's event records it
///     (user MCP servers D4).
///   - An attachment declaring none — legacy org-level MCP servers and inline
///     scoped entries — keeps `get_connection_token`, whose identity-preferring
///     lookup is unchanged, so configs predating `actsAs` behave as they did.
///
///   When no token resolves, *or the lookup errors*, the connection is marked
///   `pending_oauth_provider` so the executor returns a `connection_required`
///   tool result instead of issuing an unauthenticated request that a
///   permissive server might accept.
/// - The client uses `NoAuthProvider`, so auth is always expressed via
///   `headers`.
#[derive(Clone)]
struct WorkerMcpResolver<A: WorkerAdapters> {
    input_message_id: Option<Uuid>,
    adapters: A,
    org_id: i64,
    session_id: Uuid,
    agent_id: Option<AgentId>,
}

fn pending_oauth_connection(
    provider: &str,
    acts_as: crate::worker_runtime::core::McpServerActsAs,
    agent_id: Option<AgentId>,
) -> anyhow::Result<ConnectionRequired> {
    match (acts_as, agent_id) {
        (crate::worker_runtime::core::McpServerActsAs::Service, Some(agent_id)) => {
            Ok(ConnectionRequired::with_setup(
                provider,
                ConnectionRequiredSubject::Agent,
                format!("/agents/{agent_id}?tab=mcp"),
            ))
        }
        (crate::worker_runtime::core::McpServerActsAs::Service, None) => {
            anyhow::bail!("MCP service attachment requires an agent")
        }
        // Neither the person nor the agent has a grant. The agent's login is
        // the one that serves everybody, so the card asks for that (an admin
        // authorizes it); the person can still connect their own instead.
        (crate::worker_runtime::core::McpServerActsAs::UserOrService, Some(agent_id)) => {
            Ok(ConnectionRequired::with_setup(
                provider,
                ConnectionRequiredSubject::Agent,
                format!("/agents/{agent_id}?tab=mcp"),
            ))
        }
        (
            crate::worker_runtime::core::McpServerActsAs::User
            | crate::worker_runtime::core::McpServerActsAs::UserOrService,
            _,
        ) => Ok(ConnectionRequired::with_setup(
            provider,
            ConnectionRequiredSubject::User,
            "/settings/connections",
        )),
        _ => Ok(ConnectionRequired::provider_only(provider)),
    }
}

#[async_trait]
impl<A: WorkerAdapters> McpConnectionResolver for WorkerMcpResolver<A> {
    fn for_execution(&self, id: Uuid) -> Option<Arc<dyn McpConnectionResolver>> {
        let mut bound = self.clone();
        bound.input_message_id = Some(id);
        Some(Arc::new(bound))
    }

    async fn resolve(&self, server_prefix: &str) -> anyhow::Result<Option<McpConnection>> {
        let info = match self.input_message_id {
            Some(id) => {
                self.adapters
                    .get_mcp_server_for_execution(self.org_id, self.session_id, server_prefix, id)
                    .await
            }
            None => {
                self.adapters
                    .get_mcp_server_by_prefix(self.org_id, Some(self.session_id), server_prefix)
                    .await
            }
        }
        .map_err(|e| anyhow::anyhow!(e.to_string()))?;

        let mut headers = info.headers;
        let has_authorization = |headers: &std::collections::HashMap<String, String>| {
            headers
                .keys()
                .any(|k| k.eq_ignore_ascii_case("authorization"))
        };
        if let Some(api_key) = info.api_key
            && !has_authorization(&headers)
        {
            headers.insert("Authorization".to_string(), format!("Bearer {api_key}"));
        }

        let mut pending_oauth_provider = None;
        let mut acted_as = None;
        if info.auth_mode == crate::worker_runtime::core::McpServerAuthMode::OAuth
            && !has_authorization(&headers)
            && let Some(provider) = info.oauth_provider_id.as_deref()
        {
            // Every OAuth lookup uses the attachment's verified acting identity.
            let base = self.adapters.connection_resolver(self.org_id);
            let resolver = self
                .input_message_id
                .and_then(|id| base.for_execution(id))
                .unwrap_or(base);
            let resolver = resolver
                .for_mcp_operation(server_prefix)
                .unwrap_or(resolver);
            // `user_or_service` tries the person's grant, then the agent's;
            // the identity that answered is recorded on the call's event.
            let resolved = resolver
                .get_mcp_connection_credential(self.session_id.into(), provider, info.acts_as)
                .await;

            match resolved {
                Ok(Some(credential)) => {
                    headers.insert(
                        "Authorization".to_string(),
                        format!("Bearer {}", credential.token),
                    );
                    // Decision (2026-11-26): GitHub's MCP server turns a write
                    // (close an issue, edit a pull request) into an MCP Apps
                    // form when the client declares the views extension, and
                    // waits for a person to submit it. An agent acting as its
                    // own GitHub App has no such person: in Slack or a
                    // scheduled run the form is never seen and the write never
                    // happens. Everruns' own tool approvals gate the call, so
                    // ask GitHub to run it. An explicit header on the server
                    // still wins.
                    if credential.acted_as == crate::worker_runtime::core::McpServerActsAs::Service
                        && is_github_mcp(&info.url)
                        && !headers
                            .keys()
                            .any(|k| k.eq_ignore_ascii_case(GITHUB_MCP_FEATURES_HEADER))
                    {
                        headers.insert(
                            GITHUB_MCP_FEATURES_HEADER.to_string(),
                            GITHUB_MCP_NO_FORM_DEFERRAL.to_string(),
                        );
                    }
                    acted_as = Some(credential.acted_as);
                }
                Ok(None) => {
                    pending_oauth_provider = Some(pending_oauth_connection(
                        provider,
                        info.acts_as,
                        self.agent_id,
                    )?);
                }
                Err(error) => {
                    tracing::warn!(
                        server = %info.name,
                        provider,
                        %error,
                        "failed to resolve MCP OAuth connection token"
                    );
                    pending_oauth_provider = Some(pending_oauth_connection(
                        provider,
                        info.acts_as,
                        self.agent_id,
                    )?);
                }
            }
        }

        Ok(Some(McpConnection {
            name: info.name,
            endpoint: McpEndpoint::Http {
                url: info.url,
                headers,
            },
            auth_mode: info.auth_mode,
            protocol_mode: info.protocol_mode,
            elicitation_policy: info.elicitation_policy,
            tool_timeout_ms: info.tool_timeout_ms,
            oauth_provider_id: info.oauth_provider_id,
            pending_oauth_provider,
            // `never` turns a missing grant into a plain tool error with the
            // same setup link, so the turn does not pause on a card.
            connect_in_chat: info.connect_in_chat,
            secret_bindings: info.secret_bindings,
            acted_as,
        }))
    }

    async fn invalidate(
        &self,
        server_prefix: &str,
        rejected_connection: &McpConnection,
    ) -> anyhow::Result<()> {
        let info = match self.input_message_id {
            Some(id) => {
                self.adapters
                    .get_mcp_server_for_execution(self.org_id, self.session_id, server_prefix, id)
                    .await
            }
            None => {
                self.adapters
                    .get_mcp_server_by_prefix(self.org_id, Some(self.session_id), server_prefix)
                    .await
            }
        }
        .map_err(|e| anyhow::anyhow!(e.to_string()))?;
        if info.auth_mode != crate::worker_runtime::core::McpServerAuthMode::OAuth
            || info.acts_as == crate::worker_runtime::core::McpServerActsAs::None
        {
            return Ok(());
        }
        let Some(provider) = info.oauth_provider_id.as_deref() else {
            return Ok(());
        };
        let rejected_credential_fingerprint = match &rejected_connection.endpoint {
            McpEndpoint::Http { headers, .. } => headers
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case("authorization"))
                .and_then(|(_, value)| value.split_once(' '))
                .filter(|(scheme, token)| {
                    scheme.eq_ignore_ascii_case("bearer") && !token.is_empty()
                })
                .map(|(_, token)| everruns_internal_protocol::credential_fingerprint(token)),
            #[allow(unreachable_patterns)]
            _ => None,
        };
        let Some(rejected_credential_fingerprint) = rejected_credential_fingerprint else {
            return Ok(());
        };
        let base = self.adapters.connection_resolver(self.org_id);
        let resolver = self
            .input_message_id
            .and_then(|id| base.for_execution(id))
            .unwrap_or(base);
        let resolver = resolver
            .for_mcp_operation(server_prefix)
            .unwrap_or(resolver);
        // A `user_or_service` connection invalidates the grant that actually
        // served it, never the other one.
        let acts_as = match info.acts_as {
            crate::worker_runtime::core::McpServerActsAs::UserOrService => {
                match rejected_connection.acted_as {
                    Some(acted_as) => acted_as,
                    None => return Ok(()),
                }
            }
            acts_as => acts_as,
        };
        resolver
            .invalidate_mcp_connection(
                self.session_id.into(),
                provider,
                acts_as,
                &rejected_credential_fingerprint,
            )
            .await
            .map_err(|e| anyhow::anyhow!(e.to_string()))
    }
}

/// First-party adapter from worker backends into core host execution.
///
/// This is the bridge that lets control plane activities execute the shared
/// runtime host phases through the `WorkerAdapters` seam.
///
/// The control plane builds one over its in-process adapters and hands it to
/// the core host phases (`host::execute_reason_activity` and friends).
#[derive(Clone)]
pub struct WorkerRuntimeHost<A: WorkerAdapters> {
    causal_trace: crate::worker_runtime::worker_adapters::CausalTurnTrace,
    adapters: A,
    cancellation: Option<tokio::sync::watch::Receiver<bool>>,
    /// Explicit turn cancel only; `cancellation` also fires on ownership loss.
    cancel_requested: Option<tokio::sync::watch::Receiver<bool>>,
    event_metadata: Option<serde_json::Map<String, serde_json::Value>>,
    reads: PhaseReads,
    write_behind: WriteBehind,
    /// The session actor lease this host's turn runs on: every event it
    /// emits is appended under it (see `crate::worker_runtime::actor_lease_store::ActorFence`).
    actor_fence: Option<crate::worker_runtime::actor_lease_store::ActorFence>,
}

impl<A: WorkerAdapters> WorkerRuntimeHost<A> {
    /// The `mcp_*` tools of the turn that answers `input`, the list a worker
    /// turn gets with its turn context: the agent's and harness's servers,
    /// the session's, and the sender's own.
    pub async fn mcp_tool_definitions(
        &self,
        org_id: i64,
        session_id: SessionId,
        input: everruns_contracts::typed_id::MessageId,
    ) -> Result<Vec<everruns_contracts::tool_types::ToolDefinition>> {
        Ok(self
            .adapters
            .load_turn_context_for_execution(org_id, session_id.uuid(), input.uuid())
            .await?
            .mcp_tool_definitions)
    }

    /// Wait for the events a phase queued to be stored (see `write_behind`).
    /// Call after the phase, so nothing emitted later lands before them.
    pub async fn flush_events(&self) {
        self.write_behind.flush().await;
    }

    /// [`Self::flush_events`], failing when a queued store gave up: the log
    /// has a gap, and the turn must not go on as if those events were stored.
    pub async fn stored_events(&self) -> everruns_contracts::error::Result<()> {
        self.write_behind.stored().await
    }

    /// Share the phase's setup reads with the turn's other phases on this
    /// worker (see `turn_reads`). Call before `prefetching`.
    pub fn with_turn_reads(mut self, turn: crate::worker_runtime::turn_reads::TurnSlot) -> Self {
        self.reads = self.reads.with_turn(turn);
        self
    }

    /// A new phase of the turn this host runs begins: memoize its setup
    /// afresh and start its reads (a worker running a whole turn on a session
    /// lease keeps one host for the turn; see `actor_runtime`).
    pub fn begin_phase(&self, ids: Option<crate::worker_runtime::phase_reads::PhaseIds>) {
        self.reads.begin_phase();
        if let Some(ids) = ids {
            self.reads.prefetch(&self.adapters, ids);
        }
    }

    /// Drop the events queued and not yet stored: the turn lost its lease,
    /// and another worker now owns the session's log.
    pub fn abandon_events(&self) {
        drop(self.write_behind.take_pending());
    }

    /// Append every event this host emits under the actor lease `fence`.
    pub fn with_actor_fence(
        mut self,
        fence: Option<crate::worker_runtime::actor_lease_store::ActorFence>,
    ) -> Self {
        self.actor_fence = fence;
        self
    }

    pub fn with_turn_cancellation(
        mut self,
        cancellation: tokio::sync::watch::Receiver<bool>,
        cancel_requested: tokio::sync::watch::Receiver<bool>,
    ) -> Self {
        self.cancellation = Some(cancellation);
        self.cancel_requested = Some(cancel_requested);
        self
    }
    pub fn new(adapters: A) -> Self {
        Self::with_event_metadata(adapters, None)
    }

    pub fn with_event_metadata(
        adapters: A,
        metadata: Option<serde_json::Map<String, serde_json::Value>>,
    ) -> Self {
        Self {
            adapters,
            cancellation: None,
            cancel_requested: None,
            causal_trace: Default::default(),
            event_metadata: metadata,
            reads: PhaseReads::new(),
            write_behind: WriteBehind::new(),
            actor_fence: None,
        }
    }
}

#[async_trait]
impl<A: WorkerAdapters> RuntimeHostAdapter for WorkerRuntimeHost<A> {
    fn turn_cancellation(&self) -> Option<tokio::sync::watch::Receiver<bool>> {
        self.cancellation.clone()
    }
    fn turn_cancel_requested(&self) -> Option<tokio::sync::watch::Receiver<bool>> {
        self.cancel_requested.clone()
    }
    async fn set_session_status(
        &self,
        org_id: i64,
        session_id: SessionId,
        status: SessionExecutionState,
    ) -> Result<()> {
        // Status mutation is an acknowledged effect end to end (EVE-882):
        // neither the adapter nor the host contract exposes a session record.
        // A failed write may still have landed, so it drops what was read;
        // a successful one changed only the status.
        if let Err(error) = self
            .adapters
            .set_session_status(org_id, session_id.uuid(), &status.to_string())
            .await
        {
            self.reads.invalidate_session(org_id, session_id.uuid());
            return Err(error);
        }
        self.reads
            .session_status_written(org_id, session_id.uuid(), status);
        Ok(())
    }

    async fn load_resolved_turn(
        &self,
        org_id: i64,
        session_id: SessionId,
    ) -> Result<ResolvedTurnInputs> {
        self.load_resolved_turn_for_execution(
            org_id,
            session_id,
            everruns_contracts::typed_id::MessageId::from_uuid(Uuid::nil()),
        )
        .await
    }
    async fn load_resolved_turn_for_execution(
        &self,
        org_id: i64,
        session_id: SessionId,
        input_message_id: everruns_contracts::typed_id::MessageId,
    ) -> Result<ResolvedTurnInputs> {
        // The control plane projects batched records into portable execution
        // inputs before this worker boundary (EVE-872). The harness arrives
        // pre-merged, so the effective definition folds identically.
        let context = if input_message_id.uuid().is_nil() {
            self.adapters
                .load_turn_context(org_id, session_id.uuid())
                .await?
        } else {
            let message_id = input_message_id.uuid();
            self.reads
                .turn_context(&self.adapters, org_id, session_id.uuid(), message_id)
                .await?
        };
        // Loading seam (EVE-877/EVE-881): seed the already validated, pinned
        // batch agent and session. Later setup reads reuse these definitions.
        let (reads, agent) = (&self.reads, context.agent.as_ref());
        reads.seed(org_id, &context.session, agent);
        let harness_definition = self
            .reads
            .harness(&self.adapters, org_id, context.session.harness_id.uuid())
            .await?
            .ok_or_else(|| {
                everruns_contracts::error::AgentLoopError::harness_not_found(
                    context.session.harness_id,
                )
            })?;
        let agent_definition = context.agent.as_ref();
        let mut snapshot = ResolvedExecutionSnapshot::project(
            &harness_definition,
            agent_definition,
            &context.session,
        )?;
        if let Some((id, binding)) = context.model_binding {
            snapshot = snapshot.with_model_binding(Some(id), binding);
        }
        if let Some(model_id) = snapshot.default_model_id {
            self.reads
                .prefetch_model(&self.adapters, org_id, model_id.uuid(), session_id);
        }
        let mut messages = context.messages;
        let configs = crate::worker_runtime::core::runtime_context::resolve_snapshot_capabilities(
            &snapshot,
            &self.adapters.capability_registry(),
        );
        if crate::worker_runtime::core::host::automatic_knowledge(
            &configs.resolved_capability_configs,
        ) && let Some(service) = self.adapters.knowledge_runtime(org_id)
        {
            crate::worker_runtime::core::host::add_automatic_knowledge(
                service.as_ref(),
                &configs.resolved_capability_configs,
                session_id,
                input_message_id,
                &mut messages,
            )
            .await;
        }
        Ok(ResolvedTurnInputs {
            snapshot,
            messages,
            mcp_tool_definitions: context.mcp_tool_definitions,
        })
    }

    fn capability_registry(&self) -> CapabilityRegistry {
        self.adapters.capability_registry()
    }

    fn driver_registry(&self) -> DriverRegistry {
        self.adapters.driver_registry()
    }

    fn harness_store(&self, org_id: i64) -> Arc<dyn HarnessStore> {
        Arc::new(OrgAdapter::new(self.adapters.clone(), org_id).with_reads(self.reads.clone()))
    }

    fn agent_store(&self, org_id: i64) -> Arc<dyn AgentStore> {
        Arc::new(OrgAdapter::new(self.adapters.clone(), org_id).with_reads(self.reads.clone()))
    }

    fn session_store(&self, org_id: i64) -> Arc<dyn SessionStore> {
        Arc::new(OrgAdapter::new(self.adapters.clone(), org_id).with_reads(self.reads.clone()))
    }

    fn session_mutator(&self, org_id: i64) -> Arc<dyn SessionMutator> {
        Arc::new(OrgAdapter::new(self.adapters.clone(), org_id).with_reads(self.reads.clone()))
    }

    fn provider_store(&self, org_id: i64) -> Arc<dyn ProviderStore> {
        Arc::new(OrgAdapter::new(self.adapters.clone(), org_id).with_reads(self.reads.clone()))
    }

    fn message_store(&self) -> Arc<dyn crate::worker_runtime::core::MessageRetriever> {
        Arc::new(SessionAdapter::new(self.adapters.clone()))
    }

    fn native_async_store(
        &self,
    ) -> Option<Arc<dyn crate::worker_runtime::core::native_async_store::NativeAsyncStore>> {
        self.adapters.native_async_store()
    }

    fn dreaming_store(
        &self,
    ) -> Option<Arc<dyn crate::worker_runtime::core::dreaming::DreamingStore>> {
        self.adapters.dreaming_store()
    }

    fn compaction_checkpoint_store(
        &self,
    ) -> Option<Arc<dyn crate::worker_runtime::core::CompactionCheckpointStore>> {
        self.adapters.compaction_checkpoint_store()
    }

    fn dreaming_event_emitter(&self) -> Arc<dyn EventEmitter> {
        Arc::new(SessionAdapter::new(self.adapters.clone()))
    }

    fn event_emitter(&self) -> Arc<dyn EventEmitter> {
        Arc::new(
            SessionAdapter::new(self.adapters.clone())
                .with_causal_trace(self.causal_trace.clone())
                .with_event_metadata(self.event_metadata.clone())
                .with_reads(self.reads.clone())
                .with_write_behind(self.write_behind.clone())
                .with_actor_fence(self.actor_fence.clone()),
        )
    }

    fn bash_hook_dispatcher(
        &self,
        org_id: i64,
    ) -> Arc<dyn crate::worker_runtime::core::hook_executor::BashHookDispatcher> {
        Arc::new(
            everruns_integrations::bashkit::BashkitShellHookDispatcher::new(
                self.file_store(org_id),
            ),
        )
    }

    fn file_store(&self, org_id: i64) -> Arc<dyn SessionFileSystem> {
        if let Some(files) = self.adapters.session_file_system(org_id) {
            return files;
        }
        // Org-scoped like `provider_store` and `sqldb_store`: the file surface
        // reaches the server through the org's command transport, so it needs
        // the org the turn is running for.
        Arc::new(SessionAdapter::new(self.adapters.clone()).for_org(org_id))
    }

    fn image_resolver(&self, org_id: i64) -> Option<Arc<dyn ImageResolver>> {
        Some(Arc::new(OrgAdapter::new(self.adapters.clone(), org_id)))
    }

    fn file_resolver(&self, org_id: i64) -> Option<Arc<dyn FileResolver>> {
        Some(Arc::new(OrgAdapter::new(self.adapters.clone(), org_id)))
    }

    fn image_artifact_store(&self, org_id: i64) -> Option<Arc<dyn ImageArtifactStore>> {
        Some(self.adapters.image_artifact_store(org_id))
    }

    fn provider_credential_store(&self, org_id: i64) -> Option<Arc<dyn ProviderCredentialStore>> {
        Some(self.adapters.provider_credential_store(org_id))
    }

    fn utility_llm_service(&self) -> Option<Arc<dyn UtilityLlmService>> {
        self.adapters.utility_llm_service()
    }

    fn decisions(&self) -> Option<Arc<dyn crate::worker_runtime::core::DecisionsService>> {
        self.adapters.decisions()
    }

    fn egress_service(&self) -> Option<Arc<dyn EgressService>> {
        self.adapters.egress_service()
    }

    fn storage_store(
        &self,
        org_id: i64,
    ) -> Option<Arc<dyn crate::worker_runtime::core::session_services::SessionStorageStore>> {
        // A deferred MCP server revealed by a tool loads on the turn's next step.
        Some(Arc::new(
            crate::worker_runtime::reveal_storage::RevealAwareStorage {
                inner: self.adapters.storage_store(org_id),
                reads: self.reads.clone(),
                org_id,
            },
        ))
    }

    fn connection_resolver(
        &self,
        org_id: i64,
    ) -> Option<Arc<dyn crate::worker_runtime::core::connection_services::UserConnectionResolver>>
    {
        Some(self.adapters.connection_resolver(org_id))
    }

    fn tool_context_extensions(&self, request: ToolContextRequest<'_>) -> ToolContextExtensions {
        let ToolContextRequest {
            org_id,
            session_id,
            resolved_capabilities,
        } = request;
        let mut extensions = ToolContextExtensions::default();
        if let Some(store) = self.adapters.code_execution_store(org_id, session_id) {
            extensions.insert(Arc::new(
                everruns_contracts::runtime::durability::CodeExecutionStore(store),
            ));
        }
        let platform_store = self.adapters.platform_store(org_id, session_id);
        // Shell-surface platform harnesses omit the forwarding tools, so install
        // their catalog directly. Never expose it to a shell-only harness: the
        // `everruns` builtin is the whole platform surface, so a session without
        // the capability that grants it must not receive a command source.
        // Read from the resolved set, not the declared one — `platform` can
        // arrive by dependency expansion or under an alias, and the server-side
        // gate on InvokePlatformCommandSurface resolves the same way.
        let has_platform_capability = resolved_capabilities
            .iter()
            .any(|capability| capability.capability_id() == PLATFORM_CAPABILITY_ID);
        if has_platform_capability {
            extensions.insert(Arc::new(
                crate::worker_runtime::catalog_cli::CatalogCommandSource::handle(
                    platform_store.clone(),
                ),
            ));
        }
        // The person's own MCP servers (user_mcp manage). Unbound until the act
        // binds the turn's input message, which is how the control plane finds
        // the person; an unbound call is refused there.
        let user_mcp = resolved_capabilities
            .iter()
            .any(|capability| {
                capability.capability_id()
                    == everruns_capabilities::capabilities::USER_MCP_CAPABILITY_ID
            })
            .then(|| self.adapters.user_mcp_invoker(org_id, session_id))
            .flatten();
        if let Some(invoker) = &user_mcp {
            everruns_capabilities::capabilities::install_user_mcp_store(
                &mut extensions,
                invoker.clone(),
                None,
            );
        }
        // The Shell Code Mode capability: its rating setting and saved scripts.
        let shell_code_mode = resolved_capabilities.iter().find(|capability| {
            everruns_integrations::bashkit::shell_code_mode::is_shell_code_mode_id(
                capability.capability_id(),
            )
        });
        // Off only when the agent turned it off; the shell reads the mark, not
        // the config, so a host without the capability config keeps ratings on.
        if shell_code_mode.is_some_and(|capability| {
            !everruns_integrations::bashkit::shell_code_mode::rate_unlabeled_tools(
                capability.config_value(),
            )
        }) {
            extensions.insert(Arc::new(
                everruns_integrations::bashkit::shell_code_mode::UnlabeledToolRatingsOff,
            ));
        }
        // Unbound here; the act rebinds it to the turn so a save runs as that
        // turn's management user (`PlatformExecutionScope::bind`, TM-TOOL-067).
        let saved_scripts = shell_code_mode.and_then(|capability| {
            self.adapters
                .saved_script_store(org_id, session_id)
                .map(
                    |store| everruns_contracts::runtime::saved_scripts::SavedScripts {
                        store,
                        can_save: everruns_integrations::bashkit::shell_code_mode::manage_scripts(
                            capability.config_value(),
                        ),
                    },
                )
        });
        if let Some(saved) = &saved_scripts {
            extensions.insert(Arc::new(saved.clone()));
        }
        // Lets integration tools (github_checkout_pull_request) run in the
        // session's managed sandbox without depending on its crate.
        everruns_capabilities::capabilities::install_sandbox_workspace(
            &mut extensions,
            resolved_capabilities,
        );
        extensions.insert(Arc::new(
            crate::worker_runtime::core::tool_context::ExecutionServicesExt(Arc::new(
                PlatformExecutionScope {
                    store: platform_store.clone(),
                    has_catalog: has_platform_capability,
                    user_mcp,
                    saved_scripts,
                },
            )),
        ));
        extensions.insert(Arc::new(PlatformStoreExt(platform_store)));
        if let Some(service) = self.adapters.knowledge_runtime(org_id) {
            extensions.insert(Arc::new(
                everruns_contracts::knowledge::KnowledgeRuntimeExt(service),
            ));
        }
        if let Some(store) = self.adapters.knowledge_store() {
            extensions.insert(Arc::new(KnowledgeStoreExt(store)));
        }
        if let Some(reader) = self.adapters.session_spend_reader(org_id) {
            extensions.insert(Arc::new(
                everruns_contracts::runtime::session_spend::SessionSpendReaderExt(reader),
            ));
        }
        if let Some(search) = self.adapters.knowledge_index_search(org_id) {
            extensions.insert(Arc::new(KnowledgeIndexSearchExt(search)));
        }
        extensions.insert(Arc::new(SessionSqlDbStoreExt(
            self.adapters.sqldb_store(org_id),
        )));
        // EVE-1024. Installed per session because the invoker is bound to this
        // org and session; a deployment without a control-plane route provides
        // none and the Slack capability's tools fail closed.
        if let Some(invoker) = self.adapters.slack_action_invoker(org_id, session_id) {
            everruns_capabilities::channel_message_sender::install(&mut extensions, invoker);
        }
        if let Some(invoker) = self.adapters.poppy_invoker(org_id, session_id) {
            extensions.insert(Arc::new(
                everruns_capabilities::capabilities::PoppyInvokerExt(invoker),
            ));
        }
        if let Some(invoker) = self.adapters.plugins_invoker(org_id, session_id) {
            extensions.insert(Arc::new(
                everruns_capabilities::capabilities::PluginsInvokerExt(invoker),
            ));
        }
        if let Some(store) = self.adapters.sandbox_persistence_store() {
            let checkpoints: Arc<dyn everruns_capabilities::SandboxCheckpointStore> = store.clone();
            let state: Arc<dyn everruns_capabilities::SandboxStateStore> = store;
            extensions.insert(Arc::new(SandboxCheckpointStoreExt(checkpoints)));
            extensions.insert(Arc::new(SandboxStateStoreExt(state)));
            // Checkpoint reconciliation needs both; installing one without the
            // other silently disables it (EVE-870).
            if let Some(durable) = self.adapters.durable_tool_result_store() {
                extensions.insert(Arc::new(DurableToolResultStoreExt(durable)));
            }
        }
        // Org-selected decision models answer guardrail `jev` checks when the
        // org set `system_decisions: organization`, on the Jev tool's budget,
        // egress, and usage path.
        extensions.insert(Arc::new(
            crate::worker_runtime::core::connection_services::DecisionModelExecutorExt(Arc::new(
                everruns_integrations::typesafe::BoundDecisionExecutor,
            )),
        ));
        extensions
    }

    fn subagent_delegate(
        &self,
        org_id: i64,
        session_id: SessionId,
    ) -> Option<Arc<dyn crate::worker_runtime::core::subagent_delegation::SubagentSessionDelegate>>
    {
        Some(Arc::new(PlatformStoreSubagentDelegate(
            self.adapters.platform_store(org_id, session_id),
        )))
    }

    fn tool_augmentor(&self) -> Option<Arc<dyn crate::worker_runtime::host::HostToolAugmentor>> {
        Some(Arc::new(PlatformToolAugmentor))
    }

    fn leased_resource_store(
        &self,
        org_id: i64,
    ) -> Option<Arc<dyn crate::worker_runtime::core::session_services::LeasedResourceStore>> {
        Some(self.adapters.leased_resource_store(org_id))
    }

    fn session_resource_registry(
        &self,
        org_id: i64,
    ) -> Option<Arc<dyn crate::worker_runtime::core::session_services::SessionResourceRegistry>>
    {
        self.adapters.session_resource_registry(org_id)
    }

    fn session_task_registry(
        &self,
        org_id: i64,
    ) -> Option<Arc<dyn crate::worker_runtime::core::session_task::SessionTaskRegistry>> {
        self.adapters.session_task_registry(org_id)
    }

    fn schedule_store(
        &self,
        org_id: i64,
    ) -> Option<Arc<dyn crate::worker_runtime::core::session_services::SessionScheduleStore>> {
        Some(self.adapters.schedule_store(org_id))
    }

    fn budget_checker(
        &self,
        org_id: i64,
        agent_id: Option<AgentId>,
    ) -> Option<Arc<dyn crate::worker_runtime::core::tool_execution::BudgetChecker>> {
        self.adapters.budget_checker(org_id, agent_id)
    }

    fn session_creation_authority(
        &self,
        org_id: i64,
        session_id: SessionId,
    ) -> Option<Arc<dyn SessionCreationAuthority>> {
        self.adapters.session_creation_authority(org_id, session_id)
    }

    fn outbound_tool_rate_limiter(
        &self,
        org_id: i64,
    ) -> Option<Arc<dyn crate::worker_runtime::core::tool_execution::OutboundToolRateLimiter>> {
        self.adapters.outbound_tool_rate_limiter(org_id)
    }

    fn durable_tool_result_store(
        &self,
    ) -> Option<Arc<dyn crate::worker_runtime::core::durability::DurableToolResultStore>> {
        self.adapters.durable_tool_result_store()
    }

    fn subagent_spawn_store(
        &self,
    ) -> Option<Arc<dyn crate::worker_runtime::core::delegation_services::SubagentSpawnStore>> {
        self.adapters.subagent_spawn_store()
    }

    fn partial_stream_store(
        &self,
    ) -> Option<Arc<dyn crate::worker_runtime::core::durability::PartialStreamStore>> {
        self.adapters.partial_stream_store()
    }

    fn provider_stall_timeout(&self) -> Option<std::time::Duration> {
        self.adapters.provider_stall_timeout()
    }

    /// Execute `mcp_*` tool calls by resolving server connections over gRPC and
    /// calling them through the shared MCP client over the platform egress
    /// boundary (SSRF-guarded). Returns `None` when no egress service is
    /// available, in which case MCP tools are not registered for execution.
    async fn mcp_executor(
        &self,
        org_id: i64,
        session_id: SessionId,
        agent_id: Option<AgentId>,
    ) -> Option<Arc<dyn crate::worker_runtime::core::McpToolInvoker>> {
        let egress = self.adapters.egress_service()?;
        // A session has a user who can be shown a URL and asked about it, so
        // this host declares URL mode elicitation. It never opens anything and
        // never invents consent: the first call stands the elicitation down and
        // the turn pauses on a consent card (`UrlElicitationHook`); the run that
        // follows the user's consent finds it recorded here and answers the
        // server `accept`.
        //
        // Form mode rides the same store: the turn pauses on an `ask_user` card
        // (`FormElicitationHook`), and the retry sends the recorded answer. Only
        // servers whose policy allows it are told this client does forms.
        let answers = Arc::new(
            crate::worker_runtime::mcp_elicitation_consent::SessionElicitationConsents::new(
                self.adapters.storage_store(org_id),
                session_id,
            ),
        );
        // Hosted sessions show MCP Apps views (console frame, Slack picture),
        // so this host declares the extension to every server.
        let client = Arc::new(McpClient::with_http(
            Arc::new(
                crate::worker_runtime::mcp::HttpTransport::new(egress)
                    .with_elicitation_handler(Arc::new(
                        crate::worker_runtime::mcp::ConsentingUrlElicitations::new(answers.clone()),
                    ))
                    .with_form_elicitation_handler(Arc::new(
                        crate::worker_runtime::mcp::StoredFormAnswers::new(answers),
                    ))
                    .with_ui_apps(),
            ),
            Arc::new(NoAuthProvider),
        ));
        let resolver = Arc::new(WorkerMcpResolver {
            input_message_id: None,
            adapters: self.adapters.clone(),
            org_id,
            session_id: session_id.uuid(),
            agent_id,
        });
        Some(Arc::new(McpExecutor::new(client, resolver)))
    }

    fn hosted_mcp_resolver(
        &self,
        org_id: i64,
        session_id: SessionId,
        agent_id: Option<AgentId>,
        input_message_id: MessageId,
    ) -> Option<Arc<dyn everruns_contracts::hosted_mcp::HostedMcpResolver>> {
        Some(Arc::new(WorkerMcpResolver {
            input_message_id: Some(input_message_id.uuid()),
            adapters: self.adapters.clone(),
            org_id,
            session_id: session_id.uuid(),
            agent_id,
        }))
    }
}

/// Registered MCP servers that OpenAI calls as a hosted tool (EVE-1115).
///
/// Same lookup as `mcp_*` execution, so scoping, API keys and OAuth tokens
/// match what the agent's own MCP tools get. OpenAI calls the server itself,
/// so there is no tool call to answer `connection_required`: a missing grant
/// fails the turn with a message naming where to connect it, and a server with
/// secret-bound tool parameters is refused because OpenAI cannot inject them.
#[async_trait]
impl<A: WorkerAdapters> everruns_contracts::hosted_mcp::HostedMcpResolver for WorkerMcpResolver<A> {
    async fn resolve(
        &self,
        server: &str,
    ) -> Result<everruns_contracts::hosted_mcp::ResolvedHostedMcp> {
        let configuration = everruns_contracts::error::AgentLoopError::Configuration;
        let prefix = crate::worker_runtime::core::mcp_server::sanitize_mcp_server_name(server);
        let connection = McpConnectionResolver::resolve(self, &prefix)
            .await
            .map_err(|error| configuration(format!("MCP server {server}: {error}")))?
            .ok_or_else(|| {
                configuration(format!(
                    "MCP server {server} is not available to this session"
                ))
            })?;
        if let Some(pending) = connection.pending_oauth_provider {
            let setup = pending
                .setup_url
                .as_deref()
                .unwrap_or("/settings/connections");
            return Err(configuration(format!(
                "MCP server {server} needs a {} connection; connect it at {setup}",
                pending.provider
            )));
        }
        if !connection.secret_bindings.is_empty() {
            return Err(configuration(format!(
                "MCP server {server} binds secrets to tool parameters, which OpenAI cannot supply"
            )));
        }
        #[allow(unreachable_patterns)]
        let (url, headers) = match connection.endpoint {
            McpEndpoint::Http { url, headers } => (url, headers.into_iter().collect()),
            _ => {
                return Err(configuration(format!(
                    "MCP server {server} is not a remote server"
                )));
            }
        };
        Ok(everruns_contracts::hosted_mcp::ResolvedHostedMcp { url, headers })
    }
}

struct PlatformExecutionScope {
    store: Arc<dyn everruns_capabilities::PlatformStore>,
    has_catalog: bool,
    user_mcp: Option<Arc<dyn everruns_capabilities::capabilities::UserMcpCallInvoker>>,
    saved_scripts: Option<everruns_contracts::runtime::saved_scripts::SavedScripts>,
}
impl crate::worker_runtime::core::tool_context::ExecutionServices for PlatformExecutionScope {
    fn bind(&self, context: &mut crate::worker_runtime::core::tool_context::ToolContext, id: Uuid) {
        if let Some(saved) = &self.saved_scripts
            && let Some(store) = saved.store.for_execution(id)
        {
            context.extensions.insert(Arc::new(
                everruns_contracts::runtime::saved_scripts::SavedScripts {
                    store,
                    can_save: saved.can_save,
                },
            ));
        }
        if let Some(invoker) = &self.user_mcp {
            everruns_capabilities::capabilities::install_user_mcp_store(
                &mut context.extensions,
                invoker.clone(),
                Some(id),
            );
        }
        if let Some(store) = self.store.for_execution(id) {
            if self.has_catalog {
                context.extensions.insert(Arc::new(
                    crate::worker_runtime::catalog_cli::CatalogCommandSource::handle(store.clone()),
                ));
            }
            context.subagent_delegate =
                Some(Arc::new(PlatformStoreSubagentDelegate(store.clone())));
            context.extensions.insert(Arc::new(PlatformStoreExt(store)));
        }
    }
}

#[cfg(test)]
mod mcp_credential_tests;
