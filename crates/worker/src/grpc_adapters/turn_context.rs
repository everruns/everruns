//! Batched turn loading, including the host-selected credential-free model binding.

use super::*;

// ============================================================================
// Batch context loader
// ============================================================================

/// Turn context loaded in one batched gRPC call
pub struct TurnContext {
    pub agent: Option<AgentDefinition>,
    pub session: ExecutionSession,
    pub messages: Vec<RuntimeMessage>,
    pub model: Option<ModelSpec>,
    pub model_binding: Option<(
        everruns_contracts::typed_id::ModelId,
        everruns_contracts::ModelBinding,
    )>,
    /// MCP tool definitions pre-resolved from agent's MCP capabilities
    pub mcp_tool_definitions: Vec<everruns_contracts::tool_types::ToolDefinition>,
}

/// Load turn context in one batched call, cheaper than separate agent, session,
/// and message calls.
pub async fn load_turn_context(
    client: &GrpcClient,
    org_id: i64,
    session_id: SessionId,
) -> Result<TurnContext> {
    load_turn_context_for_execution(client, org_id, session_id, None).await
}
pub async fn load_turn_context_for_execution(
    client: &GrpcClient,
    org_id: i64,
    session_id: SessionId,
    input_message_id: Option<Uuid>,
) -> Result<TurnContext> {
    let mut grpc_client = client.inner.client();

    let request = proto::GetTurnContextRequest {
        session_id: Some(uuid_to_proto(session_id.uuid())),
        org_id,
        message_limit: None, // use server default; execution assembles its own:
        omit_messages_and_model: input_message_id.map(|_| true),
        input_message_id: input_message_id.map(uuid_to_proto),
    };

    let response = grpc_client
        .get_turn_context(request)
        .await
        .map_err(grpc_status_to_error)?;

    let inner = response.into_inner();

    let agent = inner.agent.map(proto_agent_to_definition).transpose()?;
    let proto_session = inner
        .session
        .ok_or_else(|| grpc_missing_field("No session in turn context"))?;

    let session = proto_session_to_session(proto_session)?;

    let messages: Vec<RuntimeMessage> = inner
        .messages
        .into_iter()
        .map(proto_message_to_message)
        .collect::<Result<Vec<_>>>()?;

    let model = inner.model.map(proto_model_to_model_spec).transpose()?;
    let model_binding = inner
        .model_binding
        .map(|binding| {
            let id = proto_uuid_to_uuid(binding.model_id.as_ref())?;
            let mut defaults = everruns_contracts::ModelRequestDefaults::default();
            defaults.reasoning_effort = binding
                .reasoning_effort
                .map(|effort| serde_json::from_value(serde_json::Value::String(effort)))
                .transpose()
                .map_err(|_| grpc_missing_field("Invalid model binding effort"))?;
            Ok::<_, AgentLoopError>((
                everruns_contracts::typed_id::ModelId::from_uuid(id),
                everruns_contracts::ModelBinding::from(ModelSpec::on(
                    binding.provider,
                    binding.model,
                ))
                .with_request_defaults(defaults),
            ))
        })
        .transpose()?;

    // Convert MCP tool definitions from proto to core types
    let mcp_tool_definitions = inner
        .mcp_tool_definitions
        .into_iter()
        .map(proto_mcp_tool_def_to_tool_definition)
        .collect();

    Ok(TurnContext {
        agent,
        session,
        messages,
        model,
        model_binding,
        mcp_tool_definitions,
    })
}
