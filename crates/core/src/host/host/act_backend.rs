//! Ordinary Act wiring, also used by original-call asynchronous jobs.
use super::*;

pub async fn execute_act_activity<A: RuntimeHostAdapter>(
    adapter: &A,
    input: ActInput,
) -> everruns_contracts::error::Result<ActResult> {
    execute_act_activity_with_steering(adapter, input, None).await
}

pub(crate) async fn execute_act_activity_with_steering<A: RuntimeHostAdapter>(
    adapter: &A,
    input: ActInput,
    steering: Option<Arc<dyn crate::engine::tool_steering::ToolBatchSteering>>,
) -> everruns_contracts::error::Result<ActResult> {
    execute_act_activity_with_emitter(adapter, input, steering, None).await
}

pub(crate) async fn execute_act_activity_with_emitter<A: RuntimeHostAdapter>(
    adapter: &A,
    input: ActInput,
    steering: Option<Arc<dyn crate::engine::tool_steering::ToolBatchSteering>>,
    emitter: Option<Arc<dyn crate::event_emitter::EventEmitter>>,
) -> everruns_contracts::error::Result<ActResult> {
    let org_id = input.org_id.ok_or_else(|| {
        everruns_contracts::error::AgentLoopError::config(
            "ActInput.org_id must be set for runtime host execution",
        )
    })?;

    if let Some(blocker) =
        detect_dependency_blocker(adapter, org_id, input.harness_id, input.agent_id).await?
    {
        RuntimeSessionLifecycle::new(adapter.clone(), org_id, input.context.session_id)
            .dependency_blocked(
                input.context.turn_id,
                input.context.input_message_id,
                blocker,
            )
            .await?;
        return Ok(ActResult {
            results: vec![],
            completed: true,
            success_count: 0,
            error_count: 1,
            waiting_for_tool_results: false,
            waiting_for_url_elicitation: false,
            blocked: true,
            client_tool_calls: vec![],
            client_tool_definitions: vec![],
        });
    }

    let mut execution_capabilities = load_execution_capabilities(
        adapter,
        org_id,
        input.context.session_id,
        input.harness_id,
        input.agent_id,
        input.locale.clone(),
        input.blueprint_id.as_deref(),
    )
    .await?;
    // This is runtime authority, independent of discovery and injected hook
    // availability. Check the persisted session even for blueprint execution.
    let session = adapter
        .session_store(org_id)
        .get_session(input.context.session_id)
        .await?
        .ok_or_else(|| {
            everruns_contracts::error::AgentLoopError::session_not_found(input.context.session_id)
        })?;
    if session
        .tags
        .iter()
        .any(|tag| tag == "app_channel_type:email")
        || session
            .capabilities
            .iter()
            .chain(execution_capabilities.resolved_capabilities.iter())
            .any(|c| c.capability_id() == "injected:email")
    {
        execution_capabilities
            .pre_tool_hooks
            .push(Arc::new(crate::tool_hooks::PolicyGate(
                email_policy::EmailReplyPolicy,
            )));
    }
    let mut tool_registry = execution_capabilities.tool_registry;

    if let Some(augmentor) = adapter.tool_augmentor() {
        augmentor
            .augment_act_tools(
                input.context.session_id,
                adapter.session_store(org_id),
                adapter.session_task_registry(org_id),
                adapter.file_store(org_id),
                &input.tool_definitions,
                &mut tool_registry,
            )
            .await?;
    }

    // Register session MCP tools through the regular registry path used by
    // spawn_background, tool_search, and OpenAI namespaces. Definitions already
    // contain discovered tools; the host executor supplies execution.
    // Reuse the scoped MCP client for the guardrails `mcp` check.
    let mut mcp_invoker: Option<Arc<dyn crate::McpToolInvoker>> = None;
    if let Some(mcp) = adapter
        .mcp_executor(org_id, input.context.session_id, input.agent_id)
        .await
    {
        // THREAT[TM-TOOL-063]: registry and context services share the turn's
        // attachment guard before any hosted connection can be resolved.
        let invoker = Arc::new(crate::ScopedMcpToolInvoker::new(
            &input.tool_definitions,
            mcp,
        ));
        for tool in crate::build_mcp_proxy_tools(&input.tool_definitions, invoker.clone()) {
            if tool_registry.get(tool.name()).is_some() {
                return Err(everruns_contracts::error::AgentLoopError::config(format!(
                    "MCP tool name collides with an existing tool: {}",
                    tool.name()
                )));
            }
            tool_registry.register_boxed(tool);
        }
        mcp_invoker = Some(invoker);
    }

    let builtin_tool_registry = Arc::new(tool_registry.clone());
    let mut context_services = runtime_tool_context_services(
        adapter,
        org_id,
        input.context.session_id,
        input.agent_id,
        Some(builtin_tool_registry),
        mcp_invoker,
        RuntimeToolCapabilityContext {
            subagent_nesting_policy: execution_capabilities.subagent_nesting_policy,
            resolved_capabilities: execution_capabilities.resolved_capabilities.clone(),
        },
    );
    if let Some(emitter) = &emitter {
        context_services.event_emitter = Some(emitter.clone());
    }
    tool_registry.validate_context_services(&context_services)?;
    let executor: Arc<dyn crate::tool_execution::ToolExecutor> = Arc::new(tool_registry);

    let mut atom = ActAtom::new(executor, emitter.unwrap_or_else(|| adapter.event_emitter()))
        .with_tool_batch_steering(steering)
        .with_thread_cpu_clock(crate::host::thread_cpu::clock())
        .with_context_services(context_services)
        .with_tool_surface_plan(execution_capabilities.tool_surface_plan.clone())
        .with_post_tool_hooks(execution_capabilities.post_tool_hooks)
        .with_pre_tool_hooks(execution_capabilities.pre_tool_hooks)
        .with_tool_call_hooks(execution_capabilities.tool_call_hooks);

    #[cfg(feature = "builtins")]
    {
        atom =
            atom.with_final_post_tool_hook(Arc::new(crate::builtins::PersistOutputHook::default()));
    }

    if let Some(limiter) = adapter.outbound_tool_rate_limiter(org_id) {
        atom = atom.with_outbound_tool_rate_limiter(limiter);
    }
    if let Some(store) = adapter.recovery().durable_tool_result_store {
        atom = atom.with_durable_tool_result_store(store);
    }

    atom.execute(input).await
}
