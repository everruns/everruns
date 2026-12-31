use super::*;
use everruns_contracts::error_causes::WithCauses as _;

// =============================================================================
/// Unified delegation wrapper for the subagent target of `spawn_agent`.
///
/// Carries the agent's helper models (from the `spawn_agents` capability
/// config) so the `model` enum is fixed for the session.
#[derive(Default)]
pub struct SpawnSubagentAsAgentTool {
    pub helpers: HelperModelSettings,
}

#[async_trait]
impl Tool for SpawnSubagentAsAgentTool {
    fn narrate(
        &self,
        tool_call: &everruns_contracts::tool_types::ToolCall,
        phase: everruns_core::tool_narration::ToolNarrationPhase,
        locale: Option<&str>,
        _ctx: everruns_core::tool_narration::ToolNarrationContext<'_>,
    ) -> Option<String> {
        Some(everruns_core::tool_narration::narrate_subagent_spawn(
            &tool_call.arguments,
            phase,
            locale,
        ))
    }

    fn name(&self) -> &str {
        "spawn_agent"
    }

    fn display_name(&self) -> Option<&str> {
        Some("Spawn Agent")
    }

    fn description(&self) -> &str {
        "Delegate a task to a subagent in its own context window. Set target.type to \"subagent\". Runs in the background by default and returns a task_id immediately; set mode to \"foreground\" to block until it completes."
    }

    fn parameters_schema(&self) -> Value {
        let mut schema = json!({
            "type": "object",
            "properties": {
                "name": {
                    "type": "string",
                    "description": "Human-readable name for the subagent (e.g. 'Test Runner', 'Auth Explorer'). Must be unique within this session."
                },
                "instructions": {
                    "type": "string",
                    "description": "Instructions for the subagent — what it should do."
                },
                "target": {
                    "type": "object",
                    "properties": {
                        "type": {
                            "type": "string",
                            "enum": ["subagent"],
                            "description": "Delegation target type. Use \"subagent\" for a same-agent child session."
                        }
                    },
                    "required": ["type"],
                    "additionalProperties": false
                },
                "mode": {
                    "type": "string",
                    "enum": ["background", "foreground"],
                    "description": "Execution mode. \"background\" (default) returns immediately with a task_id — monitor with get_task/wait_task; the session is notified when the subagent finishes. \"foreground\" blocks until the subagent completes and returns its result inline."
                },
                "blueprint": {
                    "type": "string",
                    "description": "Blueprint ID to spawn a specialist agent with its own tools and model. Omit to inherit parent's configuration."
                },
                "config": {
                    "type": "object",
                    "description": "Blueprint-specific configuration. Only valid when `blueprint` is set. Validated against the blueprint's config schema."
                },
                "result_schema": {
                    "type": "object",
                    "description": "Optional JSON Schema for the subagent's final structured result. When set, the child receives finish and must call it before the task can succeed."
                },
                "message_schema": {
                    "type": "object",
                    "description": "Optional JSON Schema for structured progress messages. When set, the child receives report_progress and valid calls post data messages to the task thread."
                },
                "push_configs": {
                    "type": "array",
                    "description": "Optional per-task webhook targets notified on task events. Each entry: { url, secret? (HMAC-SHA256 signing key), event_filter? (subset of [\"terminal\", \"awaiting_input\", \"message\"]; defaults to [\"terminal\"]) }. URLs are SSRF-validated.",
                    "items": {
                        "type": "object",
                        "properties": {
                            "url": { "type": "string" },
                            "secret": { "type": "string" },
                            "event_filter": {
                                "type": "array",
                                "items": {
                                    "type": "string",
                                    "enum": ["terminal", "awaiting_input", "message"]
                                }
                            }
                        },
                        "required": ["url"],
                        "additionalProperties": false
                    }
                }
            },
            "required": ["name", "instructions", "target"],
            "additionalProperties": false
        });
        if let Some(model) = self.model_property()
            && let Some(properties) = schema.get_mut("properties").and_then(Value::as_object_mut)
        {
            properties.insert("model".to_string(), model);
        }
        schema
    }

    fn hints(&self) -> ToolHints {
        ToolHints::default()
            .with_long_running(true)
            .with_concurrency_class(SPAWN_AGENT_CONCURRENCY_CLASS)
    }

    async fn execute(&self, _arguments: Value) -> ToolExecutionResult {
        ToolExecutionResult::tool_error(
            "spawn_agent requires context. This tool must be executed with session context.",
        )
    }

    async fn execute_with_context(
        &self,
        arguments: Value,
        context: &ToolContext,
    ) -> ToolExecutionResult {
        let target = arguments.get("target").unwrap_or(&Value::Null);
        if target.get("type").and_then(Value::as_str) != Some("subagent") {
            return ToolExecutionResult::tool_error(
                "spawn_agent target.type must be \"subagent\" for the subagents capability",
            );
        }
        spawn_agent_subagent_impl(arguments, context, &self.helpers)
            .await
            .unwrap_or_else(|e| e)
    }

    fn requires_context(&self) -> bool {
        true
    }
}

/// Resolve the effective spawn mode from the `mode` argument.
///
/// Background needs a session task registry (it is the only surface through
/// which the parent can observe the result): an explicit `background` without
/// one is an error, while the unspecified default degrades to foreground so
/// embedders without background tracking keep blocking semantics.
fn resolve_spawn_mode(
    arguments: &Value,
    context: &ToolContext,
) -> Result<SpawnMode, ToolExecutionResult> {
    let explicit = match arguments
        .get("mode")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        None => None,
        Some(value) => match SpawnMode::parse(value) {
            Some(mode) => Some(mode),
            None => {
                return Err(ToolExecutionResult::tool_error(format!(
                    "Invalid mode: \"{value}\". Valid modes: background, foreground."
                )));
            }
        },
    };
    let has_registry = context.session_task_registry.is_some();
    match explicit {
        Some(SpawnMode::Background) if !has_registry => Err(ToolExecutionResult::tool_error(
            "Background mode requires a session task registry, which is not available in this environment. Use mode: \"foreground\" instead.",
        )),
        Some(mode) => Ok(mode),
        None if has_registry => Ok(SpawnMode::Background),
        None => Ok(SpawnMode::Foreground),
    }
}

async fn spawn_agent_subagent_impl(
    arguments: Value,
    context: &ToolContext,
    helpers: &HelperModelSettings,
) -> Result<ToolExecutionResult, ToolExecutionResult> {
    let name = require_str(&arguments, "name")?.trim().to_string();
    let instructions = require_str(&arguments, "instructions")?.to_string();
    let goal = arguments
        .get("goal")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let mode = resolve_spawn_mode(&arguments, context)?;
    let lifetime = SpawnLifetime::parse(&arguments)?;
    let seed = parse_seed(&arguments)?;
    let fork_sandbox = parse_fork_sandbox(&arguments)?;

    let store = get_subagent_delegate(context)?;
    let session_store = get_session_store(context)?;

    let blueprint_param = arguments
        .get("blueprint")
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .map(|s| s.to_string());
    let config_param = arguments.get("config").filter(|v| !v.is_null()).cloned();
    let result_schema = normalize_result_schema(&arguments)?;
    let message_schema = normalize_message_schema(&arguments)?;
    // SSRF-validate spawn-time push config URLs before they enter the task spec.
    let push_configs = normalize_push_configs(&arguments)?;

    // Reject config without blueprint
    if config_param.is_some() && blueprint_param.is_none() {
        return Ok(ToolExecutionResult::tool_error(
            "The `config` parameter is only valid when `blueprint` is set.",
        ));
    }

    if let Some(refusal) =
        fixed_blueprint_refuses_model(&arguments, blueprint_param.as_deref(), context)
    {
        return Ok(refusal);
    }
    let helper_model =
        choose_helper_model(&arguments, context, helpers, &name, &instructions).await?;

    // Nesting check: allow governed nesting up to the resolved depth cap.
    let parent_session = match session_store.get_session(context.session_id).await {
        Ok(Some(s)) => s,
        Ok(None) => return Ok(ToolExecutionResult::tool_error("Current session not found")),
        Err(e) => return Err(ToolExecutionResult::internal_error(e)),
    };

    if lifetime == SpawnLifetime::Linked
        && let Err(error) =
            enforce_subagent_depth_cap(session_store, &parent_session, context).await
    {
        return Ok(error);
    }

    // Validate blueprint exists and is allowed for this parent session.
    if let Some(ref bp_id) = blueprint_param {
        let Some(ref registry) = context.capability_registry else {
            return Ok(ToolExecutionResult::tool_error(
                "Blueprint support requires capability_registry context.",
            ));
        };

        let Some((blueprint_capability_id, blueprint)) = registry.blueprint_with_capability(bp_id)
        else {
            return Ok(ToolExecutionResult::tool_error(format!(
                "Unknown blueprint: \"{bp_id}\". Check available blueprints."
            )));
        };

        let allowed_capability_ids = if let Some(agent_id) = parent_session.agent_id {
            match store.get_agent_by_id(agent_id).await {
                Ok(Some(agent)) => agent
                    .capabilities
                    .iter()
                    .map(|c| c.capability_id().to_string())
                    .collect::<Vec<_>>(),
                Ok(None) => vec![],
                Err(e) => return Err(ToolExecutionResult::internal_error(e)),
            }
        } else {
            match store.get_harness(parent_session.harness_id).await {
                Ok(Some(harness)) => harness
                    .capabilities
                    .iter()
                    .map(|c| c.capability_id().to_string())
                    .collect::<Vec<_>>(),
                Ok(None) => vec![],
                Err(e) => return Err(ToolExecutionResult::internal_error(e)),
            }
        };

        if !allowed_capability_ids
            .iter()
            .any(|capability_id| capability_id == &blueprint_capability_id)
        {
            return Ok(ToolExecutionResult::tool_error(format!(
                "Blueprint \"{bp_id}\" is not enabled for this session."
            )));
        }

        // Validate config against the blueprint's schema. Blueprints derive that
        // schema from a typed config struct, so this is a real contract check,
        // not just a presence test.
        //
        // THREAT[TM-AUTHZ]: this runs after the capability gate above. The error
        // echoes the blueprint's schema so the model can correct its own call,
        // which is only safe to disclose once the session is known to have the
        // contributing capability enabled.
        if let Err(error) = blueprint.validate_config(config_param.as_ref()) {
            let mut message = error.to_string();
            if let Some(schema) = blueprint.config_schema.as_ref() {
                message.push_str(&format!(
                    " Schema: {}",
                    serde_json::to_string_pretty(schema).unwrap_or_default()
                ));
            }
            return Ok(ToolExecutionResult::tool_error(message));
        }
    }

    // --- Durable spawn handle claim (EVE-535) ---
    //
    // When a spawn store and tool_call_id are available, attempt to claim a
    // spawn slot before creating the child session.  On reclaim, this lets us
    // reattach to the existing child instead of spawning a duplicate.
    if lifetime == SpawnLifetime::Linked
        && let (Some(spawn_store), Some(tool_call_id)) =
            (&context.subagent_spawn_store, &context.tool_call_id)
    {
        let claim_token = uuid::Uuid::new_v4();

        let claim = match spawn_store
            .try_claim_spawn(context.session_id, tool_call_id, claim_token)
            .await
        {
            Ok(c) => c,
            Err(e) => return Err(ToolExecutionResult::internal_error(e)),
        };

        match claim {
            SpawnClaimResult::AlreadySettled {
                child_session_id,
                terminal_status,
                terminal_result,
            } => {
                // Already settled on a previous execution: return stored result.
                let task_id = find_subagent_task(context, child_session_id)
                    .await
                    .map(|t| t.id);
                return Ok(ToolExecutionResult::success(json!({
                    "subagent_id": child_session_id.to_string(),
                    "name": name,
                    "status": terminal_status,
                    "result": terminal_result,
                    "task_id": task_id,
                    "blueprint": blueprint_param,
                })));
            }
            SpawnClaimResult::AlreadyRunning {
                child_session_id,
                claim_token: stored_claim_token,
            } => {
                // Child was spawned before but hasn't settled yet — reattach.
                // Use the stored claim_token so settle succeeds on this replay.
                let task = find_subagent_task(context, child_session_id).await;
                let (task_id, task_attempt) =
                    task.map(|t| (Some(t.id), t.attempt)).unwrap_or((None, 1));
                match mode {
                    SpawnMode::Foreground => {
                        return Ok(run_subagent_wait_and_settle(
                            store,
                            context,
                            child_session_id,
                            &name,
                            &instructions,
                            &blueprint_param,
                            task_id,
                            Some((
                                spawn_store.as_ref(),
                                tool_call_id.as_str(),
                                stored_claim_token,
                            )),
                        )
                        .await);
                    }
                    SpawnMode::Background => {
                        let background_run_permit =
                            match try_acquire_background_run_permit(context.session_id) {
                                Ok(permit) => permit,
                                Err(message) => {
                                    return Ok(ToolExecutionResult::tool_error(message));
                                }
                            };
                        // Re-arm the detached watcher so the task still settles;
                        // the instructions were already sent on the first claim.
                        spawn_background_watcher(
                            context,
                            child_session_id,
                            &name,
                            None,
                            task_id.clone(),
                            task_attempt,
                            Some(stored_claim_token),
                            background_run_permit,
                        );
                        return Ok(background_running_result(
                            child_session_id,
                            &name,
                            &task_id,
                            &blueprint_param,
                        ));
                    }
                }
            }
            SpawnClaimResult::Claimed {
                spawn_handle_id,
                claim_token: actual_claim_token,
            }
            | SpawnClaimResult::ClaimedPendingChild {
                spawn_handle_id,
                claim_token: actual_claim_token,
            } => {
                // First claim (or re-claim after crash before register):
                // create child and register it durably before waiting.
                return Ok(spawn_create_and_wait(
                    store,
                    context,
                    &parent_session,
                    &name,
                    goal.as_deref(),
                    &instructions,
                    &blueprint_param,
                    &config_param,
                    &result_schema,
                    &message_schema,
                    &push_configs,
                    &helper_model,
                    mode,
                    lifetime,
                    seed,
                    fork_sandbox,
                    Some((
                        spawn_store.as_ref(),
                        tool_call_id.as_str(),
                        spawn_handle_id,
                        actual_claim_token,
                    )),
                )
                .await);
            }
        }
    }

    // --- No-spawn-store path (dev / noop) ---
    Ok(spawn_create_and_wait(
        store,
        context,
        &parent_session,
        &name,
        goal.as_deref(),
        &instructions,
        &blueprint_param,
        &config_param,
        &result_schema,
        &message_schema,
        &push_configs,
        &helper_model,
        mode,
        lifetime,
        seed,
        fork_sandbox,
        None,
    )
    .await)
}

/// Immediate tool result for a background spawn: the child is running and the
/// task record is the surface for progress and the final result.
pub(super) fn background_running_result(
    child_id: everruns_contracts::typed_id::SessionId,
    name: &str,
    task_id: &Option<String>,
    blueprint_param: &Option<String>,
) -> ToolExecutionResult {
    ToolExecutionResult::success(json!({
        "subagent_id": child_id.to_string(),
        "name": name,
        "status": "running",
        "mode": "background",
        "task_id": task_id,
        "blueprint": blueprint_param,
        "message": "Subagent started in the background. Monitor it with get_task or wait_task using task_id; the session is notified when it finishes.",
    }))
}

// =============================================================================
// Helpers for subagent delegation
// =============================================================================

/// Create a new child session, then either wait for completion (foreground)
/// or detach a watcher and return immediately (background). Settles the spawn
/// handle (if a settle context is supplied) when the child reaches a terminal
/// state.
///
/// `settle_ctx` = (spawn_store, tool_call_id, spawn_handle_id, claim_token).
/// `spawn_handle_id` is used to call `register_child_session` after child creation.
#[allow(clippy::too_many_arguments)]
async fn spawn_create_and_wait(
    store: &dyn SubagentSessionDelegate,
    context: &ToolContext,
    parent_session: &everruns_core::session::ExecutionSession,
    name: &str,
    goal: Option<&str>,
    instructions: &str,
    blueprint_param: &Option<String>,
    config_param: &Option<Value>,
    result_schema: &Option<Value>,
    message_schema: &Option<Value>,
    push_configs: &Option<Value>,
    helper_model: &SpawnHelperModel,
    mode: SpawnMode,
    lifetime: SpawnLifetime,
    seed: SessionSeedMode,
    fork_sandbox: bool,
    settle_ctx: Option<(
        &dyn everruns_core::delegation_services::SubagentSpawnStore,
        &str,
        uuid::Uuid,
        uuid::Uuid,
    )>,
) -> ToolExecutionResult {
    let background_run_permit = if mode == SpawnMode::Background {
        match try_acquire_background_run_permit(context.session_id) {
            Ok(permit) => Some(permit),
            Err(message) => return ToolExecutionResult::tool_error(message),
        }
    } else {
        None
    };

    let Some(session_store) = context.session_store.as_ref() else {
        return ToolExecutionResult::tool_error("Subagent spawn requires session_store context");
    };
    // THREAT[TM-AUTHZ-014][TM-AGENT-028][TM-DOS-030]: Detached peers require
    // explicit session-creation authority. The host
    // returns the org-validated origin root so detached chains cannot reset
    // either spend attribution or their count-cap scope.
    let budget_root_session_id = if lifetime == SpawnLifetime::Detached {
        let Some(authority) = context.session_creation_authority.as_ref() else {
            return ToolExecutionResult::tool_error(
                "Detached spawn requires session-creation authority.",
            );
        };
        match authority
            .authorize_session_creation(context.session_id)
            .await
        {
            Ok(root_session_id) => Some(root_session_id),
            Err(error) => {
                return ToolExecutionResult::tool_error(format!(
                    "Detached spawn is not authorized to create a session: {error}"
                ));
            }
        }
    } else {
        None
    };

    // Governance gate before creating the child session. Linked subagents are
    // bounded by the descendant task caps; detached peers reset depth but are
    // bounded by the detached caps against the same origin root (EVE-767) so a
    // loop of detached spawns cannot escape governance.
    let caps_result = match lifetime {
        SpawnLifetime::Linked => {
            enforce_subagent_task_caps(session_store.as_ref(), parent_session, context).await
        }
        SpawnLifetime::Detached => match budget_root_session_id {
            Some(root) => enforce_detached_spawn_caps(context, root).await,
            None => Err(ToolExecutionResult::internal_error_msg(
                "missing detached budget root",
            )),
        },
    };
    if let Err(error) = caps_result {
        return error;
    }

    // Linked sessions are lifecycle children. Detached sessions are peers: no
    // parent_session_id, but fork lineage records who spawned them.
    let child_session = match store
        .create_session_with_options(PlatformCreateSessionRequest {
            harness_id: parent_session.harness_id,
            agent_id: if blueprint_param.is_some() {
                None // Blueprint sessions don't inherit agent
            } else {
                parent_session.agent_id
            },
            title: Some(name.to_string()),
            goal: goal.map(str::to_string),
            locale: parent_session.locale.clone(),
            blueprint_id: blueprint_param.clone(),
            blueprint_config: config_param.clone(),
            parent_session_id: (lifetime == SpawnLifetime::Linked).then_some(context.session_id),
            forked_from_session_id: (lifetime == SpawnLifetime::Detached)
                .then_some(context.session_id),
            budget_root_session_id,
            seed,
            reason: crate::platform_store::subagent_reason(name),
            helper_model: Some(helper_model.clone()),
        })
        .await
    {
        Ok(s) => s,
        Err(e) => return ToolExecutionResult::internal_error(e),
    };
    // Recorded before the child's first message, so its first sandbox use
    // finds it. A host that cannot copy sandboxes leaves the child fresh.
    let sandbox_mode = match child_sandbox_mode(context, fork_sandbox, child_session.id).await {
        Ok(mode) => mode,
        Err(error) => return error,
    };
    // Create the session task tracking this subagent (knowledge/runtime-resources/session-tasks.md).
    // Background tasks wake the parent on terminal transition through the
    // registry-level wake policy; foreground spawns already return the result
    // inline, so a wake would be noise.
    let mut task_id: Option<String> = None;
    let mut task_attempt: i32 = 1;
    let mut task_spec = json!({
        "instructions": instructions,
        "blueprint_id": blueprint_param,
        "mode": mode.as_str(),
        "lifetime": lifetime.as_str(),
        "seed": seed.as_str(),
        "sandbox": sandbox_mode,
        // Which helper model the child runs on and who picked it; the
        // resolved model is the child session's own model_id.
        "model": helper_model.key,
        "model_pick": helper_model.picked_by.as_str(),
        "model_pick_reason": helper_model.reason,
        "model_id": child_session.model_id.map(|id| id.to_string()),
    });
    if let Some(schema) = result_schema
        && let Some(spec) = task_spec.as_object_mut()
    {
        spec.insert(RESULT_SCHEMA_SPEC_KEY.to_string(), schema.clone());
    }
    if let Some(schema) = message_schema
        && let Some(spec) = task_spec.as_object_mut()
    {
        spec.insert(MESSAGE_SCHEMA_SPEC_KEY.to_string(), schema.clone());
    }
    // Spawn-time push configs (EVE-682): embed in the task spec so the webhook
    // notifier delivers alongside endpoint-created (DB-backed) configs. URLs
    // were SSRF-validated in normalize_push_configs before reaching here.
    if let Some(configs) = push_configs
        && let Some(spec) = task_spec.as_object_mut()
    {
        spec.insert(PUSH_CONFIGS_SPEC_KEY.to_string(), configs.clone());
    }

    if let Some(ref task_registry) = context.session_task_registry
        && let Ok(created) = task_registry
            .create(CreateSessionTask {
                session_id: context.session_id,
                id: None,
                kind: match lifetime {
                    SpawnLifetime::Linked => TASK_KIND_SUBAGENT,
                    SpawnLifetime::Detached => TASK_KIND_SESSION,
                }
                .to_string(),
                display_name: name.to_string(),
                spec: task_spec,
                state: SessionTaskState::Running,
                links: TaskLinks {
                    child_session_id: Some(child_session.id),
                    ..Default::default()
                },
                wake_policy: match (lifetime, mode, message_schema.is_some()) {
                    (SpawnLifetime::Detached, _, _) => TaskWakePolicy::Silent,
                    (SpawnLifetime::Linked, SpawnMode::Background, true) => {
                        TaskWakePolicy::OnActivity
                    }
                    (SpawnLifetime::Linked, SpawnMode::Background, false) => {
                        TaskWakePolicy::OnTerminal
                    }
                    (SpawnLifetime::Linked, SpawnMode::Foreground, _) => TaskWakePolicy::Silent,
                },
            })
            .await
    {
        task_id = Some(created.id);
        task_attempt = created.attempt;
    }

    // Register child session ID durably BEFORE waiting.
    // This is the durability boundary: once registered, a reclaim/replay can
    // reattach to this child instead of spawning another.
    let wait_settle_ctx = if let Some((spawn_store, tool_call_id, spawn_handle_id, claim_token)) =
        settle_ctx
    {
        if let Err(e) = spawn_store
            .register_child_session(spawn_handle_id, claim_token, child_session.id)
            .await
        {
            tracing::warn!(
                tool_call_id,
                error = %e.with_causes(),
                "Failed to register child session in spawn handle; proceeding without durable reattach"
            );
        }
        Some((spawn_store, tool_call_id, claim_token))
    } else {
        None
    };

    if mode == SpawnMode::Background {
        let Some(permit) = background_run_permit else {
            return ToolExecutionResult::internal_error_msg("missing background run permit");
        };
        // Local/embedded hosts run the child's turn synchronously inside send_message.
        spawn_background_watcher(
            context,
            child_session.id,
            name,
            Some(instructions.to_string()),
            task_id.clone(),
            task_attempt,
            wait_settle_ctx.map(|(_, _, claim_token)| claim_token),
            permit,
        );
        return background_running_result(child_session.id, name, &task_id, blueprint_param);
    }

    // Send the instructions as the first message
    if let Err(e) = store.send_message(child_session.id, instructions).await {
        finish_subagent_task(
            context,
            task_id.as_deref(),
            SessionTaskState::Failed,
            None,
            Some(TaskError {
                kind: "error".to_string(),
                message: e.to_string(),
            }),
        )
        .await;
        return ToolExecutionResult::internal_error(e);
    }

    run_subagent_wait_and_settle(
        store,
        context,
        child_session.id,
        name,
        instructions,
        blueprint_param,
        task_id,
        wait_settle_ctx,
    )
    .await
}

/// Wait for a child session to reach idle, collect its result, update the
/// registry, and settle the spawn handle (if a settle context is supplied).
#[allow(clippy::too_many_arguments)]
async fn run_subagent_wait_and_settle(
    store: &dyn SubagentSessionDelegate,
    context: &ToolContext,
    child_id: everruns_contracts::typed_id::SessionId,
    name: &str,
    _instructions: &str,
    blueprint_param: &Option<String>,
    task_id: Option<String>,
    settle_ctx: Option<(
        &dyn everruns_core::delegation_services::SubagentSpawnStore,
        &str,
        uuid::Uuid,
    )>,
) -> ToolExecutionResult {
    // Foreground mode: wait for completion
    let status = match store.wait_for_idle(child_id, Some(300)).await {
        Ok(s) => s,
        Err(e) => {
            finish_subagent_task(
                context,
                task_id.as_deref(),
                SessionTaskState::Failed,
                None,
                Some(TaskError {
                    kind: "error".to_string(),
                    message: e.to_string(),
                }),
            )
            .await;
            return ToolExecutionResult::success(json!({
                "subagent_id": child_id.to_string(),
                "name": name,
                "status": "failed",
                "error": e.to_string(),
                "task_id": task_id,
                "blueprint": blueprint_param,
            }));
        }
    };

    let result_text = match settle_subagent_outcome(
        store,
        context,
        child_id,
        &status,
        task_id.as_deref(),
        settle_ctx,
    )
    .await
    {
        Ok(text) => text,
        Err(error) => return error,
    };
    let result = result_value_for_task(context, task_id.as_deref())
        .await
        .unwrap_or_else(|| json!(result_text));

    ToolExecutionResult::success(json!({
        "subagent_id": child_id.to_string(),
        "name": name,
        "status": status,
        "result": result,
        "task_id": task_id,
        "blueprint": blueprint_param,
    }))
}

/// Collect the child's final message and, when `status` is terminal, settle
/// the spawn handle and mirror the outcome onto the session task. Non-terminal
/// statuses (paused, waiting_for_tool_results, timeout) only produce the
/// result text — the child stays active and the spawn stays reattachable.
pub(super) async fn settle_subagent_outcome(
    store: &dyn SubagentSessionDelegate,
    context: &ToolContext,
    child_id: everruns_contracts::typed_id::SessionId,
    status: &str,
    task_id: Option<&str>,
    settle_ctx: Option<(
        &dyn everruns_core::delegation_services::SubagentSpawnStore,
        &str,
        uuid::Uuid,
    )>,
) -> Result<String, ToolExecutionResult> {
    // Get the subagent's response messages
    let messages = match store.get_messages(child_id, Some(5)).await {
        Ok(m) => m,
        Err(e) => return Err(ToolExecutionResult::internal_error(e)),
    };

    let result_text = crate::platform_store::last_agent_message(&messages)
        .unwrap_or_else(|| format!("Subagent completed with status: {status}"));

    let terminal_status = terminal_subagent_status(status);

    // Settle the spawn handle only when the child reached a terminal state.
    // Non-terminal waits must stay reattachable on replay.
    if let Some((spawn_store, tool_call_id, claim_token)) = settle_ctx
        && terminal_status.is_some()
        && let Err(e) = spawn_store
            .settle_spawn(
                context.session_id,
                tool_call_id,
                claim_token,
                status,
                &result_text,
            )
            .await
    {
        // Best-effort: log but don't fail the tool execution.
        tracing::warn!(
            tool_call_id,
            error = %e.with_causes(),
            "Failed to settle subagent spawn handle"
        );
    }

    // Update the session task only when the child reached a terminal state.
    if let Some(subagent_status) = terminal_status {
        let mut task_state = terminal_subagent_task_state(&subagent_status);
        let mut task_error = if task_state == SessionTaskState::Failed {
            Some(TaskError {
                kind: status.to_string(),
                message: format!("Subagent session ended with status: {status}"),
            })
        } else {
            None
        };
        let mut summary = Some(truncate_summary(&result_text));
        if task_state == SessionTaskState::Succeeded
            && required_result_is_missing(context, task_id).await
        {
            task_state = SessionTaskState::Failed;
            task_error = Some(TaskError {
                kind: "no_result".to_string(),
                message: "Subagent completed without calling finish for its result_schema task."
                    .to_string(),
            });
            summary = Some("Subagent completed without reporting a structured result.".to_string());
        }
        finish_subagent_task(context, task_id, task_state, summary, task_error).await;
    }

    Ok(result_text)
}

/// Detach a watcher that drives a background subagent to completion: send the
/// first message (fresh spawns only), heartbeat the task registry so the
/// reaper can detect worker loss, wait for the child's terminal turn status,
/// then settle the task and spawn handle. The task's OnTerminal wake policy
/// notifies the parent session at the registry level.
#[allow(clippy::too_many_arguments)]
pub(super) fn spawn_background_watcher(
    context: &ToolContext,
    child_id: everruns_contracts::typed_id::SessionId,
    name: &str,
    first_message: Option<String>,
    task_id: Option<String>,
    task_attempt: i32,
    claim_token: Option<uuid::Uuid>,
    background_run_permit: BackgroundRunPermit,
) {
    let context = context.clone();
    let name = name.to_string();
    tokio::spawn(async move {
        let _background_run_permit = background_run_permit;
        let Some(store) = context.subagent_delegate.clone() else {
            // Callers only enter background mode with a platform store wired.
            return;
        };

        if let Some(instructions) = first_message
            && let Err(e) = store.send_message(child_id, &instructions).await
        {
            finish_subagent_task(
                &context,
                task_id.as_deref(),
                SessionTaskState::Failed,
                None,
                Some(TaskError {
                    kind: "error".to_string(),
                    message: e.to_string(),
                }),
            )
            .await;
            return;
        }

        // Heartbeat so the session task reaper can fail an orphaned watcher
        // (worker loss) instead of leaving the task running forever. Fenced on
        // the attempt captured at spawn so a superseded watcher's writes are
        // rejected once the reaper bumps the attempt counter.
        let heartbeat = async {
            let (Some(registry), Some(task_id)) =
                (context.session_task_registry.clone(), task_id.clone())
            else {
                return std::future::pending::<()>().await;
            };
            loop {
                tokio::time::sleep(std::time::Duration::from_secs(
                    BACKGROUND_HEARTBEAT_INTERVAL_SECS,
                ))
                .await;
                let _ = registry
                    .update(
                        context.session_id,
                        &task_id,
                        SessionTaskUpdate {
                            heartbeat_at: Some(chrono::Utc::now()),
                            expected_attempt: Some(task_attempt),
                            ..Default::default()
                        },
                    )
                    .await;
            }
        };

        let wait_and_settle = async {
            let started = tokio::time::Instant::now();
            loop {
                let status = match store
                    .wait_for_idle(child_id, Some(BACKGROUND_WAIT_SLICE_SECS))
                    .await
                {
                    Ok(s) => s,
                    Err(e) => {
                        finish_subagent_task(
                            &context,
                            task_id.as_deref(),
                            SessionTaskState::Failed,
                            None,
                            Some(TaskError {
                                kind: "error".to_string(),
                                message: e.to_string(),
                            }),
                        )
                        .await;
                        return;
                    }
                };

                // Local/embedded hosts (everruns_core::host) run the child's turn
                // synchronously inside send_message and report a bare `idle`;
                // hosted adapters never return it (they poll until a terminal
                // turn event lands). Map it to completion so embedder tasks
                // settle instead of looping until the cap.
                let effective = if status == "idle" {
                    "completed".to_string()
                } else {
                    status
                };

                if terminal_subagent_status(&effective).is_some() {
                    let settle_ctx = match (
                        context.subagent_spawn_store.as_ref(),
                        context.tool_call_id.as_ref(),
                        claim_token,
                    ) {
                        (Some(spawn_store), Some(tool_call_id), Some(token)) => Some((
                            spawn_store.as_ref()
                                as &dyn everruns_core::delegation_services::SubagentSpawnStore,
                            tool_call_id.as_str(),
                            token,
                        )),
                        _ => None,
                    };
                    if let Err(error) = settle_subagent_outcome(
                        store.as_ref(),
                        &context,
                        child_id,
                        &effective,
                        task_id.as_deref(),
                        settle_ctx,
                    )
                    .await
                    {
                        tracing::warn!(
                            subagent_name = name,
                            child_session_id = %child_id,
                            error = %error.with_causes(),
                            "Background subagent settle failed; marking task failed"
                        );
                        finish_subagent_task(
                            &context,
                            task_id.as_deref(),
                            SessionTaskState::Failed,
                            None,
                            Some(TaskError {
                                kind: "error".to_string(),
                                message: "Failed to read subagent result".to_string(),
                            }),
                        )
                        .await;
                    }
                    return;
                }

                if started.elapsed().as_secs() >= BACKGROUND_MAX_WAIT_SECS {
                    finish_subagent_task(
                        &context,
                        task_id.as_deref(),
                        SessionTaskState::Failed,
                        None,
                        Some(TaskError {
                            kind: "timeout".to_string(),
                            message: format!(
                                "Background subagent did not finish within {BACKGROUND_MAX_WAIT_SECS}s (last status: {effective})"
                            ),
                        }),
                    )
                    .await;
                    return;
                }

                // Non-terminal: record progress and keep waiting. Statuses
                // other than the wait-slice timeout return immediately, so
                // back off before re-waiting to avoid spinning.
                if let (Some(registry), Some(task_id)) =
                    (context.session_task_registry.as_ref(), task_id.as_deref())
                {
                    let _ = registry
                        .update(
                            context.session_id,
                            task_id,
                            SessionTaskUpdate {
                                state_detail: Some(format!(
                                    "waiting for subagent ({}s elapsed, last status: {effective})",
                                    started.elapsed().as_secs()
                                )),
                                expected_attempt: Some(task_attempt),
                                ..Default::default()
                            },
                        )
                        .await;
                }
                if !effective.starts_with("timeout") {
                    tokio::time::sleep(std::time::Duration::from_secs(
                        BACKGROUND_POLL_BACKOFF_SECS,
                    ))
                    .await;
                }
            }
        };

        tokio::select! {
            () = wait_and_settle => {}
            () = heartbeat => {}
        }
    });
}
