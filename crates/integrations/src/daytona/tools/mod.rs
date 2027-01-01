//! Tool implementations for Daytona sandbox operations.
//!
//! Trust boundary (GitHub clone-auth host allowlist): when the user has a
//! GitHub token, `daytona_git_clone` and `daytona_git_credentials` embed it
//! in HTTPS URLs. To prevent the token from leaking to arbitrary hosts that
//! happen to contain the substring `github`, host injection is gated by a
//! strict allowlist.
//!
//! 1. The default allowlist is `["github.com"]`, matching public SaaS.
//! 2. Operators running GitHub Enterprise can extend the allowlist via the
//!    `EVERRUNS_DAYTONA_GITHUB_TRUSTED_HOSTS` env var (comma-separated).
//!    Entries are matched case-insensitively against the URL host (with
//!    optional `:port` stripped). No suffix or pattern matching — to allow
//!    `github.acme.com`, the operator must list it explicitly.
//! 3. `daytona_git_credentials` writes one credential entry per trusted
//!    host so authentication works against every configured server.
//!
// See crates/integrations/src/daytona/SPEC.md (GitHub clone-auth host allowlist) and
// TM-DAYTONA-008 in knowledge/security/threat-model.md.

use everruns_contracts::runtime::exec_tool_result::ExecToolResultPayload;
use everruns_contracts::runtime::resource_ownership::{
    list_owned_external_resource_ids, ownership_tracking_unavailable_error,
    require_owned_external_resource,
};
use everruns_contracts::runtime::tool_narration::{
    arg_str, generic_phrase, labeled_phrase, narrate_read_file, narrate_write_file, safe_arg_str,
    truncate, url_display,
};
use everruns_contracts::runtime::tool_output_sanitizer::{
    READ_FILE_DEFAULT_LIMIT, build_binary_read_file_result, build_text_read_file_result,
    parse_read_file_window_args,
};
use everruns_contracts::runtime::{SessionFile, Tool, ToolContext, ToolExecutionResult};
use everruns_contracts::tool_types::ToolHints;

use async_trait::async_trait;
use serde_json::{Value, json};
use std::collections::HashSet;
use tracing::{debug, warn};

use super::client::DaytonaClient;
use super::git_auth::get_github_token;
use super::naming::{create_body, create_sandbox_with_unique_name};
use super::state::{
    SandboxState, delete_sandbox_state, get_api_key, get_sandbox_state, list_sandbox_states,
    release_sandbox_lease, required_str, save_sandbox_state, touch_sandbox_lease,
};
use super::{AUTO_STOP_INTERVAL_MINUTES, EXEC_TIMEOUT_MS, LEASE_HEARTBEAT_INTERVAL};

// Daytona REST API does not support per-sandbox resource overrides for snapshot-based creation.
// Instead, select a pre-built snapshot that matches the desired resource tier.
// See: https://github.com/daytonaio/daytona/issues/2296

/// Map a size tier to the corresponding Daytona snapshot name.
fn snapshot_for_size(size: &str) -> Result<&'static str, String> {
    match size {
        "small" => Ok("daytona-small"),
        "medium" => Ok("daytona-medium"),
        "large" => Ok("daytona-large"),
        _ => Err(
            "Invalid 'size': must be one of: small (1 vCPU, 1 GiB RAM, 10 GiB disk), \
             medium (2 vCPU, 4 GiB RAM, 10 GiB disk), \
             large (4 vCPU, 8 GiB RAM, 10 GiB disk)"
                .to_string(),
        ),
    }
}

/// Return a diagnostic hint for signal-based or notable exit codes.
///
/// Exit codes 128+N indicate the process was killed by signal N.
/// Common cases: 137 = SIGKILL (often OOM), 141 = SIGPIPE (pipe closed early),
/// 139 = SIGSEGV, 143 = SIGTERM. Providing these hints lets agents adapt
/// their retry strategy instead of blindly retrying. See EVE-252.
fn exit_code_hint(exit_code: i32) -> Option<&'static str> {
    match exit_code {
        0 => None,
        137 => Some(
            "Process was killed (SIGKILL). This usually means the process ran out of memory (OOM). Reduce memory usage or request a larger sandbox.",
        ),
        139 => Some("Process crashed with a segmentation fault (SIGSEGV)."),
        141 => Some(
            "Broken pipe (SIGPIPE). A downstream command (e.g. head, sed, tail) closed the pipe before the upstream command finished writing. This is usually harmless — check if the partial output is sufficient.",
        ),
        143 => Some(
            "Process was terminated (SIGTERM). It may have been stopped by the system or another process.",
        ),
        126 => Some("Command found but not executable. Check file permissions."),
        127 => Some("Command not found. Check that the tool is installed and in PATH."),
        _ if exit_code > 128 && exit_code <= 192 => Some("Process was killed by a signal."),
        _ => None,
    }
}

fn build_exec_tool_result(
    sandbox_id: &str,
    cwd: Option<&str>,
    result: &super::state::ExecResult,
    output_mode: &str,
) -> ToolExecutionResult {
    let payload = ExecToolResultPayload::new(
        &result.stdout,
        &result.stderr,
        result.exit_code,
        output_mode,
    );
    let ExecToolResultPayload {
        stdout,
        stderr,
        exit_code,
        success,
        truncated,
        total_lines,
        raw_output,
    } = payload;

    let mut response = json!({
        "sandbox_id": sandbox_id,
        "stdout": stdout,
        "stderr": stderr,
        "exit_code": exit_code,
        "success": success,
        "truncated": truncated,
        "total_lines": total_lines,
    });
    if let Some(cwd) = cwd {
        response["cwd"] = json!(cwd);
    }
    if let Some(hint) = exit_code_hint(exit_code) {
        response["hint"] = json!(hint);
    }

    ToolExecutionResult::success_with_raw_output(response, raw_output)
}

/// Parse an optional integer resource parameter, validating type and range.
fn parse_resource_param(
    arguments: &Value,
    name: &str,
    min: u64,
    max: u64,
) -> Result<Option<u64>, String> {
    let Some(val) = arguments.get(name) else {
        return Ok(None);
    };
    if val.is_null() {
        return Ok(None);
    }
    let n = val
        .as_u64()
        .ok_or_else(|| format!("Invalid '{name}': must be a positive integer"))?;
    if n < min || n > max {
        return Err(format!("Invalid '{name}': must be between {min} and {max}"));
    }
    Ok(Some(n))
}

fn create_sandbox_result_payload(
    sandbox_id: &str,
    requested_name: &str,
    canonical_name: &str,
    workspace_path: &str,
    uploaded_count: usize,
) -> Value {
    json!({
        "sandbox_id": sandbox_id,
        "name": canonical_name,
        "requested_name": requested_name,
        "status": "running",
        "workspace_path": workspace_path,
        "files_uploaded": uploaded_count
    })
}

// ============================================================================
// Session Path Helpers
// ============================================================================

/// Normalize a session filesystem path by stripping the `/workspace` prefix.
/// The session_file_system capability stores paths without /workspace, so
/// daytona tools must match this convention for files to be discoverable.
fn normalize_session_path(path: &str) -> String {
    if path == "/workspace" {
        "/".to_string()
    } else if let Some(stripped) = path.strip_prefix("/workspace/") {
        format!("/{stripped}")
    } else {
        path.to_string()
    }
}

mod copy_in;
mod exec;
mod files;
mod git;
mod lifecycle;

pub use copy_in::DaytonaCopyInTool;
pub use exec::{DAYTONA_OPENAPI_MOUNT_PATH, DaytonaApiCallTool, DaytonaExecTool};
pub use files::{DaytonaDownloadWorkspaceTool, DaytonaReadFileTool, DaytonaWriteFileTool};
pub use git::{DaytonaGitCloneTool, DaytonaGitCredentialsTool};
pub use lifecycle::{
    DaytonaCreateSandboxTool, DaytonaListSandboxesTool, DaytonaListSnapshotsTool,
    DaytonaManageSandboxTool,
};

#[cfg(test)]
mod tests;
