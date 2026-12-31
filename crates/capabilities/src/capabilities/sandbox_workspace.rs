//! [`SandboxWorkspace`] over the session's managed sandbox, so integration
//! tools can run a command that needs a credential without the credential
//! entering the command text, the workspace, or a checkpoint.
//!
//! Decision: the secret travels through the provider's file upload into a
//! fresh owner-only file under `/tmp` (outside the checkpointed workspace),
//! the command reads it through `$EVR_SECRET_FILE`, and a shell `trap`
//! removes it when the command exits. The checkpoint runs only after that
//! exec returned, so it never sees the file. THREAT[TM-GITHUB-007].
//! This is cleanup, not isolation from concurrent same-identity sandbox code;
//! credential scope admission belongs to the integration before this boundary.

use everruns_contracts::error_causes::WithCauses as _;
use std::sync::Arc;

use async_trait::async_trait;
use everruns_contracts::CapabilityRef;
use everruns_contracts::runtime::sandbox_workspace::{
    CodeRoot, SECRET_FILE_ENV, SandboxWorkspace, SandboxWorkspaceExt,
};
use everruns_core::tool_context::{ToolContext, ToolContextExtensions};
use everruns_core::tools::ToolExecutionResult;

use super::environment_tools::{
    canonicalize_output, repos_root, resolve_workspace_path, shell_escape, translate_command,
    workspace_root,
};
use super::session_sandbox::provider_for_config;
use crate::session_sandbox::{
    SESSION_SANDBOX_CAPABILITY_ID, SessionSandboxConfig, SessionSandboxExecRequest,
    SessionSandboxExecResponse, checkpoint_session_sandbox, ensure_session_sandbox_running,
    session_sandbox_config_from_capabilities,
};

const REDACTED: &str = "[redacted]";

/// The session's managed sandbox, bound to its capability config.
pub struct ManagedSandboxWorkspace {
    config: SessionSandboxConfig,
}

impl ManagedSandboxWorkspace {
    pub fn new(config: SessionSandboxConfig) -> Self {
        Self { config }
    }
}

/// Install the sandbox workspace when the session has a managed sandbox.
pub fn install_sandbox_workspace(
    extensions: &mut ToolContextExtensions,
    resolved_capabilities: &[CapabilityRef],
) {
    if !resolved_capabilities
        .iter()
        .any(|capability| capability.capability_id() == SESSION_SANDBOX_CAPABILITY_ID)
    {
        return;
    }
    match session_sandbox_config_from_capabilities(resolved_capabilities) {
        Ok(Some(config)) => extensions.insert(Arc::new(SandboxWorkspaceExt(Arc::new(
            ManagedSandboxWorkspace::new(config),
        )))),
        Ok(None) => {}
        Err(error) => {
            tracing::debug!(error = %error.with_causes(), "no sandbox workspace: invalid session_sandbox config")
        }
    }
}

/// Wrap `command` so it sees the secret file and always removes it.
fn with_secret_file(secret_dir: &str, secret_path: &str, command: &str) -> String {
    let path = shell_escape(secret_path);
    let trap = shell_escape(&format!("rm -rf -- {}", shell_escape(secret_dir)));
    format!(
        "trap {trap} EXIT HUP INT TERM\n\
         {SECRET_FILE_ENV}={path}; export {SECRET_FILE_ENV}\n(\n{command}\n)"
    )
}

/// Run `script` under POSIX `sh`, whatever shell the provider starts.
///
/// Decision: callers of [`SandboxWorkspace`] write POSIX scripts, and a
/// provider's default shell is not always one. Daytona runs commands under
/// zsh, where an unmatched glob is an error and unquoted variables are not
/// split, so a script that is correct in `sh` fails there.
fn posix_sh(script: &str) -> String {
    format!("sh -c {}", shell_escape(script))
}

fn redact(text: String, secret: &str) -> String {
    if secret.is_empty() {
        text
    } else {
        text.replace(secret, REDACTED)
    }
}

fn plain(command: String, cwd: Option<String>) -> SessionSandboxExecRequest {
    SessionSandboxExecRequest {
        command,
        cwd,
        timeout_ms: None,
        output_mode: "concise".to_string(),
    }
}

#[async_trait]
impl SandboxWorkspace for ManagedSandboxWorkspace {
    async fn exec_with_secret_file(
        &self,
        context: &ToolContext,
        command: &str,
        cwd: &str,
        secret: &str,
    ) -> Result<SessionSandboxExecResponse, ToolExecutionResult> {
        let config = &self.config;
        let provider = provider_for_config(config)?;
        let mut state = ensure_session_sandbox_running(context, config).await?;
        let instance = state.instance.clone();
        let cwd = resolve_workspace_path(&state.instance, cwd)
            .map_err(ToolExecutionResult::tool_error)?;
        // Decision: the secret lives in a directory only the command's user
        // can enter, not in a private file placed straight in /tmp. A
        // provider's file API may run as another user (E2B's runs as root),
        // and Linux refuses even root an overwrite of someone else's file in
        // a sticky directory (`fs.protected_regular`). The directory is
        // created before the content arrives, so the upload is never readable
        // by other users.
        let secret_dir = format!("/tmp/.everruns-secret-{}", uuid::Uuid::new_v4().simple());
        let secret_path = format!("{secret_dir}/token");
        let created = provider
            .exec(
                context,
                config,
                &state.instance,
                &plain(
                    format!("umask 077 && mkdir -- {}", shell_escape(&secret_dir)),
                    None,
                ),
            )
            .await?;
        if created.exit_code != 0 {
            return Err(ToolExecutionResult::tool_error(
                "Could not create a private directory in the sandbox",
            ));
        }
        let ran = match provider
            .write_file(
                context,
                config,
                &state.instance,
                &secret_path,
                secret.as_bytes(),
            )
            .await
        {
            Ok(_) => {
                provider
                    .exec(
                        context,
                        config,
                        &state.instance,
                        &plain(
                            posix_sh(&with_secret_file(
                                &secret_dir,
                                &secret_path,
                                &translate_command(command, &instance),
                            )),
                            Some(cwd),
                        ),
                    )
                    .await
            }
            Err(error) => Err(error),
        };
        // The trap covers a normal exit; a provider error or a killed command
        // may skip it.
        if !matches!(&ran, Ok(response) if response.exit_code == 0) {
            let _ = provider
                .exec(
                    context,
                    config,
                    &state.instance,
                    &plain(format!("rm -rf -- {}", shell_escape(&secret_dir)), None),
                )
                .await;
        }
        let mut response = ran?;
        checkpoint_session_sandbox(context, provider.as_ref(), config, &mut state).await?;
        response.stdout = redact(canonicalize_output(&response.stdout, &instance), secret);
        response.stderr = redact(canonicalize_output(&response.stderr, &instance), secret);
        response.raw_output = response
            .raw_output
            .map(|raw| redact(canonicalize_output(&raw, &instance), secret));
        Ok(response)
    }

    async fn provider_root(&self, context: &ToolContext) -> Result<String, ToolExecutionResult> {
        let state = ensure_session_sandbox_running(context, &self.config).await?;
        Ok(workspace_root(&state.instance)
            .trim_end_matches('/')
            .to_string())
    }

    async fn code_root(&self, context: &ToolContext) -> Result<CodeRoot, ToolExecutionResult> {
        let state = ensure_session_sandbox_running(context, &self.config).await?;
        Ok(match repos_root(&state.instance) {
            Some(provider) => CodeRoot {
                display: super::environment_tools::REPOS_ALIAS.to_string(),
                provider,
            },
            None => CodeRoot {
                display: "/workspace".to_string(),
                provider: workspace_root(&state.instance)
                    .trim_end_matches('/')
                    .to_string(),
            },
        })
    }

    async fn exec_raw(
        &self,
        context: &ToolContext,
        command: &str,
        cwd: Option<&str>,
        timeout_ms: Option<u64>,
    ) -> Result<SessionSandboxExecResponse, ToolExecutionResult> {
        let config = &self.config;
        let provider = provider_for_config(config)?;
        let state = ensure_session_sandbox_running(context, config).await?;
        provider
            .exec(
                context,
                config,
                &state.instance,
                &SessionSandboxExecRequest {
                    command: posix_sh(command),
                    cwd: Some(
                        cwd.map(str::to_string)
                            .unwrap_or_else(|| workspace_root(&state.instance).to_string()),
                    ),
                    timeout_ms,
                    output_mode: "full".to_string(),
                },
            )
            .await
    }

    async fn read_file_raw(
        &self,
        context: &ToolContext,
        path: &str,
    ) -> Result<Vec<u8>, ToolExecutionResult> {
        let config = &self.config;
        let provider = provider_for_config(config)?;
        let state = ensure_session_sandbox_running(context, config).await?;
        let response = provider
            .read_file(context, config, &state.instance, path)
            .await?;
        everruns_contracts::runtime::SessionFile::decode_content(
            &response.content,
            &response.encoding,
        )
        .map_err(|error| {
            ToolExecutionResult::tool_error(format!(
                "sandbox returned undecodable content: {error}"
            ))
        })
    }

    async fn write_file_raw(
        &self,
        context: &ToolContext,
        path: &str,
        content: &[u8],
    ) -> Result<(), ToolExecutionResult> {
        let config = &self.config;
        let provider = provider_for_config(config)?;
        let state = ensure_session_sandbox_running(context, config).await?;
        provider
            .write_file(context, config, &state.instance, path, content)
            .await
            .map(|_| ())
    }

    async fn checkpoint(&self, context: &ToolContext) -> Result<(), ToolExecutionResult> {
        let config = &self.config;
        let provider = provider_for_config(config)?;
        let mut state = ensure_session_sandbox_running(context, config).await?;
        checkpoint_session_sandbox(context, provider.as_ref(), config, &mut state).await
    }
}

#[cfg(test)]
#[path = "sandbox_workspace_tests.rs"]
mod tests;
