//! Stable model-facing tools for managed execution Environments.

use async_trait::async_trait;
use everruns_core::tool_context::ToolContext;
use everruns_core::tool_output_sanitizer::{
    READ_FILE_DEFAULT_LIMIT, build_text_read_file_result, parse_read_file_window_args,
};
use everruns_core::tools::{Tool, ToolExecutionResult};
use everruns_core::truncation_info::TruncationInfo;
use serde_json::{Value, json};

use super::environment_file_tools::{read_session_vfs_fallback, workspace_path};
use super::session_sandbox::{
    parse_config, provider_for_config, sandbox_exec_hint, sandbox_exec_output_mode,
    sandbox_exec_output_schema,
};
use crate::session_sandbox::{
    SessionSandboxConfig, SessionSandboxExecRequest, SessionSandboxExecResponse,
    SessionSandboxInstance, SessionSandboxReadFileResponse, checkpoint_session_sandbox,
    ensure_session_sandbox_running, session_sandbox_tool_hints, take_replacement_notice,
};

const DEFAULT_SEARCH_LIMIT: usize = 200;
const MAX_SEARCH_LIMIT: usize = 1_000;
const SEARCH_TIMEOUT_MS: u64 = 30_000;

pub(super) fn workspace_root(instance: &SessionSandboxInstance) -> &str {
    instance.workspace_path.as_deref().unwrap_or("/workspace")
}

/// The model's name for where repositories live when `/workspace` is the
/// session's mounted files.
pub const REPOS_ALIAS: &str = "/repos";

/// Where `/repos` lives on the provider, when the sandbox mounts the
/// session's files at `/workspace` (session files redesign, 2026-12-07).
///
/// Decision: a mounted `/workspace` is the session's durable files, served
/// over the network; checkouts, builds and dependency trees do not belong
/// there. They go to a `repos` folder next to the workspace on the
/// sandbox's own disk (`/home/daytona/repos` on Daytona), which the model
/// knows as `/repos`, translated the way `/workspace` is. A sandbox that is
/// pushed to has no such folder: its repositories stay under `/workspace`.
pub fn repos_root(instance: &SessionSandboxInstance) -> Option<String> {
    if instance.metadata[crate::session_sandbox::MOUNT_KEY]["mode"] != "mount" {
        return None;
    }
    let root = workspace_root(instance).trim_end_matches('/');
    let parent = match root.rfind('/') {
        Some(0) | None => "",
        Some(at) => &root[..at],
    };
    Some(format!("{parent}/repos"))
}

/// The model's path aliases and where each lives on the provider.
fn aliases(instance: &SessionSandboxInstance) -> Vec<(&'static str, String)> {
    let mut out = vec![("/workspace", workspace_root(instance).to_string())];
    if let Some(repos) = repos_root(instance) {
        out.push((REPOS_ALIAS, repos));
    }
    out
}

/// [`translate_workspace_command`] for every alias `instance` has.
pub(super) fn translate_command(command: &str, instance: &SessionSandboxInstance) -> String {
    aliases(instance)
        .iter()
        .fold(command.to_string(), |command, (alias, root)| {
            translate_alias(&command, alias, root)
        })
}

/// [`canonicalize_workspace_output`] for every alias `instance` has.
pub(super) fn canonicalize_output(output: &str, instance: &SessionSandboxInstance) -> String {
    aliases(instance)
        .iter()
        .fold(output.to_string(), |output, (alias, root)| {
            if root == alias {
                output
            } else {
                output.replace(root.trim_end_matches('/'), alias)
            }
        })
}

pub(super) fn resolve_workspace_path(
    instance: &SessionSandboxInstance,
    input: &str,
) -> Result<String, String> {
    if let Some(repos) = repos_root(instance)
        && let Some(relative) = input
            .strip_prefix("/repos/")
            .or_else(|| (input == REPOS_ALIAS).then_some(""))
    {
        if relative.split('/').any(|part| part == "..") {
            return Err("Path must stay inside /repos".to_string());
        }
        return Ok(if relative.is_empty() {
            repos
        } else {
            format!("{repos}/{relative}")
        });
    }
    let relative = input
        .strip_prefix("/workspace/")
        .or_else(|| (input == "/workspace").then_some(""))
        .unwrap_or_else(|| input.trim_start_matches('/'));
    if relative.split('/').any(|part| part == "..") {
        return Err("Path must stay inside /workspace".to_string());
    }
    let root = workspace_root(instance).trim_end_matches('/');
    Ok(if relative.is_empty() {
        root.to_string()
    } else {
        format!("{root}/{relative}")
    })
}

pub(super) fn shell_escape(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

fn is_workspace_start_boundary(value: Option<char>) -> bool {
    value.is_none_or(|character| {
        !character.is_ascii_alphanumeric() && !matches!(character, '_' | '-' | '.' | '/')
    })
}

fn is_workspace_end_boundary(value: Option<char>) -> bool {
    value.is_none_or(|character| {
        !character.is_ascii_alphanumeric() && !matches!(character, '_' | '-' | '.')
    })
}

/// Translate the model-facing mount into the provider's workspace path.
///
/// Providers are allowed to place the worktree anywhere, but `bash` is part of
/// the same `/workspace` namespace as the file tools. Keep the translation at
/// this boundary so neither prompts nor provider implementations need to know
/// one another's paths.
#[cfg(test)]
pub(super) fn translate_workspace_command(command: &str, provider_root: &str) -> String {
    translate_alias(command, "/workspace", provider_root)
}

fn translate_alias(command: &str, alias: &str, provider_root: &str) -> String {
    if provider_root == alias {
        return command.to_string();
    }

    let mut translated = String::with_capacity(command.len());
    let mut cursor = 0;
    while let Some(offset) = command[cursor..].find(alias) {
        let start = cursor + offset;
        let end = start + alias.len();
        let before = command[..start].chars().next_back();
        let after = command[end..].chars().next();
        if is_workspace_start_boundary(before) && is_workspace_end_boundary(after) {
            translated.push_str(&command[cursor..start]);
            translated.push_str(provider_root.trim_end_matches('/'));
            cursor = end;
        } else {
            translated.push_str(&command[cursor..end]);
            cursor = end;
        }
    }
    translated.push_str(&command[cursor..]);
    translated
}

#[cfg(test)]
pub(super) fn canonicalize_workspace_output(output: &str, provider_root: &str) -> String {
    if provider_root == "/workspace" {
        output.to_string()
    } else {
        output.replace(provider_root.trim_end_matches('/'), "/workspace")
    }
}

fn parse_limit(arguments: &Value) -> Result<usize, ToolExecutionResult> {
    match arguments.get("limit") {
        None => Ok(DEFAULT_SEARCH_LIMIT),
        Some(value) => match value.as_u64() {
            Some(limit) if limit > 0 => Ok((limit as usize).min(MAX_SEARCH_LIMIT)),
            _ => Err(ToolExecutionResult::tool_error(
                "limit must be a positive integer",
            )),
        },
    }
}

fn parse_timeout(arguments: &Value) -> Result<Option<u64>, ToolExecutionResult> {
    match arguments.get("timeout_ms") {
        None => Ok(None),
        Some(value) => match value.as_u64() {
            Some(timeout) if timeout > 0 => Ok(Some(timeout)),
            _ => Err(ToolExecutionResult::tool_error(
                "timeout_ms must be a positive integer",
            )),
        },
    }
}

/// Parsed tools pass their working directory separately. Never rewrite a
/// literal in a search pattern (or the matched text) as a shell path.
pub(super) async fn exec_files(
    config: &SessionSandboxConfig,
    context: &ToolContext,
    directory: Option<&str>,
    command: impl FnOnce(&str) -> String,
    timeout_ms: u64,
) -> Result<(String, SessionSandboxExecResponse), ToolExecutionResult> {
    let provider = provider_for_config(config)?;
    let state = ensure_session_sandbox_running(context, config).await?;
    let instance = &state.instance;
    let (display, resolved) =
        search_directory(instance, directory).map_err(ToolExecutionResult::tool_error)?;
    let mut response = provider
        .exec(
            context,
            config,
            instance,
            &SessionSandboxExecRequest {
                command: command(&shell_escape(&resolved)),
                // Run the explicit cd from the provider's default directory.
                // Even an initial chdir to /workspace can wake FUSE.
                cwd: None,
                timeout_ms: Some(timeout_ms),
                output_mode: "full".into(),
            },
        )
        .await?;
    response.stderr = canonicalize_output(&response.stderr, instance);
    if !response.success {
        response.stdout = canonicalize_output(&response.stdout, instance);
        response.raw_output = response
            .raw_output
            .map(|raw| canonicalize_output(&raw, instance));
    }
    Ok((display, response))
}

fn search_directory(
    instance: &SessionSandboxInstance,
    directory: Option<&str>,
) -> Result<(String, String), String> {
    let mounted = repos_root(instance).is_some();
    let path = directory.unwrap_or(if mounted { REPOS_ALIAS } else { "/workspace" });
    let resolved = resolve_workspace_path(instance, path)?;
    let display = if !mounted && is_repos_path(path) {
        format!("/workspace{path}")
    } else {
        path.to_string()
    };
    Ok((display, resolved))
}

pub(super) fn is_repos_path(path: &str) -> bool {
    path == REPOS_ALIAS || path.starts_with("/repos/")
}

fn search_result(directory: &str, line: &str) -> String {
    format!("{directory}/{}", line.strip_prefix("./").unwrap_or(line))
}

async fn exec_shell(
    config: &SessionSandboxConfig,
    context: &ToolContext,
    command: String,
    cwd: Option<String>,
    timeout_ms: Option<u64>,
    output_mode: String,
) -> Result<SessionSandboxExecResponse, ToolExecutionResult> {
    let provider = provider_for_config(config)?;
    let mut state = ensure_session_sandbox_running(context, config).await?;
    let instance = state.instance.clone();
    let mut response = provider
        .exec(
            context,
            config,
            &state.instance,
            &SessionSandboxExecRequest {
                command: translate_command(&command, &instance),
                cwd: Some(match cwd {
                    Some(path) => resolve_workspace_path(&state.instance, &path)
                        .map_err(ToolExecutionResult::tool_error)?,
                    None => workspace_root(&state.instance).to_string(),
                }),
                timeout_ms,
                output_mode,
            },
        )
        .await?;
    response.stdout = canonicalize_output(&response.stdout, &instance);
    response.stderr = canonicalize_output(&response.stderr, &instance);
    response.raw_output = response
        .raw_output
        .map(|raw| canonicalize_output(&raw, &instance));
    checkpoint_session_sandbox(context, provider.as_ref(), config, &mut state).await?;
    // Only a command the agent reads in full (`bash`) carries the notice
    // of a replaced sandbox; the parsed helpers (glob, grep, listing)
    // would drop it, so it waits for the next command.
    if let Some(notice) = take_replacement_notice(context, &mut state).await {
        response.hint = Some(match response.hint.take() {
            Some(hint) => format!("{notice}\n\n{hint}"),
            None => notice.to_string(),
        });
    }
    Ok(response)
}

pub(super) fn exec_result(
    response: SessionSandboxExecResponse,
    cwd: Option<&str>,
) -> ToolExecutionResult {
    let mut value = json!({
        "stdout": response.stdout,
        "stderr": response.stderr,
        "exit_code": response.exit_code,
        "success": response.success,
        "truncated": response.truncated,
        "total_lines": response.total_lines,
        "hint": sandbox_exec_hint(response.truncated, response.hint),
    });
    value["cwd"] = json!(cwd.unwrap_or("/workspace"));
    match response.raw_output {
        Some(raw) => ToolExecutionResult::success_with_raw_output(value, raw),
        None => ToolExecutionResult::success(value),
    }
}

pub(super) fn read_result(
    mut response: SessionSandboxReadFileResponse,
    display_path: &str,
    offset: usize,
    limit: usize,
) -> ToolExecutionResult {
    response.path = display_path.to_string();
    if response.encoding != "text" && response.encoding != "utf-8" {
        let bytes_returned = response.content.len();
        let mut value = json!({
            "path": response.path,
            "content": response.content,
            "encoding": response.encoding,
            "size_bytes": bytes_returned,
        });
        TruncationInfo::not_truncated(bytes_returned).attach(&mut value);
        return ToolExecutionResult::success(value);
    }
    ToolExecutionResult::success(build_text_read_file_result(
        "read_file",
        &response.path,
        &response.content,
        &response.encoding,
        offset,
        limit,
    ))
}

#[derive(Clone)]
pub struct EnvironmentBashTool(Value);

impl EnvironmentBashTool {
    pub fn new(config: Value) -> Self {
        Self(config)
    }
}

#[async_trait]
impl Tool for EnvironmentBashTool {
    fn narrate(
        &self,
        tool_call: &everruns_contracts::tool_types::ToolCall,
        phase: everruns_core::tool_narration::ToolNarrationPhase,
        locale: Option<&str>,
        ctx: everruns_core::tool_narration::ToolNarrationContext<'_>,
    ) -> Option<String> {
        Some(everruns_core::tool_narration::narrate_shell_exec(
            &tool_call.arguments,
            "shell command",
            phase,
            locale,
            ctx,
        ))
    }

    fn name(&self) -> &str {
        "bash"
    }

    fn description(&self) -> &str {
        "Run a shell command in the active Environment. Commands start in /workspace; files written there are visible to the generic file tools and checkpointed before the call succeeds."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "command": {"type": "string"},
                "cwd": {"type": "string", "default": "/workspace"},
                "timeout_ms": {"type": "integer", "minimum": 1},
                "output": sandbox_exec_output_schema()
            },
            "required": ["command"],
            "additionalProperties": false
        })
    }

    fn hints(&self) -> everruns_contracts::tool_types::ToolHints {
        session_sandbox_tool_hints()
    }

    async fn execute(&self, _arguments: Value) -> ToolExecutionResult {
        ToolExecutionResult::tool_error("bash requires session context")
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
        let Some(command) = arguments.get("command").and_then(Value::as_str) else {
            return ToolExecutionResult::tool_error("Missing required parameter: command");
        };
        let timeout_ms = match parse_timeout(&arguments) {
            Ok(value) => value,
            Err(error) => return error,
        };
        let cwd = arguments.get("cwd").and_then(Value::as_str);
        match exec_shell(
            &config,
            context,
            command.to_string(),
            cwd.map(ToString::to_string),
            timeout_ms,
            sandbox_exec_output_mode(&arguments),
        )
        .await
        {
            Ok(response) => exec_result(response, cwd),
            Err(error) => error,
        }
    }

    fn requires_context(&self) -> bool {
        true
    }
}

#[derive(Clone)]
pub struct EnvironmentReadFileTool(Value);

impl EnvironmentReadFileTool {
    pub fn new(config: Value) -> Self {
        Self(config)
    }
}

#[async_trait]
impl Tool for EnvironmentReadFileTool {
    fn narrate(
        &self,
        tool_call: &everruns_contracts::tool_types::ToolCall,
        phase: everruns_core::tool_narration::ToolNarrationPhase,
        locale: Option<&str>,
        _ctx: everruns_core::tool_narration::ToolNarrationContext<'_>,
    ) -> Option<String> {
        Some(everruns_core::tool_narration::narrate_read_file(
            &tool_call.arguments,
            phase,
            locale,
        ))
    }

    fn name(&self) -> &str {
        "read_file"
    }

    fn description(&self) -> &str {
        "Read a file from /workspace in the active Environment."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": {"type": "string"},
                "offset": {"type": "integer", "minimum": 0, "default": 0},
                "limit": {"type": "integer", "minimum": 1, "default": READ_FILE_DEFAULT_LIMIT}
            },
            "required": ["path"],
            "additionalProperties": false
        })
    }

    fn hints(&self) -> everruns_contracts::tool_types::ToolHints {
        session_sandbox_tool_hints()
            .with_readonly(true)
            .with_idempotent(true)
    }

    async fn execute(&self, _arguments: Value) -> ToolExecutionResult {
        ToolExecutionResult::tool_error("read_file requires session context")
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
        let (offset, limit) = match parse_read_file_window_args(&arguments) {
            Ok(value) => value,
            Err(error) => return ToolExecutionResult::tool_error(error),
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
        match provider
            .read_file(context, &config, &state.instance, &resolved)
            .await
        {
            Ok(response) => read_result(response, path, offset, limit),
            Err(ToolExecutionResult::ToolError(error)) => {
                read_session_vfs_fallback(context, path, offset, limit)
                    .await
                    .unwrap_or(ToolExecutionResult::ToolError(error))
            }
            Err(error) => error,
        }
    }

    fn requires_context(&self) -> bool {
        true
    }
}

#[derive(Clone)]
pub struct EnvironmentWriteFileTool(Value);

impl EnvironmentWriteFileTool {
    pub fn new(config: Value) -> Self {
        Self(config)
    }
}

#[async_trait]
impl Tool for EnvironmentWriteFileTool {
    fn narrate(
        &self,
        tool_call: &everruns_contracts::tool_types::ToolCall,
        phase: everruns_core::tool_narration::ToolNarrationPhase,
        locale: Option<&str>,
        _ctx: everruns_core::tool_narration::ToolNarrationContext<'_>,
    ) -> Option<String> {
        Some(everruns_core::tool_narration::narrate_write_file(
            &tool_call.arguments,
            phase,
            locale,
        ))
    }

    fn name(&self) -> &str {
        "write_file"
    }

    fn description(&self) -> &str {
        "Write UTF-8 text to a file under /workspace in the active Environment. Parent directories are created and the workspace is checkpointed before success."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": {"type": "string"},
                "content": {"type": "string"}
            },
            "required": ["path", "content"],
            "additionalProperties": false
        })
    }

    fn hints(&self) -> everruns_contracts::tool_types::ToolHints {
        session_sandbox_tool_hints().with_destructive(true)
    }

    async fn execute(&self, _arguments: Value) -> ToolExecutionResult {
        ToolExecutionResult::tool_error("write_file requires session context")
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
        let Some(content) = arguments.get("content").and_then(Value::as_str) else {
            return ToolExecutionResult::tool_error("Missing required parameter: content");
        };
        write_file(&config, context, path, content.as_bytes()).await
    }

    fn requires_context(&self) -> bool {
        true
    }
}

async fn write_file(
    config: &SessionSandboxConfig,
    context: &ToolContext,
    display_path: &str,
    content: &[u8],
) -> ToolExecutionResult {
    let provider = match provider_for_config(config) {
        Ok(value) => value,
        Err(error) => return error,
    };
    let mut state = match ensure_session_sandbox_running(context, config).await {
        Ok(value) => value,
        Err(error) => return error,
    };
    let resolved = match resolve_workspace_path(&state.instance, display_path) {
        Ok(value) => value,
        Err(error) => return ToolExecutionResult::tool_error(error),
    };
    match provider
        .write_file(context, config, &state.instance, &resolved, content)
        .await
    {
        Ok(response) => {
            if let Err(error) =
                checkpoint_session_sandbox(context, provider.as_ref(), config, &mut state).await
            {
                return error;
            }
            ToolExecutionResult::success(json!({
                "path": display_path,
                "bytes_written": response.bytes_written,
            }))
        }
        Err(error) => error,
    }
}

#[derive(Clone)]
pub struct EnvironmentEditFileTool(Value);

impl EnvironmentEditFileTool {
    pub fn new(config: Value) -> Self {
        Self(config)
    }
}

#[async_trait]
impl Tool for EnvironmentEditFileTool {
    fn narrate(
        &self,
        tool_call: &everruns_contracts::tool_types::ToolCall,
        phase: everruns_core::tool_narration::ToolNarrationPhase,
        locale: Option<&str>,
        _ctx: everruns_core::tool_narration::ToolNarrationContext<'_>,
    ) -> Option<String> {
        Some(everruns_core::tool_narration::narrate_edit_file(
            &tool_call.arguments,
            phase,
            locale,
        ))
    }

    fn name(&self) -> &str {
        "edit_file"
    }

    fn description(&self) -> &str {
        "Replace exact text in a UTF-8 file under /workspace. By default old_text must match exactly once."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": {"type": "string"},
                "old_text": {"type": "string"},
                "new_text": {"type": "string"},
                "replace_all": {"type": "boolean", "default": false}
            },
            "required": ["path", "old_text", "new_text"],
            "additionalProperties": false
        })
    }

    fn hints(&self) -> everruns_contracts::tool_types::ToolHints {
        session_sandbox_tool_hints().with_destructive(true)
    }

    async fn execute(&self, _arguments: Value) -> ToolExecutionResult {
        ToolExecutionResult::tool_error("edit_file requires session context")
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
        let Some(old_text) = arguments.get("old_text").and_then(Value::as_str) else {
            return ToolExecutionResult::tool_error("Missing required parameter: old_text");
        };
        let Some(new_text) = arguments.get("new_text").and_then(Value::as_str) else {
            return ToolExecutionResult::tool_error("Missing required parameter: new_text");
        };
        if old_text.is_empty() {
            return ToolExecutionResult::tool_error("old_text cannot be empty");
        }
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
        let read = match provider
            .read_file(context, &config, &state.instance, &resolved)
            .await
        {
            Ok(value) => value,
            Err(error) => return error,
        };
        if read.encoding != "text" && read.encoding != "utf-8" {
            return ToolExecutionResult::tool_error("edit_file only supports UTF-8 text files");
        }
        let count = read.content.matches(old_text).count();
        let replace_all = arguments
            .get("replace_all")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if count == 0 {
            return ToolExecutionResult::tool_error("old_text was not found");
        }
        if count > 1 && !replace_all {
            return ToolExecutionResult::tool_error(
                "old_text matched more than once; provide more context or set replace_all",
            );
        }
        let edited = if replace_all {
            read.content.replace(old_text, new_text)
        } else {
            read.content.replacen(old_text, new_text, 1)
        };
        match write_file(&config, context, path, edited.as_bytes()).await {
            ToolExecutionResult::Success(_) => ToolExecutionResult::success(json!({
                "path": path,
                "replacements": if replace_all { count } else { 1 },
                "bytes_written": edited.len(),
            })),
            error => error,
        }
    }

    fn requires_context(&self) -> bool {
        true
    }
}

fn glob_command(
    pattern: &str,
    limit: usize,
) -> Result<(&'static str, String), ToolExecutionResult> {
    let (directory, normalized) = if is_repos_path(pattern) {
        (
            REPOS_ALIAS,
            pattern[REPOS_ALIAS.len()..].trim_start_matches('/'),
        )
    } else {
        (
            "/workspace",
            pattern
                .strip_prefix("/workspace/")
                .unwrap_or(pattern.trim_start_matches('/')),
        )
    };
    if normalized.split('/').any(|part| part == "..") {
        return Err(ToolExecutionResult::tool_error(
            "Pattern must stay inside the search directory",
        ));
    }
    let predicate = if normalized.contains('/') {
        format!("-path {}", shell_escape(&format!("./{normalized}")))
    } else {
        format!("-name {}", shell_escape(normalized))
    };
    let fetch_limit = limit + 1;
    let command = format!("find . -type f {predicate} -print | sort | head -n {fetch_limit}");
    Ok((directory, command))
}

fn grep_command(pattern: &str, glob: Option<&str>, limit: usize) -> String {
    let include = glob
        .map(|value| format!(" --include={}", shell_escape(value)))
        .unwrap_or_default();
    let fetch_limit = limit + 1;
    format!(
        "grep -rInE{include} -- {} . | head -n {fetch_limit}",
        shell_escape(pattern)
    )
}

#[derive(Clone)]
pub struct EnvironmentGlobTool(Value);

impl EnvironmentGlobTool {
    pub fn new(config: Value) -> Self {
        Self(config)
    }
}

#[async_trait]
impl Tool for EnvironmentGlobTool {
    fn narrate(
        &self,
        tool_call: &everruns_contracts::tool_types::ToolCall,
        phase: everruns_core::tool_narration::ToolNarrationPhase,
        locale: Option<&str>,
        ctx: everruns_core::tool_narration::ToolNarrationContext<'_>,
    ) -> Option<String> {
        Some(everruns_core::tool_narration::narrate_list_directory(
            &tool_call.arguments,
            phase,
            locale,
            ctx,
        ))
    }

    fn name(&self) -> &str {
        "glob"
    }

    fn description(&self) -> &str {
        "List files matching a shell glob under /workspace (default) or /repos on mounted sandboxes."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "pattern": {"type": "string"},
                "limit": {"type": "integer", "minimum": 1, "maximum": MAX_SEARCH_LIMIT, "default": DEFAULT_SEARCH_LIMIT}
            },
            "required": ["pattern"],
            "additionalProperties": false
        })
    }

    fn hints(&self) -> everruns_contracts::tool_types::ToolHints {
        session_sandbox_tool_hints()
            .with_readonly(true)
            .with_idempotent(true)
    }

    async fn execute(&self, _arguments: Value) -> ToolExecutionResult {
        ToolExecutionResult::tool_error("glob requires session context")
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
        let Some(pattern) = arguments.get("pattern").and_then(Value::as_str) else {
            return ToolExecutionResult::tool_error("Missing required parameter: pattern");
        };
        let limit = match parse_limit(&arguments) {
            Ok(value) => value,
            Err(error) => return error,
        };
        let (directory, command) = match glob_command(pattern, limit) {
            Ok(query) => query,
            Err(error) => return error,
        };
        match exec_files(
            &config,
            context,
            Some(directory),
            |dir| format!("cd {dir} || exit 2; {command}"),
            SEARCH_TIMEOUT_MS,
        )
        .await
        {
            Ok((directory, response)) if response.exit_code == 0 => {
                let mut paths = response
                    .stdout
                    .lines()
                    .map(|line| search_result(&directory, line))
                    .collect::<Vec<_>>();
                let truncated = paths.len() > limit;
                paths.truncate(limit);
                ToolExecutionResult::success(json!({"paths": paths, "truncated": truncated}))
            }
            Ok((directory, response)) => exec_result(response, Some(&directory)),
            Err(error) => error,
        }
    }

    fn requires_context(&self) -> bool {
        true
    }
}

#[derive(Clone)]
pub struct EnvironmentGrepTool(Value);

impl EnvironmentGrepTool {
    pub fn new(config: Value) -> Self {
        Self(config)
    }
}

#[async_trait]
impl Tool for EnvironmentGrepTool {
    fn narrate(
        &self,
        tool_call: &everruns_contracts::tool_types::ToolCall,
        phase: everruns_core::tool_narration::ToolNarrationPhase,
        locale: Option<&str>,
        ctx: everruns_core::tool_narration::ToolNarrationContext<'_>,
    ) -> Option<String> {
        Some(everruns_core::tool_narration::narrate_grep_files(
            &tool_call.arguments,
            phase,
            locale,
            ctx,
        ))
    }

    fn name(&self) -> &str {
        "grep"
    }

    fn description(&self) -> &str {
        "Search UTF-8 files with an extended regular expression. Defaults to /repos on mounted sandboxes and /workspace elsewhere."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "pattern": {"type": "string"},
                "glob": {"type": "string"},
                "path": {"type": "string", "description": "Directory to search, e.g. /repos/app or /workspace/notes. Relative paths start in /workspace."},
                "limit": {"type": "integer", "minimum": 1, "maximum": MAX_SEARCH_LIMIT, "default": DEFAULT_SEARCH_LIMIT}
            },
            "required": ["pattern"],
            "additionalProperties": false
        })
    }

    fn hints(&self) -> everruns_contracts::tool_types::ToolHints {
        session_sandbox_tool_hints()
            .with_readonly(true)
            .with_idempotent(true)
    }

    async fn execute(&self, _arguments: Value) -> ToolExecutionResult {
        ToolExecutionResult::tool_error("grep requires session context")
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
        let Some(pattern) = arguments.get("pattern").and_then(Value::as_str) else {
            return ToolExecutionResult::tool_error("Missing required parameter: pattern");
        };
        let limit = match parse_limit(&arguments) {
            Ok(value) => value,
            Err(error) => return error,
        };
        let directory = match arguments.get("path") {
            None => None,
            Some(Value::String(path)) => match workspace_path(path) {
                Ok(path) => Some(path),
                Err(error) => return ToolExecutionResult::tool_error(error),
            },
            Some(_) => return ToolExecutionResult::tool_error("path must be a directory name"),
        };
        let command = grep_command(
            pattern,
            arguments.get("glob").and_then(Value::as_str),
            limit,
        );
        match exec_files(
            &config,
            context,
            directory.as_deref(),
            |dir| format!("cd {dir} || exit 2; {command}"),
            SEARCH_TIMEOUT_MS,
        )
        .await
        {
            Ok((directory, response)) if matches!(response.exit_code, 0 | 1) => {
                let mut matches = response
                    .stdout
                    .lines()
                    .map(|line| search_result(&directory, line))
                    .collect::<Vec<_>>();
                let truncated = matches.len() > limit;
                matches.truncate(limit);
                ToolExecutionResult::success(json!({"matches": matches, "truncated": truncated}))
            }
            Ok((directory, response)) => exec_result(response, Some(&directory)),
            Err(error) => error,
        }
    }

    fn requires_context(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use everruns_core::host::InMemorySessionStorageStore;
    use everruns_core::tools::Tool;

    use super::*;

    #[test]
    fn search_defaults_to_local_disk_and_preserves_the_display_root() {
        let mut instance = SessionSandboxInstance {
            workspace_path: Some("/home/daytona/workspace".into()),
            ..Default::default()
        };
        assert_eq!(search_directory(&instance, None).unwrap().0, "/workspace");
        assert_eq!(
            search_directory(&instance, Some("/repos/app")).unwrap().0,
            "/workspace/repos/app"
        );
        instance.metadata = json!({crate::session_sandbox::MOUNT_KEY: {"mode":"mount"}});
        assert_eq!(
            search_directory(&instance, None).unwrap(),
            ("/repos".into(), "/home/daytona/repos".into())
        );
        let (directory, provider) = search_directory(&instance, Some("/repos/app")).unwrap();
        assert_eq!(provider, "/home/daytona/repos/app");
        assert_eq!(
            search_result(&directory, "./.hidden:1:./match"),
            "/repos/app/.hidden:1:./match"
        );
        assert_eq!(
            search_directory(&instance, Some("/workspace")).unwrap().0,
            "/workspace"
        );
        assert!(search_directory(&instance, Some("/repos/../x")).is_err());
    }

    #[test]
    fn glob_and_grep_search_the_requested_tree_with_real_shell_commands() {
        let base = std::env::temp_dir().join(format!("search-{}", uuid::Uuid::new_v4()));
        let ws = base.join("workspace");
        let repo = base.join("repos/app");
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::write(ws.join("note.rs"), "TODO workspace").unwrap();
        std::fs::write(repo.join("main.rs"), "TODO ./repo").unwrap();
        let instance = SessionSandboxInstance {
            workspace_path: Some(ws.to_string_lossy().into_owned()),
            metadata: json!({crate::session_sandbox::MOUNT_KEY: {"mode":"mount"}}),
            ..Default::default()
        };
        let run = |dir: Option<&str>, cmd: &str| {
            let (display, resolved) = search_directory(&instance, dir).unwrap();
            let output = std::process::Command::new("sh")
                .arg("-c")
                .arg(cmd)
                .current_dir(resolved)
                .output()
                .unwrap();
            assert!(output.status.success());
            String::from_utf8(output.stdout)
                .unwrap()
                .lines()
                .map(|line| search_result(&display, line))
                .collect::<Vec<_>>()
        };
        let (dir, command) = glob_command("/repos/app/*.rs", 10).unwrap();
        assert_eq!(run(Some(dir), &command), ["/repos/app/main.rs"]);
        let (dir, command) = glob_command("*.rs", 10).unwrap();
        assert_eq!(run(Some(dir), &command), ["/workspace/note.rs"]);
        assert!(glob_command("/repos/../*.rs", 10).is_err());
        let command = grep_command("TODO", Some("*.rs"), 10);
        assert_eq!(run(None, &command), ["/repos/app/main.rs:1:TODO ./repo"]);
        assert_eq!(
            run(Some("/repos/app"), &command),
            ["/repos/app/main.rs:1:TODO ./repo"]
        );
        assert_eq!(
            run(Some("/workspace"), &command),
            ["/workspace/note.rs:1:TODO workspace"]
        );
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn maps_model_workspace_paths_to_the_provider_workspace() {
        let instance = SessionSandboxInstance {
            workspace_path: Some("/home/daytona/workspace".to_string()),
            ..Default::default()
        };
        assert_eq!(
            resolve_workspace_path(&instance, "/workspace/src/lib.rs").unwrap(),
            "/home/daytona/workspace/src/lib.rs"
        );
        assert!(resolve_workspace_path(&instance, "/workspace/../secret").is_err());
    }

    #[test]
    fn maps_shell_workspace_paths_without_rewriting_larger_tokens() {
        let command = "pwd; cat /workspace/a; cat '/workspace/b'; P=/workspace/c; echo /workspace-old https://example.test/workspace";
        assert_eq!(
            translate_workspace_command(command, "/home/daytona/workspace"),
            "pwd; cat /home/daytona/workspace/a; cat '/home/daytona/workspace/b'; P=/home/daytona/workspace/c; echo /workspace-old https://example.test/workspace"
        );
    }

    #[test]
    fn a_mounted_workspace_puts_repositories_at_slash_repos() {
        let mut instance = SessionSandboxInstance {
            workspace_path: Some("/home/daytona/workspace".to_string()),
            ..Default::default()
        };
        // Pushed to: no `/repos`, which stays a folder of the workspace.
        assert_eq!(repos_root(&instance), None);
        assert_eq!(
            resolve_workspace_path(&instance, "/repos/app").unwrap(),
            "/home/daytona/workspace/repos/app"
        );
        assert_eq!(
            translate_command("cd /repos/app", &instance),
            "cd /repos/app"
        );

        instance.metadata = serde_json::json!({
            crate::session_sandbox::MOUNT_KEY: { "mode": "mount", "mounted": true }
        });
        assert_eq!(
            repos_root(&instance).as_deref(),
            Some("/home/daytona/repos")
        );
        assert_eq!(
            resolve_workspace_path(&instance, "/repos/app/src").unwrap(),
            "/home/daytona/repos/app/src"
        );
        assert_eq!(
            resolve_workspace_path(&instance, "/repos").unwrap(),
            "/home/daytona/repos"
        );
        assert!(resolve_workspace_path(&instance, "/repos/../workspace").is_err());
        assert_eq!(
            translate_command(
                "cd /repos/app && cat /workspace/notes.md /repos-old",
                &instance
            ),
            "cd /home/daytona/repos/app && cat /home/daytona/workspace/notes.md /repos-old"
        );
        assert_eq!(
            canonicalize_output(
                "/home/daytona/repos/app\n/home/daytona/workspace/a",
                &instance
            ),
            "/repos/app\n/workspace/a"
        );
        // A workspace at the top level puts repositories at the top too.
        instance.workspace_path = Some("/workspace".to_string());
        assert_eq!(repos_root(&instance).as_deref(), Some("/repos"));
        assert_eq!(translate_command("ls /repos", &instance), "ls /repos");
    }

    #[test]
    fn canonicalizes_provider_workspace_in_command_output() {
        assert_eq!(
            canonicalize_workspace_output(
                "cwd=/home/daytona/workspace\n/home/daytona/workspace/src/main.rs\n",
                "/home/daytona/workspace",
            ),
            "cwd=/workspace\n/workspace/src/main.rs\n"
        );
    }

    /// Sandbox output is never persisted, so a cut must say so and the default
    /// must not be the 1 KiB persistence-first `auto` budget.
    #[test]
    fn sandbox_shell_output_is_not_cut_to_the_persisted_budget_and_says_when_cut() {
        let response = |stdout: &str, truncated: bool| SessionSandboxExecResponse {
            exit_code: 0,
            stdout: stdout.to_string(),
            stderr: String::new(),
            success: true,
            truncated,
            total_lines: 1,
            raw_output: None,
            hint: None,
        };
        assert_eq!(
            sandbox_exec_output_mode(&json!({"command": "ls"})),
            "normal"
        );
        assert_eq!(
            sandbox_exec_output_mode(&json!({"command": "ls", "output": "auto"})),
            "normal"
        );
        assert_eq!(
            sandbox_exec_output_mode(&json!({"command": "ls", "output": "full"})),
            "full"
        );

        let cut = exec_result(
            response("head\n\n[... 9000 bytes omitted ...]\n\ntail", true),
            None,
        );
        let ToolExecutionResult::Success(cut) = cut else {
            panic!("expected success, got {cut:?}");
        };
        assert!(cut["hint"].as_str().unwrap().contains("not saved"), "{cut}");

        let whole = exec_result(response("all of it", false), None);
        let ToolExecutionResult::Success(whole) = whole else {
            panic!("expected success, got {whole:?}");
        };
        assert!(whole["hint"].is_null(), "{whole}");
    }

    #[tokio::test]
    async fn bash_rejects_zero_timeout_before_provider_resolution() {
        let tool = EnvironmentBashTool::new(json!({"provider": "missing-provider"}));
        let context = ToolContext::new(everruns_contracts::typed_id::SessionId::new());

        let result = tool
            .execute_with_context(json!({"command": "echo hi", "timeout_ms": 0}), &context)
            .await;

        let ToolExecutionResult::ToolError(message) = result else {
            panic!("expected tool error, got {result:?}");
        };
        assert!(message.contains("timeout_ms must be a positive integer"));
    }

    #[tokio::test]
    async fn file_and_shell_tools_share_one_provider_workspace() {
        let context = ToolContext::with_storage_store(
            everruns_contracts::typed_id::SessionId::new(),
            Arc::new(InMemorySessionStorageStore::new()),
        );
        let config = json!({"provider": "core-test-session-sandbox"});

        let write = EnvironmentWriteFileTool::new(config.clone())
            .execute_with_context(
                json!({"path": "/workspace/proof.txt", "content": "same workspace"}),
                &context,
            )
            .await;
        assert!(
            matches!(write, ToolExecutionResult::Success(_)),
            "{write:?}"
        );

        let read = EnvironmentReadFileTool::new(config.clone())
            .execute_with_context(json!({"path": "/workspace/proof.txt"}), &context)
            .await;
        let ToolExecutionResult::Success(read) = read else {
            panic!("read_file failed: {read:?}");
        };
        assert_eq!(read["content"], "1|same workspace");

        let shell = EnvironmentBashTool::new(config)
            .execute_with_context(json!({"command": "cat /workspace/proof.txt"}), &context)
            .await;
        let ToolExecutionResult::Success(shell) = shell else {
            panic!("bash failed: {shell:?}");
        };
        assert_eq!(shell["stdout"], "same workspace");
    }
}
