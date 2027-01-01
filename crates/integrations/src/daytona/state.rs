//! Daytona API types and session state management.

use everruns_contracts::error_causes::WithCauses as _;
use everruns_contracts::runtime::resource_ownership::verify_owned_external_resource_if_available;
use everruns_contracts::runtime::tool_context::ToolContext;
use everruns_contracts::runtime::tools::ToolExecutionResult;
use everruns_contracts::session_sandbox::{
    SessionSandboxContext, SessionSandboxCredential, SessionSandboxLease,
};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tracing::{error, warn};

use crate::daytona::DAYTONA_SANDBOX_SECRET_PREFIX;

// ============================================================================
// API Response Types
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SandboxInfo {
    pub id: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub state: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct VolumeInfo {
    pub id: String,
    pub name: String,
    pub state: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecResult {
    #[serde(default)]
    pub stdout: String,
    #[serde(default)]
    pub stderr: String,
    #[serde(default)]
    pub result: String,
    #[serde(default)]
    pub exit_code: i32,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ExecStream {
    Stdout,
    Stderr,
}

impl ExecStream {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stdout => "stdout",
            Self::Stderr => "stderr",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ExecOutputChunk {
    pub stream: ExecStream,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotInfo {
    pub id: String,
    pub name: String,
    pub state: String,
    #[serde(default)]
    pub cpu: Option<u64>,
    #[serde(default)]
    pub mem: Option<u64>,
    #[serde(default)]
    pub disk: Option<u64>,
    #[serde(default)]
    pub gpu: Option<u64>,
    #[serde(default)]
    pub size: Option<String>,
    #[serde(default)]
    pub general: Option<bool>,
    #[serde(default)]
    pub image_name: Option<String>,
    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default)]
    pub updated_at: Option<String>,
}

// ============================================================================
// Persisted Sandbox State (stored in session secrets as JSON)
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SandboxState {
    pub sandbox_id: String,
    pub workspace_path: String,
    pub started_at: String,
}

/// Everruns lease duration for Daytona sandboxes.
///
/// Daytona's own auto-stop handles the fast inactivity path. The leased-resource
/// cleanup deadline is intentionally longer so the control plane deletes stopped
/// sandboxes after a wider inactivity window.
pub const DAYTONA_SANDBOX_LEASE_DURATION_SECONDS: u32 = 20 * 60;

// ============================================================================
// State Management Helpers
// ============================================================================

/// Resolve Daytona API key via user connection (Settings > Connections).
pub async fn get_api_key(
    context: &dyn SessionSandboxContext,
) -> Result<String, ToolExecutionResult> {
    match context.connection_token("daytona").await {
        Ok(Some(key)) => return Ok(key),
        Ok(None) => {}
        Err(err) => error!(error = %err.with_causes(), "Failed to resolve Daytona user connection"),
    }

    // THREAT[TM-AGENT-016]: Asking secrets in chat stores them plaintext in events.
    // Return ConnectionRequired so the UI renders an inline connection dialog
    // instead of a plain error message.
    Err(ToolExecutionResult::connection_required("daytona"))
}

/// Resolve the exact credential pinned by a managed Session sandbox.
pub async fn get_managed_api_key(
    context: &dyn SessionSandboxContext,
    credential: &SessionSandboxCredential,
) -> Result<String, ToolExecutionResult> {
    match context
        .sandbox_connection_token("daytona", credential)
        .await
    {
        Ok(Some(key)) if !key.trim().is_empty() => Ok(key),
        Ok(_) => Err(ToolExecutionResult::connection_required("daytona")),
        Err(err) => {
            error!(error = %err.with_causes(), "Failed to resolve pinned Daytona connection");
            Err(err)
        }
    }
}

pub async fn get_sandbox_state(
    context: &ToolContext,
    sandbox_id: &str,
) -> Result<SandboxState, ToolExecutionResult> {
    let storage = context
        .storage_store
        .as_ref()
        .ok_or_else(|| ToolExecutionResult::tool_error("Storage not available in this context"))?;

    let secret_name = format!("{DAYTONA_SANDBOX_SECRET_PREFIX}{sandbox_id}");
    let json_str = storage
        .get_secret(context.session_id, &secret_name)
        .await
        .map_err(|e| {
            error!(error = %e.with_causes(), "Failed to read sandbox state");
            ToolExecutionResult::internal_error_msg(format!("Failed to read sandbox state: {e}"))
        })?;
    let Some(json_str) = json_str else {
        verify_owned_external_resource_if_available(context, "daytona", "sandbox", sandbox_id)
            .await?;
        return Err(ToolExecutionResult::tool_error(format!(
            "Sandbox '{sandbox_id}' not found. Create one first with daytona_create_sandbox."
        )));
    };

    let state: SandboxState = serde_json::from_str(&json_str).map_err(|e| {
        error!(error = %e.with_causes(), "Corrupt sandbox state for {sandbox_id}");
        ToolExecutionResult::internal_error_msg(format!("Corrupt sandbox state: {e}"))
    })?;
    // A migrated logical alias points at the new physical resource, which
    // still must pass the host's ownership check. Never trust an alias alone.
    verify_owned_external_resource_if_available(context, "daytona", "sandbox", &state.sandbox_id)
        .await?;
    Ok(state)
}

pub(super) async fn resolve_sandbox_for_use(
    context: &ToolContext,
    client: &super::client::DaytonaClient,
    sandbox_id: &str,
) -> Result<SandboxState, ToolExecutionResult> {
    let mut state = get_sandbox_state(context, sandbox_id).await?;
    if !client.prefers_v2() || !super::v2::is_legacy_id(&state.sandbox_id) {
        return Ok(state);
    }
    let legacy = state.sandbox_id.clone();
    let archived_or_missing = match client.get_sandbox(&legacy).await {
        Ok(info) => matches!(info.state.as_str(), "archived" | "destroyed" | "destroying"),
        Err(error) if error.contains("404 Not Found") || error.contains("410 Gone") => true,
        Err(error) => return Err(ToolExecutionResult::tool_error(error)),
    };
    if !archived_or_missing {
        return Ok(state);
    }
    let labels = context
        .resource_labels()
        .await
        .into_iter()
        .filter_map(|(key, value)| value.as_str().map(|v| (key, v.to_owned())))
        .collect();
    let receipt_name = format!("daytona-v0-import:{legacy}");
    let receipt = context.get_provider_secret(&receipt_name).await?;
    let imported = client
        .v2()
        .map_err(ToolExecutionResult::tool_error)?
        .import_archived(&legacy, &labels, receipt.as_deref())
        .await
        .map_err(ToolExecutionResult::tool_error)?
        .ok_or_else(|| {
            ToolExecutionResult::tool_error(
                "Legacy Daytona sandbox is unavailable and has no importable archived backup",
            )
        })?;
    context
        .set_provider_secret(&receipt_name, &imported.id)
        .await?;
    client
        .wait_for_ready(&imported.id)
        .await
        .map_err(ToolExecutionResult::tool_error)?;
    super::network::apply_to_running(
        client,
        &imported.id,
        &super::network::tool_egress_rules(context)?,
    )
    .await?;
    state.sandbox_id = imported.id;
    touch_sandbox_lease(context, &state, Some(imported.name)).await?;
    save_sandbox_state(context, &state).await?;
    let storage = context.storage_store.as_ref().ok_or_else(|| {
        ToolExecutionResult::internal_error_msg("Storage not available for Daytona migration alias")
    })?;
    let alias = serde_json::to_string(&state).map_err(ToolExecutionResult::internal_error)?;
    storage
        .set_secret(
            context.session_id,
            &format!("{DAYTONA_SANDBOX_SECRET_PREFIX}{legacy}"),
            &alias,
        )
        .await
        .map_err(ToolExecutionResult::internal_error)?;
    Ok(state)
}

pub async fn save_sandbox_state(
    context: &ToolContext,
    state: &SandboxState,
) -> Result<(), ToolExecutionResult> {
    let storage = context
        .storage_store
        .as_ref()
        .ok_or_else(|| ToolExecutionResult::tool_error("Storage not available in this context"))?;

    let secret_name = format!("{DAYTONA_SANDBOX_SECRET_PREFIX}{}", state.sandbox_id);
    let json_str = serde_json::to_string(state).map_err(|e| {
        ToolExecutionResult::internal_error_msg(format!("Failed to serialize sandbox state: {e}"))
    })?;

    storage
        .set_secret(context.session_id, &secret_name, &json_str)
        .await
        .map_err(|e| {
            error!(error = %e.with_causes(), "Failed to save sandbox state");
            ToolExecutionResult::internal_error_msg(format!("Failed to save sandbox state: {e}"))
        })
}

pub async fn delete_sandbox_state(
    context: &ToolContext,
    sandbox_id: &str,
) -> Result<(), ToolExecutionResult> {
    let storage = context
        .storage_store
        .as_ref()
        .ok_or_else(|| ToolExecutionResult::tool_error("Storage not available in this context"))?;

    let secret_name = format!("{DAYTONA_SANDBOX_SECRET_PREFIX}{sandbox_id}");
    storage
        .delete_secret(context.session_id, &secret_name)
        .await
        .map_err(|e| {
            error!(error = %e.with_causes(), "Failed to delete sandbox state");
            ToolExecutionResult::internal_error_msg(format!("Failed to delete sandbox state: {e}"))
        })?;
    Ok(())
}

pub async fn list_sandbox_states(
    context: &ToolContext,
) -> Result<Vec<SandboxState>, ToolExecutionResult> {
    let storage = context
        .storage_store
        .as_ref()
        .ok_or_else(|| ToolExecutionResult::tool_error("Storage not available in this context"))?;

    let secrets = storage
        .list_secrets(context.session_id)
        .await
        .map_err(|e| {
            error!(error = %e.with_causes(), "Failed to list secrets");
            ToolExecutionResult::internal_error_msg(format!("Failed to list secrets: {e}"))
        })?;

    let mut states = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for secret_info in secrets {
        if let Some(sandbox_id) = secret_info.name.strip_prefix(DAYTONA_SANDBOX_SECRET_PREFIX) {
            match get_sandbox_state(context, sandbox_id).await {
                Ok(state) if seen.insert(state.sandbox_id.clone()) => states.push(state),
                Ok(_) => {}
                Err(_) => {
                    warn!(sandbox_id = %sandbox_id, "Skipping corrupt sandbox state");
                }
            }
        }
    }

    Ok(states)
}

/// Register or refresh the Daytona sandbox lease for generic cleanup.
pub async fn touch_sandbox_lease(
    context: &dyn SessionSandboxContext,
    state: &SandboxState,
    display_name: Option<String>,
) -> Result<(), ToolExecutionResult> {
    touch_sandbox_lease_with_credential(context, state, display_name, None).await
}

pub async fn touch_sandbox_lease_with_credential(
    context: &dyn SessionSandboxContext,
    state: &SandboxState,
    display_name: Option<String>,
    credential: Option<SessionSandboxCredential>,
) -> Result<(), ToolExecutionResult> {
    context
        .refresh_lease(SessionSandboxLease {
            provider: "daytona".to_string(),
            external_id: state.sandbox_id.clone(),
            display_name,
            duration_seconds: DAYTONA_SANDBOX_LEASE_DURATION_SECONDS,
            credential: credential.unwrap_or_default(),
            // THREAT[TM-API-015]: cleanup metadata is API-visible; credentials stay
            // behind the context's bound connection resolver.
            metadata: json!({
                "workspace_path": state.workspace_path,
                "started_at": state.started_at,
            }),
        })
        .await
}

/// Release the Daytona sandbox lease after explicit deletion.
pub async fn release_sandbox_lease(
    context: &dyn SessionSandboxContext,
    sandbox_id: &str,
) -> Result<(), ToolExecutionResult> {
    context.release_lease("daytona", sandbox_id).await
}

/// Extract a required string parameter from tool arguments.
pub fn required_str<'a>(args: &'a Value, name: &str) -> Result<&'a str, ToolExecutionResult> {
    args.get(name).and_then(|v| v.as_str()).ok_or_else(|| {
        ToolExecutionResult::tool_error(format!("Missing required parameter: {name}"))
    })
}

// ============================================================================
// Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_required_str_missing() {
        let args = serde_json::json!({"other": "value"});
        let result = required_str(&args, "name");
        assert!(result.is_err());
    }

    #[test]
    fn test_snapshot_info_deserialization() {
        let json = r#"{"id": "snap_1", "name": "my-snap", "state": "active", "cpu": 2, "mem": 4, "disk": 10}"#;
        let info: SnapshotInfo = serde_json::from_str(json).unwrap();
        assert_eq!(info.id, "snap_1");
        assert_eq!(info.name, "my-snap");
        assert_eq!(info.state, "active");
        assert_eq!(info.cpu, Some(2));
        assert_eq!(info.mem, Some(4));
        assert_eq!(info.disk, Some(10));
        assert_eq!(info.gpu, None);
    }

    #[test]
    fn test_sandbox_info_without_name() {
        let json = r#"{"id": "sb_abc", "state": "stopped"}"#;
        let info: SandboxInfo = serde_json::from_str(json).unwrap();
        assert_eq!(info.id, "sb_abc");
        assert_eq!(info.name, None);
        assert_eq!(info.state, "stopped");
    }

    #[test]
    fn test_exec_result_defaults() {
        let json = r#"{}"#;
        let result: ExecResult = serde_json::from_str(json).unwrap();
        assert_eq!(result.stdout, "");
        assert_eq!(result.stderr, "");
        assert_eq!(result.result, "");
        assert_eq!(result.exit_code, 0);
    }
}
