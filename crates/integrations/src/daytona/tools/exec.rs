use super::*;
use everruns_contracts::error_causes::WithCauses as _;

// ============================================================================
// DaytonaExecTool
// ============================================================================

pub struct DaytonaExecTool;

#[async_trait]
impl Tool for DaytonaExecTool {
    fn narrate(
        &self,
        tool_call: &everruns_contracts::tool_types::ToolCall,
        phase: everruns_contracts::runtime::tool_narration::ToolNarrationPhase,
        locale: Option<&str>,
        ctx: everruns_contracts::runtime::tool_narration::ToolNarrationContext<'_>,
    ) -> Option<String> {
        Some(
            everruns_contracts::runtime::tool_narration::narrate_shell_exec(
                &tool_call.arguments,
                self.display_name().unwrap_or("Daytona"),
                phase,
                locale,
                ctx,
            ),
        )
    }

    fn name(&self) -> &str {
        "daytona_exec"
    }

    fn description(&self) -> &str {
        "Execute a shell command in a Daytona sandbox. Streams output in real time. \
         Default timeout: 2 minutes. Working directory defaults to /home/daytona. \
         For long builds (cargo, npm), pass a larger timeout explicitly."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "sandbox_id": {
                    "type": "string",
                    "description": "Sandbox ID to execute in"
                },
                "command": {
                    "type": "string",
                    "description": "Shell command to execute (e.g., 'python app.py')"
                },
                "cwd": {
                    "type": "string",
                    "description": "Working directory (optional, defaults to sandbox workspace)"
                },
                "timeout": {
                    "type": "integer",
                    "description": "Timeout in milliseconds (optional, default: 300000)"
                },
                "output": everruns_contracts::runtime::tool_output_sanitizer::output_verbosity_schema()
            },
            "required": ["sandbox_id", "command"],
            "additionalProperties": false
        })
    }

    fn hints(&self) -> ToolHints {
        ToolHints::default()
            .with_open_world(true)
            .with_requires_secrets(true)
            .with_long_running(true)
            .with_persist_output(true)
    }

    async fn execute(&self, _arguments: Value) -> ToolExecutionResult {
        ToolExecutionResult::tool_error(
            "daytona_exec requires context. This tool must be executed with session context.",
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
        let command = match required_str(&arguments, "command") {
            Ok(s) => s,
            Err(e) => return e,
        };
        let cwd = arguments.get("cwd").and_then(|v| v.as_str());
        let output_mode = arguments
            .get("output")
            .and_then(|v| v.as_str())
            .unwrap_or("auto");
        let timeout = arguments
            .get("timeout")
            .and_then(|v| v.as_u64())
            .unwrap_or(EXEC_TIMEOUT_MS);

        let api_key = match get_api_key(context).await {
            Ok(k) => k,
            Err(e) => return e,
        };
        let client =
            super::super::client_test_override::daytona_client_from_context(api_key, context);
        let state = match super::super::state::resolve_sandbox_for_use(context, &client, sandbox_id)
            .await
        {
            Ok(state) => state,
            Err(e) => return e,
        };
        let sandbox_id = state.sandbox_id.as_str();

        debug!("Executing in sandbox {sandbox_id}: {command}");

        // Spawn a heartbeat task that periodically renews the Everruns
        // leased-resource record while the exec call is in-flight. This
        // prevents leased-resource cleanup from reclaiming the sandbox
        // during long-running commands (e.g. Rust compilation).
        // Note: this does NOT ping Daytona — use `auto_stop_minutes` on
        // sandbox creation to extend Daytona's inactivity timer.
        let heartbeat_ctx = context.clone();
        let heartbeat_state = state.clone();
        // Dropped with this call, however it ends: a cancelled exec must not
        // leave a task renewing the lease forever.
        let mut heartbeat = tokio::task::JoinSet::new();
        heartbeat.spawn(async move {
            loop {
                debug!("Heartbeat: renewing Everruns sandbox lease during exec");
                if let Err(e) = touch_sandbox_lease(&heartbeat_ctx, &heartbeat_state, None).await {
                    warn!(error = %e.with_causes(), "Heartbeat lease renewal failed");
                }
                tokio::time::sleep(LEASE_HEARTBEAT_INTERVAL).await;
            }
        });

        // Use streaming exec to emit real-time output via tool.output.delta events.
        // Send chunks over an mpsc channel to a single emitter task to preserve
        // ordering and avoid unbounded task spawning.
        let (tx, mut rx) =
            tokio::sync::mpsc::unbounded_channel::<super::super::state::ExecOutputChunk>();
        let streaming_ctx = context.clone();
        let emitter = tokio::spawn(async move {
            while let Some(delta) = rx.recv().await {
                streaming_ctx
                    .emit_tool_output("daytona_exec", &delta.text, delta.stream.as_str())
                    .await;
            }
        });

        let result = client
            .exec(sandbox_id, command, cwd, Some(timeout), |chunk| {
                let _ = tx.send(chunk);
            })
            .await;
        drop(tx); // Close the channel so the emitter task finishes.
        let _ = emitter.await;
        drop(heartbeat);

        match result {
            Ok(result) => {
                if let Err(e) = touch_sandbox_lease(context, &state, None).await {
                    return e;
                }
                build_exec_tool_result(sandbox_id, cwd, &result, output_mode)
            }
            Err(e) => ToolExecutionResult::tool_error(e),
        }
    }

    fn requires_context(&self) -> bool {
        true
    }
}

// ============================================================================
// DaytonaApiCallTool (opt-in via capability config: enable_api_calling)
// ============================================================================

/// Session filesystem path where the Daytona OpenAPI spec is mounted.
pub const DAYTONA_OPENAPI_MOUNT_PATH: &str = "/daytona/openapi.yaml";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ScopedSandboxPath<'a> {
    SandboxCollection,
    Sandbox(&'a str),
    Toolbox(&'a str),
}

pub struct DaytonaApiCallTool;

#[async_trait]
impl Tool for DaytonaApiCallTool {
    fn narrate(
        &self,
        tool_call: &everruns_contracts::tool_types::ToolCall,
        phase: everruns_contracts::runtime::tool_narration::ToolNarrationPhase,
        _locale: Option<&str>,
        _ctx: everruns_contracts::runtime::tool_narration::ToolNarrationContext<'_>,
    ) -> Option<String> {
        // Show only the endpoint path; never render the request body.
        let endpoint = safe_arg_str(&tool_call.arguments, &["path", "endpoint"])
            .map(|value| truncate(value, 48));
        Some(labeled_phrase(
            "Calling Daytona API",
            "Called Daytona API",
            "Failed to call Daytona API",
            endpoint,
            phase,
        ))
    }

    fn name(&self) -> &str {
        "daytona_api_call"
    }

    fn display_name(&self) -> Option<&str> {
        Some("Daytona API Call")
    }

    fn description(&self) -> &str {
        "Call any Daytona REST API endpoint directly. \
         Routes automatically: paths starting with /toolbox/{sandbox_id}/... go to the \
         Toolbox API; all other paths go to the Management API. \
         Authentication headers are injected automatically — do NOT specify headers. \
         V2 routes are described at /daytona/v2-api.md; the legacy OpenAPI spec is at /daytona/openapi.yaml in the \
         session filesystem — read it to discover available endpoints, parameters, \
         and schemas. \
         For sandbox lifecycle (create/exec/files), prefer the dedicated daytona_* tools \
         which handle state tracking and streaming. Use this tool for endpoints not \
         covered by dedicated tools (e.g. labels, ports, git status, search, replace)."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "method": {
                    "type": "string",
                    "enum": ["GET", "POST", "PUT", "PATCH", "DELETE"],
                    "description": "HTTP method"
                },
                "path": {
                    "type": "string",
                    "description": "API path. V2 management: /sandboxes, /sandboxes/{id}, /images; legacy: /sandbox/{id}. Toolbox: /toolbox/{sandbox_id}/files, /toolbox/{sandbox_id}/processes."
                },
                "body": {
                    "description": "JSON request body (optional, for POST/PUT/PATCH). Usually an object, but arrays are also accepted for endpoints that require them."
                }
            },
            "required": ["method", "path"],
            "additionalProperties": false
        })
    }

    fn hints(&self) -> ToolHints {
        ToolHints::default()
            .with_open_world(true)
            .with_requires_secrets(true)
    }

    fn requires_context(&self) -> bool {
        true
    }

    async fn execute(&self, _arguments: Value) -> ToolExecutionResult {
        ToolExecutionResult::tool_error(
            "daytona_api_call requires context. This tool must be executed with session context.",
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

        let method_str = match required_str(&arguments, "method") {
            Ok(m) => m.to_string(),
            Err(e) => return e,
        };
        let path = match required_str(&arguments, "path") {
            Ok(p) => p.to_string(),
            Err(e) => return e,
        };

        // Normalize path: ensure leading /, strip trailing /, strip query string
        let path = Self::normalize_api_path(&path);
        if path
            .split('/')
            .any(|segment| matches!(segment, "." | "..") || segment.contains(['\\', '%']))
        {
            return ToolExecutionResult::tool_error("Invalid Daytona API path");
        }

        let sandbox_scope = match Self::enforce_session_scope(context, &method_str, &path).await {
            Ok(scope) => scope,
            Err(e) => return e,
        };

        if method_str == "GET"
            && matches!(
                path.as_str(),
                "/sandbox" | "/sandboxes" | "/sandboxes/search"
            )
            && sandbox_scope.as_ref().is_some_and(HashSet::is_empty)
        {
            return ToolExecutionResult::success(json!([]));
        }

        let method = match method_str.as_str() {
            "GET" => reqwest::Method::GET,
            "POST" => reqwest::Method::POST,
            "PUT" => reqwest::Method::PUT,
            "PATCH" => reqwest::Method::PATCH,
            "DELETE" => reqwest::Method::DELETE,
            _ => {
                return ToolExecutionResult::tool_error(format!(
                    "Unsupported method: {method_str}. Use GET, POST, PUT, PATCH, or DELETE."
                ));
            }
        };

        let mut body = arguments
            .get("body")
            .and_then(|v| if v.is_null() { None } else { Some(v.clone()) });

        // Inject ownership labels into POST /sandbox body for audit/cleanup traceability.
        // Without these labels, sandboxes created via raw API are invisible to
        // Daytona-side orphan cleanup that filters on the "everruns" label.
        let is_sandbox_create = method_str == "POST" && path == "/sandbox";
        if is_sandbox_create {
            body = Some(Self::inject_labels(context, body.unwrap_or_else(|| json!({}))).await);
        }

        let client =
            super::super::client_test_override::daytona_client_from_context(api_key, context);
        if client.prefers_v2() {
            // New sandboxes must go through the dedicated, scoped v2 creation
            // path; raw creation/fork/import could attach another Session's
            // volume or bypass its required egress and lease registration.
            if (method_str == "POST" && matches!(path.as_str(), "/sandbox" | "/sandboxes"))
                || path.starts_with("/migration/")
                || (method_str != "GET" && path.starts_with("/images"))
                || (path.starts_with("/sandboxes/")
                    && method_str != "GET"
                    && !matches!(path.rsplit('/').next(), Some("start" | "stop" | "restart"))
                    && !(method_str == "DELETE" && path.split('/').count() == 3))
            {
                return ToolExecutionResult::tool_error(
                    "Use dedicated Daytona sandbox tools for this resource-changing operation",
                );
            }
        }
        match client.api_call(method, &path, body).await {
            Ok(response) => {
                let response = if let Some(owned_ids) = sandbox_scope.as_ref() {
                    Self::filter_owned_sandboxes(response, owned_ids)
                } else {
                    response
                };
                // Track sandbox resources created/deleted via raw API calls
                self.track_resources(context, &method_str, &path, &response)
                    .await;
                ToolExecutionResult::success(response)
            }
            Err(e) => ToolExecutionResult::tool_error(e),
        }
    }
}

impl DaytonaApiCallTool {
    pub(super) fn normalize_api_path(path: &str) -> String {
        let path = path.split('?').next().unwrap_or(path);
        let segments: Vec<&str> = path
            .split('/')
            .filter(|segment| !segment.is_empty())
            .collect();
        if segments.is_empty() {
            "/".to_string()
        } else {
            format!("/{}", segments.join("/"))
        }
    }

    pub(super) fn scoped_sandbox_path(path: &str) -> Option<ScopedSandboxPath<'_>> {
        if matches!(path, "/sandbox" | "/sandboxes" | "/sandboxes/search") {
            return Some(ScopedSandboxPath::SandboxCollection);
        }

        if let Some(rest) = path
            .strip_prefix("/sandbox/")
            .or_else(|| path.strip_prefix("/sandboxes/"))
            && let Some(sandbox_id) = rest.split('/').next()
            && !sandbox_id.is_empty()
        {
            return Some(ScopedSandboxPath::Sandbox(sandbox_id));
        }

        if let Some(rest) = path.strip_prefix("/toolbox/")
            && let Some(sandbox_id) = rest.split('/').next()
            && !sandbox_id.is_empty()
        {
            return Some(ScopedSandboxPath::Toolbox(sandbox_id));
        }

        None
    }

    async fn enforce_session_scope(
        context: &ToolContext,
        method: &str,
        path: &str,
    ) -> Result<Option<HashSet<String>>, ToolExecutionResult> {
        match Self::scoped_sandbox_path(path) {
            Some(ScopedSandboxPath::SandboxCollection) if method == "GET" => {
                let Some(owned_ids) =
                    list_owned_external_resource_ids(context, "daytona", "sandbox").await?
                else {
                    return Err(ownership_tracking_unavailable_error("daytona", "sandbox"));
                };
                Ok(Some(owned_ids))
            }
            Some(ScopedSandboxPath::Sandbox(sandbox_id))
            | Some(ScopedSandboxPath::Toolbox(sandbox_id)) => {
                require_owned_external_resource(context, "daytona", "sandbox", sandbox_id).await?;
                Ok(None)
            }
            _ => Ok(None),
        }
    }

    pub(super) fn filter_owned_sandboxes(response: Value, owned_ids: &HashSet<String>) -> Value {
        match response {
            Value::Array(items) => Value::Array(
                items
                    .into_iter()
                    .filter(|item| {
                        item.get("id")
                            .and_then(|value| value.as_str())
                            .is_some_and(|id| owned_ids.contains(id))
                    })
                    .collect(),
            ),
            Value::Object(mut page) => {
                for key in ["items", "sandboxes"] {
                    if let Some(items) = page.remove(key) {
                        let filtered = Self::filter_owned_sandboxes(items, owned_ids);
                        page.insert(key.to_string(), filtered);
                    }
                }
                // Global totals disclose other sessions' sandbox counts.
                page.remove("total");
                page.remove("total_relation");
                Value::Object(page)
            }
            other => other,
        }
    }

    /// Build ownership labels for Daytona sandbox audit/cleanup.
    ///
    /// Mirrors the labels added by `DaytonaCreateSandboxTool` so that sandboxes
    /// created via raw API are still discoverable by label-based cleanup queries.
    async fn build_labels(context: &ToolContext) -> serde_json::Map<String, Value> {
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
        labels
    }

    /// Inject everruns ownership labels into a POST /sandbox request body.
    ///
    /// Merges with any user-provided labels (user labels take precedence for
    /// non-everruns keys; everruns.* keys are always set to prevent tampering).
    async fn inject_labels(context: &ToolContext, body: Value) -> Value {
        let labels = Self::build_labels(context).await;

        let mut obj = match body {
            Value::Object(map) => map,
            _ => serde_json::Map::new(),
        };

        let mut existing_labels = match obj.remove("labels") {
            Some(Value::Object(map)) => map,
            _ => serde_json::Map::new(),
        };

        for (k, v) in labels {
            existing_labels.insert(k, v);
        }

        obj.insert("labels".to_string(), Value::Object(existing_labels));
        Value::Object(obj)
    }

    /// Best-effort resource tracking for sandbox lifecycle operations via raw API.
    ///
    /// When the agent creates or deletes sandboxes through `daytona_api_call` instead
    /// of the dedicated tools, we still want leased-resource tracking to work.
    /// Labels are injected pre-request via `inject_labels()`; Daytona's PUT labels
    /// API does not reliably update labels post-creation, so we rely solely on
    /// injecting them into the POST /sandbox body.
    async fn track_resources(
        &self,
        context: &ToolContext,
        method: &str,
        path: &str,
        response: &Value,
    ) {
        // POST /sandbox → new sandbox created, register lease
        if method == "POST"
            && path == "/sandbox"
            && let Some(sandbox_id) = response.get("id").and_then(|v| v.as_str())
        {
            let display_name = response
                .get("name")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let state = SandboxState {
                sandbox_id: sandbox_id.to_string(),
                workspace_path: super::super::DAYTONA_WORKSPACE_PATH.to_string(),
                started_at: chrono::Utc::now().to_rfc3339(),
            };
            if let Err(e) = save_sandbox_state(context, &state).await {
                warn!(error = %e.with_causes(), "Failed to save sandbox state from api_call");
            }
            if let Err(e) = touch_sandbox_lease(context, &state, display_name).await {
                warn!(error = %e.with_causes(), "Failed to register sandbox lease from api_call");
            }
            debug!(sandbox_id, "Tracked sandbox created via daytona_api_call");
        }

        // DELETE /sandbox/{id} → sandbox deleted, release lease
        if method == "DELETE"
            && let Some(sandbox_id) = path
                .strip_prefix("/sandbox/")
                .or_else(|| path.strip_prefix("/sandboxes/"))
                .filter(|rest| !rest.contains('/'))
        {
            if let Err(e) = delete_sandbox_state(context, sandbox_id).await {
                warn!(error = %e.with_causes(), "Failed to delete sandbox state from api_call");
            }
            if let Err(e) = release_sandbox_lease(context, sandbox_id).await {
                warn!(error = %e.with_causes(), "Failed to release sandbox lease from api_call");
            }
            debug!(sandbox_id, "Tracked sandbox deletion via daytona_api_call");
        }
    }
}
