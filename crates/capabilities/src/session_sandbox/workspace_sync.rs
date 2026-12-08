//! A host that pushes the session's files into a disposable sandbox.
//!
//! By default the sandbox becomes the source of truth once seeded, and a
//! provider checkpoint archives it after each mutating call. A host that
//! installs [`SandboxWorkspaceSyncExt`] treats the sandbox's disk as
//! disposable instead (data plane v2, "session files and disposable
//! machines"): session files flow one way, workspace -> sandbox, before a
//! sandbox call. Nothing the sandbox writes is copied back automatically;
//! the agent keeps a file with `keep_file` (or sends it), which uploads that
//! one file under a hard byte cap. A lost sandbox is replaced, the session
//! files are pushed again, and the agent is told what was kept and what is
//! gone. Provider checkpoints are not taken.
//!
//! Decision (owner, 2026-12-07): never copy sandbox files automatically. The
//! bulk pull after every mutating call was the v2 executor OOM cause, and a
//! restore from a synced subset misled agents about what survived.

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::json;

use everruns_core::tool_context::ToolContext;
use everruns_core::tools::ToolExecutionResult;

use super::{
    SessionSandboxConfig, SessionSandboxProvider, SessionSandboxState, now_rfc3339,
    save_session_sandbox_state, workspace_seed,
};

#[async_trait]
pub trait SandboxWorkspaceSync: Send + Sync {
    /// Before a new sandbox is created for the session: a chance to remove
    /// one an earlier attempt created but never recorded.
    async fn before_create(
        &self,
        _context: &ToolContext,
        _provider: &dyn SessionSandboxProvider,
        _config: &SessionSandboxConfig,
    ) -> Result<(), ToolExecutionResult> {
        Ok(())
    }

    /// Write the session's files into the sandbox. `fresh`: the sandbox was
    /// just created or replaced, and holds nothing of the session yet. Never
    /// deletes a file the sandbox created itself.
    async fn push(
        &self,
        context: &ToolContext,
        provider: &dyn SessionSandboxProvider,
        config: &SessionSandboxConfig,
        state: &mut SessionSandboxState,
        fresh: bool,
    ) -> Result<(), ToolExecutionResult>;
}

/// Installs a [`SandboxWorkspaceSync`] on a tool context.
#[derive(Clone)]
pub struct SandboxWorkspaceSyncExt(pub Arc<dyn SandboxWorkspaceSync>);

pub(super) fn installed(context: &ToolContext) -> Option<Arc<dyn SandboxWorkspaceSync>> {
    context
        .extensions
        .get::<SandboxWorkspaceSyncExt>()
        .map(|ext| ext.0.clone())
}

/// The workspace into the sandbox: synced when the host syncs, else the
/// one-time seed of a new sandbox.
pub(super) async fn seed_or_push(
    context: &ToolContext,
    provider: &dyn SessionSandboxProvider,
    config: &SessionSandboxConfig,
    state: &mut SessionSandboxState,
) -> Result<(), ToolExecutionResult> {
    let Some(sync) = installed(context) else {
        return workspace_seed::seed_if_pending(context, provider, config, state).await;
    };
    let fresh = workspace_seed::is_pending(&state.instance);
    sync.push(context, provider, config, state, fresh).await?;
    if fresh {
        state.instance.metadata[workspace_seed::STATE_KEY] = json!(workspace_seed::COMPLETE);
        state.updated_at = now_rfc3339();
        save_session_sandbox_state(context, state).await?;
    }
    Ok(())
}
