use super::*;
use everruns_contracts::error_causes::WithCauses as _;

// ============================================================================
// DaytonaCreateSandboxTool
// ============================================================================

pub struct DaytonaCreateSandboxTool;

#[async_trait]
impl Tool for DaytonaCreateSandboxTool {
    fn narrate(
        &self,
        _tool_call: &everruns_contracts::tool_types::ToolCall,
        phase: everruns_contracts::runtime::tool_narration::ToolNarrationPhase,
        _locale: Option<&str>,
        _ctx: everruns_contracts::runtime::tool_narration::ToolNarrationContext<'_>,
    ) -> Option<String> {
        Some(generic_phrase(
            "Creating Daytona sandbox",
            "Created Daytona sandbox",
            "Failed to create Daytona sandbox",
            None,
            phase,
        ))
    }

    fn name(&self) -> &str {
        "daytona_create_sandbox"
    }

    fn description(&self) -> &str {
        "Create a new Daytona cloud sandbox. Optionally upload files from session storage. \
         Default size: small (1 vCPU, 1 GiB RAM, 10 GiB disk). \
         Auto-stops after 5 minutes of inactivity."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "title": {
                    "type": "string",
                    "description": "Sandbox name (optional)"
                },
                "size": {
                    "type": "string",
                    "description": "Sandbox size: small (1 vCPU, 1 GiB RAM, 10 GiB disk), medium (2 vCPU, 4 GiB RAM, 10 GiB disk), or large (4 vCPU, 8 GiB RAM, 10 GiB disk). Default: small.",
                    "enum": ["small", "medium", "large"],
                    "default": "small"
                },
                "snapshot": {
                    "type": "string",
                    "description": "Daytona snapshot name (advanced, overrides size). Use size parameter for standard tiers."
                },
                "auto_stop_minutes": {
                    "type": "integer",
                    "description": "Minutes of inactivity before auto-stop (1-60, default: 5). Increase for long builds.",
                    "minimum": 1,
                    "maximum": 60,
                    "default": 5
                },
                "upload_files": {
                    "type": "array",
                    "description": "Files to upload from session storage (optional)",
                    "items": {
                        "type": "object",
                        "properties": {
                            "session_path": { "type": "string", "description": "Source path in session storage" },
                            "sandbox_path": { "type": "string", "description": "Destination path in sandbox" }
                        },
                        "required": ["session_path", "sandbox_path"]
                    }
                }
            },
            "additionalProperties": false
        })
    }

    fn hints(&self) -> ToolHints {
        ToolHints::default()
            .with_open_world(true)
            .with_requires_secrets(true)
            .with_long_running(true)
    }

    async fn execute(&self, _arguments: Value) -> ToolExecutionResult {
        ToolExecutionResult::tool_error(
            "daytona_create_sandbox requires context. This tool must be executed with session context.",
        )
    }

    async fn execute_with_context(
        &self,
        arguments: Value,
        context: &ToolContext,
    ) -> ToolExecutionResult {
        let api_key = match get_api_key(context).await {
            Ok(k) => k,
            Err(e) => return e,
        };

        let client = DaytonaClient::new(api_key);

        // Build create request
        let requested_name = arguments
            .get("title")
            .and_then(|v| v.as_str())
            .unwrap_or("Everruns Sandbox");

        // Build ownership labels for audit/cleanup traceability
        let mut labels = serde_json::Map::new();
        labels.insert("everruns".to_string(), json!("true"));
        labels.insert(
            "everruns.session_id".to_string(),
            json!(context.session_id.to_string()),
        );
        if let Some(session_store) = &context.session_store
            && let Ok(Some(session)) = session_store.get_session(context.session_id).await
        {
            labels.insert(
                "everruns.harness_id".to_string(),
                json!(session.harness_id.to_string()),
            );
            labels.insert(
                "everruns.org_id".to_string(),
                json!(&session.organization_id),
            );
            if let Some(agent_id) = &session.agent_id {
                labels.insert("everruns.agent_id".to_string(), json!(agent_id.to_string()));
            }
        }
        // A data plane cell's session records name its own default org.
        if let Some(owner) = context
            .extensions
            .get::<everruns_contracts::runtime::sandbox_context::ResourceOwnerOrg>(
        ) {
            labels.insert("everruns.org_id".to_string(), json!(owner.0));
        }

        let auto_stop = match parse_resource_param(&arguments, "auto_stop_minutes", 1, 60) {
            Ok(v) => v.unwrap_or(AUTO_STOP_INTERVAL_MINUTES),
            Err(e) => return ToolExecutionResult::tool_error(&e),
        };

        let mut create_body = create_body(&labels, auto_stop);
        if let Err(error) = super::super::network::apply_tool_rules(context, &mut create_body) {
            return error;
        }
        // Resolve snapshot: explicit snapshot > size tier > default (small)
        let explicit_snapshot = arguments
            .get("snapshot")
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty());
        let size = arguments.get("size").and_then(|v| v.as_str());
        let snapshot_name = match explicit_snapshot {
            Some(snap) => snap.to_string(),
            None => match snapshot_for_size(size.unwrap_or("small")) {
                Ok(name) => name.to_string(),
                Err(e) => return ToolExecutionResult::tool_error(&e),
            },
        };

        create_body.snapshot = Some(snapshot_name);

        // Create sandbox
        let (sandbox_info, sandbox_name) =
            match create_sandbox_with_unique_name(&client, requested_name, create_body).await {
                Ok(result) => result,
                Err(e) => return ToolExecutionResult::tool_error(e),
            };
        let canonical_name = sandbox_name.canonical_name;
        let sandbox_id = sandbox_info.id.clone();
        let requested_name = sandbox_name.requested_name;
        debug!(
            "Created Daytona sandbox from requested name '{}' as canonical name '{}'",
            requested_name, canonical_name
        );

        // Wait for sandbox to reach "started" state
        debug!("Waiting for sandbox to start: {sandbox_id}");
        if let Err(e) = client.wait_for_ready(&sandbox_id).await {
            if client.prefers_v2() {
                let _ = client.delete_sandbox(&sandbox_id).await;
                return ToolExecutionResult::tool_error(e);
            }
            warn!(error = %e.with_causes(), "Sandbox readiness check failed");
            // Continue anyway — the sandbox was created, agent can retry later
        }

        if client.prefers_v2() {
            let rules = match super::super::network::tool_egress_rules(context) {
                Ok(rules) => rules,
                Err(error) => return error,
            };
            if let Err(error) =
                super::super::network::apply_to_running(&client, &sandbox_id, &rules).await
            {
                let _ = client.delete_sandbox(&sandbox_id).await;
                return error;
            }
        }
        let workspace_path = super::super::DAYTONA_WORKSPACE_PATH.to_string();

        // Ensure workspace directory exists
        if let Err(e) = client
            .exec(
                &sandbox_id,
                &format!("mkdir -p {}", super::super::DAYTONA_WORKSPACE_PATH),
                None,
                None,
                |_| {},
            )
            .await
        {
            if client.prefers_v2() {
                let _ = client.delete_sandbox(&sandbox_id).await;
                return ToolExecutionResult::tool_error(e);
            }
            warn!(error = %e.with_causes(), "Failed to create workspace directory");
        }

        // Save state
        let state = SandboxState {
            sandbox_id: sandbox_id.clone(),
            workspace_path: workspace_path.clone(),
            started_at: chrono::Utc::now().to_rfc3339(),
        };
        if let Err(e) = save_sandbox_state(context, &state).await {
            return e;
        }
        if let Err(e) = touch_sandbox_lease(context, &state, Some(canonical_name.clone())).await {
            return e;
        }

        // Optionally upload files
        let mut uploaded_count = 0;
        if let Some(files) = arguments.get("upload_files").and_then(|v| v.as_array()) {
            let file_store = match context.file_store.as_ref() {
                Some(fs) => fs,
                None => {
                    return ToolExecutionResult::tool_error(
                        "File store not available for file upload",
                    );
                }
            };

            for file_spec in files {
                let session_path = match file_spec.get("session_path").and_then(|v| v.as_str()) {
                    Some(p) => p,
                    None => continue,
                };
                let sandbox_path = match file_spec.get("sandbox_path").and_then(|v| v.as_str()) {
                    Some(p) => p,
                    None => continue,
                };

                // Read from session storage
                match file_store.read_file(context.session_id, session_path).await {
                    Ok(Some(file)) => {
                        let content = file.content.unwrap_or_default();
                        if let Err(e) = client
                            .file_upload(&sandbox_id, sandbox_path, content.as_bytes())
                            .await
                        {
                            warn!(error = %e.with_causes(), "Failed to upload {session_path} to sandbox");
                        } else {
                            uploaded_count += 1;
                        }
                    }
                    Ok(None) => {
                        warn!("File not found in session storage: {session_path}");
                    }
                    Err(e) => {
                        warn!(error = %e.with_causes(), "Failed to read {session_path}");
                    }
                }
            }
        }

        ToolExecutionResult::success(create_sandbox_result_payload(
            &sandbox_id,
            &requested_name,
            &canonical_name,
            &workspace_path,
            uploaded_count,
        ))
    }

    fn requires_context(&self) -> bool {
        true
    }
}

// ============================================================================
// DaytonaListSnapshotsTool
// ============================================================================

pub struct DaytonaListSnapshotsTool;

#[async_trait]
impl Tool for DaytonaListSnapshotsTool {
    fn narrate(
        &self,
        _tool_call: &everruns_contracts::tool_types::ToolCall,
        phase: everruns_contracts::runtime::tool_narration::ToolNarrationPhase,
        _locale: Option<&str>,
        _ctx: everruns_contracts::runtime::tool_narration::ToolNarrationContext<'_>,
    ) -> Option<String> {
        Some(generic_phrase(
            "Listing snapshots",
            "Listed snapshots",
            "Failed to list snapshots",
            None,
            phase,
        ))
    }

    fn name(&self) -> &str {
        "daytona_list_snapshots"
    }

    fn description(&self) -> &str {
        "List available Daytona snapshots that can be used when creating sandboxes. \
         Returns snapshot names, resource specs (CPU, memory, disk), and state. \
         Use the snapshot name in daytona_create_sandbox's `snapshot` parameter."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {},
            "additionalProperties": false
        })
    }

    fn hints(&self) -> ToolHints {
        ToolHints::default()
            .with_readonly(true)
            .with_idempotent(true)
            .with_open_world(true)
            .with_requires_secrets(true)
    }

    async fn execute(&self, _arguments: Value) -> ToolExecutionResult {
        ToolExecutionResult::tool_error(
            "daytona_list_snapshots requires context. This tool must be executed with session context.",
        )
    }

    async fn execute_with_context(
        &self,
        _arguments: Value,
        context: &ToolContext,
    ) -> ToolExecutionResult {
        let api_key = match get_api_key(context).await {
            Ok(k) => k,
            Err(e) => return e,
        };

        let client = DaytonaClient::new(api_key);
        let snapshots = match client.list_snapshots().await {
            Ok(s) => s,
            Err(e) => return ToolExecutionResult::tool_error(e),
        };

        let items: Vec<Value> = snapshots
            .iter()
            .filter(|s| s.state == "active")
            .map(|s| {
                let mut obj = json!({
                    "name": s.name,
                    "state": s.state,
                });
                if let Some(cpu) = s.cpu {
                    obj["cpu"] = json!(cpu);
                }
                if let Some(mem) = s.mem {
                    obj["memory_gb"] = json!(mem);
                }
                if let Some(disk) = s.disk {
                    obj["disk_gb"] = json!(disk);
                }
                if let Some(gpu) = s.gpu {
                    obj["gpu"] = json!(gpu);
                }
                if let Some(ref size) = s.size {
                    obj["size"] = json!(size);
                }
                if let Some(general) = s.general {
                    obj["general"] = json!(general);
                }
                obj
            })
            .collect();

        ToolExecutionResult::success(json!({
            "snapshots": items,
            "count": items.len()
        }))
    }

    fn requires_context(&self) -> bool {
        true
    }
}

// ============================================================================
// DaytonaListSandboxesTool
// ============================================================================

pub struct DaytonaListSandboxesTool;

#[async_trait]
impl Tool for DaytonaListSandboxesTool {
    fn narrate(
        &self,
        _tool_call: &everruns_contracts::tool_types::ToolCall,
        phase: everruns_contracts::runtime::tool_narration::ToolNarrationPhase,
        _locale: Option<&str>,
        _ctx: everruns_contracts::runtime::tool_narration::ToolNarrationContext<'_>,
    ) -> Option<String> {
        Some(generic_phrase(
            "Listing sandboxes",
            "Listed sandboxes",
            "Failed to list sandboxes",
            None,
            phase,
        ))
    }

    fn name(&self) -> &str {
        "daytona_list_sandboxes"
    }

    fn description(&self) -> &str {
        "List all Daytona sandboxes created in this session."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {},
            "additionalProperties": false
        })
    }

    fn hints(&self) -> ToolHints {
        ToolHints::default()
            .with_readonly(true)
            .with_idempotent(true)
            .with_open_world(true)
            .with_requires_secrets(true)
    }

    async fn execute(&self, _arguments: Value) -> ToolExecutionResult {
        ToolExecutionResult::tool_error(
            "daytona_list_sandboxes requires context. This tool must be executed with session context.",
        )
    }

    async fn execute_with_context(
        &self,
        _arguments: Value,
        context: &ToolContext,
    ) -> ToolExecutionResult {
        let states = match list_sandbox_states(context).await {
            Ok(s) => s,
            Err(e) => return e,
        };

        let sandboxes: Vec<Value> = states
            .iter()
            .map(|s| {
                json!({
                    "sandbox_id": s.sandbox_id,
                    "started_at": s.started_at,
                    "workspace_path": s.workspace_path
                })
            })
            .collect();

        ToolExecutionResult::success(json!({
            "sandboxes": sandboxes,
            "count": sandboxes.len()
        }))
    }

    fn requires_context(&self) -> bool {
        true
    }
}

// ============================================================================
// DaytonaManageSandboxTool
// ============================================================================

pub struct DaytonaManageSandboxTool;

#[async_trait]
impl Tool for DaytonaManageSandboxTool {
    fn narrate(
        &self,
        tool_call: &everruns_contracts::tool_types::ToolCall,
        phase: everruns_contracts::runtime::tool_narration::ToolNarrationPhase,
        _locale: Option<&str>,
        _ctx: everruns_contracts::runtime::tool_narration::ToolNarrationContext<'_>,
    ) -> Option<String> {
        Some(labeled_phrase(
            "Managing sandbox",
            "Managed sandbox",
            "Failed to manage sandbox",
            arg_str(&tool_call.arguments, &["action"]).map(str::to_string),
            phase,
        ))
    }

    fn name(&self) -> &str {
        "daytona_manage_sandbox"
    }

    fn description(&self) -> &str {
        "Manage sandbox lifecycle: stop or delete a Daytona sandbox."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "sandbox_id": {
                    "type": "string",
                    "description": "Sandbox ID"
                },
                "action": {
                    "type": "string",
                    "enum": ["stop", "delete"],
                    "description": "Action to perform: stop (halt sandbox), delete (permanently remove)"
                }
            },
            "required": ["sandbox_id", "action"],
            "additionalProperties": false
        })
    }

    fn hints(&self) -> ToolHints {
        ToolHints::default()
            .with_open_world(true)
            .with_requires_secrets(true)
            .with_destructive(true)
    }

    async fn execute(&self, _arguments: Value) -> ToolExecutionResult {
        ToolExecutionResult::tool_error(
            "daytona_manage_sandbox requires context. This tool must be executed with session context.",
        )
    }

    async fn execute_with_context(
        &self,
        arguments: Value,
        context: &ToolContext,
    ) -> ToolExecutionResult {
        let sandbox_id = match required_str(&arguments, "sandbox_id") {
            Ok(s) => s,
            Err(e) => return e,
        };
        let action = match required_str(&arguments, "action") {
            Ok(s) => s,
            Err(e) => return e,
        };

        let api_key = match get_api_key(context).await {
            Ok(k) => k,
            Err(e) => return e,
        };
        let state = match get_sandbox_state(context, sandbox_id).await {
            Ok(state) => state,
            Err(e) => return e,
        };

        let client = DaytonaClient::new(api_key);

        let result = match action {
            "delete" => {
                let r = client.delete_sandbox(&state.sandbox_id).await;
                if r.is_ok() {
                    let _ = delete_sandbox_state(context, sandbox_id).await;
                    let _ = delete_sandbox_state(context, &state.sandbox_id).await;
                    let _ = release_sandbox_lease(context, &state.sandbox_id).await;
                }
                r
            }
            "stop" => client.stop_sandbox(&state.sandbox_id).await,
            _ => {
                return ToolExecutionResult::tool_error(format!(
                    "Invalid action: '{action}'. Must be one of: stop, delete"
                ));
            }
        };

        match result {
            Ok(()) => {
                if action == "stop"
                    && let Err(e) = touch_sandbox_lease(context, &state, None).await
                {
                    return e;
                }
                ToolExecutionResult::success(json!({
                    "sandbox_id": sandbox_id,
                    "action": action,
                    "success": true
                }))
            }
            Err(e) => ToolExecutionResult::tool_error(e),
        }
    }

    fn requires_context(&self) -> bool {
        true
    }
}
