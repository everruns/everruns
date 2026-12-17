//! Runtime-only hosted delegation adapter.

use super::*;

#[async_trait]
impl SessionCreationAuthority for DirectPlatformStore {
    fn for_execution(&self, id: Uuid) -> Option<Arc<dyn SessionCreationAuthority>> {
        let mut bound = self.clone();
        bound.input_message_id = Some(id);
        Some(Arc::new(bound))
    }

    async fn authorize_session_creation(
        &self,
        session_id: SessionId,
    ) -> everruns_contracts::error::Result<SessionId> {
        if session_id != self.session_id {
            return Err(AgentLoopError::tool(
                "session-creation authority is scoped to the current session",
            ));
        }
        let caller = self.resolve_caller().await?;
        crate::domains::sessions::SESSION_MANAGE
            .evaluate_with(self.permission_resolver.as_ref(), &caller)
            .map_err(|error| AgentLoopError::tool(error.message))?;
        let session = self
            .db
            .get_session(self.org_id, session_id)
            .await
            .map_err(|error| store_error(format!("Failed to load session budget root: {error}")))?
            .ok_or_else(|| store_error("Session not found for session-creation authority"))?;
        Ok(session.root_session_id.unwrap_or(session.id))
    }
}

#[async_trait]
impl everruns_capabilities::PlatformStore for DirectPlatformStore {
    fn for_execution(&self, id: Uuid) -> Option<Arc<dyn everruns_capabilities::PlatformStore>> {
        let mut bound = self.clone();
        bound.input_message_id = Some(id);
        Some(Arc::new(bound))
    }

    async fn platform_discover(
        &self,
        arguments: serde_json::Value,
    ) -> everruns_contracts::error::Result<String> {
        self.invoke_platform_command_surface(
            crate::worker_link::platform_command_surface::Operation::Discover,
            arguments,
        )
        .await
    }

    async fn platform_query(
        &self,
        arguments: serde_json::Value,
    ) -> everruns_contracts::error::Result<String> {
        self.invoke_platform_command_surface(
            crate::worker_link::platform_command_surface::Operation::Query,
            arguments,
        )
        .await
    }

    async fn platform_execute(
        &self,
        arguments: serde_json::Value,
    ) -> everruns_contracts::error::Result<String> {
        self.invoke_platform_command_surface(
            crate::worker_link::platform_command_surface::Operation::Execute,
            arguments,
        )
        .await
    }

    async fn platform_run(
        &self,
        command: &str,
        params: serde_json::Value,
    ) -> everruns_contracts::error::Result<String> {
        self.invoke_platform_command_surface(
            crate::worker_link::platform_command_surface::Operation::Run,
            serde_json::json!({ "command": command, "params": params }),
        )
        .await
    }

    // =========================================================================
    // Harness Operations
    // =========================================================================

    async fn get_harness(
        &self,
        id: HarnessId,
    ) -> everruns_contracts::error::Result<Option<everruns_core::HarnessDefinition>> {
        self.execute_runtime_lookup("get_harness", serde_json::json!({"id": id.to_string()}))
            .await
    }

    // =========================================================================
    // Agent Operations
    // =========================================================================

    async fn get_agent_by_id(
        &self,
        id: AgentId,
    ) -> everruns_contracts::error::Result<Option<everruns_core::AgentDefinition>> {
        self.execute_runtime_lookup("get_agent", serde_json::json!({"id": id.to_string()}))
            .await
    }

    async fn get_agent_harness_id(
        &self,
        id: AgentId,
    ) -> everruns_contracts::error::Result<Option<HarnessId>> {
        self.execute_runtime_lookup(
            "get_agent_harness",
            serde_json::json!({"id": id.to_string()}),
        )
        .await
    }

    async fn set_session_archived(
        &self,
        session_id: SessionId,
        archived: bool,
        reason: &str,
    ) -> everruns_contracts::error::Result<()> {
        let command = if archived {
            "archive_session"
        } else {
            "unarchive_session"
        };
        let _: bool = self
            .execute_runtime_command(
                command,
                serde_json::json!({"session_id": session_id.to_string()}),
                reason,
            )
            .await?;
        Ok(())
    }

    // =========================================================================
    // Channel Operations
    // =========================================================================

    // =========================================================================
    // Session Operations
    // =========================================================================

    async fn create_session_with_options(
        &self,
        request: everruns_capabilities::PlatformCreateSessionRequest,
    ) -> everruns_contracts::error::Result<everruns_core::ExecutionSession> {
        self.execute_runtime_command(
            "create_session",
            serde_json::json!({
                "harness_id": request.harness_id.to_string(),
                "agent_id": request.agent_id.map(|id| id.to_string()),
                "title": request.title,
                "goal": request.goal,
                "locale": request.locale,
                "tags": ["managed"],
                "capabilities": [],
                "tools": [],
                "mcp_servers": {},
                "initial_files": [],
                "blueprint_id": request.blueprint_id,
                "blueprint_config": request.blueprint_config,
                "parent_session_id": request.parent_session_id.map(|id| id.to_string()),
                "forked_from_session_id": request.forked_from_session_id.map(|id| id.to_string()),
                "budget_root_session_id": request.budget_root_session_id.map(|id| id.to_string()),
                "helper_model": request.helper_model,
                "seed": request.seed,
            }),
            &request.reason,
        )
        .await
    }

    async fn get_session_by_id(
        &self,
        id: SessionId,
    ) -> everruns_contracts::error::Result<Option<everruns_core::ExecutionSession>> {
        self.execute_runtime_lookup(
            "get_session",
            serde_json::json!({"session_id": id.to_string()}),
        )
        .await
    }

    async fn add_agent_session_participant(
        &self,
        session_id: SessionId,
        agent_id: AgentId,
        reason: &str,
    ) -> everruns_contracts::error::Result<everruns_contracts::typed_id::SessionParticipantId> {
        self.execute_runtime_command(
            "add_session_participant",
            serde_json::json!({
                "session_id": session_id.to_string(),
                "kind": "agent",
                "agent_id": agent_id.to_string(),
            }),
            reason,
        )
        .await
    }

    // =========================================================================
    // Messaging
    // =========================================================================

    async fn send_message(
        &self,
        session_id: SessionId,
        content: &str,
    ) -> everruns_contracts::error::Result<()> {
        self.send_message_with_causal_context(session_id, content, &Default::default())
            .await
    }

    async fn send_message_with_causal_context(
        &self,
        session_id: SessionId,
        content: &str,
        causes: &everruns_contracts::runtime::causal::CausalContext,
    ) -> everruns_contracts::error::Result<()> {
        let _: serde_json::Value = self
            .execute_domain_command(
                "create_message",
                serde_json::json!({
                    "session_id": session_id.to_string(),
                    "message": {
                        "content": [{ "type": "text", "text": content }],
                    },
                    "metadata": causes.event_metadata(),
                }),
            )
            .await?;
        Ok(())
    }

    async fn get_messages(
        &self,
        session_id: SessionId,
        limit: Option<usize>,
    ) -> everruns_contracts::error::Result<Vec<everruns_capabilities::PlatformMessage>> {
        let mut messages: Vec<crate::domains::messages::types::Message> = self
            .execute_domain_command(
                "list_messages",
                serde_json::json!({
                    "session_id": session_id.to_string(),
                    "limit": limit.unwrap_or(10),
                }),
            )
            .await?;
        messages.retain(|message| {
            matches!(
                message.role,
                crate::domains::messages::types::MessageRole::User
                    | crate::domains::messages::types::MessageRole::Agent
            )
        });

        Ok(messages
            .into_iter()
            .filter_map(|message| {
                // Agent commentary is working text, not part of the conversation
                // a parent or coordinator reads back.
                let content = match message.role {
                    crate::domains::messages::types::MessageRole::Agent => {
                        everruns_core::conversation::said_text_with_phase(
                            message.phase,
                            &message.content,
                        )?
                    }
                    _ => everruns_core::conversation::spoken_text(&message.content),
                };
                if content.is_empty() {
                    return None;
                }
                Some(everruns_capabilities::PlatformMessage {
                    role: match message.role {
                        crate::domains::messages::types::MessageRole::User => "user".to_string(),
                        _ => "agent".to_string(),
                    },
                    content,
                    created_at: message.created_at,
                })
            })
            .collect())
    }

    // =========================================================================
    // Turn Management
    // =========================================================================

    async fn wait_for_idle(
        &self,
        session_id: SessionId,
        timeout_secs: Option<u64>,
    ) -> everruns_contracts::error::Result<String> {
        self.execute_runtime_lookup(
            "wait_session_idle",
            serde_json::json!({
                "session_id": session_id.to_string(),
                "timeout_secs": timeout_secs.unwrap_or(120),
            }),
        )
        .await?
        .ok_or_else(|| everruns_contracts::error::AgentLoopError::store("Session not found"))
    }

    // =========================================================================
    // Capabilities
    // =========================================================================

    // =========================================================================
    // UI Links
    // =========================================================================
}
