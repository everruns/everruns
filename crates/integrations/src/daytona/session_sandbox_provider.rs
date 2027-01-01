//! Daytona implementation of the provider-neutral session_sandbox contract.

use everruns_contracts::error_causes::WithCauses as _;
use everruns_contracts::runtime::computer_use::{ComputerSession, ComputerUseConfig, DisplaySize};
use everruns_contracts::runtime::exec_tool_result::ExecToolResultPayload;
use everruns_contracts::session_sandbox::{
    DesktopRecording, OwnedSandbox, ProviderSandboxView, SandboxAdminError, SessionSandboxConfig,
    SessionSandboxContext, SessionSandboxExecRequest, SessionSandboxExecResponse,
    SessionSandboxInstance, SessionSandboxProvider, SessionSandboxReadFileResponse,
    SessionSandboxState, SessionSandboxStatus, SessionSandboxStatusResponse,
    SessionSandboxWriteFileResponse,
};
use everruns_contracts::tools::ToolExecutionResult;
use everruns_contracts::typed_id::SessionId;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::time::Duration;
use tracing::{debug, warn};

use crate::daytona::api::management::types::SandboxVolume;
use crate::daytona::client::DaytonaClient;
use crate::daytona::naming::{create_body, create_sandbox_with_unique_name};
use crate::daytona::network;
use crate::daytona::owned;
use crate::daytona::state::{
    SandboxInfo, SandboxState, VolumeInfo, get_managed_api_key, release_sandbox_lease,
    touch_sandbox_lease_with_credential,
};
use crate::daytona::{DAYTONA_WORKSPACE_PATH, EXEC_TIMEOUT_MS, LEASE_HEARTBEAT_INTERVAL};

#[path = "migration.rs"]
mod migration;
#[path = "recovery_storage.rs"]
mod recovery_storage;
use recovery_storage::{checkpoint_workspace, clear_recovery_storage, restore_workspace};
#[path = "sandbox_fork.rs"]
mod sandbox_fork;

pub struct DaytonaSessionSandboxProvider;

const DAYTONA_STATE_POLL_INTERVAL: Duration = Duration::from_secs(1);
const DAYTONA_STATE_POLL_ATTEMPTS: usize = 20;
const DAYTONA_VOLUME_POLL_ATTEMPTS: usize = 60;
const DEFAULT_RECOVERY_VOLUME_NAME: &str = "everruns-recovery";
const DEFAULT_RECOVERY_MOUNT_PATH: &str = "/mnt/everruns-recovery";
const DEFAULT_RECOVERY_RETAINED_REVISIONS: usize = 10;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
struct DaytonaRecoveryBinding {
    volume_id: String,
    volume_name: String,
    mount_path: String,
    subpath: String,
    retained_revisions: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    head_revision: Option<String>,
}

#[derive(Debug, Clone)]
struct DaytonaRecoverySettings {
    volume_id: Option<String>,
    volume_name: String,
    mount_path: String,
    retained_revisions: usize,
}

fn is_not_found(err: &str) -> bool {
    err.contains("404 Not Found")
        || err.contains("(404)")
        || err.contains("statusCode\":404")
        || err.contains("410 Gone")
}

fn is_conflict(err: &str) -> bool {
    err.contains("409 Conflict") || err.contains("(409)") || err.contains("statusCode\":409")
}

fn is_safe_absolute_path(path: &str) -> bool {
    path.starts_with('/')
        && path != "/"
        && path
            .split('/')
            .skip(1)
            .all(|component| !component.is_empty() && component != "." && component != "..")
}

fn is_valid_revision(revision: &str) -> bool {
    revision.strip_prefix("rev-").is_some_and(|suffix| {
        !suffix.is_empty() && suffix.bytes().all(|byte| byte.is_ascii_digit())
    })
}

fn recovery_settings(
    config: &SessionSandboxConfig,
    workspace_path: &str,
) -> Result<Option<DaytonaRecoverySettings>, ToolExecutionResult> {
    let Some(recovery) = config
        .provider_config
        .get("recovery")
        .filter(|value| value.get("enabled").and_then(|v| v.as_bool()) == Some(true))
    else {
        return Ok(None);
    };

    if !is_safe_absolute_path(workspace_path) {
        return Err(ToolExecutionResult::tool_error(
            "session_sandbox Daytona recovery workspace_path must be a normalized absolute non-root path",
        ));
    }
    if workspace_path == DAYTONA_WORKSPACE_PATH {
        return Err(ToolExecutionResult::tool_error(format!(
            "session_sandbox Daytona recovery requires a dedicated workspace below {DAYTONA_WORKSPACE_PATH}, such as {DAYTONA_WORKSPACE_PATH}/workspace"
        )));
    }

    let mount_path = recovery
        .get("mount_path")
        .and_then(|v| v.as_str())
        .filter(|v| !v.trim().is_empty())
        .unwrap_or(DEFAULT_RECOVERY_MOUNT_PATH)
        .trim_end_matches('/')
        .to_string();
    if !is_safe_absolute_path(&mount_path) {
        return Err(ToolExecutionResult::tool_error(
            "session_sandbox Daytona recovery mount_path must be a normalized absolute non-root path",
        ));
    }
    let workspace_prefix = format!("{}/", workspace_path.trim_end_matches('/'));
    if mount_path == workspace_path || mount_path.starts_with(&workspace_prefix) {
        return Err(ToolExecutionResult::tool_error(
            "session_sandbox Daytona recovery mount_path must be outside workspace_path",
        ));
    }

    let retained_revisions = recovery
        .get("retained_revisions")
        .and_then(|v| v.as_u64())
        .unwrap_or(DEFAULT_RECOVERY_RETAINED_REVISIONS as u64);
    if !(2..=100).contains(&retained_revisions) {
        return Err(ToolExecutionResult::tool_error(
            "session_sandbox Daytona recovery retained_revisions must be between 2 and 100",
        ));
    }

    Ok(Some(DaytonaRecoverySettings {
        volume_id: recovery
            .get("volume_id")
            .and_then(|v| v.as_str())
            .filter(|v| !v.trim().is_empty())
            .map(ToString::to_string),
        volume_name: recovery
            .get("volume_name")
            .and_then(|v| v.as_str())
            .filter(|v| !v.trim().is_empty())
            .unwrap_or(DEFAULT_RECOVERY_VOLUME_NAME)
            .to_string(),
        mount_path,
        retained_revisions: retained_revisions as usize,
    }))
}

fn recovery_binding(
    session_id: &SessionId,
    instance: &SessionSandboxInstance,
) -> Result<Option<DaytonaRecoveryBinding>, ToolExecutionResult> {
    let Some(value) = instance.provider_state.get("recovery") else {
        return Ok(None);
    };
    let binding: DaytonaRecoveryBinding = serde_json::from_value(value.clone()).map_err(|err| {
        ToolExecutionResult::internal_error_msg(format!("Corrupt Daytona recovery binding: {err}"))
    })?;
    let workspace_path = instance
        .workspace_path
        .as_deref()
        .unwrap_or(DAYTONA_WORKSPACE_PATH);
    let workspace_prefix = format!("{}/", workspace_path.trim_end_matches('/'));
    // THREAT[TM-DAYTONA-009]: Persisted provider state is validated before it
    // becomes a volume mount or a path in a maintenance shell command.
    if binding.volume_id.trim().is_empty()
        || !is_safe_absolute_path(&binding.mount_path)
        || binding.mount_path == workspace_path
        || binding.mount_path.starts_with(&workspace_prefix)
        || binding.subpath.starts_with('/')
        || binding.subpath.contains("..")
        || binding.subpath.contains("//")
        || binding.subpath != format!("sessions/{session_id}")
        || !(2..=100).contains(&binding.retained_revisions)
        || binding
            .head_revision
            .as_deref()
            .is_some_and(|revision| !is_valid_revision(revision))
    {
        return Err(ToolExecutionResult::internal_error_msg(
            "Corrupt Daytona recovery binding: invalid volume, mount, subpath, retention, or revision",
        ));
    }
    Ok(Some(binding))
}

async fn wait_for_volume_ready(
    client: &DaytonaClient,
    mut volume: VolumeInfo,
) -> Result<VolumeInfo, ToolExecutionResult> {
    for _ in 0..DAYTONA_VOLUME_POLL_ATTEMPTS {
        match volume.state.as_str() {
            "ready" => return Ok(volume),
            "error" | "deleting" | "pending_delete" => {
                return Err(ToolExecutionResult::tool_error(format!(
                    "Daytona recovery volume '{}' entered '{}' state",
                    volume.name, volume.state
                )));
            }
            _ => {
                tokio::time::sleep(DAYTONA_STATE_POLL_INTERVAL).await;
                volume = client
                    .get_volume(&volume.id)
                    .await
                    .map_err(ToolExecutionResult::tool_error)?;
            }
        }
    }

    Err(ToolExecutionResult::tool_error(format!(
        "Daytona recovery volume '{}' did not reach 'ready' state (last state: {})",
        volume.name, volume.state
    )))
}

async fn resolve_recovery_binding(
    client: &DaytonaClient,
    context: &dyn SessionSandboxContext,
    settings: DaytonaRecoverySettings,
) -> Result<DaytonaRecoveryBinding, ToolExecutionResult> {
    let volume = if client.prefers_v2() {
        let v2 = client.v2().map_err(ToolExecutionResult::tool_error)?;
        let volume = match settings.volume_id.as_deref() {
            Some(id) if super::v2::is_volume_id(id) => v2.volume(id).await,
            _ => {
                let name = format!("{}-v2", settings.volume_name);
                match v2.volume_by_name(&name).await {
                    Ok(volume) => Ok(volume),
                    Err(error) if is_not_found(&error) => match v2.create_bucket(&name).await {
                        Ok(volume) => Ok(volume),
                        Err(error) if is_conflict(&error) => v2.volume_by_name(&name).await,
                        Err(error) => Err(error),
                    },
                    Err(error) => Err(error),
                }
            }
        }
        .map_err(ToolExecutionResult::tool_error)?;
        if !volume.is_independent_ready_bucket() {
            return Err(ToolExecutionResult::tool_error(
                "Daytona v2 recovery requires an independent ready bucket, not an imported legacy volume",
            ));
        }
        volume.info()
    } else if let Some(volume_id) = &settings.volume_id {
        client
            .get_volume(volume_id)
            .await
            .map_err(ToolExecutionResult::tool_error)?
    } else {
        match client.get_volume_by_name(&settings.volume_name).await {
            Ok(volume) => volume,
            Err(err) if is_not_found(&err) => {
                match client.create_volume(&settings.volume_name).await {
                    Ok(volume) => volume,
                    Err(create_err) if is_conflict(&create_err) => client
                        .get_volume_by_name(&settings.volume_name)
                        .await
                        .map_err(ToolExecutionResult::tool_error)?,
                    Err(create_err) => return Err(ToolExecutionResult::tool_error(create_err)),
                }
            }
            Err(err) => return Err(ToolExecutionResult::tool_error(err)),
        }
    };
    let volume = wait_for_volume_ready(client, volume).await?;

    Ok(DaytonaRecoveryBinding {
        volume_id: volume.id,
        volume_name: volume.name,
        mount_path: settings.mount_path,
        subpath: format!("sessions/{}", context.session_id()),
        retained_revisions: settings.retained_revisions,
        head_revision: None,
    })
}

/// Daytona answers 404 for a deleted sandbox only once it has finished going
/// away; until then GET returns it as `destroying` or `destroyed`, at times for
/// over a minute (EVE-1280). Either way its compute and disk are gone, so it is
/// lost, never paused or startable.
fn is_gone_state(state: &str) -> bool {
    state.eq_ignore_ascii_case("destroying") || state.eq_ignore_ascii_case("destroyed")
}

fn is_transition_state(state: &str) -> bool {
    matches!(state, "starting" | "stopping")
}

fn is_state_change_in_progress(err: &str) -> bool {
    err.contains("409 Conflict") && err.contains("state change in progress")
}

async fn wait_for_sandbox_state(
    client: &DaytonaClient,
    sandbox_id: &str,
    desired_state: &str,
) -> Result<SandboxInfo, ToolExecutionResult> {
    let mut last_state = None;

    for _ in 0..DAYTONA_STATE_POLL_ATTEMPTS {
        let info = client
            .get_sandbox(sandbox_id)
            .await
            .map_err(ToolExecutionResult::tool_error)?;
        if info.state == desired_state {
            return Ok(info);
        }
        last_state = Some(info.state);
        tokio::time::sleep(DAYTONA_STATE_POLL_INTERVAL).await;
    }

    Err(ToolExecutionResult::tool_error(format!(
        "Daytona sandbox did not reach '{desired_state}' state (last state: {})",
        last_state.unwrap_or_else(|| "unknown".to_string())
    )))
}

/// Start the sandbox and wait for it. `None` when it no longer exists, which
/// the caller answers by replacing it.
async fn ensure_sandbox_started(
    client: &DaytonaClient,
    sandbox_id: &str,
) -> Result<Option<SandboxInfo>, ToolExecutionResult> {
    let mut last_state = None;

    for _ in 0..DAYTONA_STATE_POLL_ATTEMPTS {
        let info = match client.get_sandbox(sandbox_id).await {
            Ok(info) if is_gone_state(&info.state) => return Ok(None),
            Ok(info) => info,
            Err(err) if is_not_found(&err) => return Ok(None),
            Err(err) => return Err(ToolExecutionResult::tool_error(err)),
        };
        last_state = Some(info.state.clone());

        if info.state == "started" {
            return Ok(Some(info));
        }
        if is_transition_state(&info.state) {
            tokio::time::sleep(DAYTONA_STATE_POLL_INTERVAL).await;
            continue;
        }

        match client.start_sandbox(sandbox_id).await {
            Ok(()) => {
                if let Err(err) = client.wait_for_ready(sandbox_id).await {
                    warn!(
                        sandbox_id = %sandbox_id,
                        error = %err.with_causes(),
                        "Daytona sandbox readiness check failed after start"
                    );
                }
            }
            Err(err) if is_state_change_in_progress(&err) => {}
            Err(err) => return Err(ToolExecutionResult::tool_error(err)),
        }

        tokio::time::sleep(DAYTONA_STATE_POLL_INTERVAL).await;
    }

    Err(ToolExecutionResult::tool_error(format!(
        "Daytona sandbox '{sandbox_id}' did not reach 'started' state (last state: {})",
        last_state.unwrap_or_else(|| "unknown".to_string())
    )))
}

async fn delete_sandbox_with_retry(
    client: &DaytonaClient,
    sandbox_id: &str,
) -> Result<(), ToolExecutionResult> {
    for _ in 0..DAYTONA_STATE_POLL_ATTEMPTS {
        match client.delete_sandbox(sandbox_id).await {
            Ok(()) => return Ok(()),
            Err(err) if is_not_found(&err) => return Ok(()),
            Err(err) if is_state_change_in_progress(&err) => {
                tokio::time::sleep(DAYTONA_STATE_POLL_INTERVAL).await;
            }
            Err(err) => return Err(ToolExecutionResult::tool_error(err)),
        }
    }

    Err(ToolExecutionResult::tool_error(format!(
        "Daytona sandbox delete remained in transition for sandbox {sandbox_id}"
    )))
}

fn requested_sandbox_name(
    context: &dyn SessionSandboxContext,
    config: &SessionSandboxConfig,
) -> String {
    config
        .provider_config
        .get("title")
        .and_then(|v| v.as_str())
        .filter(|v| !v.trim().is_empty())
        .map(ToString::to_string)
        .unwrap_or_else(|| format!("Session Sandbox {}", context.session_id()))
}

async fn sandbox_labels(
    context: &dyn SessionSandboxContext,
) -> serde_json::Map<String, serde_json::Value> {
    context.managed_resource_labels().await
}

async fn run_sandbox_maintenance_command(
    client: &DaytonaClient,
    sandbox_id: &str,
    command: &str,
    operation: &str,
) -> Result<(), ToolExecutionResult> {
    let result = client
        .exec(sandbox_id, command, None, Some(EXEC_TIMEOUT_MS), |_| {})
        .await
        .map_err(|err| {
            ToolExecutionResult::tool_error(format!(
                "Failed to {operation} in Daytona sandbox: {err}"
            ))
        })?;
    if result.exit_code == 0 {
        return Ok(());
    }

    let output = if result.stderr.trim().is_empty() {
        result.stdout.trim()
    } else {
        result.stderr.trim()
    };
    Err(ToolExecutionResult::tool_error(format!(
        "Failed to {operation} in Daytona sandbox (exit code {}): {output}",
        result.exit_code
    )))
}

async fn configured_create_body(
    context: &dyn SessionSandboxContext,
    config: &SessionSandboxConfig,
    recovery: Option<&DaytonaRecoveryBinding>,
) -> Result<super::api::management::types::CreateSandbox, ToolExecutionResult> {
    let mut create_body = create_body(&sandbox_labels(context).await, auto_stop_minutes(config)?);
    match desktop_display(config) {
        // Daytona's default image is the one that ships the desktop; its size
        // is fixed at create time.
        Some(display) => {
            // A builder can bake the desktop base. Keep its pinned snapshot
            // instead of silently replacing it with Daytona's default image.
            create_body.snapshot = config
                .provider_config
                .get("snapshot")
                .and_then(serde_json::Value::as_str)
                .map(str::to_string);
            create_body.env = [
                (
                    crate::daytona::computer::RESOLUTION_ENV.to_string(),
                    display.to_string(),
                ),
                (
                    "DISPLAY".to_string(),
                    crate::daytona::computer::DESKTOP_DISPLAY.to_string(),
                ),
            ]
            .into();
        }
        None => create_body.snapshot = Some(snapshot_name(config)?),
    }
    network::apply_to_create(&mut create_body, &network::egress_rules(context, config)?);
    if let Some(recovery) = recovery {
        create_body.volumes = vec![SandboxVolume {
            volume_id: Some(recovery.volume_id.clone()),
            mount_path: Some(recovery.mount_path.clone()),
            subpath: Some(recovery.subpath.clone()),
        }];
    }

    Ok(create_body)
}

async fn create_daytona_instance(
    client: &DaytonaClient,
    context: &dyn SessionSandboxContext,
    config: &SessionSandboxConfig,
    requested_name: &str,
    recovery: Option<DaytonaRecoveryBinding>,
    restore: bool,
) -> Result<SessionSandboxInstance, ToolExecutionResult> {
    let workspace_path = workspace_path(config);
    let create_body = configured_create_body(context, config, recovery.as_ref()).await?;
    let (sandbox_info, sandbox_name) =
        create_sandbox_with_unique_name(client, requested_name, create_body)
            .await
            .map_err(ToolExecutionResult::tool_error)?;
    let canonical_name = sandbox_name.canonical_name;

    let setup_result = async {
        if let Err(error) = client.wait_for_ready(&sandbox_info.id).await {
            if client.prefers_v2() {return Err(ToolExecutionResult::tool_error(error));}
            warn!(sandbox_id=%sandbox_info.id,error=%error.with_causes(),"Daytona sandbox readiness check failed");
        }
        if client.prefers_v2() {
            network::apply_to_running(
                client,
                &sandbox_info.id,
                &network::egress_rules(context, config)?,
            )
            .await?;
        }
        run_sandbox_maintenance_command(
            client,
            &sandbox_info.id,
            &format!("mkdir -p -- {}", shell_escape(&workspace_path)),
            "create the workspace directory",
        )
        .await?;
        if restore && let Some(recovery) = &recovery {
            restore_workspace(client, &sandbox_info.id, &workspace_path, recovery).await?;
        }
        start_configured_desktop(client, config, &sandbox_info.id).await?;
        Ok::<(), ToolExecutionResult>(())
    }
    .await;
    if let Err(err) = setup_result {
        if let Err(delete_err) = client.delete_sandbox(&sandbox_info.id).await {
            warn!(
                sandbox_id = %sandbox_info.id,
                error = %delete_err.with_causes(),
                "Failed to delete Daytona sandbox after setup failure"
            );
        }
        return Err(err);
    }

    let state = SandboxState {
        sandbox_id: sandbox_info.id.clone(),
        workspace_path: workspace_path.clone(),
        started_at: chrono::Utc::now().to_rfc3339(),
    };
    touch_sandbox_lease_with_credential(
        context,
        &state,
        Some(canonical_name.clone()),
        Some(config.credential.clone()),
    )
    .await?;

    let mut provider_state = match recovery {
        Some(recovery) => json!({"recovery":recovery}),
        None => json!({}),
    };
    if client.prefers_v2() && super::v2::is_sandbox_id(&sandbox_info.id) {
        provider_state["api_version"] = json!("v2");
    }
    Ok(SessionSandboxInstance {
        external_id: sandbox_info.id,
        display_name: Some(canonical_name),
        workspace_path: Some(workspace_path),
        provider_state,
        metadata: json!({
            "remote_state": sandbox_info.state,
            "recovered": restore,
        }),
    })
}

#[async_trait::async_trait]
impl SessionSandboxProvider for DaytonaSessionSandboxProvider {
    fn id(&self) -> &str {
        "daytona"
    }

    async fn list_owned(
        &self,
        token: &str,
        labels: &std::collections::BTreeMap<String, String>,
    ) -> Result<Vec<OwnedSandbox>, SandboxAdminError> {
        owned::list_owned(&DaytonaClient::new(token.to_string()), labels).await
    }

    async fn stop_by_id(&self, token: &str, external_id: &str) -> Result<(), SandboxAdminError> {
        owned::stop(&DaytonaClient::new(token.to_string()), external_id).await
    }

    async fn describe_by_id(
        &self,
        token: &str,
        external_id: &str,
    ) -> Result<ProviderSandboxView, SandboxAdminError> {
        owned::describe(&DaytonaClient::new(token.to_string()), external_id).await
    }

    async fn delete_by_id(&self, token: &str, external_id: &str) -> Result<(), SandboxAdminError> {
        owned::delete(&DaytonaClient::new(token.to_string()), external_id).await
    }

    async fn create(
        &self,
        context: &dyn SessionSandboxContext,
        config: &SessionSandboxConfig,
    ) -> Result<SessionSandboxInstance, ToolExecutionResult> {
        let api_key = get_managed_api_key(context, &config.credential).await?;
        let client = build_client(api_key, config);
        let workspace_path = workspace_path(config);
        let recovery = match recovery_settings(config, &workspace_path)? {
            Some(settings) => Some(resolve_recovery_binding(&client, context, settings).await?),
            None => None,
        };
        create_daytona_instance(
            &client,
            context,
            config,
            &requested_sandbox_name(context, config),
            recovery,
            false,
        )
        .await
    }

    /// Daytona forks VM sandboxes (a `daytona-vm-*` or custom `LINUX_VM`
    /// snapshot), memory and processes included. A container sandbox answers
    /// 422, which means "start fresh".
    ///
    /// Decision: a source with a recovery volume is not forked. The copy would
    /// mount the same volume subpath, and its checkpoints would overwrite the
    /// source's recovery history.
    async fn fork(
        &self,
        context: &dyn SessionSandboxContext,
        config: &SessionSandboxConfig,
        source: &SessionSandboxInstance,
    ) -> Result<Option<SessionSandboxInstance>, ToolExecutionResult> {
        sandbox_fork::fork(context, config, source).await
    }

    async fn resume(
        &self,
        context: &dyn SessionSandboxContext,
        config: &SessionSandboxConfig,
        instance: &SessionSandboxInstance,
    ) -> Result<SessionSandboxInstance, ToolExecutionResult> {
        let api_key = get_managed_api_key(context, &config.credential).await?;
        let client = build_client(api_key, config);
        let recovery = recovery_binding(&context.session_id(), instance)?;
        if client.prefers_v2()
            && !super::v2::is_sandbox_id(&instance.external_id)
            && let Some(binding) = recovery.as_ref()
            && binding.head_revision.is_some()
        {
            let legacy = client.get_sandbox(&instance.external_id).await;
            match legacy {
                Ok(info)
                    if matches!(
                        info.state.as_str(),
                        "stopped" | "archived" | "destroyed" | "destroying"
                    ) =>
                {
                    return migration::migrate_recovery(
                        &client, context, config, instance, binding,
                    )
                    .await;
                }
                Err(error) if is_not_found(&error) || error.contains("410 Gone") => {
                    return migration::migrate_recovery(
                        &client, context, config, instance, binding,
                    )
                    .await;
                }
                Err(error) => return Err(ToolExecutionResult::tool_error(error)),
                _ => {} // still active or transitioning; keep v0 custody
            }
        }
        if client.prefers_v2()
            && !super::v2::is_sandbox_id(&instance.external_id)
            && recovery.is_none()
        {
            let legacy = client.get_sandbox(&instance.external_id).await;
            let missing = match &legacy {
                Ok(info) => is_gone_state(&info.state),
                Err(error) if is_not_found(error) => true,
                Err(error) => return Err(ToolExecutionResult::tool_error(error.clone())),
            };
            let archived = legacy.as_ref().is_ok_and(|info| info.state == "archived");
            if missing || archived {
                if let Some(migrated) =
                    migration::migrate_archived_instance(&client, context, config, instance).await?
                {
                    return Ok(migrated);
                }
                if missing {
                    return Err(ToolExecutionResult::tool_error(
                        "Legacy Daytona sandbox has no importable backup; refusing to replace it with an empty v2 workspace",
                    ));
                }
            }
        }
        // Daytona deletes a stopped sandbox on its own (`autoDeleteInterval`),
        // so a session that comes back later finds nothing to start. Replace
        // it either way: with its workspace when a recovery volume holds one,
        // empty otherwise, and the host seeds and initializes it again.
        let Some(info) = ensure_sandbox_started(&client, &instance.external_id).await? else {
            let replacement_name = instance
                .display_name
                .clone()
                .unwrap_or_else(|| requested_sandbox_name(context, config));
            let restore = recovery.is_some();
            let mut replacement = create_daytona_instance(
                &client,
                context,
                config,
                &replacement_name,
                recovery,
                restore,
            )
            .await?;
            replacement.metadata["replaced"] = json!(instance.external_id);
            if let Err(release_err) = release_sandbox_lease(context, &instance.external_id).await {
                warn!(
                    sandbox_id = %instance.external_id,
                    error = %release_err.with_causes(),
                    "Failed to release lease for lost Daytona sandbox"
                );
            }
            return Ok(replacement);
        };
        start_configured_desktop(&client, config, &instance.external_id).await?;
        network::apply_to_running(
            &client,
            &instance.external_id,
            &network::egress_rules(context, config)?,
        )
        .await?;

        let workspace_path = instance
            .workspace_path
            .clone()
            .unwrap_or_else(|| workspace_path(config));
        let state = SandboxState {
            sandbox_id: instance.external_id.clone(),
            workspace_path: workspace_path.clone(),
            started_at: chrono::Utc::now().to_rfc3339(),
        };
        touch_sandbox_lease_with_credential(
            context,
            &state,
            instance.display_name.clone(),
            Some(config.credential.clone()),
        )
        .await?;

        Ok(SessionSandboxInstance {
            external_id: instance.external_id.clone(),
            display_name: instance.display_name.clone().or(info.name.clone()),
            workspace_path: Some(workspace_path),
            provider_state: instance.provider_state.clone(),
            metadata: json!({ "remote_state": "started" }),
        })
    }

    async fn open_desktop(
        &self,
        context: &dyn SessionSandboxContext,
        config: &SessionSandboxConfig,
        instance: &SessionSandboxInstance,
        display: DisplaySize,
    ) -> Result<Box<dyn ComputerSession>, ToolExecutionResult> {
        if desktop_display(config).is_none() {
            return Err(ToolExecutionResult::tool_error(
                "this Daytona sandbox was created without a desktop",
            ));
        }
        let api_key = get_managed_api_key(context, &config.credential).await?;
        let session = crate::daytona::computer::DaytonaDesktopSession::start(
            build_client(api_key.clone(), config),
            instance.external_id.clone(),
            display,
        )
        .await
        .map_err(ToolExecutionResult::tool_error)?;
        // A recording that fails to start must not cost the agent its desktop.
        if config.desktop_recording()
            && let Err(error) = crate::daytona::recording::ensure_started(
                &build_client(api_key, config),
                &instance.external_id,
            )
            .await
        {
            warn!(sandbox_id = %instance.external_id, error = %error.with_causes(), "Daytona desktop recording did not start");
        }
        Ok(Box::new(session))
    }

    async fn collect_desktop_recordings(
        &self,
        context: &dyn SessionSandboxContext,
        config: &SessionSandboxConfig,
        instance: &SessionSandboxInstance,
    ) -> Result<Vec<DesktopRecording>, ToolExecutionResult> {
        if desktop_display(config).is_none() {
            return Ok(Vec::new());
        }
        let api_key = get_managed_api_key(context, &config.credential).await?;
        crate::daytona::recording::collect(
            std::sync::Arc::new(build_client(api_key, config)),
            &instance.external_id,
        )
        .await
        .map_err(ToolExecutionResult::tool_error)
    }

    async fn pause(
        &self,
        context: &dyn SessionSandboxContext,
        config: &SessionSandboxConfig,
        instance: &SessionSandboxInstance,
    ) -> Result<SessionSandboxInstance, ToolExecutionResult> {
        let api_key = get_managed_api_key(context, &config.credential).await?;
        let client = build_client(api_key, config);
        match client.stop_sandbox(&instance.external_id).await {
            Ok(()) => {}
            Err(err) if is_not_found(&err) => {
                return Ok(SessionSandboxInstance {
                    metadata: json!({
                        "remote_state": "lost",
                        "recoverable": recovery_binding(&context.session_id(), instance)?.is_some(),
                    }),
                    ..instance.clone()
                });
            }
            // Managed sandboxes carry Daytona's own autoStopInterval, so Daytona has
            // often stopped or archived the sandbox before our idle pause fires and
            // rejects the stop (400 "not in a stoppable state", or 409 mid-transition).
            // Reconcile against the live state so the pause converges instead of
            // failing on every idle sweep (Sentry EVERRUNS-2M).
            Err(err) => {
                let current = client
                    .get_sandbox(&instance.external_id)
                    .await
                    .map_err(|_| ToolExecutionResult::tool_error(err.clone()))?;
                match current.state.as_str() {
                    "stopped" | "archived" => {
                        return Ok(SessionSandboxInstance {
                            metadata: json!({ "remote_state": current.state }),
                            ..instance.clone()
                        });
                    }
                    "stopping" => {}
                    _ => return Err(ToolExecutionResult::tool_error(err)),
                }
            }
        }
        let info = wait_for_sandbox_state(&client, &instance.external_id, "stopped").await?;

        Ok(SessionSandboxInstance {
            metadata: json!({ "remote_state": info.state }),
            ..instance.clone()
        })
    }

    async fn delete(
        &self,
        context: &dyn SessionSandboxContext,
        config: &SessionSandboxConfig,
        instance: &SessionSandboxInstance,
    ) -> Result<(), ToolExecutionResult> {
        let api_key = get_managed_api_key(context, &config.credential).await?;
        let client = build_client(api_key, config);
        let recovery = recovery_binding(&context.session_id(), instance)?;
        let delete_instance = if let Some(recovery) = &recovery {
            if ensure_sandbox_started(&client, &instance.external_id)
                .await?
                .is_some()
            {
                instance.clone()
            } else {
                let replacement_name = instance
                    .display_name
                    .clone()
                    .unwrap_or_else(|| requested_sandbox_name(context, config));
                create_daytona_instance(
                    &client,
                    context,
                    config,
                    &replacement_name,
                    Some(recovery.clone()),
                    false,
                )
                .await?
            }
        } else {
            instance.clone()
        };

        if let Some(recovery) = &recovery {
            clear_recovery_storage(&client, &delete_instance.external_id, recovery).await?;
        }
        delete_sandbox_with_retry(&client, &delete_instance.external_id).await?;
        release_sandbox_lease(context, &delete_instance.external_id).await?;
        if delete_instance.external_id != instance.external_id {
            release_sandbox_lease(context, &instance.external_id).await?;
        }
        Ok(())
    }

    async fn exec(
        &self,
        context: &dyn SessionSandboxContext,
        config: &SessionSandboxConfig,
        instance: &SessionSandboxInstance,
        request: &SessionSandboxExecRequest,
    ) -> Result<SessionSandboxExecResponse, ToolExecutionResult> {
        let api_key = get_managed_api_key(context, &config.credential).await?;
        let client = build_client(api_key, config);
        let workspace_path = instance
            .workspace_path
            .clone()
            .unwrap_or_else(|| workspace_path(config));
        let lease_state = SandboxState {
            sandbox_id: instance.external_id.clone(),
            workspace_path,
            started_at: chrono::Utc::now().to_rfc3339(),
        };

        let heartbeat_ctx = context.clone_context();
        let heartbeat_state = lease_state.clone();
        let display_name = instance.display_name.clone();
        let heartbeat_credential = config.credential.clone();
        // Dropped with this call, however it ends: a cancelled exec must not
        // leave a task renewing the lease forever.
        let mut heartbeat = tokio::task::JoinSet::new();
        heartbeat.spawn(async move {
            loop {
                if let Err(err) = touch_sandbox_lease_with_credential(
                    heartbeat_ctx.as_ref(),
                    &heartbeat_state,
                    display_name.clone(),
                    Some(heartbeat_credential.clone()),
                )
                .await
                {
                    warn!(error = %err.with_causes(), "Daytona session sandbox heartbeat failed");
                }
                tokio::time::sleep(LEASE_HEARTBEAT_INTERVAL).await;
            }
        });

        debug!(
            sandbox_id = %instance.external_id,
            command = %request.command,
            "Executing in session-managed Daytona sandbox"
        );
        let result = client
            .exec(
                &instance.external_id,
                &request.command,
                request.cwd.as_deref(),
                Some(request.timeout_ms.unwrap_or(EXEC_TIMEOUT_MS)),
                |_| {},
            )
            .await;
        drop(heartbeat);

        let result = result.map_err(ToolExecutionResult::tool_error)?;
        touch_sandbox_lease_with_credential(
            context,
            &lease_state,
            instance.display_name.clone(),
            Some(config.credential.clone()),
        )
        .await?;

        let payload = ExecToolResultPayload::new(
            &result.stdout,
            &result.stderr,
            result.exit_code,
            &request.output_mode,
        );

        Ok(SessionSandboxExecResponse {
            exit_code: payload.exit_code,
            stdout: payload.stdout,
            stderr: payload.stderr,
            success: payload.success,
            truncated: payload.truncated,
            total_lines: payload.total_lines,
            raw_output: Some(payload.raw_output),
            hint: exit_code_hint(payload.exit_code).map(ToString::to_string),
        })
    }

    async fn read_file(
        &self,
        context: &dyn SessionSandboxContext,
        config: &SessionSandboxConfig,
        instance: &SessionSandboxInstance,
        path: &str,
    ) -> Result<SessionSandboxReadFileResponse, ToolExecutionResult> {
        let api_key = get_managed_api_key(context, &config.credential).await?;
        let client = build_client(api_key, config);
        let remote_path = client.file_path(
            &instance.external_id,
            instance
                .workspace_path
                .as_deref()
                .unwrap_or("/home/daytona"),
            path,
        );
        let bytes = client
            .file_download(&instance.external_id, &remote_path)
            .await
            .map_err(ToolExecutionResult::tool_error)?;

        let lease_state = SandboxState {
            sandbox_id: instance.external_id.clone(),
            workspace_path: instance
                .workspace_path
                .clone()
                .unwrap_or_else(|| workspace_path(config)),
            started_at: chrono::Utc::now().to_rfc3339(),
        };
        touch_sandbox_lease_with_credential(
            context,
            &lease_state,
            instance.display_name.clone(),
            Some(config.credential.clone()),
        )
        .await?;

        let (content, encoding) = everruns_contracts::runtime::SessionFile::encode_content(&bytes);
        Ok(SessionSandboxReadFileResponse {
            path: path.to_string(),
            content,
            encoding: encoding.to_string(),
        })
    }

    async fn write_file(
        &self,
        context: &dyn SessionSandboxContext,
        config: &SessionSandboxConfig,
        instance: &SessionSandboxInstance,
        path: &str,
        content: &[u8],
    ) -> Result<SessionSandboxWriteFileResponse, ToolExecutionResult> {
        let api_key = get_managed_api_key(context, &config.credential).await?;
        let client = build_client(api_key, config);
        let remote_path = client.file_path(
            &instance.external_id,
            instance
                .workspace_path
                .as_deref()
                .unwrap_or("/home/daytona"),
            path,
        );
        client
            .file_upload(&instance.external_id, &remote_path, content)
            .await
            .map_err(ToolExecutionResult::tool_error)?;

        let workspace_path = instance
            .workspace_path
            .clone()
            .unwrap_or_else(|| workspace_path(config));
        let lease_state = SandboxState {
            sandbox_id: instance.external_id.clone(),
            workspace_path,
            started_at: chrono::Utc::now().to_rfc3339(),
        };
        touch_sandbox_lease_with_credential(
            context,
            &lease_state,
            instance.display_name.clone(),
            Some(config.credential.clone()),
        )
        .await?;

        Ok(SessionSandboxWriteFileResponse {
            path: path.to_string(),
            bytes_written: content.len(),
        })
    }

    async fn checkpoint(
        &self,
        context: &dyn SessionSandboxContext,
        config: &SessionSandboxConfig,
        instance: &SessionSandboxInstance,
    ) -> Result<SessionSandboxInstance, ToolExecutionResult> {
        let Some(mut recovery) = recovery_binding(&context.session_id(), instance)? else {
            return Ok(instance.clone());
        };
        let api_key = get_managed_api_key(context, &config.credential).await?;
        let client = build_client(api_key, config);
        let workspace_path = instance
            .workspace_path
            .clone()
            .unwrap_or_else(|| workspace_path(config));

        let revision = match checkpoint_workspace(
            &client,
            &instance.external_id,
            &workspace_path,
            &recovery,
        )
        .await
        {
            Ok(revision) => revision,
            Err(checkpoint_err) => {
                if let Err(restore_err) =
                    restore_workspace(&client, &instance.external_id, &workspace_path, &recovery)
                        .await
                {
                    return Err(ToolExecutionResult::tool_error(format!(
                        "Daytona workspace checkpoint failed ({checkpoint_err:?}) and rollback failed ({restore_err:?})"
                    )));
                }
                return Err(checkpoint_err);
            }
        };

        recovery.head_revision = Some(revision.clone());
        let mut checkpointed = instance.clone();
        checkpointed.provider_state["recovery"] =
            serde_json::to_value(&recovery).map_err(|err| {
                ToolExecutionResult::internal_error_msg(format!(
                    "Failed to persist Daytona recovery binding: {err}"
                ))
            })?;
        checkpointed.metadata["checkpoint_revision"] = json!(revision);
        Ok(checkpointed)
    }

    async fn rewind_checkpoint(
        &self,
        context: &dyn SessionSandboxContext,
        _config: &SessionSandboxConfig,
        instance: &SessionSandboxInstance,
        revision: Option<&str>,
    ) -> Result<SessionSandboxInstance, ToolExecutionResult> {
        let Some(mut recovery) = recovery_binding(&context.session_id(), instance)? else {
            return Ok(instance.clone());
        };
        if recovery.head_revision.as_deref() == revision {
            return Ok(instance.clone());
        }
        // Rewrites the pointer only. The rejected revision's archive stays on
        // the volume until checkpoint retention or the unattached-checkpoint
        // collector drops it, so a mistaken rollback is still recoverable and a
        // failure here cannot destroy bytes.
        if let Some(revision) = revision
            && !is_valid_revision(revision)
        {
            return Err(ToolExecutionResult::internal_error_msg(format!(
                "Refusing to rewind Daytona recovery to malformed revision '{revision}'"
            )));
        }
        recovery.head_revision = revision.map(str::to_string);

        let mut rewound = instance.clone();
        rewound.provider_state["recovery"] = serde_json::to_value(&recovery).map_err(|err| {
            ToolExecutionResult::internal_error_msg(format!(
                "Failed to persist Daytona recovery binding: {err}"
            ))
        })?;
        Ok(rewound)
    }

    async fn status(
        &self,
        context: &dyn SessionSandboxContext,
        config: &SessionSandboxConfig,
        state: &SessionSandboxState,
    ) -> Result<SessionSandboxStatusResponse, ToolExecutionResult> {
        let api_key = get_managed_api_key(context, &config.credential).await?;
        let client = build_client(api_key, config);
        let info = match client.get_sandbox(&state.instance.external_id).await {
            Ok(info) if !is_gone_state(&info.state) => info,
            Ok(_) => return lost_status(&client, context, state).await,
            Err(err) if is_not_found(&err) => return lost_status(&client, context, state).await,
            Err(err) => return Err(ToolExecutionResult::tool_error(err)),
        };

        Ok(SessionSandboxStatusResponse {
            provider: state.provider.clone(),
            session_status: match info.state.as_str() {
                "started" => SessionSandboxStatus::Running,
                _ => SessionSandboxStatus::Paused,
            },
            external_id: state.instance.external_id.clone(),
            display_name: state.instance.display_name.clone().or(info.name.clone()),
            workspace_path: state.instance.workspace_path.clone(),
            metadata: json!({
                "remote_state": info.state,
            }),
        })
    }
}

async fn lost_status(
    client: &DaytonaClient,
    context: &dyn SessionSandboxContext,
    state: &SessionSandboxState,
) -> Result<SessionSandboxStatusResponse, ToolExecutionResult> {
    // A binding alone (or an empty volume) cannot restore workspace data.
    // Verify the volume without starting compute; unreadable recovery stays
    // unknown rather than hiding a real loss behind a historical checkpoint.
    let recoverable = match recovery_binding(&context.session_id(), &state.instance) {
        Ok(Some(binding)) if binding.head_revision.is_some() => {
            let volume = if client.prefers_v2() && !super::v2::is_volume_id(&binding.volume_id) {
                match client.v2() {
                    Ok(v2) => v2
                        .imported_volume(&binding.volume_id)
                        .await
                        .map(|volume| volume.info()),
                    Err(error) => Err(error),
                }
            } else {
                client.get_volume(&binding.volume_id).await
            };
            match volume {
                Ok(volume) => Some(volume.state == "ready"),
                Err(err) if is_not_found(&err) => Some(false),
                Err(_) => None,
            }
        }
        Ok(_) => Some(false),
        Err(_) => None,
    };
    Ok(SessionSandboxStatusResponse {
        provider: state.provider.clone(),
        session_status: SessionSandboxStatus::Lost,
        external_id: state.instance.external_id.clone(),
        display_name: state.instance.display_name.clone(),
        workspace_path: state.instance.workspace_path.clone(),
        metadata: json!({
            "remote_state": "lost",
            "recoverable": recoverable,
        }),
    })
}

fn build_client(api_key: String, config: &SessionSandboxConfig) -> DaytonaClient {
    let api_base = config
        .provider_config
        .get("api_base")
        .and_then(|v| v.as_str())
        .filter(|v| !v.trim().is_empty())
        .map(ToString::to_string);
    let toolbox_base = config
        .provider_config
        .get("toolbox_base")
        .and_then(|v| v.as_str())
        .filter(|v| !v.trim().is_empty())
        .map(ToString::to_string);

    match (api_base, toolbox_base) {
        (Some(api_base), Some(toolbox_base)) => {
            DaytonaClient::with_base_urls(api_key, api_base, toolbox_base)
        }
        _ => DaytonaClient::new(api_key),
    }
}

fn workspace_path(config: &SessionSandboxConfig) -> String {
    config
        .provider_config
        .get("workspace_path")
        .and_then(|v| v.as_str())
        .filter(|v| !v.trim().is_empty())
        .unwrap_or(DAYTONA_WORKSPACE_PATH)
        .to_string()
}

/// Minutes past Everruns' own idle pause before Daytona's idle stop acts.
const AUTO_STOP_BACKSTOP_MINUTES: u64 = 15;

/// Daytona's own idle stop for a managed sandbox.
///
/// Decision (2026-12-03, owner): Everruns stops idle sandboxes itself (idle
/// timer, then the idle sweep) and Daytona's idle stop is only the last
/// resort, set `AUTO_STOP_BACKSTOP_MINUTES` past the pinned idle limit. With a
/// fixed 5 minutes Daytona stopped nearly every sandbox before Everruns'
/// pause, so Everruns never recorded the stop and metered the box as running.
/// An explicit `auto_stop_minutes` in the template still wins.
fn auto_stop_minutes(config: &SessionSandboxConfig) -> Result<u64, ToolExecutionResult> {
    let Some(value) = config
        .provider_config
        .get("auto_stop_minutes")
        .and_then(|v| v.as_u64())
    else {
        return Ok(config.idle_pause_after_seconds.div_ceil(60) + AUTO_STOP_BACKSTOP_MINUTES);
    };
    if (1..=60).contains(&value) {
        Ok(value)
    } else {
        Err(ToolExecutionResult::tool_error(
            "session_sandbox Daytona auto_stop_minutes must be between 1 and 60",
        ))
    }
}

/// The display size of a sandbox created with a desktop, from
/// `provider_config.desktop`.
/// Bring up the desktop of a sandbox created with one as soon as the sandbox
/// runs, not on the first `computer` action: a browser the agent starts from
/// the shell needs the X server already there, or it exits with no display.
async fn start_configured_desktop(
    client: &DaytonaClient,
    config: &SessionSandboxConfig,
    sandbox_id: &str,
) -> Result<(), ToolExecutionResult> {
    if desktop_display(config).is_none() {
        return Ok(());
    }
    crate::daytona::computer::start_desktop(client, sandbox_id)
        .await
        .map(|_| ())
        .map_err(ToolExecutionResult::tool_error)
}

fn desktop_display(config: &SessionSandboxConfig) -> Option<DisplaySize> {
    config
        .desktop()
        .map(|settings| ComputerUseConfig::from_value_or_default(&settings).display())
}

fn snapshot_name(config: &SessionSandboxConfig) -> Result<String, ToolExecutionResult> {
    if let Some(snapshot) = config
        .provider_config
        .get("snapshot")
        .and_then(|v| v.as_str())
        .filter(|v| !v.trim().is_empty())
    {
        return Ok(snapshot.to_string());
    }

    let size = config
        .provider_config
        .get("size")
        .and_then(|v| v.as_str())
        .unwrap_or("small");
    match size {
        "small" => Ok("daytona-small".to_string()),
        "medium" => Ok("daytona-medium".to_string()),
        "large" => Ok("daytona-large".to_string()),
        _ => Err(ToolExecutionResult::tool_error(
            "session_sandbox Daytona size must be one of: small, medium, large",
        )),
    }
}

fn exit_code_hint(exit_code: i32) -> Option<&'static str> {
    match exit_code {
        0 => None,
        137 => {
            Some("Process was killed (SIGKILL). This often means the process ran out of memory.")
        }
        139 => Some("Process crashed with a segmentation fault (SIGSEGV)."),
        141 => Some("Broken pipe (SIGPIPE). A downstream command closed the pipe early."),
        143 => Some("Process was terminated (SIGTERM)."),
        126 => Some("Command found but not executable. Check file permissions."),
        127 => Some("Command not found. Check that the tool is installed and in PATH."),
        _ if exit_code > 128 && exit_code <= 192 => Some("Process was killed by a signal."),
        _ => None,
    }
}

fn shell_escape(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

#[cfg(test)]
#[path = "session_sandbox_provider_tests.rs"]
mod tests;
