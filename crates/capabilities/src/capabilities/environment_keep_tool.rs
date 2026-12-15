//! `keep_file`: save one file from the managed sandbox into the session's
//! files.
//!
//! A sandbox's disk is disposable: it can be paused, lost and replaced, and
//! nothing it writes is copied out on its own. A file the agent wants to
//! outlive the sandbox (a report, a build artifact, an image to send) is
//! kept explicitly, one file per call, and from then on it is a session
//! file: listed in the Files tab, sendable with `send_message`, and put back
//! into `/workspace` when a replacement sandbox starts.
//!
//! Decision (owner, 2026-12-07): no automatic copy of sandbox files. A bulk
//! copy after every mutating call ran v2 executors out of memory; budgeting
//! it by estimates was rejected as fragile. Here every keep is bounded by
//! two hard numbers that need no estimate: the file's size, checked in the
//! sandbox before a byte is read ([`KEEP_FILE_MAX`]), and the bytes all
//! keeps in this process hold at once ([`KEEP_BYTES_IN_FLIGHT`]).

use std::sync::LazyLock;

use async_trait::async_trait;
use everruns_core::tool_context::ToolContext;
use everruns_core::tools::{Tool, ToolExecutionResult};
use serde_json::{Value, json};
use tokio::sync::Semaphore;

use super::environment_tools::{resolve_workspace_path, shell_escape};
use super::session_sandbox::{parse_config, provider_for_config};
use crate::session_sandbox::{
    SessionSandboxExecRequest, ensure_session_sandbox_running, session_sandbox_tool_hints,
};

/// Largest file one keep takes. Matches the session file API's upload cap,
/// so what is kept can also be downloaded and re-uploaded.
pub const KEEP_FILE_MAX: u64 = 32 * 1024 * 1024;
/// File bytes all keeps in this process read at once. A keep holds about
/// three copies of its file while it decodes and re-encodes it, so this
/// bounds keeps to a few hundred MiB of heap however many sessions keep at
/// once; the rest wait.
pub const KEEP_BYTES_IN_FLIGHT: u64 = 64 * 1024 * 1024;
/// Permit granularity: one permit per KiB.
const PERMIT_BYTES: u64 = 1024;

static IN_FLIGHT: LazyLock<Semaphore> =
    LazyLock::new(|| Semaphore::new((KEEP_BYTES_IN_FLIGHT / PERMIT_BYTES) as usize));

/// Permits a file of `size` bytes takes while it is kept.
fn permits(size: u64) -> u32 {
    size.div_ceil(PERMIT_BYTES).max(1) as u32
}

/// The session path a sandbox path is kept as: the same place relative to
/// `/workspace`, or `to` when given.
fn session_path(display_path: &str, to: Option<&str>) -> Result<String, String> {
    let raw = match to {
        Some(to) => to,
        None => display_path,
    };
    let relative = raw
        .strip_prefix("/workspace/")
        .unwrap_or_else(|| raw.trim_start_matches('/'));
    if relative.is_empty() || relative == "workspace" {
        return Err("Name a file, not the workspace".to_string());
    }
    if relative
        .split('/')
        .any(|part| part.is_empty() || part == "." || part == "..")
    {
        return Err(format!("{raw} is not a plain file path"));
    }
    Ok(format!("/{relative}"))
}

/// What the activity feed says about a keep.
fn narrate_keep(
    path: Option<&str>,
    phase: everruns_core::tool_narration::ToolNarrationPhase,
    ukrainian: bool,
) -> String {
    use everruns_core::tool_narration::ToolNarrationPhase as Phase;
    let path = path.unwrap_or(if ukrainian { "файл" } else { "a file" });
    match (phase, ukrainian) {
        (Phase::Completed, false) => format!("Kept {path}"),
        (Phase::Failed, false) => format!("Could not keep {path}"),
        (_, false) => format!("Keeping {path}"),
        (Phase::Completed, true) => format!("Збережено {path}"),
        (Phase::Failed, true) => format!("Не вдалося зберегти {path}"),
        (_, true) => format!("Збереження {path}"),
    }
}

#[derive(Clone)]
pub struct EnvironmentKeepFileTool(Value);

impl EnvironmentKeepFileTool {
    pub fn new(config: Value) -> Self {
        Self(config)
    }
}

#[async_trait]
impl Tool for EnvironmentKeepFileTool {
    fn narrate(
        &self,
        tool_call: &everruns_contracts::tool_types::ToolCall,
        phase: everruns_core::tool_narration::ToolNarrationPhase,
        locale: Option<&str>,
        _ctx: everruns_core::tool_narration::ToolNarrationContext<'_>,
    ) -> Option<String> {
        Some(narrate_keep(
            tool_call.arguments.get("path").and_then(Value::as_str),
            phase,
            locale.is_some_and(|l| l.starts_with("uk")),
        ))
    }

    fn name(&self) -> &str {
        "keep_file"
    }

    fn description(&self) -> &str {
        "Keep a file from the sandbox in the session's files, so it outlives the sandbox. The sandbox's disk is disposable: it can be replaced, and nothing in it is saved unless you keep it. A kept file shows in the session's Files, can be sent with send_message, and is put back into /workspace if the sandbox is replaced. Up to 32 MiB per file."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": {
                    "type": "string",
                    "description": "The file in the sandbox, such as /workspace/report.pdf."
                },
                "to": {
                    "type": "string",
                    "description": "Optional session path to keep it as, such as /outputs/report.pdf. Defaults to the same path."
                }
            },
            "required": ["path"],
            "additionalProperties": false
        })
    }

    fn hints(&self) -> everruns_contracts::tool_types::ToolHints {
        session_sandbox_tool_hints()
    }

    async fn execute(&self, _arguments: Value) -> ToolExecutionResult {
        ToolExecutionResult::tool_error("keep_file requires session context")
    }

    async fn execute_with_context(
        &self,
        arguments: Value,
        context: &ToolContext,
    ) -> ToolExecutionResult {
        let config = match parse_config(&self.0) {
            Ok(value) => value,
            Err(error) => return error,
        };
        let Some(path) = arguments.get("path").and_then(Value::as_str) else {
            return ToolExecutionResult::tool_error("Missing required parameter: path");
        };
        let to = arguments.get("to").and_then(Value::as_str);
        let target = match session_path(path, to) {
            Ok(target) => target,
            Err(error) => return ToolExecutionResult::tool_error(error),
        };
        let Some(store) = context.file_store.clone() else {
            return ToolExecutionResult::tool_error(
                "Session files are unavailable here; the file stays in the sandbox",
            );
        };
        let provider = match provider_for_config(&config) {
            Ok(value) => value,
            Err(error) => return error,
        };
        let state = match ensure_session_sandbox_running(context, &config).await {
            Ok(value) => value,
            Err(error) => return error,
        };
        let resolved = match resolve_workspace_path(&state.instance, path) {
            Ok(value) => value,
            Err(error) => return ToolExecutionResult::tool_error(error),
        };

        // The size first, in the sandbox: a file over the cap is never read.
        let stat = match provider
            .exec(
                context,
                &config,
                &state.instance,
                &SessionSandboxExecRequest {
                    command: format!(
                        "test -f {path} && stat -c %s {path}",
                        path = shell_escape(&resolved)
                    ),
                    cwd: None,
                    timeout_ms: Some(30_000),
                    output_mode: "full".into(),
                },
            )
            .await
        {
            Ok(response) => response,
            Err(error) => return error,
        };
        let size = match stat.stdout.trim().parse::<u64>() {
            Ok(size) if stat.success => size,
            _ => {
                return ToolExecutionResult::tool_error(format!(
                    "{path} is not a file in the sandbox"
                ));
            }
        };
        if size > KEEP_FILE_MAX {
            return ToolExecutionResult::tool_error(format!(
                "{path} is {size} bytes; keep_file takes up to {KEEP_FILE_MAX} bytes. It stays in the sandbox: compress or split it, or publish it elsewhere."
            ));
        }

        let Ok(_permit) = IN_FLIGHT.acquire_many(permits(size)).await else {
            return ToolExecutionResult::internal_error_msg("keep_file is shutting down");
        };
        let file = match provider
            .read_file(context, &config, &state.instance, &resolved)
            .await
        {
            Ok(file) => file,
            Err(error) => return error,
        };
        let bytes = match everruns_core::SessionFile::decode_content(&file.content, &file.encoding)
        {
            Ok(bytes) => bytes,
            Err(error) => return ToolExecutionResult::internal_error_msg(error.to_string()),
        };
        drop(file);
        // The file may have grown between the size check and the read.
        if bytes.len() as u64 > KEEP_FILE_MAX {
            return ToolExecutionResult::tool_error(format!(
                "{path} grew past {KEEP_FILE_MAX} bytes while it was read; it stays in the sandbox"
            ));
        }
        let (content, encoding) = everruns_core::SessionFile::encode_content(&bytes);
        drop(bytes);
        if let Err(error) = store
            .write_file(context.session_id, &target, &content, &encoding)
            .await
        {
            return ToolExecutionResult::tool_error(format!("Could not keep {path}: {error}"));
        }
        ToolExecutionResult::success(json!({
            "path": path,
            "kept_as": target,
            "bytes": size,
        }))
    }

    fn requires_context(&self) -> bool {
        true
    }
}

#[cfg(test)]
#[path = "environment_keep_tool_tests.rs"]
mod tests;
