//! Forking a session and copying its events, workspace files and storage.

use super::*;

impl SessionService {
    /// Fork a session into a new, independent session.
    ///
    /// Creates a fresh session that is config-identical to `parent_id` (modulo
    /// `overrides`), then deep-copies the parent's conversation history (events)
    /// and workspace files into it. Leased resources, tasks, and schedules are
    /// intentionally not copied — the fork re-leases on demand. The sandbox
    /// starts fresh unless `overrides.sandbox` asks for a copy of the parent's.
    /// Fork provenance is recorded via `set_session_fork_lineage`.
    ///
    /// Existence/active-status of the parent are also checked by the calling
    /// command for precise HTTP status codes; this method is the service-side
    /// source of truth for the config to copy and the workspace to clone.
    pub async fn fork(
        &self,
        caller: &Caller,
        parent_id: SessionId,
        overrides: ForkOverrides,
    ) -> Result<Session> {
        let org_id = caller.org_id;

        let parent_row = self
            .db
            .get_session(org_id, parent_id)
            .await?
            .ok_or_else(|| ResourceNotFoundError::new("Session"))?;
        let helper_model_binding = parent_row
            .helper_model_binding
            .clone()
            .map(|binding| binding.0);
        let parent = Self::row_to_session(parent_row, &caller.org_public_id, None);

        if !crate::domains::sessions::platform_chat_owner_matches_session(&self.db, caller, &parent)
            .await?
        {
            return Err(
                everruns_core::PolicyError::denied("platform_chat_owner", "session owner").into(),
            );
        }

        // Resolve the agent's internal id (public -> internal) when one is
        // assigned, mirroring CreateSession.
        let agent_public = overrides.agent_id.or(parent.agent_id);
        let (agent_internal_id, agent_public_id) = if let Some(agent_id) = agent_public {
            match self
                .db
                .get_agent_by_public_id(org_id, &agent_id.to_string())
                .await?
            {
                Some(row) => {
                    let public_id: AgentId = row
                        .public_id
                        .parse()
                        .unwrap_or_else(|_| AgentId::from_uuid(row.id.uuid()));
                    (Some(row.id.uuid()), Some(public_id))
                }
                None => {
                    return Err(ResourceNotFoundError::new("Agent").into());
                }
            }
        } else {
            (None, None)
        };

        // THREAT[TM-AGENT-017]: Forking must not bypass the managed Agent's
        // fixed configuration, including for an API-origin conversation.
        if crate::platform_chat_agent::is_platform_chat(&self.db, org_id, parent.agent_id).await?
            && (agent_public != parent.agent_id || overrides.system_prompt.is_some())
        {
            return Err(BadRequestError::new(
                "Platform Chat forks must keep the managed Agent configuration",
            )
            .into());
        }
        if parent.source == SessionSource::Playground {
            return Err(BadRequestError::new(
                "Start a fresh Playground conversation to test another configuration",
            )
            .into());
        }
        let title = overrides.title.or_else(|| {
            Some(match parent.title.as_deref() {
                Some(t) => format!("{t} (fork)"),
                None => "Fork".to_string(),
            })
        });
        let goal = overrides.goal.or(parent.goal);
        // Branch from a message: resolve where history stops before anything
        // is created, so an unknown message fails without leaving a session.
        let fork_up_to_sequence = match overrides.up_to_message_id.as_deref() {
            Some(message_id) => {
                // A v2 parent's history is in its shard.
                let cut = match super::fork_plane::plane_of(&self.db, org_id, parent_id).await? {
                    Some(plane) => super::fork_plane::cut_on_plane(&plane, message_id).await?,
                    None => self.db.fork_cut_sequence(parent_id, message_id).await?,
                };
                Some(cut.ok_or_else(|| ResourceNotFoundError::new("Message"))?)
            }
            None => None,
        };
        let harness_uuid = parent.harness_id.uuid();

        // Build a create request from the parent's config + overrides. A new
        // isolated workspace is forced (`workspace_id: None`); never a subagent
        // (`parent_session_id: None`).
        let req = CreateSessionRequest {
            playground_user_id: None,
            source: None,
            harness_id: Some(parent.harness_id),
            harness_name: None,
            agent_id: agent_public_id,
            agent_name: None,
            virtual_user_id: parent.virtual_user_id,
            title,
            goal,
            locale: overrides.locale.or(parent.locale),
            tags: overrides
                .tags
                .unwrap_or(parent.tags)
                .into_iter()
                .filter(|t| t != PLATFORM_CHAT_STARTER_TAG)
                .collect(),
            model_id: overrides.model_id.or(parent.model_id),
            capabilities: parent.capabilities,
            sandbox: None,
            tools: parent.tools,
            mcp_servers: parent.mcp_servers,
            system_prompt: overrides.system_prompt.or(parent.system_prompt),
            initial_files: parent.initial_files,
            hints: parent.hints,
            network_access: parent.network_access,
            max_iterations: parent.max_iterations,
            parallel_tool_calls: parent.parallel_tool_calls,
            parent_session_id: None,
            forked_from_session_id: Some(parent_id),
            budget_root_session_id: None,
            seed: SessionSeedMode::Fork,
            fork_up_to_sequence,
            helper_model: None,
            workspace_id: None,
        };

        let child = self
            .create_inner(
                caller,
                harness_uuid,
                agent_internal_id,
                agent_public_id,
                // A fork is not an ingress arrival, so it gets no channel
                // or trigger identity. It keeps only the origin, below.
                None,
                None,
                None,
                // A fork keeps the origin of what it branched from: a forked
                // chat thread is still a chat thread.
                parent.source,
                req,
                helper_model_binding,
            )
            .await?;

        // The copy itself happens on the fork's first sandbox use, in the
        // fork's own runtime context; here we only record the request.
        if overrides.sandbox == crate::domains::sessions::types::ForkSandbox::Fork {
            use everruns_capabilities::sandbox_state::SandboxStateStore;
            let recorded = crate::storage::PgSandboxCheckpointStore::new(self.db.pool().clone())
                .request_fork(child.id, parent_id)
                .await?;
            if !recorded {
                tracing::warn!(session_id = %child.id, "sandbox copy request was not recorded");
            }
        }

        Ok(child)
    }

    pub(crate) async fn copy_session_events(
        &self,
        source_session_id: SessionId,
        child_session_id: SessionId,
        up_to_sequence: Option<i32>,
    ) -> Result<Option<i32>> {
        // Copy page by page (bounded by rows and stored bytes), so forking a
        // large session never holds its whole history, and every event is
        // copied rather than the first 10,000.
        let mut page = crate::storage::ListEventsParams {
            session_id: source_session_id,
            after_sequence: Some(0),
            before_sequence: up_to_sequence.map(|cut| cut.saturating_add(1)),
            limit: Some(500),
            ..Default::default()
        };
        let mut fork_sequence = None;
        loop {
            let (events, more) = self
                .db
                .list_events_advanced_page(&page, crate::services::event::EVENT_PAGE_MAX_BYTES)
                .await?;
            for event in events {
                page.after_sequence = Some(event.sequence);
                fork_sequence = Some(event.sequence);
                self.db
                    .create_event(CreateEventRow {
                        session_id: child_session_id,
                        event_type: event.event_type,
                        ts: event.ts,
                        context: event.context,
                        data: event.data,
                        metadata: event.metadata,
                        tags: event.tags,
                    })
                    .await?;
            }
            if !more {
                break;
            }
        }
        Ok(fork_sequence)
    }

    pub(crate) async fn copy_workspace_files(
        &self,
        source_workspace_id: Uuid,
        child_workspace_id: Uuid,
    ) -> Result<()> {
        self.db
            .copy_all_session_files(source_workspace_id, child_workspace_id)
            .await?;
        Ok(())
    }

    pub(crate) async fn copy_session_storage(
        &self,
        source_session_id: SessionId,
        child_session_id: SessionId,
    ) -> Result<()> {
        for key in self.db.list_session_keys(source_session_id.uuid()).await? {
            if let Some(row) = self
                .db
                .get_session_key_value(source_session_id.uuid(), &key.key)
                .await?
            {
                self.db
                    .upsert_session_key_value(UpsertSessionKeyValue {
                        session_id: child_session_id,
                        key: row.key,
                        value: row.value,
                    })
                    .await?;
            }
        }
        for secret in self
            .db
            .list_session_secrets(source_session_id.uuid())
            .await?
        {
            // A legacy sandbox record names the parent's physical sandbox; a
            // copy of it would have both sessions driving one machine.
            if secret.name == everruns_capabilities::session_sandbox::SESSION_SANDBOX_SECRET_NAME {
                continue;
            }
            if let Some(row) = self
                .db
                .get_session_secret(source_session_id.uuid(), &secret.name)
                .await?
            {
                self.db
                    .upsert_session_secret(UpsertSessionSecret {
                        session_id: child_session_id,
                        name: row.name,
                        value_encrypted: row.value_encrypted,
                        binding: row.binding.map(|binding| binding.0),
                    })
                    .await?;
            }
        }
        Ok(())
    }
}
