//! Protocol v1 shapes into their v2 form.

use everruns_contracts::error_causes::WithCauses as _;
use std::collections::HashSet;

use agent_client_protocol::v1::schema as v1s;
use agent_client_protocol::v2::schema as s;
use everruns_core::ScopedMcpServers;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use super::link::LinkSession;
use crate::acp::server::{http_server, stdio_server};
use crate::acp::{internal_error, invalid_params};

/// The id of the one plan a session has: its todo list.
const PLAN_ID: &str = "todos";

/// Serialize one protocol's value and read it back as the other's. Used only
/// where the two versions share a wire shape; a mismatch is an internal error,
/// and the translation tests pin each shape sent.
pub(super) fn convert<A: Serialize, B: DeserializeOwned>(
    value: &A,
) -> Result<B, agent_client_protocol::Error> {
    let value = serde_json::to_value(value).map_err(|e| internal_error(e.to_string()))?;
    serde_json::from_value(value).map_err(|e| internal_error(e.to_string()))
}

/// Translate one v1 `session/update` into its v2 form: usually one update,
/// none for updates v2 dropped (`current_mode_update`: the `mode` config
/// option replaces it), two when a replayed message opens with its marker.
pub(super) fn translate_update(
    state: &mut LinkSession,
    update: v1s::SessionUpdate,
    mut new_id: impl FnMut() -> String,
) -> Result<Vec<s::SessionUpdate>, agent_client_protocol::Error> {
    let mut value = serde_json::to_value(&update).map_err(|e| internal_error(e.to_string()))?;
    let kind = value
        .get("sessionUpdate")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let Some(object) = value.as_object_mut() else {
        return Ok(Vec::new());
    };
    let mut before = None;
    match kind.as_str() {
        "agent_message_chunk" | "agent_thought_chunk" | "user_message_chunk" => {
            let (open, whole) = match kind.as_str() {
                "agent_message_chunk" => (&mut state.agent_message, "agent_message"),
                "agent_thought_chunk" => (&mut state.agent_thought, "agent_thought"),
                _ => (&mut state.user_message, "user_message"),
            };
            let provided = object
                .get("messageId")
                .and_then(Value::as_str)
                .map(str::to_string);
            let opened = provided
                .as_ref()
                .map_or_else(|| open.is_none(), |id| open.as_ref() != Some(id));
            if let Some(id) = provided {
                *open = Some(id);
            }
            let id = open
                .get_or_insert_with(|| {
                    object
                        .get("messageId")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                        .unwrap_or_else(&mut new_id)
                })
                .clone();
            if opened && state.replaying {
                before = Some(json!({ "sessionUpdate": whole, "messageId": id, "content": [] }));
            }
            // A different kind of chunk starts a new message of its own.
            if kind != "agent_message_chunk"
                && let Some(closed) = state.agent_message.take()
            {
                state.last_agent_message = Some(closed);
            }
            if kind != "agent_thought_chunk" {
                state.agent_thought = None;
            }
            if kind != "user_message_chunk" {
                state.user_message = None;
            }
            // v1 may carry its own optional id; v2 requires the link's.
            object.insert("messageId".into(), Value::String(id));
        }
        "tool_call" | "tool_call_update" => {
            state.close_messages();
            // v2 has no separate create: the first upsert for an id creates it.
            object.insert("sessionUpdate".into(), json!("tool_call_update"));
            let id = object
                .get("toolCallId")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            // A concrete content array replaces the call's content, so it
            // keeps the terminal and gains the edit's diff.
            if let Some(Value::Array(content)) = object.get_mut("content") {
                if let Some(diff) = state.diffs.remove(&id) {
                    content.insert(0, diff);
                }
                if state.terminals.contains_key(&id) {
                    content.insert(0, json!({ "type": "terminal", "terminalId": id }));
                }
            }
            let status = object
                .get("status")
                .and_then(Value::as_str)
                .map(str::to_string);
            let status = status.as_deref();
            if matches!(status, Some("completed" | "failed")) {
                // A final status ends every control the call offered.
                if state.terminals.contains_key(&id) {
                    object.insert("capabilities".into(), Value::Null);
                }
                if status == Some("failed") && state.cancelled.remove(&id) {
                    object.insert("status".into(), json!("cancelled"));
                }
            }
        }
        "plan" => {
            state.close_messages();
            let entries = object.remove("entries").unwrap_or_else(|| json!([]));
            let meta = object.remove("_meta");
            object.clear();
            object.insert("sessionUpdate".into(), json!("plan_update"));
            object.insert(
                "plan".into(),
                json!({ "type": "items", "planId": PLAN_ID, "entries": entries }),
            );
            if let Some(meta) = meta {
                object.insert("_meta".into(), meta);
            }
        }
        "available_commands_update" => {
            if let Some(Value::Array(commands)) = object.get_mut("availableCommands") {
                for command in commands {
                    v2_command(command);
                }
            }
        }
        "config_option_update" => {
            if let Some(Value::Array(options)) = object.get_mut("configOptions") {
                for option in options {
                    v2_config_option(option);
                }
            }
        }
        "session_info_update"
        | "usage_update"
        | "notice"
        | "compaction_update"
        | "subagent_update"
        | "cursor_update"
        | "session_rewound"
        | "plan_update" => {}
        // v2 removed modes; the `mode` config option carries the level.
        "current_mode_update" => return Ok(Vec::new()),
        other => {
            tracing::debug!(kind = other, "acp v2: dropping update with no v2 form");
            return Ok(Vec::new());
        }
    }
    let mut updates = Vec::new();
    for value in before.into_iter().chain(std::iter::once(value)) {
        updates.push(
            serde_json::from_value(value).map_err(|e| internal_error(format!("{kind}: {e}")))?,
        );
    }
    Ok(updates)
}

/// v1 command → v2: commands and their input gain a `type` discriminator.
fn v2_command(command: &mut Value) {
    let Some(command) = command.as_object_mut() else {
        return;
    };
    command.insert("type".into(), json!("command"));
    if let Some(Value::Object(input)) = command.get_mut("input")
        && !input.contains_key("type")
    {
        input.insert("type".into(), json!("text"));
    }
}

/// v1 config option → v2: `id` is `configId` and a group's `group` is `groupId`.
fn v2_config_option(option: &mut Value) {
    let Some(option) = option.as_object_mut() else {
        return;
    };
    if let Some(id) = option.remove("id") {
        option.insert("configId".into(), id);
    }
    if let Some(Value::Array(entries)) = option.get_mut("options") {
        for entry in entries {
            if let Some(entry) = entry.as_object_mut()
                && let Some(group) = entry.remove("group")
            {
                entry.insert("groupId".into(), group);
            }
        }
    }
}

pub(super) fn config_options(
    options: Vec<v1s::SessionConfigOption>,
) -> Vec<s::SessionConfigOption> {
    options
        .into_iter()
        .filter_map(|option| {
            let mut value = serde_json::to_value(option).ok()?;
            v2_config_option(&mut value);
            serde_json::from_value(value)
                .inspect_err(|err| tracing::warn!(error = %err.with_causes(), "acp v2: config option did not convert"))
                .ok()
        })
        .collect()
}

pub(super) fn available_commands(commands: Vec<v1s::AvailableCommand>) -> Vec<s::AvailableCommand> {
    commands
        .into_iter()
        .filter_map(|command| {
            let mut value = serde_json::to_value(command).ok()?;
            v2_command(&mut value);
            serde_json::from_value(value)
                .inspect_err(|err| tracing::warn!(error = %err.with_causes(), "acp v2: command did not convert"))
                .ok()
        })
        .collect()
}

/// v2 prompt content → the v1 blocks the core reads. Same wire shape.
pub(super) fn prompt_blocks(
    blocks: &[s::ContentBlock],
) -> Result<Vec<v1s::ContentBlock>, agent_client_protocol::Error> {
    if blocks.is_empty() {
        return Err(invalid_params(
            "prompt must contain at least one content block",
        ));
    }
    blocks
        .iter()
        .map(|block| match block {
            s::ContentBlock::Text(_)
            | s::ContentBlock::ResourceLink(_)
            | s::ContentBlock::Resource(_)
            | s::ContentBlock::Image(_) => {
                convert(block).map_err(|e| invalid_params(e.message.clone()))
            }
            _ => Err(invalid_params("unsupported prompt content type")),
        })
        .collect()
}

pub(super) fn scoped_mcp_servers(
    servers: &[s::McpServer],
) -> Result<ScopedMcpServers, agent_client_protocol::Error> {
    let mut scoped = ScopedMcpServers::new();
    let mut names = HashSet::new();
    for server in servers {
        let (name, entry) = match server {
            s::McpServer::Http(http) => {
                let headers = http.headers.iter();
                (
                    http.name.clone(),
                    http_server(
                        &http.url,
                        headers.map(|header| (header.name.clone(), header.value.clone())),
                    ),
                )
            }
            s::McpServer::Stdio(stdio) if stdio.command.0.is_absolute() => {
                let env = stdio.env.iter();
                (
                    stdio.name.clone(),
                    stdio_server(
                        &stdio.command.0,
                        &stdio.args,
                        env.map(|variable| (variable.name.clone(), variable.value.clone())),
                    ),
                )
            }
            s::McpServer::Stdio(_) => {
                return Err(invalid_params("MCP stdio command must be an absolute path"));
            }
            _ => return Err(invalid_params("unsupported MCP server transport")),
        };
        if !names.insert(name.clone()) {
            return Err(invalid_params(format!(
                "duplicate mcp server name `{name}`"
            )));
        }
        scoped.insert(name, entry);
    }
    Ok(scoped)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::acp::v2::activity;
    use std::sync::atomic::{AtomicU64, Ordering};

    #[test]
    fn editor_updates_survive_v2_translation() {
        let updates = [
            v1s::SessionUpdate::UsageUpdate(v1s::UsageUpdate::new(131, 200)),
            v1s::SessionUpdate::CompactionUpdate(v1s::CompactionUpdate::new(
                "compact",
                v1s::CompactionStatus::Completed,
            )),
            v1s::SessionUpdate::Notice(v1s::Notice::new(
                v1s::NoticeSeverity::Info,
                "checkpoint saved",
            )),
            v1s::SessionUpdate::PlanUpdate(v1s::PlanUpdate::new(v1s::PlanUpdateContent::markdown(
                "design", "# Design",
            ))),
        ];
        for update in updates {
            let expected = json!(&update);
            let actual = translate(&mut LinkSession::default(), update);
            assert_eq!(actual, expected);
        }
    }
    fn translate(state: &mut LinkSession, update: v1s::SessionUpdate) -> Value {
        let mut updates = translate_all(state, update);
        assert_eq!(updates.len(), 1, "one v2 update: {updates:?}");
        updates.remove(0)
    }

    fn translate_all(state: &mut LinkSession, update: v1s::SessionUpdate) -> Vec<Value> {
        // Ids come from the link's counter; a fresh one per call is enough
        // to tell an open message (same id) from a new one.
        static NEXT: AtomicU64 = AtomicU64::new(1);
        translate_update(state, update, || {
            format!("id{}", NEXT.fetch_add(1, Ordering::Relaxed))
        })
        .expect("translates")
        .into_iter()
        .map(|update| serde_json::to_value(update).unwrap())
        .collect()
    }

    fn text(text: &str) -> v1s::ContentChunk {
        v1s::ContentChunk::new(v1s::ContentBlock::Text(v1s::TextContent::new(text)))
    }

    #[test]
    fn chunks_share_a_message_id_until_another_update_closes_it() {
        let mut state = LinkSession::default();
        let first = translate(&mut state, v1s::SessionUpdate::AgentMessageChunk(text("a")));
        let second = translate(&mut state, v1s::SessionUpdate::AgentMessageChunk(text("b")));
        assert_eq!(first["messageId"], second["messageId"]);
        assert_eq!(first["sessionUpdate"], "agent_message_chunk");

        let tool = translate(
            &mut state,
            v1s::SessionUpdate::ToolCall(v1s::ToolCall::new("call_1", "Read file")),
        );
        assert_eq!(tool["sessionUpdate"], "tool_call_update");
        assert_eq!(tool["toolCallId"], "call_1");
        assert_eq!(tool["title"], "Read file");

        let after = translate(&mut state, v1s::SessionUpdate::AgentMessageChunk(text("c")));
        assert_ne!(
            after["messageId"], first["messageId"],
            "the tool call closed it"
        );

        let thought = translate(&mut state, v1s::SessionUpdate::AgentThoughtChunk(text("t")));
        let resumed = translate(&mut state, v1s::SessionUpdate::AgentMessageChunk(text("d")));
        assert_ne!(thought["messageId"], after["messageId"]);
        assert_ne!(
            resumed["messageId"], after["messageId"],
            "a thought closes it too"
        );
    }

    #[test]
    fn plan_becomes_an_items_plan_update() {
        let mut state = LinkSession::default();
        let plan = translate(
            &mut state,
            v1s::SessionUpdate::Plan(v1s::Plan::new(vec![v1s::PlanEntry::new(
                "write tests",
                v1s::PlanEntryPriority::Medium,
                v1s::PlanEntryStatus::InProgress,
            )])),
        );
        assert_eq!(plan["sessionUpdate"], "plan_update");
        assert_eq!(plan["plan"]["type"], "items");
        assert_eq!(plan["plan"]["planId"], PLAN_ID);
        assert_eq!(plan["plan"]["entries"][0]["content"], "write tests");
    }

    #[test]
    fn commands_and_config_options_gain_v2_discriminators() {
        let mut state = LinkSession::default();
        let commands = translate(
            &mut state,
            v1s::SessionUpdate::AvailableCommandsUpdate(v1s::AvailableCommandsUpdate::new(vec![
                v1s::AvailableCommand::new("setup", "Connect a provider").input(
                    v1s::AvailableCommandInput::Unstructured(v1s::UnstructuredCommandInput::new(
                        "provider",
                    )),
                ),
            ])),
        );
        let command = &commands["availableCommands"][0];
        assert_eq!(command["type"], "command");
        assert_eq!(command["input"]["type"], "text");
        assert_eq!(command["input"]["hint"], "provider");

        let options = translate(
            &mut state,
            v1s::SessionUpdate::ConfigOptionUpdate(v1s::ConfigOptionUpdate::new(vec![
                v1s::SessionConfigOption::select(
                    "mode",
                    "Approval",
                    "normal",
                    vec![v1s::SessionConfigSelectOption::new("normal", "Normal")],
                )
                .category(v1s::SessionConfigOptionCategory::Mode),
            ])),
        );
        let option = &options["configOptions"][0];
        assert_eq!(option["configId"], "mode");
        assert_eq!(option["category"], "mode");
        assert_eq!(option["currentValue"], "normal");
    }

    #[test]
    fn mode_updates_have_no_v2_form() {
        let mut state = LinkSession::default();
        let update = translate_update(
            &mut state,
            v1s::SessionUpdate::CurrentModeUpdate(v1s::CurrentModeUpdate::new("off")),
            || "id".into(),
        )
        .unwrap();
        assert!(update.is_empty());
    }

    #[test]
    fn replayed_messages_open_with_an_empty_whole_message() {
        let mut state = LinkSession {
            replaying: true,
            ..LinkSession::default()
        };
        let first = translate_all(&mut state, v1s::SessionUpdate::AgentMessageChunk(text("a")));
        assert_eq!(first.len(), 2);
        assert_eq!(first[0]["sessionUpdate"], "agent_message");
        assert_eq!(first[0]["messageId"], first[1]["messageId"]);
        assert_eq!(first[1]["sessionUpdate"], "agent_message_chunk");
        let next = translate_all(&mut state, v1s::SessionUpdate::AgentMessageChunk(text("b")));
        assert_eq!(next.len(), 1, "the open message takes more chunks");
    }

    #[test]
    fn a_completed_edit_carries_its_diff_and_a_shell_call_its_terminal() {
        let mut state = LinkSession::default();
        state
            .diffs
            .insert("edit".into(), json!({ "type": "diff", "changes": [] }));
        state.terminals.insert("sh".into(), b"out".to_vec());
        let done = |id: &str| {
            v1s::SessionUpdate::ToolCallUpdate(v1s::ToolCallUpdate::new(
                id.to_string(),
                v1s::ToolCallUpdateFields::new()
                    .status(v1s::ToolCallStatus::Completed)
                    .content(vec![v1s::ToolCallContent::from("done")]),
            ))
        };
        let edit = translate(&mut state, done("edit"));
        assert_eq!(edit["content"][0]["type"], "diff");
        assert_eq!(edit["content"][1]["type"], "content");
        let shell = translate(&mut state, done("sh"));
        assert_eq!(shell["content"][0]["type"], "terminal");
        assert_eq!(shell["content"][0]["terminalId"], "sh");
    }

    #[test]
    fn link_only_updates_parse_as_v2() {
        // The updates the link writes as JSON, so a schema change fails here
        // rather than being dropped with a warning at runtime.
        for update in [
            json!({ "sessionUpdate": "terminal_update", "terminalId": "t", "command": "ls", "cwd": "/w",
                    "capabilities": { "cancel": {} } }),
            json!({ "sessionUpdate": "terminal_update", "terminalId": "t",
                    "output": { "data": activity::base64(b"hi") }, "exitStatus": { "exitCode": 0 },
                    "capabilities": null }),
            json!({ "sessionUpdate": "terminal_update", "terminalId": "t",
                    "exitStatus": { "signal": "SIGKILL" }, "capabilities": null }),
            json!({ "sessionUpdate": "terminal_output_chunk", "terminalId": "t", "data": "aGk=" }),
            json!({ "sessionUpdate": "tool_call_update", "toolCallId": "t", "name": "bash",
                    "content": [{ "type": "terminal", "terminalId": "t" }],
                    "capabilities": { "cancel": {} } }),
            json!({ "sessionUpdate": "tool_call_content_chunk", "toolCallId": "t",
                    "content": { "type": "content", "content": { "type": "text", "text": "x" } } }),
            json!({ "sessionUpdate": "agent_message", "messageId": "m",
                    "content": [{ "type": "text", "text": "redacted" }] }),
            json!({ "sessionUpdate": "tool_call_update", "toolCallId": "e",
                    "content": [{ "type": "diff", "changes": [{ "operation": "modify", "path": "/w/a", "fileType": "text" }],
                                  "patch": { "format": "git_patch", "text": "diff --git a/w/a b/w/a\n" } }] }),
        ] {
            let parsed: s::SessionUpdate = serde_json::from_value(update.clone())
                .unwrap_or_else(|err| panic!("{update}: {err}"));
            let round = serde_json::to_value(parsed).unwrap();
            assert_eq!(round["sessionUpdate"], update["sessionUpdate"]);
            // Malformed controls fall back to none, so check they survive.
            assert_eq!(
                round.get("capabilities"),
                update.get("capabilities"),
                "{update}"
            );
            assert_eq!(
                round.get("exitStatus"),
                update.get("exitStatus"),
                "{update}"
            );
        }
    }

    #[test]
    fn a_cancelled_shell_call_ends_cancelled_without_controls() {
        let mut state = LinkSession::default();
        state.terminals.insert("sh".into(), Vec::new());
        state.terminals.insert("other".into(), Vec::new());
        state.cancelled.insert("sh".into());
        let failed = |id: &str| {
            v1s::SessionUpdate::ToolCallUpdate(v1s::ToolCallUpdate::new(
                id.to_string(),
                v1s::ToolCallUpdateFields::new().status(v1s::ToolCallStatus::Failed),
            ))
        };
        let shell = translate(&mut state, failed("sh"));
        assert_eq!(shell["status"], "cancelled");
        assert_eq!(shell.get("capabilities"), Some(&Value::Null));
        assert!(!state.cancelled.contains("sh"));
        let other = translate(&mut state, failed("other"));
        assert_eq!(
            other["status"], "failed",
            "only a cancelled call reads cancelled"
        );
    }

    #[test]
    fn duplicate_mcp_server_names_are_invalid_params() {
        let server = s::McpServer::Http(s::McpServerHttp::new("docs", "https://example.com/mcp"));
        let err = scoped_mcp_servers(&[server.clone(), server]).unwrap_err();
        assert_eq!(err.code, agent_client_protocol::ErrorCode::INVALID_PARAMS);
    }
}
