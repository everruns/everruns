//! Making a session's managed sandbox ready, within a limit.

use super::*;

/// How long making a session's sandbox ready may take, without its init
/// commands.
///
/// Decision: the start holds the session's lifecycle lock, so one provider
/// call that never returns would block every later sandbox call of the
/// session too. Providers bound their own requests; this is the backstop for
/// the one that does not, set well above a slow image pull.
const START_LIMIT: std::time::Duration = std::time::Duration::from_secs(20 * 60);
/// What each configured init command adds to [`START_LIMIT`].
const INIT_COMMAND_ALLOWANCE: std::time::Duration = std::time::Duration::from_secs(10 * 60);

/// Start the managed sandbox when absent and resume it when paused.
pub async fn ensure_session_sandbox_running(
    context: &ToolContext,
    config: &SessionSandboxConfig,
) -> Result<SessionSandboxState, ToolExecutionResult> {
    // Models may issue file and shell calls in parallel. Serialize lifecycle
    // reconciliation per session so physical loss creates one replacement,
    // not one replacement per concurrent tool call.
    let lifecycle_lock = sandbox_recovery::lifecycle_lock(context.session_id);
    let _lifecycle_guard = lifecycle_lock.lock().await;
    let limit = START_LIMIT + INIT_COMMAND_ALLOWANCE * config.init.commands.len() as u32;
    match tokio::time::timeout(limit, start_or_resume(context, config)).await {
        Ok(result) => result,
        Err(_) => Err(ToolExecutionResult::tool_error(format!(
            "The sandbox was not ready after {} minutes, so starting it was given up. \
             The next sandbox call tries again.",
            limit.as_secs() / 60
        ))),
    }
}

async fn start_or_resume(
    context: &ToolContext,
    config: &SessionSandboxConfig,
) -> Result<SessionSandboxState, ToolExecutionResult> {
    let Some(provider) = create_session_sandbox_provider(&config.provider) else {
        return Err(ToolExecutionResult::tool_error(format!(
            "Session sandbox provider '{}' is not registered",
            config.provider
        )));
    };

    match load_state_for_provider(context, &config.provider).await? {
        Some(existing) => {
            if existing.provider != config.provider {
                return Err(ToolExecutionResult::tool_error(format!(
                    "Session sandbox provider mismatch: state has '{}', config requests '{}'",
                    existing.provider, config.provider
                )));
            }

            let mut state = existing;

            // Before anything reads the recovery pointer: a checkpoint attached
            // by a tool call that never settled must not be what this session
            // resumes onto (EVE-870). A syncing host has no checkpoints.
            if workspace_sync::installed(context).is_none() {
                reconcile_session_sandbox_checkpoint(
                    context,
                    provider.as_ref(),
                    config,
                    &mut state,
                )
                .await?;
            }
            sandbox_recovery::resume_if_needed(context, provider.as_ref(), config, &mut state)
                .await?;
            workspace_sync::seed_or_push(context, provider.as_ref(), config, &mut state).await?;
            run_session_sandbox_init_if_needed(context, provider.as_ref(), config, &mut state)
                .await?;
            Ok(state)
        }
        None => {
            if let Some(sync) = workspace_sync::installed(context) {
                sync.before_create(context, provider.as_ref(), config)
                    .await?;
            }
            // A session forked or spawned with `sandbox: "fork"` starts from a
            // copy of its source's machine. The copy already holds the files
            // and the finished init, so it skips both; anything that cannot be
            // copied falls back to the ordinary fresh sandbox.
            let (instance, init_completed_at) =
                match sandbox_fork::fork_from_source(context, provider.as_ref(), config).await {
                    Some(forked) => forked,
                    None => {
                        let mut instance = provider.create(context, config).await?;
                        workspace_seed::mark_pending(&mut instance);
                        (instance, None)
                    }
                };
            let mut state = SessionSandboxState {
                sandbox: None,
                provider: config.provider.clone(),
                status: SessionSandboxStatus::Running,
                instance,
                init_completed_at,
                last_init_error: None,
                created_at: now_rfc3339(),
                updated_at: now_rfc3339(),
            };
            save_session_sandbox_state(context, &mut state).await?;
            workspace_sync::seed_or_push(context, provider.as_ref(), config, &mut state).await?;
            run_session_sandbox_init_if_needed(context, provider.as_ref(), config, &mut state)
                .await?;
            Ok(state)
        }
    }
}
