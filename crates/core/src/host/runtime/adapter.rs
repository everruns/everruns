//! [`RuntimeHostAdapter`] for [`InProcessRuntime`]: the services a turn
//! reads, including the ones a trusted host forwards
//! ([`HostExtensions`](crate::host::HostExtensions)).

use super::*;

#[async_trait]
impl RuntimeHostAdapter for InProcessRuntime {
    async fn set_session_status(
        &self,
        _org_id: i64,
        session_id: SessionId,
        status: SessionExecutionState,
    ) -> Result<()> {
        // The existence check keeps lifecycle warnings surfacing a missing
        // session; the store decides whether the state is kept.
        self.session_store
            .get_session(session_id)
            .await?
            .ok_or_else(|| AgentLoopError::session_not_found(session_id))?;
        self.session_store
            .set_execution_state(session_id, status)
            .await
    }

    async fn load_resolved_turn(
        &self,
        _org_id: i64,
        session_id: SessionId,
    ) -> Result<ResolvedTurnInputs> {
        let session = self.attached_session(session_id).await?;
        let agent = match session.agent_id {
            Some(agent_id) => self.agent_store.get_agent(agent_id).await?,
            None => None,
        };
        let harness = self
            .harness_store
            .get_harness(session.harness_id)
            .await?
            .ok_or_else(|| AgentLoopError::harness_not_found(session.harness_id))?;
        // Platform projection: stored records stop here; execution receives
        // the canonical resolved value (EVE-872).
        let snapshot = ResolvedExecutionSnapshot::project(&harness, agent.as_ref(), &session)?;
        let messages = match self
            .compaction_checkpoint_store
            .latest_source_sequence(session_id)
            .await?
        {
            Some(checkpoint) => {
                self.event_history
                    .load_since_checkpoint(session_id, checkpoint)
                    .await?
            }
            None => self.event_history.load(session_id).await?,
        };

        // Discover session MCP tools for the LLM (knowledge/integrations/runtime-mcp.md D4).
        // A host that serves MCP lists them per input instead
        // (`load_resolved_turn_for_execution`).
        #[cfg(feature = "mcp")]
        let mcp_tool_definitions = if self.extensions.hooks.mcp.is_some() {
            vec![]
        } else {
            let scoped_servers = self.session_mcp_servers(&session, agent.as_ref()).await;
            crate::host::mcp::discover_turn_tool_definitions(
                &self.mcp_discovery_cache,
                self.mcp_client(session_id),
                session_id,
                &scoped_servers,
                self.storage_store.as_ref(),
            )
            .await
        };
        #[cfg(not(feature = "mcp"))]
        let mcp_tool_definitions = vec![];

        Ok(ResolvedTurnInputs {
            snapshot,
            messages,
            mcp_tool_definitions,
        })
    }

    async fn mcp_executor(
        &self,
        _org_id: i64,
        session_id: SessionId,
        _agent_id: Option<AgentId>,
    ) -> Option<Arc<dyn crate::McpToolInvoker>> {
        if let Some(mcp) = &self.extensions.hooks.mcp {
            return mcp.executor().await;
        }
        self.framework_mcp_executor(session_id).await
    }

    fn capability_registry(&self) -> CapabilityRegistry {
        // Snapshot per call, so a capability registered after composition
        // (EVE-917) reaches the next caller rather than a stale copy.
        (*self.host_composition.capability_registry()).clone()
    }

    fn driver_registry(&self) -> DriverRegistry {
        self.host_composition.driver_registry().clone()
    }

    fn harness_store(&self, _org_id: i64) -> Arc<dyn HarnessStore> {
        self.harness_store.clone()
    }

    fn agent_store(&self, _org_id: i64) -> Arc<dyn AgentStore> {
        self.agent_store.clone()
    }

    fn session_store(&self, _org_id: i64) -> Arc<dyn SessionStore> {
        self.session_store.clone()
    }

    fn session_mutator(&self, _org_id: i64) -> Arc<dyn SessionMutator> {
        self.session_store.clone()
    }

    fn provider_store(&self, _org_id: i64) -> Arc<dyn ProviderStore> {
        self.provider_store.clone()
    }

    fn recovery(&self) -> crate::host::RecoveryStores {
        crate::host::RecoveryStores {
            native_async_store: self.native_async_store.clone(),
            compaction_checkpoint_store: Some(self.compaction_checkpoint_store.clone()),
            durable_tool_result_store: self.extensions.stores.durable_tool_results.clone(),
            partial_stream_store: Some(super::super::partial_stream::over(&self.event_log)),
        }
    }
    fn model_services(&self, _org_id: i64) -> crate::host::ModelServices {
        crate::host::ModelServices {
            image_resolver: self.extensions.stores.images.clone(),
            file_resolver: self.extensions.stores.files.clone(),
            provider_stall_timeout: self.provider_stall_timeout,
            provider_retry_config: self.provider_retry_config.clone(),
        }
    }
    fn tool_services(&self, org_id: i64, session_id: SessionId) -> crate::host::ToolServices {
        crate::host::ToolServices {
            image_artifact_store: self.extensions.stores.image_artifacts.clone(),
            provider_credential_store: self.extensions.stores.provider_credentials.clone(),
            utility_llm_service: Some(
                self.extensions
                    .composition
                    .utility_llm
                    .clone()
                    .unwrap_or_else(|| self.host_composition.utility_llm_service()),
            ),
            decisions: Some(
                self.extensions
                    .composition
                    .decisions
                    .clone()
                    .unwrap_or_else(|| self.host_composition.decisions()),
            ),
            egress_service: Some(
                self.extensions
                    .composition
                    .egress
                    .clone()
                    .unwrap_or_else(|| self.host_composition.egress_service()),
            ),
            subagent_delegate: self
                .subagent_delegate_factory
                .as_ref()
                .map(|factory| factory(org_id, session_id)),
            leased_resource_store: self.extensions.stores.leased_resources.clone(),
            session_resource_registry: self.extensions.stores.session_resources.clone(),
            schedule_store: self
                .schedule_store_factory
                .as_ref()
                .map(|factory| factory(org_id)),
            session_creation_authority: self.extensions.authorities.session_creation.clone(),
            subagent_spawn_store: self.extensions.stores.subagent_spawns.clone(),
        }
    }
    fn message_store(&self) -> Arc<dyn MessageRetriever> {
        self.event_history.clone()
    }

    fn background_services(&self) -> crate::host::BackgroundServices {
        crate::host::BackgroundServices {
            turn_end_listener: crate::host::dreaming::turn_end_listener(self),
            dreaming: Some(self.dreaming_store.clone()),
            events: self.event_emitter(),
        }
    }

    fn event_emitter(&self) -> Arc<dyn EventEmitter> {
        self.event_emitter.clone()
    }

    fn bash_hook_dispatcher(
        &self,
        org_id: i64,
    ) -> Arc<dyn crate::hook_executor::BashHookDispatcher> {
        self.bash_hook_dispatcher_factory
            .as_ref()
            .map(|factory| factory(self.file_store(org_id)))
            .unwrap_or_else(|| Arc::new(crate::host::DisabledBashHookDispatcher))
    }

    fn file_store(&self, _org_id: i64) -> Arc<dyn SessionFileSystem> {
        self.file_store.clone()
    }

    fn session_services(&self, _org_id: i64) -> crate::host::SessionServices {
        crate::host::SessionServices {
            storage: Some(self.storage_store.clone()),
            connections: self.connection_resolver.clone(),
            tasks: self.session_task_registry.clone(),
            augmentor: self.tool_augmentor.clone(),
        }
    }

    fn tool_context_extensions(
        &self,
        request: crate::host::runtime_host::ToolContextRequest<'_>,
    ) -> crate::tool_context::ToolContextExtensions {
        self.tool_context_extensions_factory
            .as_ref()
            .map(|factory| factory(request.org_id, request.session_id))
            .unwrap_or_default()
    }

    fn reasoning_control(&self, _session_id: SessionId) -> crate::host::ReasoningControl {
        crate::host::ReasoningControl {
            live: self.reasoning_effort_handle.clone(),
            initial: self
                .session_reasoning_effort
                .as_ref()
                .and_then(crate::tool_context::ReasoningEffortHandle::get),
        }
    }

    #[cfg(feature = "turn-loop")]
    fn turn_loop(&self) -> Option<Arc<dyn crate::host::TurnLoop>> {
        self.extensions.hooks.turn_loop.clone()
    }

    #[cfg(feature = "turn-loop")]
    fn turn_loop_store(&self) -> Option<Arc<dyn crate::host::TurnLoopStore>> {
        self.extensions.stores.turn_loop.clone()
    }

    fn turn_policies(&self, _: i64, agent: Option<AgentId>) -> crate::host::TurnPolicies {
        crate::host::TurnPolicies {
            budget: match &self.extensions.authorities.budget {
                Some(budget) => budget(agent),
                None => self.budget_checker.clone(),
            },
            outbound: self.extensions.authorities.outbound_rate_limiter.clone(),
            ..Default::default()
        }
    }

    fn hosted_mcp_resolver(
        &self,
        _: i64,
        _: SessionId,
        agent: Option<AgentId>,
        input: MessageId,
    ) -> Option<Arc<dyn everruns_contracts::hosted_mcp::HostedMcpResolver>> {
        self.extensions
            .hooks
            .hosted_mcp
            .as_ref()
            .and_then(|resolve| resolve(agent, input))
    }

    async fn load_resolved_turn_for_execution(
        &self,
        org_id: i64,
        session_id: SessionId,
        input_message_id: MessageId,
    ) -> Result<ResolvedTurnInputs> {
        let mut inputs = self.load_resolved_turn(org_id, session_id).await?;
        if let Some(mcp) = &self.extensions.hooks.mcp {
            inputs.mcp_tool_definitions = mcp.tool_definitions(input_message_id).await?;
        }
        if let Some(knowledge) = &self.extensions.hooks.knowledge {
            let configs = crate::runtime_context::resolve_snapshot_capabilities(
                &inputs.snapshot,
                &self.capability_registry(),
            );
            crate::host::add_automatic_knowledge(
                knowledge.as_ref(),
                &configs.resolved_capability_configs,
                session_id,
                input_message_id,
                &mut inputs.messages,
            )
            .await;
        }
        Ok(inputs)
    }
}

impl InProcessRuntime {
    /// The executor over the session agent's own MCP servers, through the
    /// Framework MCP client.
    #[cfg(feature = "mcp")]
    async fn framework_mcp_executor(
        &self,
        session_id: SessionId,
    ) -> Option<Arc<dyn crate::McpToolInvoker>> {
        let session = self.session_store.get_session(session_id).await.ok()??;
        let agent = match session.agent_id {
            Some(agent_id) => self.agent_store.get_agent(agent_id).await.ok().flatten(),
            None => None,
        };
        let scoped_servers = self.session_mcp_servers(&session, agent.as_ref()).await;
        crate::host::mcp::build_executor(self.mcp_client(session_id), &scoped_servers)
            .map(|executor| executor as Arc<dyn crate::McpToolInvoker>)
    }

    #[cfg(not(feature = "mcp"))]
    async fn framework_mcp_executor(
        &self,
        _session_id: SessionId,
    ) -> Option<Arc<dyn crate::McpToolInvoker>> {
        None
    }
}
