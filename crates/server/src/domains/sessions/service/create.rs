//! Constructing sessions: from scratch, from a channel, from a trigger, from a blueprint.

use super::*;
use crate::domains::harnesses::record::HarnessExecution;
use crate::domains::sandbox_templates::record::SandboxTargetKind;

impl SessionService {
    pub fn new(db: Arc<StorageBackend>) -> Self {
        Self {
            principal_service: PrincipalService::new(db.clone()),
            capability_registry: crate::platform::oss_capability_registry(),
            session_file_service: WorkspaceFileService::new(db.clone()),
            db,
            session_sandbox_service: None,
            caps: OrgCaps::from_env(),
        }
    }

    /// Create a new SessionService with a custom capability registry.
    pub fn with_registry(db: Arc<StorageBackend>, registry: CapabilityRegistry) -> Self {
        Self {
            principal_service: PrincipalService::new(db.clone()),
            capability_registry: registry,
            session_file_service: WorkspaceFileService::new(db.clone()),
            db,
            session_sandbox_service: None,
            caps: OrgCaps::from_env(),
        }
    }

    pub fn with_caps(mut self, caps: OrgCaps) -> Self {
        self.caps = caps;
        self
    }

    /// Share virtual mounts with consumer workspace views, so read-only
    /// capability files cannot be shadowed by a separate HTTP registry.
    pub fn workspace_file_service(&self) -> &WorkspaceFileService {
        &self.session_file_service
    }

    /// Attach a virtual mount registry to the internal session file service.
    pub fn with_virtual_registry(
        mut self,
        registry: Arc<crate::domains::session_files::virtual_mount_registry::VirtualMountRegistry>,
    ) -> Self {
        self.session_file_service =
            WorkspaceFileService::new(self.db.clone()).with_virtual_registry(registry);
        self
    }

    pub fn with_session_sandbox_service(mut self, service: Arc<SessionSandboxService>) -> Self {
        self.session_sandbox_service = Some(service);
        self
    }

    pub async fn create(
        &self,
        caller: &Caller,
        harness_id: Uuid,
        agent_internal_id: Option<Uuid>,
        agent_public_id: Option<AgentId>,
        source: SessionSource,
        req: CreateSessionRequest,
    ) -> Result<Session> {
        self.create_bound(
            caller,
            harness_id,
            agent_internal_id,
            agent_public_id,
            source,
            req,
            None,
        )
        .await
    }

    /// Carry a host-resolved binding separately from client-supplied configuration.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn create_bound(
        &self,
        caller: &Caller,
        harness_id: Uuid,
        agent_internal_id: Option<Uuid>,
        agent_public_id: Option<AgentId>,
        source: SessionSource,
        req: CreateSessionRequest,
        model_binding: Option<everruns_contracts::ModelBinding>,
    ) -> Result<Session> {
        self.create_inner(
            caller,
            harness_id,
            agent_internal_id,
            agent_public_id,
            None,
            None,
            None,
            source,
            req,
            model_binding,
        )
        .await
    }

    /// Create an ingress-owned session using the channel's verified execution
    /// owner and identity. Internal callers must pass structural attribution;
    /// users cannot set these pointers or choose another channel's owner.
    #[allow(clippy::too_many_arguments)]
    pub async fn create_from_channel(
        &self,
        caller: &Caller,
        harness_id: Uuid,
        agent_internal_id: Option<Uuid>,
        agent_public_id: Option<AgentId>,
        channel_internal_id: Option<Uuid>,
        trigger_internal_id: Option<Uuid>,
        owner_principal_id: PrincipalId,
        resolved_owner_user_id: Option<Uuid>,
        source: SessionSource,
        req: CreateSessionRequest,
    ) -> Result<Session> {
        self.create_inner(
            caller,
            harness_id,
            agent_internal_id,
            agent_public_id,
            channel_internal_id,
            trigger_internal_id,
            Some((owner_principal_id, resolved_owner_user_id)),
            source,
            req,
            None,
        )
        .await
    }

    /// Create a session owned by an agent that one of its triggers started.
    /// Create a trigger-owned session with its persisted execution authority.
    #[allow(clippy::too_many_arguments)]
    pub async fn create_from_agent_trigger(
        &self,
        caller: &Caller,
        harness_id: Uuid,
        agent_internal_id: Uuid,
        agent_public_id: AgentId,
        // The trigger that started this session, recorded as
        // `sessions.trigger_id` so its budget subject is a column rather than
        // the `agent_trigger:` tag (EVE-1138).
        trigger_internal_id: Option<Uuid>,
        owner_principal_id: PrincipalId,
        resolved_owner_user_id: Option<Uuid>,
        source: SessionSource,
        req: CreateSessionRequest,
    ) -> Result<Session> {
        self.create_inner(
            caller,
            harness_id,
            Some(agent_internal_id),
            Some(agent_public_id),
            None,
            trigger_internal_id,
            Some((owner_principal_id, resolved_owner_user_id)),
            source,
            req,
            None,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn create_inner(
        &self,
        caller: &Caller,
        harness_id: Uuid,
        agent_internal_id: Option<Uuid>,
        agent_public_id: Option<AgentId>,
        // Endpoint whose ingress is creating this session (EVE-1004). Every
        // channel path knows its endpoint, so this is passed rather than
        // inferred from tags — the tag spelling differs per transport and a
        // channel may have sibling channels with different authority.
        channel_id: Option<Uuid>,
        // Agent trigger whose ingress is creating this session (EVE-1138).
        // Passed rather than inferred from the `app_channel:`/`agent_trigger:`
        // tags: it is the budget subject for trigger ingress, and no budget
        // subject is resolved from a tag any more.
        trigger_id: Option<Uuid>,
        // (principal, resolved_user) override; used by channel ingress so
        // the session owner matches the channel (not the internal caller).
        owner_override: Option<(PrincipalId, Option<Uuid>)>,
        // How this session was started (EVE-852). Resolved by the calling
        // ingress path, never read from the request body except for the two
        // client-declarable variants the CreateSession command validates.
        source: SessionSource,
        req: CreateSessionRequest,
        model_binding: Option<everruns_contracts::ModelBinding>,
    ) -> Result<Session> {
        // Every ingress path lands here, so the retired attach is refused at the
        // creation boundary too, not only by the `CreateSession` command.
        if req.workspace_id.is_some() {
            return Err(BadRequestError::new(
                crate::domains::sessions::types::WORKSPACE_ATTACH_RETIRED,
            )
            .into());
        }
        let org_id = caller.org_id;
        let org_public_id = &caller.org_public_id;
        let harness_id = HarnessId::from_uuid(harness_id);
        let agent_id = agent_internal_id.map(AgentId::from_uuid);

        if req.seed != SessionSeedMode::Fresh && req.forked_from_session_id.is_none() {
            return Err(BadRequestError::new("seed requires forked_from_session_id").into());
        }

        // EVE-508: check per-org concurrent session cap before creating.
        let active_sessions = self.db.count_active_sessions_for_org(org_id).await?;
        if active_sessions >= self.caps.max_concurrent_sessions as i64 {
            return Err(BadRequestError::new(format!(
                "Too many concurrent sessions: org has {} active sessions (limit {}); retry later",
                active_sessions, self.caps.max_concurrent_sessions
            ))
            .into());
        }

        let harness = self
            .db
            .get_harness(org_id, harness_id)
            .await?
            .ok_or_else(|| ResourceNotFoundError::new("Harness"))?;
        if harness.status != "active" {
            anyhow::bail!("Archived or deleted harnesses cannot be assigned");
        }
        let effective_harness = resolve_effective_harness(self.db.as_ref(), org_id, harness_id)
            .await?
            .ok_or_else(|| ResourceNotFoundError::new("Harness"))?;
        let agent = if let Some(aid) = agent_id {
            let agent = self
                .db
                .get_agent(org_id, aid)
                .await?
                .ok_or_else(|| ResourceNotFoundError::new("Agent"))?;
            if agent.status != "active" {
                anyhow::bail!("Archived or deleted agents cannot be assigned");
            }
            Some(agent)
        } else {
            None
        };
        let agent_mcp_servers = agent
            .as_ref()
            .map(|agent| serde_json::from_value(agent.mcp_servers.clone()).unwrap_or_default());

        // Every session runs the agent's current configuration; it records
        // the history revision it started on so a trace still says exactly
        // what ran (`everruns history show <agent> --revision N`). Agent
        // versions and pinning are retired (change-history phase 5).
        let agent_revision = match &agent {
            Some(agent) => {
                self.db
                    .latest_entity_revision(
                        org_id,
                        crate::domains::change_history::EntityKind::Agent.as_str(),
                        &agent.public_id,
                    )
                    .await?
            }
            None => None,
        };

        let resolved_sandbox = resolve_primary_sandbox(
            &self.db,
            org_id,
            harness.id.uuid(),
            &effective_harness,
            agent.as_ref(),
            req.sandbox.as_ref(),
            caller.user_id,
        )
        .await?;
        // A session follows its agent's harness and sandbox when the agent
        // changes them, unless it chose its own here
        // (`data_plane::follow`).
        let own_setup = match &agent {
            Some(agent) => {
                let agent_harness = if agent.harness_source == "organization_default" {
                    self.db
                        .get_organization_settings(org_id)
                        .await?
                        .and_then(|row| row.default_harness_id)
                        .unwrap_or(agent.harness_id)
                } else {
                    agent.harness_id
                };
                agent_harness != harness_id || req.sandbox.is_some()
            }
            None => false,
        };

        let actor_id = if let Some(identity_id) = req.actor_id {
            let identity = self
                .db
                .get_actor(org_id, identity_id)
                .await?
                .ok_or_else(|| ResourceNotFoundError::new("Agent identity"))?;
            if identity.status != "active" {
                anyhow::bail!("Archived or deleted actors cannot be assigned");
            }
            Some(identity.id)
        } else {
            None
        };

        // Store only an explicitly requested model. Turns resolve the rest
        // (agent, then harness, then org default) when they run, so changing
        // the agent's default model reaches sessions that already exist.
        let model_id = self.validate_model_id(org_id, req.model_id).await?;

        let has_caller_supplied_session_capabilities = !req.capabilities.is_empty();
        crate::domains::capabilities::validation::validate_caller_sandbox_capabilities(
            &req.capabilities,
        )?;
        // Agent-cap lookup failures propagate (sandbox auto-start treats them
        // as fatal), unlike the best-effort `resolve_session_capability_configs`
        // used by the advisory delete path.
        let agent_capabilities = if let Some(agent_id) = agent_id {
            self.db
                .get_agent_capabilities(agent_id.uuid())
                .await?
                .into_iter()
                .map(|row| AgentCapabilityConfig::with_config(row.capability_id, row.config))
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        let mut session_capabilities =
            crate::domains::sandbox_templates::resolution::apply_sandbox_to_capabilities(
                &req.capabilities,
                &merge_capabilities(&effective_harness.capabilities, &agent_capabilities),
                resolved_sandbox.as_ref().map(|sandbox| &sandbox.spec),
            );
        // Decision (2026-11-25): children talk to each other only when their
        // parent's agent turned on Sibling communication
        // (knowledge/runtime-resources/threads.md). The host attaches it to
        // the child session, not the child's agent: the same agent on its own
        // has no run to talk in.
        if let Some(parent_id) = req.parent_session_id
            && self.parent_allows_sibling_talk(org_id, parent_id).await?
        {
            attach_sibling_communication(
                &mut session_capabilities,
                &[&effective_harness.capabilities, &agent_capabilities],
            );
        }

        // EVE-AARDVARK: authorize high-risk session capability assignment
        // before full config validation so unauthorized callers cannot force
        // expensive validation for capabilities they are not allowed to use.
        self.require_admin_for_high_risk_session_capabilities(
            caller,
            org_id,
            harness_id.uuid(),
            agent_id.map(|id| id.uuid()),
            &session_capabilities,
            has_caller_supplied_session_capabilities,
        )
        .await?;

        // Validate session-level capability refs before persisting.
        crate::domains::capabilities::validation::validate_resolved_capability_refs(
            &self.db,
            org_id,
            &session_capabilities,
        )
        .await?;

        // EVE-709: reject sessions whose harness/agent/session require a built-in
        // capability that is not available in this deployment (e.g. a feature-gated
        // `container_sandbox` when `FEATURE_CONTAINER_SANDBOX` is off). Without this
        // gate the missing capability's tools are silently dropped and the session
        // degrades into a different execution target (e.g. Bashkit), so the user
        // believes isolated work ran when it did not. Fail clearly instead.
        self.require_available_capabilities(
            org_id,
            harness_id.uuid(),
            agent_id.map(|id| id.uuid()),
            &session_capabilities,
        )
        .await?;

        let mut scoped_mcp_layers = vec![&effective_harness.mcp_servers];
        if let Some(ref agent_mcp_servers) = agent_mcp_servers {
            scoped_mcp_layers.push(agent_mcp_servers);
        }
        scoped_mcp_layers.push(&req.mcp_servers);
        crate::domains::mcp_servers::scoped_mcp::validate_merged_scoped_mcp_servers_for_org(
            &self.db,
            org_id,
            scoped_mcp_layers,
        )
        .await?;

        // Serialize capabilities to JSON for storage
        let capabilities_json = serde_json::to_value(&session_capabilities)?;

        let hints_json = req
            .hints
            .as_ref()
            .map(|h| serde_json::to_value(h).unwrap_or_default());

        if !caller.is_internal
            && req.tags.iter().any(|tag| {
                RESERVED_SESSION_TAG_PREFIXES
                    .iter()
                    .any(|prefix| tag.starts_with(prefix))
            })
        {
            return Err(BadRequestError::new(RESERVED_SESSION_TAG_ERROR).into());
        }

        let (owner_principal_id, resolved_owner_user_id) = match owner_override {
            // Channel ingress: trust the channel's owner so shared-session
            // lookups (which key on `channel.owner_principal_id`) actually match
            // sessions created here.
            Some((principal_id, resolved_user_id)) => (principal_id, resolved_user_id),
            None => {
                let owner_principal = self
                    .principal_service
                    .default_runtime_owner_principal(caller, actor_id)
                    .await?;
                (owner_principal.id, owner_principal.resolved_user_id)
            }
        };

        let requested_goal = req.goal.clone();
        let forked_from_session_id = req.forked_from_session_id;
        let seed = req.seed;
        let fork_up_to_sequence = req.fork_up_to_sequence;

        // On a data plane, its own settings run as its own declaration.
        let session_layer = crate::domains::data_plane::sessions::session_layer(&req);
        let input = CreateSessionRow {
            mcp_creator: crate::auth::mcp_attribution::for_user(caller.user_id)
                .map(serde_json::to_value)
                .transpose()?,
            org_id,
            source,
            channel_id,
            trigger_id,
            harness_id: Some(harness_id),
            agent_id,
            agent_revision,
            actor_id,
            playground_user_id: req.playground_user_id,
            owner_principal_id,
            resolved_owner_user_id,
            title: req.title,
            locale: req.locale.clone(),
            tags: req.tags,
            model_id,
            helper_model_binding: model_binding,
            capabilities: capabilities_json,
            tools: serde_json::to_value(&req.tools).unwrap_or_default(),
            mcp_servers: serde_json::to_value(&req.mcp_servers).unwrap_or_default(),
            system_prompt: req.system_prompt.clone(),
            initial_files: serde_json::to_value(&req.initial_files).unwrap_or_default(),
            hints: hints_json,
            network_access: req
                .network_access
                .as_ref()
                .map(|na| serde_json::to_value(na).unwrap_or_default()),
            max_iterations: max_iterations::to_db(req.max_iterations)?,
            parallel_tool_calls: req.parallel_tool_calls,
            blueprint_id: None,
            blueprint_config: None,
            parent_session_id: req.parent_session_id,
            budget_root_session_id: req.budget_root_session_id,
            // Always a fresh default workspace (see `WORKSPACE_ATTACH_RETIRED`).
            workspace_id: None,
        };
        // Data plane v2: the record is written here and the session runs on
        // the org's data plane (see `data_plane::sessions`).
        let data_plane = crate::domains::data_plane::ControlPlane::from_env(self.db.clone());
        let on_data_plane =
            crate::domains::data_plane::sessions::on_data_plane(&data_plane, org_id).await?
                && !crate::domains::data_plane::sessions::runs_on_custom_worker(&self.db, agent_id)
                    .await?;
        let row = self.db.create_session(input).await?;
        if own_setup {
            self.db.set_session_own_setup(org_id, row.id, true).await?;
        }
        let scoped_memory = ScopedMemoryContext {
            agent_id,
            harness_id: Some(harness_id),
            // User memory is private to the resolved user; Playground sessions
            // run as someone else's preview and never receive it.
            user_id: if self.db.is_playground_session(row.id).await? {
                None
            } else {
                resolved_owner_user_id
            },
        };
        // A data plane is sent the session's Memory mounts with the create
        // (`data_plane::memory`), resolved from Memories that must exist by
        // then.
        if on_data_plane {
            self.ensure_scoped_memories(org_id, scoped_memory).await?;
        }
        // Pinned before a data plane creates the session: it runs the
        // pinned sandbox (`data_plane::sandboxes`).
        if let Some(sandbox) = &resolved_sandbox {
            self.db
                .pin_primary_sandbox(row.id, &sandbox.name, &sandbox.spec)
                .await?;
        }
        if on_data_plane
            && let Err(error) = crate::domains::data_plane::sessions::created(
                &data_plane,
                org_id,
                row.id,
                harness_id,
                agent_id,
                &req.initial_files,
                session_layer,
            )
            .await
        {
            tracing::warn!(session_id = %row.id, error = %format!("{error:#}"), "the data plane did not create the session");
            // A record nothing runs would take messages nobody answers.
            self.db.delete_session(org_id, row.id).await?;
            return Err(crate::errors::ConflictError::new(
                "the organization's data plane did not take the session; try again",
            )
            .with_code("data_plane_unavailable")
            .into());
        }
        let row = if requested_goal.is_some() {
            self.db
                .update_session(
                    org_id,
                    row.id,
                    UpdateSession {
                        goal: requested_goal,
                        ..Default::default()
                    },
                )
                .await?
                .unwrap_or(row)
        } else {
            row
        };
        let mut session = Self::row_to_session(row, org_public_id, Some(harness_id));
        self.hydrate_ownership(org_id, &mut session).await?;

        // Populate features before overriding agent_id (needs internal UUID)
        self.populate_features(org_id, &mut session).await?;

        // Override agent_id with public_id (DB stores internal UUID as FK)
        session.agent_id = agent_public_id;

        // Apply capability mounts (harness + agent + session capabilities) and
        // address the session's working tree, keyed by workspace id.
        self.apply_capability_mounts(
            org_id,
            harness_id.uuid(),
            agent_id.map(|a| a.uuid()),
            &session_capabilities,
            session.workspace_id.uuid(),
            Some(scoped_memory),
        )
        .await?;

        // Agent/harness files seed the session's fresh workspace.
        self.apply_initial_files(
            org_id,
            harness_id.uuid(),
            agent_id.map(|a| a.uuid()),
            &req.initial_files,
            session.workspace_id.uuid(),
        )
        .await?;

        // Effective capability list (harness + agent + session), resolved once
        // and shared by sandbox auto-start and the session_start hook so the
        // merge rule lives in exactly one place per call.
        let effective_capabilities = merge_capabilities(
            &merge_capabilities(&effective_harness.capabilities, &agent_capabilities),
            &session_capabilities,
        );
        let effective_capabilities =
            crate::domains::capabilities::queries::hydrate_declarative_capability_configs(
                self.db.as_ref(),
                org_id,
                effective_capabilities,
            )
            .await?;

        if let Some(service) = &self.session_sandbox_service {
            let service = service.clone();
            let session_id = session.id;
            let capabilities = effective_capabilities.clone();
            crate::storage::transaction::after_commit(async move {
                service
                    .auto_start_for_capabilities(session_id, &capabilities)
                    .await;
            })
            .await;
        }

        // session_start lifecycle hooks (advisory). Fire after the session row,
        // mounts, and initial files are in place so a hook can observe/seed the
        // session VFS.
        self.fire_session_lifecycle_hooks(
            org_id,
            session.id,
            agent_id.map(|a| a.to_string()),
            &effective_capabilities,
            everruns_core::user_hook_types::HookEvent::SessionStart,
            serde_json::json!({ "agent_id": agent_id.map(|a| a.to_string()) }),
        )
        .await;

        if let Some(source_session_id) = forked_from_session_id {
            self.apply_session_seed(
                org_id,
                source_session_id,
                session.id,
                session.workspace_id.uuid(),
                seed,
                fork_up_to_sequence,
                &mut session,
            )
            .await?;
        }

        Ok(session)
    }

    /// Create a blueprint-backed session (used by gRPC platform create).
    /// Skips agent validation since blueprint sessions don't inherit agent config.
    pub async fn create_blueprint_session(
        &self,
        caller: &Caller,
        harness_id: Uuid,
        blueprint_id: String,
        blueprint_config: Option<serde_json::Value>,
        source: SessionSource,
        req: CreateSessionRequest,
    ) -> Result<Session> {
        let org_id = caller.org_id;
        let org_public_id = &caller.org_public_id;
        let harness_id = HarnessId::from_uuid(harness_id);
        let effective_harness = crate::domains::harnesses::queries::resolve_effective(
            self.db.as_ref(),
            org_id,
            harness_id,
        )
        .await?
        .ok_or_else(|| ResourceNotFoundError::new("Harness"))?;
        crate::domains::mcp_servers::scoped_mcp::validate_merged_scoped_mcp_servers_for_org(
            &self.db,
            org_id,
            [&effective_harness.mcp_servers, &req.mcp_servers],
        )
        .await?;
        let owner_principal = self
            .principal_service
            .default_runtime_owner_principal(caller, None)
            .await?;
        let requested_goal = req.goal.clone();

        let input = CreateSessionRow {
            mcp_creator: crate::auth::mcp_attribution::for_user(caller.user_id)
                .map(serde_json::to_value)
                .transpose()?,
            playground_user_id: None,
            workspace_id: None,
            org_id,
            source,

            channel_id: None,
            trigger_id: None,
            harness_id: Some(harness_id),
            agent_id: None,
            agent_revision: None,
            actor_id: None,
            owner_principal_id: owner_principal.id,
            resolved_owner_user_id: owner_principal.resolved_user_id,
            title: req.title,
            locale: req.locale,
            tags: req.tags,
            model_id: None,
            helper_model_binding: None,
            capabilities: serde_json::Value::Array(vec![]),
            tools: serde_json::Value::Array(vec![]),
            mcp_servers: serde_json::to_value(&req.mcp_servers).unwrap_or_default(),
            system_prompt: req.system_prompt.clone(),
            initial_files: serde_json::to_value(&req.initial_files).unwrap_or_default(),
            hints: None,
            network_access: req
                .network_access
                .as_ref()
                .map(|na| serde_json::to_value(na).unwrap_or_default()),
            max_iterations: max_iterations::to_db(req.max_iterations)?,
            parallel_tool_calls: req.parallel_tool_calls,
            blueprint_id: Some(blueprint_id),
            blueprint_config,
            parent_session_id: None,
            budget_root_session_id: None,
        };
        let mut row = self.db.create_session(input).await?;
        if requested_goal.is_some() {
            row = self
                .db
                .update_session(
                    org_id,
                    row.id,
                    UpdateSession {
                        goal: requested_goal,
                        ..Default::default()
                    },
                )
                .await?
                .unwrap_or(row);
        }
        let mut session = Self::row_to_session(row, org_public_id, Some(harness_id));
        self.populate_features(org_id, &mut session).await?;

        // Apply session-level initial files to the session filesystem
        if !req.initial_files.is_empty() {
            self.apply_initial_files(
                org_id,
                harness_id.uuid(),
                None, // Blueprint sessions have no agent
                &req.initial_files,
                session.id.uuid(),
            )
            .await?;
        }

        Ok(session)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn apply_session_seed(
        &self,
        org_id: i64,
        source_session_id: SessionId,
        child_session_id: SessionId,
        child_workspace_id: Uuid,
        seed: SessionSeedMode,
        fork_up_to_sequence: Option<i32>,
        child: &mut Session,
    ) -> Result<()> {
        let source = self
            .db
            .get_session(org_id, source_session_id)
            .await?
            .ok_or_else(|| ResourceNotFoundError::new("Source session"))?;
        // A v2 source's history and storage are in its shard (`fork_plane`).
        if let Some(plane) =
            super::fork_plane::plane_of(&self.db, org_id, source_session_id).await?
        {
            let fork_sequence = if seed == SessionSeedMode::Fork {
                super::fork_plane::seed_fork(
                    &self.db,
                    org_id,
                    &plane,
                    child_session_id,
                    fork_up_to_sequence,
                )
                .await?
            } else {
                None
            };
            self.db
                .set_session_fork_lineage(child_session_id, source_session_id, fork_sequence)
                .await?;
            child.forked_from_session_id = Some(source_session_id);
            child.forked_from_sequence = fork_sequence;
            return Ok(());
        }
        let fork_sequence = if seed == SessionSeedMode::Fork {
            Some(
                self.copy_session_events(source_session_id, child_session_id, fork_up_to_sequence)
                    .await?,
            )
            .flatten()
        } else {
            None
        };

        if matches!(seed, SessionSeedMode::Fork | SessionSeedMode::Workspace) {
            self.copy_workspace_files(source.workspace_id, child_workspace_id)
                .await?;
        }
        if seed == SessionSeedMode::Fork {
            self.copy_session_storage(source_session_id, child_session_id)
                .await?;
            self.db
                .copy_session_databases(source_session_id, child_session_id)
                .await?;
            if let Some(fork_sequence) = fork_sequence {
                self.db
                    .copy_compaction_checkpoints(source_session_id, child_session_id, fork_sequence)
                    .await?;
            }
        }

        self.db
            .set_session_fork_lineage(child_session_id, source_session_id, fork_sequence)
            .await?;
        child.forked_from_session_id = Some(source_session_id);
        child.forked_from_sequence = fork_sequence;
        Ok(())
    }

    pub(crate) async fn validate_model_id(
        &self,
        org_id: i64,
        model_id: Option<ModelId>,
    ) -> Result<Option<ModelId>> {
        let Some(model_id) = model_id else {
            return Ok(None);
        };

        let model = self
            .db
            .get_model(org_id, model_id.uuid())
            .await?
            .ok_or_else(|| ResourceNotFoundError::new("Model"))?;

        crate::domains::models::catalog::require_chat(model.provider_metadata.as_ref())?;
        Ok(Some(model_id))
    }

    /// Whether the agent of `parent` has Sibling communication, so its
    /// children may talk to each other.
    async fn parent_allows_sibling_talk(&self, org_id: i64, parent: SessionId) -> Result<bool> {
        use everruns_capabilities::capabilities::SIBLING_COMMUNICATION_CAPABILITY_ID;
        let Some(agent_id) = self
            .db
            .get_session(org_id, parent)
            .await?
            .and_then(|session| session.agent_id)
        else {
            return Ok(false);
        };
        Ok(self
            .db
            .get_agent_capabilities(agent_id.uuid())
            .await?
            .iter()
            .any(|row| {
                row.capability_id == SIBLING_COMMUNICATION_CAPABILITY_ID
                    || row.capability_id
                        == everruns_contracts::capability::delegation::LEGACY_RUN_CONVERSATION_ID
            }))
    }
}

/// The primary sandbox a session of harness `harness_id` running `agent`
/// is pinned to (`requested`: the session's own choice), its credential
/// bound to the account that pays: `user_id` is the session's person. A
/// data plane's subagent gets its sandbox the same way
/// (`data_plane::subagents`).
pub(crate) async fn resolve_primary_sandbox(
    db: &Arc<StorageBackend>,
    org_id: i64,
    harness_id: Uuid,
    effective_harness: &crate::domains::harnesses::record::Harness,
    agent: Option<&crate::storage::AgentRow>,
    requested: Option<&crate::domains::sandbox_templates::record::SandboxSelection>,
    user_id: Option<Uuid>,
) -> Result<Option<crate::domains::sandbox_templates::resolution::ResolvedSandboxSelection>> {
    let agent_sandbox_policy: Option<SandboxPolicy> = agent
        .and_then(|agent| agent.environments.clone())
        .and_then(|value| serde_json::from_value(value).ok());
    let execution = crate::domains::harnesses::queries::execution_rule(
        db,
        org_id,
        HarnessId::from_uuid(harness_id),
    )
    .await?;
    let harness_fixes_bashkit = execution == HarnessExecution::FixedBashkit;
    let harness_requires_execution = effective_harness.capabilities.iter().any(|capability| {
        matches!(
            capability.capability_id(),
            "bashkit_shell" | "session_sandbox" | "container_sandbox"
        )
    });
    // A harness with a shell but no chosen sandbox keeps the managed
    // Bashkit default. Sandbox Worker never takes that default: it needs
    // a full sandbox, and falling back would hide a missing policy.
    let use_managed_bashkit = harness_fixes_bashkit
        || (execution == HarnessExecution::Unbound
            && agent_sandbox_policy.is_none()
            && requested.is_none()
            && harness_requires_execution);
    if harness_fixes_bashkit && (agent_sandbox_policy.is_some() || requested.is_some()) {
        return Err(BadRequestError::new(
            "Bashkit Worker fixes the Sandbox Template to Bashkit Virtual Workspace; Agent and Session overrides are not allowed",
        )
        .into());
    }
    let mut resolved_sandbox = if use_managed_bashkit {
        let managed_bashkit = db.ensure_managed_bashkit_sandbox_template(org_id).await?;
        Some(
            crate::domains::sandbox_templates::resolution::selection_from_sandbox_template(
                &managed_bashkit,
            )
            .map_err(BadRequestError::new)?,
        )
    } else {
        crate::domains::sandbox_templates::resolution::resolve_sandbox_selection(
            agent_sandbox_policy.as_ref(),
            requested,
        )
        .map_err(BadRequestError::new)?
    };
    if execution == HarnessExecution::FullSandbox
        && resolved_sandbox
            .as_ref()
            .is_none_or(|sandbox| sandbox.spec.target.kind == SandboxTargetKind::Vfs)
    {
        return Err(BadRequestError::new(
            "Sandbox Worker needs a full sandbox; set the Agent sandbox_policy to a container or managed Sandbox Template, or use Bashkit Worker",
        )
        .into());
    }

    // Resolve the credential owner once and persist it in the Session
    // sandbox snapshot. Provider calls and eventual cleanup use this exact
    // binding; neither may fall back to a different account.
    if let Some(sandbox) = resolved_sandbox.as_mut() {
        use everruns_contracts::session_sandbox::SessionSandboxCredentialSource;
        let provider = sandbox.spec.target.provider.clone().unwrap_or_default();
        let credential = &mut sandbox.spec.target.credential;
        match credential.source {
            // Platform targets run on the deployment's own access.
            SessionSandboxCredentialSource::None | SessionSandboxCredentialSource::Platform => {}
            SessionSandboxCredentialSource::SessionUser if user_id.is_none() => {
                // Trigger and channel ingress start Sessions without a
                // person. Rebind to the organization's sole account for the
                // provider and pin it, so the snapshot names the account
                // that actually pays.
                let accounts = db.list_organization_connections(org_id).await?;
                let account =
                    crate::domains::sandbox_templates::resolution::sole_organization_account(
                        &provider,
                        accounts,
                        |account| account.provider.as_str(),
                    )
                    .map_err(BadRequestError::new)?;
                credential.source = SessionSandboxCredentialSource::Organization;
                credential.connection_id = Some(account.id);
                credential.actor_id = Some(account.actor_id.uuid());
            }
            SessionSandboxCredentialSource::SessionUser => {
                let user_id = user_id.ok_or_else(|| {
                    BadRequestError::new(
                        "This Sandbox Template requires the Session user's connection, but this session has no authenticated user",
                    )
                })?;
                credential.actor_id = Some(db.default_actor(org_id, user_id).await?.id.uuid());
                credential.connection_id = None;
            }
            SessionSandboxCredentialSource::Agent => {
                let agent = agent.ok_or_else(|| {
                    BadRequestError::new(
                        "This Sandbox Template requires an Agent connection, but no Agent is assigned",
                    )
                })?;
                let (identity, _) =
                    crate::domains::actors::lifecycle::ensure_identity_for_agent(db, org_id, agent)
                        .await?;
                credential.actor_id = Some(identity.uuid());
                credential.connection_id = None;
            }
            SessionSandboxCredentialSource::Organization => {
                let connection_id = credential.connection_id.ok_or_else(|| {
                    BadRequestError::new(
                        "Organization Sandbox credentials require an account selection",
                    )
                })?;
                let connection = db
                    .get_organization_connection(org_id, connection_id)
                    .await?
                    .ok_or_else(|| BadRequestError::new("Organization connection not found"))?;
                if connection.provider != sandbox.spec.target.provider.as_deref().unwrap_or("") {
                    return Err(BadRequestError::new(
                        "Organization connection does not match the Sandbox provider",
                    )
                    .into());
                }
                credential.actor_id = Some(connection.actor_id.uuid());
            }
        }
    }
    Ok(resolved_sandbox)
}

/// Add Sibling communication to a child session, unless its harness or agent
/// already has it.
fn attach_sibling_communication(
    session_capabilities: &mut Vec<AgentCapabilityConfig>,
    inherited: &[&[AgentCapabilityConfig]],
) {
    use everruns_capabilities::capabilities::SIBLING_COMMUNICATION_CAPABILITY_ID;
    let present = session_capabilities
        .iter()
        .chain(inherited.iter().flat_map(|caps| caps.iter()))
        .any(|capability| capability.id() == SIBLING_COMMUNICATION_CAPABILITY_ID);
    if !present {
        session_capabilities.push(AgentCapabilityConfig::new(
            SIBLING_COMMUNICATION_CAPABILITY_ID,
        ));
    }
}
