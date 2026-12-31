//! Engine-owned authority and retained behavior reconstruction.
use super::*;
use crate::hosting::{
    AgentBuild, SESSION_RUNTIME_VERSION, SessionBinding, SessionCompatibility, SessionHosting,
};
use everruns_contracts::error::{AgentLoopError, Result};

#[derive(Clone)]
pub(super) struct Registration {
    pub agent: Agent,
    pub harness: Option<Harness>,
    pub environment: Option<(String, Arc<dyn crate::hosting::EnvironmentFactory>)>,
    /// Hydrated from a definition the authority keeps, not registered as
    /// code. Its revision alone names the whole behavior, Harness included.
    pub defined: bool,
}

impl EngineBuilder {
    /// Select the coherent session authority, admission and activation profile.
    pub fn hosting(mut self, profile: impl SessionHosting) -> Self {
        self.volatile_default = false;
        self.hosting = Some(Arc::new(profile));
        self
    }

    /// Retain executable behavior under an immutable, secret-free build key.
    /// Registration is configuration: changing behavior requires a new key.
    pub fn register(mut self, build: AgentBuild, agent: Agent) -> Self {
        // THREAT[TM-DURABLE-012]: retained identities name trusted host code;
        // an existing key cannot be rebound to a different executable Agent.
        assert!(
            !self.registry.contains_key(&build),
            "duplicate agent build registration"
        );
        self.registry.insert(
            build,
            Registration {
                agent,
                harness: None,
                environment: None,
                defined: false,
            },
        );
        self
    }

    /// Hydrate agent definitions the authority keeps (see
    /// [`AgentDefinition`](crate::hosting::AgentDefinition)) with this
    /// hydrator instead of the agent-package mapping. Stability: experimental.
    pub fn hydrator(mut self, hydrator: impl crate::hosting::AgentHydrator) -> Self {
        self.hydrator = Arc::new(hydrator);
        self
    }

    /// Where sessions of defined agents keep their files: one factory for
    /// every agent and revision, opened by session identity, so a session
    /// keeps its workspace when its agent is edited. The default keeps
    /// files in this Engine's memory; a host that outlives the process
    /// installs durable storage (for example
    /// [`DirectoryEnvironmentFactory`](crate::hosting::DirectoryEnvironmentFactory)).
    /// Stability: experimental.
    pub fn definition_environment(
        mut self,
        factory: impl crate::hosting::EnvironmentFactory,
    ) -> Self {
        self.definition_environment = Some(Arc::new(factory));
        self
    }

    /// How many hydrated definition revisions this Engine keeps (default
    /// 256), least recently used dropped first and hydrated again from the
    /// authority when next needed. Stability: experimental.
    pub fn hydrated_capacity(mut self, capacity: usize) -> Self {
        self.hydrated_capacity = capacity.max(1);
        self
    }

    /// Register behavior together with its immutable Harness definition.
    pub fn register_with_harness(
        mut self,
        build: AgentBuild,
        agent: Agent,
        harness: Harness,
    ) -> Self {
        assert!(
            !self.registry.contains_key(&build),
            "duplicate agent build registration"
        );
        self.registry.insert(
            build,
            Registration {
                agent,
                harness: Some(harness),
                environment: None,
                defined: false,
            },
        );
        self
    }
}

impl Engine {
    /// Engine-held live controls of a hosted session, synchronized with the
    /// authority's retained model and effort selections (EVE-1297).
    pub(crate) async fn hosted_live_controls(
        &self,
        session: SessionId,
    ) -> Result<Arc<crate::session::LiveControls>> {
        let snapshot = self.profile()?.query_snapshot(session).await?;
        let live = self.live_controls(session);
        live.sync_authority(&snapshot.configuration);
        Ok(live)
    }

    pub(crate) async fn query_runtime_hosted(
        &self,
        session: SessionId,
    ) -> Result<crate::session::HostedQuery> {
        let snapshot = self.profile()?.query_snapshot(session).await?;
        let live = self.live_controls(session);
        live.sync_authority(&snapshot.configuration);
        let registration = self
            .resolve(&snapshot.binding.behavior)
            .await?
            .registration()?;
        self.cache_hosted(session, snapshot.binding.clone(), &registration)?;
        let environment = if snapshot.binding.environment.is_some() {
            self.hosted_environment(session).await?
        } else {
            registration
                .agent
                .default_session_environment(session)
                .await
                .map_err(|error| AgentLoopError::config(error.to_string()))?
        };
        let mut backends = self.profile()?.reader(session);
        backends.event_log = Arc::new(crate::hosting::query::InputFilterLog::new(
            backends.event_log,
            snapshot.rejected_inputs.into_iter().collect(),
        ));
        backends.event_log = Arc::new(crate::hosting::query::SnapshotLog::new(
            backends.event_log,
            session,
            snapshot.high_watermark,
        ));
        let metadata = HostBackends::in_memory().session_store;
        backends.session_store = metadata.clone();
        let runtime = registration
            .agent
            .build_context_runtime(
                backends,
                session,
                environment,
                registration.harness.as_ref(),
                Some(live.as_ref()),
            )
            .await?;
        for capability in self.registered_capabilities() {
            if let Err(error) = crate::session::register_engine_capability(&runtime, &capability) {
                tracing::warn!(error = %error.with_causes(), "Engine capability not registered on query runtime");
            }
        }
        if let Some(mut existing) = snapshot.execution {
            let seeded = metadata
                .get_session(session)
                .await?
                .ok_or_else(|| AgentLoopError::store("query metadata was not initialized"))?;
            // These are query-local association ids for the pinned definitions;
            // mutable settings remain from the captured authority record.
            existing.harness_id = seeded.harness_id;
            existing.agent_id = seeded.agent_id;
            metadata.add_session(existing).await?;
        }
        let mut record = metadata
            .get_session(session)
            .await?
            .ok_or_else(|| AgentLoopError::store("query metadata missing"))?;
        snapshot.configuration.apply(&mut record);
        // The session layer is the overlay only: Agent capabilities resolve
        // from the agent layer, and a copy here would look removable.
        let agent_ids = registration.agent.capability_ids();
        record
            .capabilities
            .retain(|capability| !agent_ids.contains(capability.capability_id()));
        record.mcp_servers = {
            let mut servers = record.mcp_servers;
            live.apply_mcp(&mut servers);
            servers
        };
        metadata.add_session(record).await?;
        Ok(crate::session::HostedQuery {
            runtime,
            store: metadata,
            agent: registration.agent,
        })
    }

    /// Run eligible durable dreaming work for one session. Hosts may call this from an alarm.
    pub async fn maintain_dreaming(&self, session: SessionId) -> Result<bool> {
        let runtime = self.query_runtime_hosted(session).await?.runtime;
        let context = runtime.load_context(session).await?;
        let org =
            everruns_core::host::in_process_internal_org_id(&context.snapshot.organization_id);
        let host =
            everruns_core::host::dreaming::RuntimeDreamingHost::new(runtime, org, session).await?;
        everruns_core::engine::dreaming::runner::run_session(&host, org, session).await
    }
    /// Inspect, accept, or discard pending Memory proposals. Accept and discard are mutually exclusive.
    pub async fn review_dreaming(
        &self,
        session: SessionId,
        accept: bool,
        discard: bool,
    ) -> Result<String> {
        if accept && discard {
            return Err(AgentLoopError::config("choose accept or discard"));
        }
        let runtime = self.query_runtime_hosted(session).await?.runtime;
        let context = runtime.load_context(session).await?;
        let org =
            everruns_core::host::in_process_internal_org_id(&context.snapshot.organization_id);
        everruns_core::host::dreaming::RuntimeDreamingHost::new(runtime, org, session)
            .await?
            .proposals(accept, discard)
            .await
    }

    /// Consolidate completed experience now, bypassing the automatic trigger threshold.
    pub async fn dream(&self, session: SessionId) -> Result<bool> {
        let status = self.session_status(session).await?;
        // A completed turn may retain its actor lease while finishing receipts.
        // Only an open logical turn makes experience incomplete; maintenance
        // uses its own claims and never needs the foreground execution epoch.
        if status.open_turn.is_some() {
            return Err(AgentLoopError::config("dreaming requires a completed turn"));
        }
        let runtime = self.query_runtime_hosted(session).await?.runtime;
        let context = runtime.load_context(session).await?;
        let org =
            everruns_core::host::in_process_internal_org_id(&context.snapshot.organization_id);
        let host =
            everruns_core::host::dreaming::RuntimeDreamingHost::new(runtime, org, session).await?;
        host.enqueue(true).await?;
        everruns_core::engine::dreaming::runner::run_session(&host, org, session).await
    }

    pub(crate) async fn inspect_hosted(&self, session: SessionId) -> Result<crate::SessionContext> {
        let query = self.query_runtime_hosted(session).await?;
        let commands = query.runtime.list_commands(session).await?;
        let context = query.runtime.load_context(session).await?;
        let compaction = query.runtime.context_compaction(&context).await?;
        Ok(crate::SessionContext::from_runtime(
            context,
            query.agent.plugin_warnings(),
            commands,
            compaction,
        ))
    }

    pub(crate) async fn interrupted_hosted(
        &self,
        session: SessionId,
    ) -> Result<
        Option<(
            crate::InterruptedTurn,
            everruns_contracts::typed_id::MessageId,
        )>,
    > {
        let status = self.session_status(session).await?;
        if status.executing || !status.waiting.is_empty() || !status.runnable {
            return Ok(None);
        }
        let runtime = self.query_runtime_hosted(session).await?.runtime;
        Ok(runtime.interrupted_tool_calls(session).await?.map(|turn| {
            (
                crate::InterruptedTurn {
                    turn_id: turn.turn_id.to_string(),
                    tool_calls: turn.tool_calls,
                    not_rerun: turn.not_rerun,
                },
                turn.input_message_id,
            )
        }))
    }

    /// Whether creation and admission use a coherent session authority.
    pub fn has_session_hosting(&self) -> bool {
        self.inner.hosting.is_some()
    }

    /// Add an immutable retained build at host startup. Existing keys cannot
    /// be replaced; newer behavior requires a new build identity.
    pub fn register_agent(&self, build: AgentBuild, agent: Agent) -> Result<()> {
        self.register_agent_with_harness(build, agent, None)
    }

    /// Add a retained build with its immutable Harness at host startup.
    pub fn register_agent_with_harness(
        &self,
        build: AgentBuild,
        agent: Agent,
        harness: Option<Harness>,
    ) -> Result<()> {
        let mut registry = self
            .inner
            .registry
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if registry.contains_key(&build) {
            return Err(AgentLoopError::config("agent build is already registered"));
        }
        registry.insert(
            build,
            Registration {
                agent,
                harness,
                environment: None,
                defined: false,
            },
        );
        Ok(())
    }
    /// Whether this execution host retains the exact executable registration.
    pub fn has_agent_build(&self, build: &AgentBuild) -> bool {
        self.registration(build).is_ok()
    }

    /// Register a retained build with explicit host services. The reference
    /// pins the factory configuration without persisting closures or secrets.
    pub fn register_agent_with_environment(
        &self,
        build: AgentBuild,
        agent: Agent,
        harness: Option<Harness>,
        reference: impl Into<String>,
        factory: impl crate::hosting::EnvironmentFactory,
    ) -> Result<()> {
        let reference = reference.into();
        if reference.is_empty() || reference.len() > 512 {
            return Err(AgentLoopError::config("invalid Environment reference"));
        }
        let mut registry = self
            .inner
            .registry
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if registry.contains_key(&build) {
            return Err(AgentLoopError::config("agent build is already registered"));
        }
        registry.insert(
            build,
            Registration {
                agent,
                harness,
                environment: Some((reference, Arc::new(factory))),
                defined: false,
            },
        );
        Ok(())
    }

    pub(crate) async fn hosted_environment(
        &self,
        session: SessionId,
    ) -> Result<crate::Environment> {
        self.hosted_environment_for_epoch(session, None).await
    }

    pub(crate) async fn hosted_environment_for_epoch(
        &self,
        session: SessionId,
        fence: Option<u64>,
    ) -> Result<crate::Environment> {
        let local_binding = self
            .inner
            .sessions
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(&session)
            .filter(|entry| entry.creation.is_some())
            .and_then(|entry| entry.durable_binding.clone());
        let binding = match local_binding {
            Some(binding) => binding,
            None => self.session_binding(session).await?,
        };
        let registration = self.resolve(&binding.behavior).await?.registration()?;
        let Some((reference, factory)) = registration.environment else {
            return Err(AgentLoopError::config(
                "no retained Environment factory is configured",
            ));
        };
        if binding.environment.as_ref() != Some(&reference) {
            return Err(AgentLoopError::config(
                "retained Environment does not match binding",
            ));
        }
        let environment = match fence {
            Some(fence) => factory.open_for_epoch(session, fence).await?,
            None => factory.open(session).await?,
        };
        // A cutover retained the legacy workspace head (EVE-1298). A factory
        // that opens any other head would silently move the session to a new
        // workspace; fail instead.
        if let Ok(Some(imported)) = self
            .profile()?
            .record(session, crate::hosting::cutover::CUTOVER_WORKSPACE)
            .await
        {
            let imported: everruns_core::host::WorkspaceBinding = serde_json::from_value(imported)
                .map_err(|_| AgentLoopError::store("imported workspace binding is corrupt"))?;
            if environment.workspace_head().binding() != &imported {
                return Err(AgentLoopError::config(
                    "retained Environment does not reopen the imported workspace head",
                ));
            }
        }
        Ok(environment)
    }

    /// Read authoritative scheduling and durable wait state without activation.
    pub async fn session_status(
        &self,
        session: SessionId,
    ) -> Result<crate::hosting::HostingStatus> {
        self.profile()?.status(session).await
    }
    /// Read the authority's conversation branch catalog (EVE-1305): the
    /// active branch, its current extent and every retained branch.
    pub async fn history_lineage(
        &self,
        session: SessionId,
    ) -> Result<crate::hosting::HistoryLineage> {
        self.profile()?.history_lineage(session).await
    }

    /// Change the active conversation branch while the session is quiescent
    /// (EVE-1305). The journal is never rewritten: context and history follow
    /// the selected branch, raw exports keep every event and new input extends
    /// the selected branch. `expected_revision` comes from
    /// [`Engine::history_lineage`]; a concurrent change, an execution epoch,
    /// an open turn, outstanding waits or unconsumed input refuse instead of
    /// being discarded. With `ranges`, create (or confirm) `branch`, for
    /// example from [`HistoryLineage::rewind_ranges`](crate::hosting::HistoryLineage::rewind_ranges);
    /// without, reselect a retained branch for redo. Retain `command` across
    /// lost replies: a retry replays its first reply. Privileged hosts
    /// authorize callers. Stability: experimental.
    pub async fn select_history_branch(
        &self,
        session: SessionId,
        command: uuid::Uuid,
        expected_revision: u64,
        branch: &str,
        ranges: Option<Vec<crate::hosting::SequenceRange>>,
    ) -> Result<crate::hosting::HistorySelection> {
        self.profile()?
            .select_history_branch(session, command, expected_revision, branch, ranges)
            .await
    }

    /// Read an authoritative binding without reconstructing executable code.
    pub async fn session_binding(&self, session: SessionId) -> Result<SessionBinding> {
        Ok(self.profile()?.status(session).await?.binding)
    }

    /// Inspect retained-code compatibility without claiming execution or
    /// changing suspension, history, accepted inputs or pending waits.
    pub async fn session_compatibility(&self, session: SessionId) -> Result<SessionCompatibility> {
        let binding = self.session_binding(session).await?;
        let resolved = self.resolve(&binding.behavior).await?;
        binding_compatibility(&binding, resolved.available())
    }

    /// Retry a compatibility suspension after restoring the required code.
    /// The authority checks the unchanged binding and absence of an active
    /// epoch atomically. This never migrates builds or clears uncertain effects.
    /// Retain `command` across lost replies. Privileged hosts authorize callers.
    pub async fn retry_session(&self, session: SessionId, command: uuid::Uuid) -> Result<()> {
        let binding = self.session_binding(session).await?;
        let resolved = self.resolve(&binding.behavior).await?;
        let compatibility = binding_compatibility(&binding, resolved.available())?;
        if !compatibility.is_available() {
            return Err(AgentLoopError::config(compatibility.suspension_reason()));
        }
        self.profile()?
            .command(
                session,
                crate::hosting::spi::session_commands::SessionCommand::RetryExecution {
                    id: command.to_string(),
                    binding: serde_json::to_value(binding)
                        .map_err(|e| AgentLoopError::config(e.to_string()))?,
                },
            )
            .await?;
        self.binding(session).activate();
        Ok(())
    }
    /// Commit a session binding at a caller-retained identity. Retrying the
    /// same creation is safe even after losing the entire Engine process.
    pub async fn create_registered(
        &self,
        session: SessionId,
        build: &AgentBuild,
    ) -> Result<Session> {
        self.create_registered_with_metadata(session, build, serde_json::Value::Null)
            .await
    }

    /// Commit metadata with the immutable binding. Retry a lost response at
    /// the same session id with the same configuration, including metadata.
    pub async fn create_registered_with_metadata(
        &self,
        session: SessionId,
        build: &AgentBuild,
        metadata: serde_json::Value,
    ) -> Result<Session> {
        if serde_json::to_vec(&metadata)
            .map_err(|_| AgentLoopError::config("invalid creation metadata"))?
            .len()
            > 64 * 1024
        {
            return Err(AgentLoopError::config("creation metadata exceeds limit"));
        }
        let profile = self.profile()?;
        let registration = self.resolve(build).await?.registration()?;
        let binding = registered_binding(build, &registration, metadata)?;
        if let Some((_, factory)) = &registration.environment {
            let environment = factory.open(session).await?;
            if let Some(harness) = &registration.harness {
                harness
                    .negotiate(&environment)
                    .map_err(|error| AgentLoopError::config(error.to_string()))?;
            }
        } else if registration.agent.requires_hosted_workspace() {
            return Err(AgentLoopError::config(
                "this Agent requires a retained Environment factory",
            ));
        }
        profile.create(session, &binding).await?;
        self.cache_hosted(session, binding, &registration)?;
        self.resume_hosted(session).await
    }

    pub(crate) fn profile(&self) -> Result<&Arc<dyn SessionHosting>> {
        self.inner
            .hosting
            .as_ref()
            .ok_or_else(|| AgentLoopError::config("Engine has no session hosting profile"))
    }

    /// What this process has for `build`: a code registration, else a
    /// cached hydrated revision, else the authority's definition hydrated
    /// now (see `hosting::definitions`). A member build resolves through
    /// its lead.
    ///
    /// Decision: the caller keeps the returned registration for the whole
    /// operation. Looking the build up a second time could miss, because
    /// the bounded cache may drop the revision in between, and a miss
    /// reads as "build unavailable", which suspends the session.
    pub(super) async fn resolve(&self, build: &AgentBuild) -> Result<Resolved> {
        if let Ok(registration) = self.registration(build) {
            return Ok(Resolved::Ready(Box::new(registration)));
        }
        let (target, member) = match build.lead() {
            Some((lead, member)) => (lead, Some(member)),
            None => (build.clone(), None),
        };
        let Some(definitions) = self.profile()?.definitions() else {
            return Ok(Resolved::Unknown);
        };
        let Some(definition) = definitions.definition(&target).await? else {
            return Ok(Resolved::Unknown);
        };
        if definition.build != target {
            return Err(AgentLoopError::store(
                "authority returned another definition revision",
            ));
        }
        let hydrated = match self.inner.hydrator.hydrate(&definition) {
            Ok(hydrated) => hydrated,
            Err(error) => {
                tracing::warn!(
                    agent = %target.agent,
                    revision = %target.build_id,
                    error = %error.with_causes(),
                    "agent definition cannot be hydrated by this Engine"
                );
                return Ok(Resolved::Unbuildable(error.to_string()));
            }
        };
        let lead = self
            .inner
            .hydrated
            .insert(target, self.hydrated_registration(hydrated));
        Ok(match member {
            None => Resolved::Ready(Box::new(lead)),
            Some(member) => member_registration(&lead, member)
                .map(|member| Resolved::Ready(Box::new(member)))
                .unwrap_or(Resolved::Unknown),
        })
    }

    /// A hydrated definition as a registration. Every defined agent runs
    /// in the Engine's definition Environment, under one reference.
    ///
    /// Decision: the Environment does not depend on the revision. A
    /// session's Environment is fixed at creation while its revision
    /// moves, so an Environment derived from the revision's content (does
    /// it have files?) made an edit that adds an agent's first file
    /// suspend that agent's sessions, and an Environment owned by the
    /// hydrated Agent gave a session a new, empty workspace on every
    /// revision and every cache eviction.
    fn hydrated_registration(&self, hydrated: crate::hosting::Hydrated) -> Registration {
        let crate::hosting::Hydrated { agent, harness } = hydrated;
        Registration {
            agent,
            harness,
            environment: Some((
                DEFINITION_ENVIRONMENT.to_owned(),
                self.inner.definition_environment.clone(),
            )),
            defined: true,
        }
    }

    /// Publish a revision of an agent definition to the session authority
    /// and make it the agent's current one (see
    /// [`AgentDefinition`](crate::hosting::AgentDefinition)). Sessions of
    /// the agent run it from their next turn; a turn already started keeps
    /// the revision it started with. Hydration is checked first, so a
    /// definition this Engine cannot build is refused before any session
    /// can bind to it. Stability: experimental.
    pub async fn publish_definition(
        &self,
        definition: &crate::hosting::AgentDefinition,
    ) -> Result<()> {
        definition.validate()?;
        let hydrated = self.inner.hydrator.hydrate(definition)?;
        let registration = self.hydrated_registration(hydrated);
        registered_binding(&definition.build, &registration, serde_json::Value::Null)?;
        self.profile()?
            .definitions()
            .ok_or_else(|| {
                AgentLoopError::config("this hosting profile does not keep agent definitions")
            })?
            .publish_definition(definition)
            .await?;
        self.inner
            .hydrated
            .insert(definition.build.clone(), registration);
        Ok(())
    }

    /// Create a session of a defined agent, bound to its current revision:
    /// `definition` is published first (a no-op when the authority already
    /// has it), then the session is created as for a registered build.
    /// Retry a lost response with the same session id and definition.
    /// Stability: experimental.
    pub async fn create_from_definition(
        &self,
        session: SessionId,
        definition: &crate::hosting::AgentDefinition,
    ) -> Result<Session> {
        self.publish_definition(definition).await?;
        self.create_registered(session, &definition.build).await
    }

    pub(super) fn registration(&self, build: &AgentBuild) -> Result<Registration> {
        let registry = self
            .inner
            .registry
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if let Some(registration) = registry.get(build) {
            return Ok(registration.clone());
        }
        // A member's build is derived from its lead's (`member_build`), so a
        // member session resumes after a restart once the lead is registered.
        build
            .lead()
            .and_then(|(lead_build, member)| {
                let lead = registry
                    .get(&lead_build)
                    .cloned()
                    .or_else(|| self.inner.hydrated.get(&lead_build))?;
                member_registration(&lead, member)
            })
            .or_else(|| self.inner.hydrated.get(build))
            .ok_or_else(|| AgentLoopError::config("retained agent build is unavailable"))
    }

    /// The build a member of the agent registered under `lead` runs as.
    #[cfg(feature = "local")]
    pub(crate) fn member_build(
        &self,
        lead: &AgentBuild,
        member: everruns_contracts::typed_id::AgentId,
    ) -> Option<AgentBuild> {
        let registration = self.registration(lead).ok()?;
        registration.agent.member_on_host(member)?;
        Some(lead.member(member))
    }

    pub(super) fn cache_hosted(
        &self,
        session: SessionId,
        binding: SessionBinding,
        registration: &Registration,
    ) -> Result<()> {
        let compatibility = binding_compatibility(&binding, Some(registration))?;
        if !compatibility.is_available() {
            return Err(AgentLoopError::config(compatibility.suspension_reason()));
        }
        let registration = registration.clone();
        let mut sessions = self
            .inner
            .sessions
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let used = self.inner.session_cache.tick();
        if let Some(existing) = sessions.get_mut(&session) {
            if existing.durable_binding.as_ref() != Some(&binding) {
                // Decision: an authority moves a session to a newer revision
                // (agent build, runtime format and its Harness) for new
                // turns (data plane v2 step 1; an unfinished turn keeps its
                // own, see `TurnRevision`). What the session was created
                // with, its Environment and metadata, never changes.
                let same_session = existing.durable_binding.as_ref().is_some_and(|cached| {
                    cached.environment == binding.environment && cached.metadata == binding.metadata
                });
                if !same_session {
                    return Err(AgentLoopError::config(
                        "session cache binding conflicts with authority",
                    ));
                }
                existing.durable_binding = Some(binding);
            }
            existing.agent = Some(registration.agent);
            existing.harness = registration.harness;
            existing.used = used;
        } else {
            sessions.insert(
                session,
                EngineSessionEntry {
                    agent: Some(registration.agent),
                    harness: registration.harness,
                    state: None,
                    selected_environment: None,
                    durable_binding: Some(binding),
                    provisional: false,
                    creation: None,
                    used,
                },
            );
        }
        if self.inner.session_cache.trim(&mut sessions) {
            // Lock order: sessions, then live controls.
            super::session_cache::trim_live_controls(
                &mut self
                    .inner
                    .live_controls
                    .lock()
                    .unwrap_or_else(|p| p.into_inner()),
                &sessions,
            );
        }
        Ok(())
    }

    /// Who an admitted input acts for, as the trusted host that admitted it
    /// said ([`Session::send_as`]); `None` for an input admitted without
    /// one, or not admitted. Host code that resolves per-person access for a
    /// turn (a person's own MCP connections) reads it for the turn's input.
    /// Stability: experimental.
    pub async fn input_context(
        &self,
        session: SessionId,
        message: everruns_contracts::typed_id::MessageId,
    ) -> Result<Option<crate::hosting::InputContext>> {
        use everruns_core::host::{EventCursor, EventReadLimit, EventReadRequest};
        let profile = self.profile()?;
        let Some(receipt) = profile.receipt(session, message).await? else {
            return Ok(None);
        };
        let store = |error: &dyn std::fmt::Display| AgentLoopError::store(error.to_string());
        let page = profile
            .reader(session)
            .event_log
            .read_page(EventReadRequest::from_cursor(
                EventCursor::continuation(session, receipt.sequence - 1, receipt.sequence)
                    .map_err(|e| store(&e))?,
                EventReadLimit::new(1).map_err(|e| store(&e))?,
            ))
            .await
            .map_err(|e| store(&e))?;
        Ok(page.events.first().and_then(|event| {
            crate::hosting::InputContext::from_event_metadata(event.metadata.as_ref())
        }))
    }

    pub(crate) async fn resume_hosted(&self, session: SessionId) -> Result<Session> {
        let status = self.profile()?.status(session).await?;
        let cached = match self.resolve(&status.binding.behavior).await?.available() {
            Some(registration) => self
                .cache_hosted(session, status.binding.clone(), registration)
                .is_ok(),
            None => false,
        };
        if !cached {
            // Readers need authoritative identity and ports, not executable
            // code. A missing retained build is handled by activation, which
            // suspends execution without hiding history or existing outcomes.
            let harness = status
                .binding
                .harness
                .clone()
                .map(serde_json::from_value)
                .transpose()
                .map_err(|_| AgentLoopError::store("invalid retained Harness"))?;
            self.inner
                .sessions
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .entry(session)
                .or_insert(EngineSessionEntry {
                    agent: None,
                    harness,
                    state: None,
                    selected_environment: None,
                    durable_binding: Some(status.binding),
                    provisional: false,
                    creation: None,
                    used: 0,
                });
        }
        if let Some(state) = self.state(session) {
            return Ok(Session::from_inner(state));
        }
        // Synchronous process-local sessions retain their selected Environment
        // across frontend handle loss. Remote readers must not require it.
        let environment = self
            .inner
            .sessions
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(&session)
            .and_then(|entry| entry.selected_environment.clone());
        let handle = Session::new(
            self.binding(session),
            environment,
            self.inner.observers.clone(),
        );
        self.remember_state(session, &handle);
        Ok(handle)
    }

    /// Host activation entry. An alarm or native scheduler supplies only the
    /// session identity; authority and the retained registry decide its code.
    pub async fn activate(&self, session: SessionId) -> Result<()> {
        let profile = self.profile()?;
        let config = everruns_core::host::session_actor::SessionActorConfig::new(
            uuid::Uuid::new_v4().to_string(),
        );
        let mut ran = false;
        loop {
            // After a run, ask before claiming: a claim is an authority write,
            // and most runs leave nothing to claim (data plane v2 step 1).
            if ran {
                let status = profile.status(session).await?;
                if status.suspended || (!status.runnable && status.wake_at.is_none()) {
                    return Ok(());
                }
            }
            let Some(activation) = profile
                .claim(session, &config.holder, config.lease_ttl)
                .await?
            else {
                if !ran || !profile.process_scheduler() {
                    return Ok(());
                }
                let status = profile.status(session).await?;
                if status.suspended || (!status.runnable && status.wake_at.is_none()) {
                    return Ok(());
                }
                everruns_contracts::rt::sleep(Duration::from_millis(if status.runnable {
                    50
                } else {
                    1000
                }))
                .await;
                continue;
            };
            if activation.actor.session_id != session {
                return Err(AgentLoopError::config(
                    "activation belongs to another session",
                ));
            }
            let missing: Vec<String> = activation
                .epoch
                .requires()
                .into_iter()
                .filter(|capability| {
                    !crate::hosting::PROTOCOL_CAPABILITIES.contains(&capability.as_str())
                })
                .collect();
            if !missing.is_empty() {
                // Hand the epoch back untouched and unsuspended: an executor
                // that knows these capabilities runs the session.
                activation
                    .epoch
                    .actor_store()
                    .release_actor(
                        session,
                        &config.holder,
                        activation.actor.fence,
                        activation.actor.consumed_seq,
                    )
                    .await?;
                return Err(AgentLoopError::config(format!(
                    "session requires protocol capabilities this Engine lacks: {}",
                    missing.join(", ")
                )));
            }
            let release = || async {
                activation
                    .epoch
                    .actor_store()
                    .release_actor(
                        session,
                        &config.holder,
                        activation.actor.fence,
                        activation.actor.consumed_seq,
                    )
                    .await
            };
            let resolved = match self.resolve(&activation.binding.behavior).await {
                Ok(Resolved::Unbuildable(error)) => {
                    // Decision: a definition the authority has but this
                    // process cannot build (a capability it lacks, an
                    // older executor) is this executor's limit, not the
                    // session's. Hand the epoch back untouched and
                    // unsuspended, as for a missing protocol capability:
                    // an executor that can build it runs the session.
                    release().await?;
                    return Err(AgentLoopError::config(format!(
                        "this Engine cannot build the session's agent definition: {error}"
                    )));
                }
                Ok(resolved) => resolved,
                Err(error) => {
                    release().await?;
                    return Err(error);
                }
            };
            let compatibility = binding_compatibility(&activation.binding, resolved.available())?;
            if !compatibility.is_available() {
                let reason = compatibility.suspension_reason();
                activation.epoch.suspend(reason).await?;
                // No runtime/effects were started. Release the claim without
                // consuming input so restored code can be retried immediately.
                activation
                    .epoch
                    .actor_store()
                    .release_actor(
                        session,
                        &config.holder,
                        activation.actor.fence,
                        activation.actor.consumed_seq,
                    )
                    .await?;
                return Err(AgentLoopError::config(reason));
            }
            let registration = resolved.registration()?;
            self.cache_hosted(session, activation.binding.clone(), &registration)?;
            let (actor_store, fence, consumed) = (
                activation.epoch.actor_store(),
                activation.actor.fence,
                activation.actor.consumed_seq,
            );
            // Heap-allocate the activation: the full runtime build and driver
            // future is large, and hosts often await activation inline.
            let ran_once = Box::pin(crate::hosting::execution::run(
                self,
                session,
                registration.agent,
                registration.harness,
                activation,
                config.clone(),
            ))
            .await;
            if let Err(error) = ran_once {
                // Decision: an unreachable event store (an object store outage
                // behind a data plane) is not this turn's failure. Setup reads
                // the session's history before the actor's lease loop starts,
                // and an error there ended the activation with the claim held:
                // it expired and counted an attempt, and three such claims
                // sealed the turn (10-minute store outage at 25,000 sessions a
                // shard on the Mac mini, 2026-11-24). Back off, then hand the
                // claim back without consuming input: a release resets the
                // poison guard's count, the input stays runnable, and the turn
                // runs once the store answers. The actor's own retries cover
                // the same outage inside the lease (`session_actor::turn`).
                if outage_release(session, &error, profile.event_store_down()) {
                    everruns_contracts::rt::sleep(BACKEND_RELEASE_BACKOFF).await;
                    if let Err(release) = actor_store
                        .release_actor(session, &config.holder, fence, consumed)
                        .await
                    {
                        tracing::warn!(%session, error = %release, "releasing a claim after a store outage failed");
                    }
                }
                return Err(error);
            }
            OUTAGE_RELEASES
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .remove(&session);
            if !profile.process_scheduler() {
                return Ok(());
            }
            ran = true;
        }
    }
}

/// How long an activation waits before handing back a claim its setup could
/// not use because the event store was unreachable (`Engine::activate`).
const BACKEND_RELEASE_BACKOFF: Duration = Duration::from_secs(5);

/// Per session, when its claims first started going back for a store outage.
static OUTAGE_RELEASES: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<SessionId, std::time::Instant>>,
> = std::sync::LazyLock::new(Default::default);

/// Whether an activation that failed with `error` hands its claim back
/// instead of letting it count toward the poison guard.
///
/// Decision: only while the host says its event store is down as a whole
/// (`SessionHosting::event_store_down`), not on one session's backend error
/// alone: an object that is missing or unreadable while the store answers is
/// that session's problem, and handing its claim back forever would keep a
/// turn that can never load from ever being sealed. And only for
/// `BACKEND_OUTAGE_LIMIT` per session, as the actor's own wait inside a lease;
/// past it the poison guard applies as for any failure.
fn outage_release(session: SessionId, error: &AgentLoopError, store_down: bool) -> bool {
    use everruns_core::host::session_actor::BACKEND_OUTAGE_LIMIT;
    if !error.is_backend_unavailable() || !store_down {
        return false;
    }
    let mut releases = OUTAGE_RELEASES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let since = *releases
        .entry(session)
        .or_insert_with(std::time::Instant::now);
    since.elapsed() < BACKEND_OUTAGE_LIMIT
}

#[cfg(test)]
mod outage_tests {
    use super::*;

    #[test]
    fn a_claim_goes_back_only_while_the_store_is_down_as_a_whole() {
        let backend =
            AgentLoopError::store("event log backend failure: Unable to open file x.messages.json");
        let healthy = SessionId::new();
        // One session's object unreadable while the store answers: the poison
        // guard must still see these, so the turn is sealed after its attempts.
        assert!(!outage_release(healthy, &backend, false));
        let down = SessionId::new();
        assert!(outage_release(down, &backend, true));
        // A missing object is final, outage or not.
        let missing = AgentLoopError::store("event log backend failure: object not found");
        assert!(!outage_release(down, &missing, true));
        // Bounded: past the limit the claim counts again.
        OUTAGE_RELEASES.lock().unwrap().insert(
            down,
            std::time::Instant::now() - everruns_core::host::session_actor::BACKEND_OUTAGE_LIMIT,
        );
        assert!(!outage_release(down, &backend, true));
    }
}

/// The Environment reference every defined agent's sessions bind.
const DEFINITION_ENVIRONMENT: &str = "agent-default";

/// The default definition Environment: one in-memory workspace per
/// session, kept as long as the Engine.
pub(super) fn volatile_definition_environment() -> Arc<dyn crate::hosting::EnvironmentFactory> {
    let workspace = crate::default_workspace::DefaultWorkspace::in_memory();
    Arc::new(move |session| {
        let workspace = workspace.clone();
        async move {
            workspace
                .environment(session)
                .await
                .map_err(|error| AgentLoopError::config(error.to_string()))
        }
    })
}

/// What a process has for an agent build (`Engine::resolve`).
pub(super) enum Resolved {
    /// Executable here.
    Ready(Box<Registration>),
    /// Neither registered here nor defined in the authority.
    Unknown,
    /// Defined in the authority, but this process cannot build it.
    Unbuildable(String),
}

impl Resolved {
    pub(super) fn available(&self) -> Option<&Registration> {
        match self {
            Self::Ready(registration) => Some(registration),
            Self::Unknown | Self::Unbuildable(_) => None,
        }
    }

    pub(super) fn registration(self) -> Result<Registration> {
        match self {
            Self::Ready(registration) => Ok(*registration),
            Self::Unknown => Err(AgentLoopError::config(
                "retained agent build is unavailable",
            )),
            Self::Unbuildable(error) => Err(AgentLoopError::config(format!(
                "this Engine cannot build the agent definition: {error}"
            ))),
        }
    }
}

/// The registration of a member of `lead`'s team. A member's build is
/// derived from its lead's (`member_build`), so a member session resumes
/// after a restart once the lead is available.
fn member_registration(
    lead: &Registration,
    member: everruns_contracts::typed_id::AgentId,
) -> Option<Registration> {
    Some(Registration {
        agent: lead.agent.member_on_host(member)?,
        harness: None,
        environment: lead.environment.clone(),
        defined: lead.defined,
    })
}

/// The Harness a session binding records for `registration`.
///
/// Decision: a session of a defined agent binds no Harness. Its revision
/// names the Harness, and the session moves between revisions, so a bound
/// copy could only disagree: the authority would have to derive it from
/// the definition the same way every executor's hydrator does, and any
/// difference suspended the session as unavailable configuration.
fn bound_harness(registration: &Registration) -> serde_json::Result<Option<serde_json::Value>> {
    if registration.defined {
        return Ok(None);
    }
    registration
        .harness
        .as_ref()
        .map(serde_json::to_value)
        .transpose()
}

/// Whether `registration`, what this process has for the binding's build,
/// can run a session bound as `binding`.
fn binding_compatibility(
    binding: &SessionBinding,
    registration: Option<&Registration>,
) -> Result<SessionCompatibility> {
    if binding.framework != SESSION_RUNTIME_VERSION {
        return Ok(SessionCompatibility::UnsupportedRuntimeVersion {
            required: binding.framework,
            supported: SESSION_RUNTIME_VERSION,
        });
    }
    let Some(registration) = registration else {
        return Ok(SessionCompatibility::MissingBuild {
            required: binding.behavior.clone(),
        });
    };
    let harness = bound_harness(registration)
        .map_err(|_| AgentLoopError::config("invalid registered Harness"))?;
    if binding.harness != harness
        || binding.environment
            != registration
                .environment
                .as_ref()
                .map(|(reference, _)| reference.clone())
    {
        return Ok(SessionCompatibility::ConfigurationUnavailable);
    }
    Ok(SessionCompatibility::Available)
}

/// The immutable binding a registered build creates. An Agent cannot choose a
/// second authority beneath the Engine profile.
pub(super) fn registered_binding(
    build: &AgentBuild,
    registration: &Registration,
    metadata: serde_json::Value,
) -> Result<SessionBinding> {
    if registration.agent.custom_backends().is_some() {
        return Err(AgentLoopError::config(
            "Agent backends conflict with Engine hosting",
        ));
    }
    #[cfg(feature = "local")]
    if registration.agent.local_config().is_some() {
        return Err(AgentLoopError::config(
            "Agent local profile conflicts with Engine hosting",
        ));
    }
    Ok(SessionBinding {
        behavior: build.clone(),
        harness: bound_harness(registration)
            .map_err(|_| AgentLoopError::config("invalid Harness binding"))?,
        environment: registration
            .environment
            .as_ref()
            .map(|(reference, _)| reference.clone()),
        framework: SESSION_RUNTIME_VERSION,
        metadata,
    })
}

impl Engine {
    pub(super) fn is_hosted(&self, session: SessionId) -> bool {
        self.inner
            .sessions
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(&session)
            .is_none_or(|entry| entry.durable_binding.is_some())
    }

    pub(super) fn create_volatile(&self, agent: Agent) -> Session {
        let session = SessionId::new();
        let build = AgentBuild::new(agent.name(), format!("process-{session}"));
        let reference = format!("process-environment-{session}");
        let factory = agent.environment_factory();
        self.register_agent_with_environment(
            build.clone(),
            agent.clone(),
            None,
            &reference,
            factory,
        )
        .expect("fresh process registration");
        self.inner
            .sessions
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(
                session,
                EngineSessionEntry {
                    agent: Some(agent),
                    harness: None,
                    state: None,
                    selected_environment: None,
                    durable_binding: Some(SessionBinding {
                        framework: SESSION_RUNTIME_VERSION,
                        behavior: build,
                        harness: None,
                        environment: Some(reference),
                        metadata: serde_json::Value::Null,
                    }),
                    provisional: true,
                    creation: Some(Arc::new(OnceCell::new())),
                    used: 0,
                },
            );
        let handle = Session::new(self.binding(session), None, self.inner.observers.clone());
        self.remember_state(session, &handle);
        handle
    }

    pub(super) async fn ensure_hosted_created(&self, session: SessionId) -> Result<()> {
        let creation = self
            .inner
            .sessions
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(&session)
            .and_then(|entry| entry.creation.clone());
        if let Some(creation) = creation {
            creation
                .get_or_try_init(|| async {
                    let binding = {
                        let mut sessions = self
                            .inner
                            .sessions
                            .lock()
                            .unwrap_or_else(|p| p.into_inner());
                        let entry = sessions
                            .get_mut(&session)
                            .ok_or_else(|| AgentLoopError::SessionNotFound(session))?;
                        entry.provisional = false;
                        entry
                            .durable_binding
                            .clone()
                            .ok_or_else(|| AgentLoopError::config("missing provisional binding"))?
                    };
                    self.profile()?.create(session, &binding).await
                })
                .await?;
            Ok(())
        } else {
            self.profile()?.status(session).await.map(|_| ())
        }
    }

    pub(super) fn bind_volatile_environment(
        &self,
        session: SessionId,
        environment: crate::Environment,
    ) -> std::result::Result<bool, SessionEnvironmentError> {
        let mut sessions = self
            .inner
            .sessions
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let entry = sessions
            .get_mut(&session)
            .ok_or(SessionEnvironmentError::Unavailable)?;
        if !entry.provisional {
            return Ok(false);
        }
        entry
            .agent
            .as_ref()
            .ok_or(SessionEnvironmentError::Unavailable)?
            .validate_session_environment(&environment)?;
        let binding = entry
            .durable_binding
            .as_mut()
            .ok_or(SessionEnvironmentError::Unavailable)?;
        entry.selected_environment = Some(environment.clone());
        let reference = format!("process-environment-{session}");
        let factory = Arc::new(move |_| {
            let environment = environment.clone();
            async move { Ok(environment) }
        });
        self.inner
            .registry
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get_mut(&binding.behavior)
            .ok_or(SessionEnvironmentError::Unavailable)?
            .environment = Some((reference.clone(), factory));
        binding.environment = Some(reference);
        Ok(true)
    }
}

#[cfg(all(test, feature = "builtins", feature = "filesystem"))]
mod dreaming_tests {
    use super::*;

    #[tokio::test]
    async fn session_timer_does_not_postpone_another_sessions_due_job() {
        let directory = tempfile::tempdir().unwrap();
        let mut config = crate::DreamingConfig::new(crate::DreamDestination {
            mount: "/memory/user".into(),
            path: "/learned".into(),
            instructions: String::new(),
        });
        config.trigger.mode = crate::DreamTriggerMode::Manual;
        config.budget.max_cost_usd_per_day = None;
        let make_agent = |config| {
            Agent::builder()
                .instructions("Acknowledge")
                .model(crate::Model::simulated("{\"notes\":[]}"))
                .memory_directory("/memory/user", directory.path())
                .capability(config)
                .build()
                .unwrap()
        };
        let engine = Engine::new();
        let other = engine.create(make_agent(config.clone()));
        other.send_and_wait("Remember UTC.").await.unwrap();
        let runtime = engine
            .query_runtime_hosted(other.session_id())
            .await
            .unwrap()
            .runtime;
        let context = runtime.load_context(other.session_id()).await.unwrap();
        let org =
            everruns_core::host::in_process_internal_org_id(&context.snapshot.organization_id);
        let host = everruns_core::host::dreaming::RuntimeDreamingHost::new(
            runtime,
            org,
            other.session_id(),
        )
        .await
        .unwrap();
        assert!(host.enqueue(true).await.unwrap());
        // This due job deliberately has no local timer. Another session's
        // callback must leave it for its own host/alarm, not postpone it.
        let store = everruns_core::engine::dreaming::runner::DreamingHost::store(&host);
        let other_key = everruns_core::engine::dreaming::runner::job_key(other.session_id());
        let before = store.get(org, &other_key).await.unwrap().unwrap();
        config.trigger.mode = crate::DreamTriggerMode::Idle;
        config.trigger.min_new_turns = 1;
        config.trigger.idle_after_seconds = 1;
        let automatic = engine.create(make_agent(config));
        automatic.send_and_wait("Remember Rust.").await.unwrap();
        let key = everruns_core::engine::dreaming::runner::job_key(automatic.session_id());
        let deadline = everruns_contracts::rt::Instant::now() + Duration::from_secs(10);
        loop {
            let completed = store.get(org, &key).await.unwrap().is_some_and(|row| {
                serde_json::from_str::<serde_json::Value>(&row.value).unwrap()["job"]["completed"]
                    == true
            });
            if completed {
                break;
            }
            assert!(
                everruns_contracts::rt::Instant::now() < deadline,
                "own dreaming job did not finish"
            );
            everruns_contracts::rt::sleep(Duration::from_millis(10)).await;
        }
        let after = store.get(org, &other_key).await.unwrap().unwrap();
        assert_eq!(before.revision, after.revision);
        assert_eq!(before.value, after.value);
        assert_eq!(before.due_at, after.due_at);
    }
}
