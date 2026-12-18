// Portable Agent Plugins 1.1 hooks: the event objects handlers read on stdin,
// the portable tool profiles, and the output contract.
//
// Spec: https://agent-plugins.org/specification §7.3 (hooks) and §9 (plugin
// subprocess environment). Everruns maps the portable events onto its own
// hook points (`knowledge/runtime-resources/user-hooks.md`, "Portable plugin
// hooks"). Decisions:
//
// - Handlers run in the session's virtual shell (bashkit), not a host process:
//   the same sandbox and limits user hooks already have. `PLUGIN_ROOT` is a
//   read-only overlay of the plugin's text files; `PLUGIN_DATA` is a directory
//   in the session's files (state lives as long as the session's files do).
// - The event object follows the 1.1.0 producer schemas exactly: only fields
//   defined by 1.1.0, so handlers validating strictly still accept it.
// - Every failure (launch, nonzero exit, invalid output, timeout) is "no
//   result". Everruns never denies a prompt or tool call because a portable
//   handler failed; the spec permits it, but it would let a broken plugin
//   stop every session that attaches it.
// - `allow` from PreToolUse is accepted but does not skip approval prompts:
//   tool approval in Everruns is organization or agent policy, which the spec
//   lets a client keep requiring.
// - A tool profile is sent only when the tool's operation is known to match
//   it. Unknown tools carry native data only, as the spec requires.

use async_trait::async_trait;
use serde_json::{Map, Value, json};
use std::sync::Arc;

use crate::runtime::hook_executor::{
    BashExecOutput, BashHookDispatcher, ExecutorOpts, HookExecutor, HookPayload,
};
use crate::runtime::user_hook_types::{HookEvent, HookOutcome, PortableHookHandler};

/// Where a plugin's files appear inside the hook shell (`/.plugins/<name>`).
pub const PLUGIN_ROOT_DIR: &str = "/.plugins";
/// Where a plugin's writable data lives in the session files.
pub const PLUGIN_DATA_DIR: &str = "/.plugin-data";
/// The agent's working directory, reported as the event's `cwd`.
pub const AGENT_CWD: &str = "/workspace";

/// The plugin root a handler runs in.
pub fn plugin_root(plugin: &str) -> String {
    format!("{PLUGIN_ROOT_DIR}/{plugin}")
}

/// The plugin's persistent data directory.
pub fn plugin_data(plugin: &str) -> String {
    format!("{PLUGIN_DATA_DIR}/{plugin}")
}

/// Expand `${PLUGIN_ROOT}` and `${PLUGIN_DATA}` in one argument: textual,
/// single pass, non-recursive (§9.2). Other placeholder-like text stays.
pub fn expand_portable_arg(arg: &str, root: &str, data: &str) -> String {
    let mut out = String::with_capacity(arg.len());
    let mut rest = arg;
    while let Some(start) = rest.find("${PLUGIN_") {
        out.push_str(&rest[..start]);
        let tail = &rest[start..];
        if let Some(after) = tail.strip_prefix("${PLUGIN_ROOT}") {
            out.push_str(root);
            rest = after;
        } else if let Some(after) = tail.strip_prefix("${PLUGIN_DATA}") {
            out.push_str(data);
            rest = after;
        } else {
            out.push_str("${PLUGIN_");
            rest = &tail["${PLUGIN_".len()..];
        }
    }
    out.push_str(rest);
    out
}

/// One portable handler invocation, as the dispatcher runs it.
#[derive(Debug, Clone)]
pub struct PortableHookRun<'a> {
    pub session_id: crate::runtime::typed_id::SessionId,
    pub handler: &'a PortableHookHandler,
    /// Expanded arguments.
    pub args: Vec<String>,
    /// Absolute plugin root (`PLUGIN_ROOT`), also the working directory.
    pub root: String,
    /// Absolute plugin data directory (`PLUGIN_DATA`).
    pub data: String,
    /// The event object written to stdin.
    pub stdin: String,
}

/// Runs one portable handler through the session's hook dispatcher.
pub struct PortableHookExecutor {
    pub handler: PortableHookHandler,
    pub dispatcher: Arc<dyn BashHookDispatcher>,
}

#[async_trait]
impl HookExecutor for PortableHookExecutor {
    fn kind(&self) -> &'static str {
        "portable"
    }

    async fn run(&self, payload: HookPayload, opts: &ExecutorOpts) -> HookOutcome {
        let Some(input) = portable_hook_input(&payload) else {
            return HookOutcome::Error {
                message: format!(
                    "event `{}` has no portable hook contract",
                    payload.event.as_str()
                ),
            };
        };
        let root = plugin_root(&self.handler.plugin);
        let data = plugin_data(&self.handler.plugin);
        let run = PortableHookRun {
            session_id: payload.session_id,
            handler: &self.handler,
            args: self
                .handler
                .args
                .iter()
                .map(|arg| expand_portable_arg(arg, &root, &data))
                .collect(),
            root,
            data,
            stdin: input.to_string(),
        };
        match self.dispatcher.dispatch_portable(&run, opts).await {
            Ok(output) => parse_portable_output(payload.event, &output),
            Err(message) => HookOutcome::Error { message },
        }
    }
}

/// The 1.1.0 event object for a hook payload, or `None` for Everruns-only
/// events (`turn_end`, `session_end`).
pub fn portable_hook_input(payload: &HookPayload) -> Option<Value> {
    let data = &payload.data;
    let mut input = Map::new();
    let name = match payload.event {
        HookEvent::SessionStart => "SessionStart",
        HookEvent::UserPromptSubmit => "UserPromptSubmit",
        HookEvent::PreToolUse => "PreToolUse",
        HookEvent::PostToolUse => "PostToolUse",
        HookEvent::Stop => "Stop",
        HookEvent::TurnEnd | HookEvent::SessionEnd => return None,
    };
    input.insert("hook_event_name".into(), json!(name));
    input.insert("session_id".into(), json!(payload.session_id.to_string()));
    input.insert("cwd".into(), json!(AGENT_CWD));
    match payload.event {
        HookEvent::UserPromptSubmit => {
            let prompt = data.get("message").and_then(Value::as_str).unwrap_or("");
            input.insert("prompt".into(), json!(prompt));
        }
        HookEvent::PreToolUse | HookEvent::PostToolUse => {
            let tool_name = data.get("tool_name").and_then(Value::as_str)?;
            let tool_use_id = data.get("tool_call_id").and_then(Value::as_str)?;
            let arguments = data.get("arguments").cloned().unwrap_or(Value::Null);
            input.insert("tool_use_id".into(), json!(tool_use_id));
            input.insert("tool_name".into(), json!(tool_name));
            input.insert("tool_input".into(), arguments.clone());
            let result = (payload.event == HookEvent::PostToolUse).then(|| native_result(data));
            if let Some(result) = &result {
                input.insert("tool_result".into(), result.clone());
            }
            let outcome = result.as_ref().map(|_| ToolOutcome::of(data));
            if let Some(profile) = tool_profile(tool_name, &arguments, outcome.as_ref()) {
                input.insert("tool_profile".into(), profile);
            }
        }
        HookEvent::Stop => {
            let active = data
                .get("continuation_active")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            input.insert("continuation_active".into(), json!(active));
        }
        _ => {}
    }
    Some(Value::Object(input))
}

/// The completed native result: the tool's result, or its error.
fn native_result(data: &Value) -> Value {
    match (
        data.get("result"),
        data.get("error").and_then(Value::as_str),
    ) {
        (_, Some(error)) => json!({ "error": error }),
        (Some(result), None) if !result.is_null() => result.clone(),
        _ => json!({}),
    }
}

/// What a completed call returned, for the result half of a profile.
#[derive(Debug, Clone)]
pub struct ToolOutcome {
    pub result: Value,
    pub error: Option<String>,
}

impl ToolOutcome {
    fn of(data: &Value) -> Self {
        Self {
            result: data.get("result").cloned().unwrap_or(Value::Null),
            error: data
                .get("error")
                .and_then(Value::as_str)
                .map(str::to_string),
        }
    }
}

/// The portable profile for an Everruns tool call, or `None` when the call is
/// not known to match one. `outcome` is `Some` for PostToolUse, where the
/// whole profile is omitted if its result half cannot be built.
pub fn tool_profile(tool_name: &str, args: &Value, outcome: Option<&ToolOutcome>) -> Option<Value> {
    if let Some((_, mcp_tool)) = crate::runtime::mcp_server::parse_mcp_tool_name(tool_name) {
        let arguments = match args {
            Value::Object(_) => args.clone(),
            Value::Null => json!({}),
            _ => return None,
        };
        let input = json!({ "name": mcp_tool, "arguments": arguments });
        return match outcome {
            None => Some(json!({ "name": "mcp", "input": input })),
            Some(outcome) => {
                let result = mcp_result(outcome)?;
                Some(json!({ "name": "mcp", "input": input, "result": result }))
            }
        };
    }
    let path = |key: &str| {
        args.get(key)
            .and_then(Value::as_str)
            .filter(|path| !path.is_empty())
            .map(absolute_path)
    };
    let (name, input) = match tool_name {
        "bash" => (
            "shell",
            json!({ "command": args.get("command").and_then(Value::as_str)? }),
        ),
        "read_file" => ("file.read", json!({ "path": path("path")? })),
        "write_file" => (
            "file.modify",
            json!({ "operations": [{ "kind": "write", "path": path("path")? }] }),
        ),
        "edit_file" => (
            "file.modify",
            json!({ "operations": [{ "kind": "edit", "path": path("path")? }] }),
        ),
        "delete_file" => (
            "file.modify",
            json!({ "operations": [{ "kind": "delete", "path": path("path")? }] }),
        ),
        "web_fetch" => (
            "web.fetch",
            json!({ "url": args.get("url").and_then(Value::as_str).filter(|u| !u.is_empty())? }),
        ),
        "web_search" => {
            let queries: Vec<&str> = match (args.get("queries"), args.get("query")) {
                (Some(Value::Array(items)), _) => items.iter().filter_map(Value::as_str).collect(),
                (_, Some(Value::String(query))) => vec![query.as_str()],
                _ => Vec::new(),
            };
            if queries.is_empty() {
                return None;
            }
            ("web.search", json!({ "queries": queries }))
        }
        _ => return None,
    };
    let Some(outcome) = outcome else {
        return Some(json!({ "name": name, "input": input }));
    };
    let result = match name {
        "shell" => shell_result(outcome)?,
        "file.read" => file_read_result(outcome)?,
        "file.modify" => match &outcome.error {
            Some(error) => json!({ "error": error }),
            None => json!({}),
        },
        "web.fetch" => web_fetch_result(outcome)?,
        "web.search" => web_search_result(outcome)?,
        _ => return None,
    };
    Some(json!({ "name": name, "input": input, "result": result }))
}

/// Agent paths are relative to the workspace when not absolute.
fn absolute_path(path: &str) -> String {
    if path.starts_with('/') {
        path.to_string()
    } else {
        format!("{AGENT_CWD}/{}", path.trim_start_matches("./"))
    }
}

fn shell_result(outcome: &ToolOutcome) -> Option<Value> {
    // A shell that failed to run has no exit status; the profile is omitted.
    let exit_code = outcome.result.get("exit_code").and_then(Value::as_i64)?;
    let text = |key: &str| {
        outcome
            .result
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or("")
    };
    Some(json!({
        "output": format!("{}{}", text("stdout"), text("stderr")),
        "exit_code": exit_code,
    }))
}

fn file_read_result(outcome: &ToolOutcome) -> Option<Value> {
    if let Some(error) = &outcome.error {
        return Some(json!({ "error": error }));
    }
    let content = outcome.result.get("content").and_then(Value::as_str)?;
    Some(json!({ "content": [{ "type": "text", "text": content }] }))
}

fn web_fetch_result(outcome: &ToolOutcome) -> Option<Value> {
    let status = outcome
        .result
        .get("status_code")
        .or_else(|| outcome.result.get("status"))
        .and_then(Value::as_u64)
        .filter(|status| (100..=599).contains(status))?;
    let text = outcome
        .result
        .get("content")
        .and_then(Value::as_str)
        .unwrap_or("");
    Some(json!({ "status_code": status, "content": [{ "type": "text", "text": text }] }))
}

fn web_search_result(outcome: &ToolOutcome) -> Option<Value> {
    if let Some(error) = &outcome.error {
        return Some(json!({ "error": error }));
    }
    let results = outcome.result.get("results").and_then(Value::as_array)?;
    let items: Vec<Value> = results
        .iter()
        .filter_map(|item| {
            let url = item.get("url").and_then(Value::as_str)?;
            let title = item.get("title").and_then(Value::as_str).unwrap_or("");
            let mut out = json!({ "url": url, "title": title });
            if let Some(snippet) = item
                .get("snippet")
                .or_else(|| item.get("description"))
                .and_then(Value::as_str)
            {
                out["snippet"] = json!(snippet);
            }
            Some(out)
        })
        .collect();
    Some(json!({ "items": items }))
}

fn mcp_result(outcome: &ToolOutcome) -> Option<Value> {
    // Only a result already shaped as an MCP CallToolResult is passed through.
    let content = outcome.result.get("content").and_then(Value::as_array)?;
    let mut result = json!({ "content": content });
    if let Some(structured) = outcome.result.get("structuredContent") {
        result["structuredContent"] = structured.clone();
    }
    if outcome.error.is_some() || outcome.result.get("isError") == Some(&json!(true)) {
        result["isError"] = json!(true);
    }
    Some(result)
}

/// Parse a handler's output under the portable contract (§7.3.3).
pub fn parse_portable_output(event: HookEvent, output: &BashExecOutput) -> HookOutcome {
    if output.exit_code != 0 {
        let stderr = output.stderr.trim();
        return HookOutcome::Error {
            message: if stderr.is_empty() {
                format!("handler exited with status {}", output.exit_code)
            } else {
                format!(
                    "handler exited with status {}: {}",
                    output.exit_code,
                    first_chars(stderr, 500)
                )
            },
        };
    }
    let trimmed = output
        .stdout
        .trim_matches(|c| matches!(c, ' ' | '\t' | '\n' | '\r'));
    if trimmed.is_empty() {
        return HookOutcome::Allow;
    }
    let invalid = |why: &str| HookOutcome::Error {
        message: format!("invalid {} output: {why}", event.as_str()),
    };
    let Ok(Value::Object(object)) = serde_json::from_str::<Value>(trimmed) else {
        return invalid("expected one JSON object");
    };
    let text = |key: &str| {
        object
            .get(key)
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
    };
    let keys: Vec<&str> = object.keys().map(String::as_str).collect();
    let only = |allowed: &[&str]| {
        keys.len() == allowed.len() && keys.iter().all(|key| allowed.contains(key))
    };
    let decision = object.get("decision").and_then(Value::as_str);
    match event {
        HookEvent::SessionStart | HookEvent::PostToolUse => match text("additional_context") {
            Some(context) if only(&["additional_context"]) => HookOutcome::Context {
                additional_context: context,
            },
            _ => invalid("expected only a nonempty additional_context"),
        },
        HookEvent::UserPromptSubmit => {
            if only(&["additional_context"])
                && let Some(context) = text("additional_context")
            {
                return HookOutcome::Context {
                    additional_context: context,
                };
            }
            match (decision, text("reason")) {
                (Some("deny"), Some(reason)) if only(&["decision", "reason"]) => {
                    HookOutcome::Block {
                        reason,
                        user_message: None,
                    }
                }
                _ => invalid("expected additional_context or a deny decision with a reason"),
            }
        }
        HookEvent::PreToolUse => match (decision, text("reason")) {
            (Some("allow"), _) if only(&["decision"]) => HookOutcome::Allow,
            (Some("deny"), Some(reason)) if only(&["decision", "reason"]) => HookOutcome::Block {
                reason,
                user_message: None,
            },
            _ => invalid("expected an allow decision, or a deny decision with a reason"),
        },
        HookEvent::Stop => match (decision, text("reason")) {
            (Some("continue"), Some(reason)) if only(&["decision", "reason"]) => {
                HookOutcome::Continue { reason }
            }
            _ => invalid("expected a continue decision with a reason"),
        },
        HookEvent::TurnEnd | HookEvent::SessionEnd => invalid("no portable contract"),
    }
}

fn first_chars(text: &str, max: usize) -> &str {
    match text.char_indices().nth(max) {
        Some((end, _)) => &text[..end],
        None => text,
    }
}

#[cfg(test)]
#[path = "portable_hooks_tests.rs"]
mod tests;
