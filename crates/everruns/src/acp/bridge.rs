//! Translation from everruns runtime events into ACP `session/update`s.
//!
//! The runtime emits a rich event stream (reasoning deltas and summaries,
//! message deltas, tool lifecycle, todo writes). ACP wants a narrower
//! vocabulary: assistant message chunks, thought chunks, tool calls,
//! tool-call updates, plans, and session metadata.
//! [`Translator`] is the pure, per-turn state machine that performs that
//! mapping. Keeping it free of I/O is what makes the wire behaviour fully
//! unit-testable without a live model.

use std::collections::HashSet;

use everruns_core::events::Event as RuntimeEvent;
use everruns_core::{ContentPart, RuntimeMessageRole};
use everruns_core::{EventData, ToolCompletedData};
use serde_json::Value;

use super::host::TurnText;
use super::protocol::{
    self, ContentBlock, ImageContent, Plan, PlanEntry, PlanEntryPriority, PlanEntryStatus,
    SessionInfoUpdate, SessionUpdate, ToolCall, ToolCallContent, ToolCallStatus, ToolCallUpdate,
    ToolCallUpdateFields, ToolKind,
};
use super::text::{result_value, truncated};

/// The runtime's todo tool. write_todos updates are surfaced as ACP plans
/// rather than opaque tool calls so clients render them in their plan UI.
const WRITE_TODOS: &str = "write_todos";

/// Turns runtime events into protocol updates for one turn or one replay.
///
/// Make a new one for each, so that what was streamed and seen starts empty.
pub struct Translator {
    /// v2 already sends shell output through an agent-owned terminal.
    pub(super) terminal_updates: bool,
    /// The host's words.
    pub(super) text: Box<dyn TurnText>,
    /// Text of the message so far while none of it was sent.
    held: String,
    /// Whether the in-flight assistant message has streamed any delta. When
    /// a provider streams (Anthropic), we forward deltas and suppress the
    /// terminal full-text chunk to avoid duplication. When it does not
    /// (fixed llmsim, some OpenAI paths), we synthesise one chunk from the
    /// completed message instead.
    current_message_streamed: bool,
    /// Event ids already translated. The runtime can redeliver the same
    /// event across the live broadcast and the catch-up drain; dedup keeps
    /// the client from seeing doubles.
    seen: HashSet<String>,
    /// Tool calls already introduced to the client. Persisted history keeps
    /// completed assistant messages and tool completions, but not the
    /// transient `tool.started` events used by the live bridge.
    started_tool_calls: HashSet<String>,
    previewed_shell_calls: HashSet<String>,
    running: std::collections::BTreeMap<String, String>,
    /// Replay mode is used only for `session/load`, where ACP requires the
    /// agent to stream the historical user turns back to the client. Live
    /// `session/prompt` handling leaves this off because the client already
    /// has the prompt it just sent.
    replay_history: bool,
}

impl Translator {
    pub(super) fn progress(&self, elapsed: u64) -> Option<String> {
        if self.running.is_empty() || self.current_message_streamed {
            return None;
        }
        let names = self
            .running
            .values()
            .take(3)
            .cloned()
            .collect::<Vec<_>>()
            .join(", ");
        Some(format!(
            "\n\nTurn elapsed {elapsed}s. Running tools ({}): {names}.\n\n",
            self.running.len()
        ))
    }

    /// For a live turn: the client has the prompt already.
    pub fn new(text: Box<dyn TurnText>) -> Self {
        Self {
            terminal_updates: false,
            text,
            held: String::new(),
            current_message_streamed: false,
            seen: HashSet::new(),
            started_tool_calls: HashSet::new(),
            previewed_shell_calls: HashSet::new(),
            running: Default::default(),
            replay_history: false,
        }
    }

    /// For history sent to a client that opens the session again: includes
    /// the person's messages.
    pub fn for_replay(text: Box<dyn TurnText>) -> Self {
        Self {
            replay_history: true,
            ..Self::new(text)
        }
    }

    /// Whether this event was already translated (live and drained copies of
    /// one event arrive twice).
    pub fn has_seen(&self, event: &RuntimeEvent) -> bool {
        self.seen.contains(&event.id.to_string())
    }

    /// Translate a single runtime event into zero or more ACP updates.
    /// Returns an empty vec for events with no client-visible mapping.
    pub fn on_event(&mut self, event: &RuntimeEvent) -> Vec<SessionUpdate> {
        if !self.seen.insert(event.id.to_string()) {
            return Vec::new();
        }
        match &event.data {
            EventData::InputMessage(data) => {
                if !self.replay_history {
                    return Vec::new();
                }
                if data.message.role != RuntimeMessageRole::User
                    || data.message.is_turn_continuation()
                {
                    return Vec::new();
                }
                data.message
                    .content
                    .iter()
                    .filter_map(|part| {
                        let block = match part {
                            ContentPart::Text(text) if !text.text.is_empty() => {
                                protocol::text_block(&text.text)
                            }
                            ContentPart::Image(image) => ContentBlock::Image(ImageContent::new(
                                image.base64.clone()?,
                                image.media_type.clone()?,
                            )),
                            _ => return None,
                        };
                        Some(SessionUpdate::UserMessageChunk(
                            protocol::ContentChunk::new(block).message_id(
                                agent_client_protocol::v1::schema::MessageId::new(
                                    data.message.id.to_string(),
                                ),
                            ),
                        ))
                    })
                    .collect()
            }
            EventData::OutputMessageStarted(_) => {
                self.text.message_started();
                self.held.clear();
                self.current_message_streamed = false;
                Vec::new()
            }
            EventData::OutputMessageDelta(data) => {
                if data.delta.is_empty() {
                    return Vec::new();
                }
                let text = if self.current_message_streamed {
                    data.delta.clone()
                } else {
                    // Held text goes out in one piece as soon as the host
                    // lets go of it; later deltas then stream normally.
                    if data.accumulated.is_empty() {
                        self.held.push_str(&data.delta);
                    } else {
                        self.held.clone_from(&data.accumulated);
                    }
                    if self.text.hold(&self.held) {
                        return Vec::new();
                    }
                    std::mem::take(&mut self.held)
                };
                self.current_message_streamed = true;
                vec![SessionUpdate::AgentMessageChunk(
                    protocol::text_chunk(text).message_id(
                        agent_client_protocol::v1::schema::MessageId::new(
                            data.message_id.to_string(),
                        ),
                    ),
                )]
            }
            EventData::OutputMessageCompleted(data) => {
                if data.message.role != RuntimeMessageRole::Agent {
                    return Vec::new();
                }
                let text = self.text.message_completed(data);
                if self.current_message_streamed {
                    return Vec::new();
                }
                let mut updates = text
                    .map(|text| {
                        vec![SessionUpdate::AgentMessageChunk(
                            protocol::text_chunk(text).message_id(
                                agent_client_protocol::v1::schema::MessageId::new(
                                    data.message.id.to_string(),
                                ),
                            ),
                        )]
                    })
                    .unwrap_or_default();
                if data.message.has_tool_calls() {
                    if !self.replay_history {
                        return updates;
                    }
                    updates.extend(data.message.content.iter().filter_map(|part| {
                        match part {
                            ContentPart::ToolCall(call) if call.name == WRITE_TODOS => {
                                plan_from_value(&call.arguments)
                                    .map(|entries| SessionUpdate::Plan(Plan::new(entries)))
                            }
                            ContentPart::ToolCall(call)
                                if self.started_tool_calls.insert(call.id.clone()) =>
                            {
                                Some(SessionUpdate::ToolCall(
                                    ToolCall::new(call.id.clone(), call.name.clone())
                                        .name(call.name.clone())
                                        .kind(tool_kind(&call.name))
                                        .status(ToolCallStatus::InProgress)
                                        .raw_input(non_null(call.arguments.clone())),
                                ))
                            }
                            _ => None,
                        }
                    }));
                }
                updates
            }
            EventData::ReasonThinkingDelta(data) => {
                if data.delta.is_empty() {
                    return Vec::new();
                }
                vec![SessionUpdate::AgentThoughtChunk(protocol::text_chunk(
                    &data.delta,
                ))]
            }
            EventData::ReasonItem(data) => {
                // Provider-curated summaries are displayable reasoning, while
                // opaque continuation content remains private.
                let summary = data
                    .summary
                    .iter()
                    .map(|segment| segment.trim())
                    .filter(|segment| !segment.is_empty())
                    .collect::<Vec<_>>()
                    .join("\n\n");
                if summary.is_empty() {
                    Vec::new()
                } else {
                    vec![SessionUpdate::AgentThoughtChunk(protocol::text_chunk(
                        summary,
                    ))]
                }
            }
            EventData::SessionTitleUpdated(data) => vec![SessionUpdate::SessionInfoUpdate(
                SessionInfoUpdate::new().title(data.title.clone()),
            )],
            EventData::ToolStarted(data) => {
                let name = data.tool_call.name.as_str();
                if name == WRITE_TODOS {
                    return plan_from_value(&data.tool_call.arguments)
                        .map(|entries| vec![SessionUpdate::Plan(Plan::new(entries))])
                        .unwrap_or_default();
                }
                if !self.started_tool_calls.insert(data.tool_call.id.clone()) {
                    return Vec::new();
                }
                self.running
                    .insert(data.tool_call.id.clone(), name.to_string());
                let title = data
                    .narration
                    .as_deref()
                    .or(data.display_name.as_deref())
                    .unwrap_or(name)
                    .to_string();
                vec![SessionUpdate::ToolCall(
                    ToolCall::new(data.tool_call.id.clone(), title)
                        .name(name.to_string())
                        .kind(tool_kind(name))
                        .status(ToolCallStatus::InProgress)
                        .raw_input(non_null(data.tool_call.arguments.clone())),
                )]
            }
            // V1 has replacement updates, not a terminal stream. Show the
            // first output promptly without resending a growing log every tick.
            EventData::ToolOutputDelta(data)
                if !self.terminal_updates
                    && !self.replay_history
                    && data.tool_name == "bash"
                    && !data.delta.trim().is_empty()
                    && self.started_tool_calls.contains(&data.tool_call_id)
                    && self.previewed_shell_calls.insert(data.tool_call_id.clone()) =>
            {
                let preview = data.delta.chars().take(1024).collect::<String>();
                let fields = ToolCallUpdateFields::new()
                    .content(vec![protocol::content(preview.trim_end())]);
                vec![SessionUpdate::ToolCallUpdate(ToolCallUpdate::new(
                    data.tool_call_id.clone(),
                    fields,
                ))]
            }
            EventData::ToolCompleted(data) => {
                self.running.remove(&data.tool_call_id);
                if data.tool_name == WRITE_TODOS {
                    // The result echoes the authoritative todo list with
                    // updated statuses; re-emit the plan so the client's view
                    // reflects completion.
                    return result_value(data)
                        .as_ref()
                        .and_then(plan_from_value)
                        .map(|entries| vec![SessionUpdate::Plan(Plan::new(entries))])
                        .unwrap_or_default();
                }
                let result = result_value(data);
                let command_failed = result.as_ref().is_some_and(|value| {
                    value.get("success").and_then(Value::as_bool) == Some(false)
                });
                let status = if data.success && !command_failed {
                    ToolCallStatus::Completed
                } else {
                    ToolCallStatus::Failed
                };
                let shell = (data.tool_name == "bash" && !self.terminal_updates)
                    .then_some(result.as_ref())
                    .flatten();
                let summary = self.text.tool_summary(data);
                let content = tool_result_content(data, summary, shell)
                    .into_iter()
                    .map(|block| ToolCallContent::Content(protocol::Content::new(block)))
                    .collect::<Vec<_>>();
                let title = data
                    .narration
                    .as_deref()
                    .or(data.display_name.as_deref())
                    .unwrap_or(&data.tool_name)
                    .to_string();
                let mut updates = Vec::new();
                if self.replay_history && self.started_tool_calls.insert(data.tool_call_id.clone())
                {
                    updates.push(SessionUpdate::ToolCall(
                        ToolCall::new(data.tool_call_id.clone(), title.clone())
                            .name(data.tool_name.clone())
                            .kind(tool_kind(&data.tool_name))
                            .status(ToolCallStatus::InProgress),
                    ));
                }
                let mut fields = ToolCallUpdateFields::new().status(status).content(content);
                if let Some(raw) = result
                    .as_ref()
                    .and_then(|v| structured_result(&data.tool_name, v))
                {
                    fields = fields.raw_output(raw);
                }
                if let Some(error) = data.error.as_deref() {
                    // ACP clients may derive the failure reason from rawOutput
                    // separately from the human-facing summary content.
                    let mut raw = fields
                        .raw_output
                        .take()
                        .unwrap_or_else(|| serde_json::json!({}));
                    raw["message"] = error.into();
                    fields = fields.raw_output(raw);
                }
                if self.replay_history {
                    fields = fields.title(title);
                }
                updates.push(SessionUpdate::ToolCallUpdate(ToolCallUpdate::new(
                    data.tool_call_id.clone(),
                    fields,
                )));
                updates
            }
            _ => self
                .text
                .notice(event)
                .map(|text| {
                    vec![SessionUpdate::AgentMessageChunk(protocol::text_chunk(
                        format!("\n\n{text}\n\n"),
                    ))]
                })
                .unwrap_or_default(),
        }
    }
}

/// Map built-in and dynamically prefixed MCP tool names to ACP's semantic
/// categories. Unknown tools are executable actions, which is more useful to
/// clients than ACP's omitted `other` default.
pub(super) fn tool_kind(name: &str) -> ToolKind {
    let name = everruns_core::parse_mcp_tool_name(name)
        .map(|(_, tool)| tool)
        .unwrap_or_else(|| name.to_string());
    let normalized = name.to_ascii_lowercase();
    if normalized == "progress_checkpoint" {
        return ToolKind::Think;
    }
    let tokens = normalized
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|token| !token.is_empty())
        .collect::<Vec<_>>();
    let has = |values: &[&str]| tokens.iter().any(|token| values.contains(token));

    if has(&["delete", "remove", "unlink"]) {
        ToolKind::Delete
    } else if has(&["move", "rename"]) {
        ToolKind::Move
    } else if has(&[
        "search", "find", "grep", "query", "lookup", "map", "symbols",
    ]) {
        ToolKind::Search
    } else if has(&["fetch", "browse", "download", "http", "web"]) {
        ToolKind::Fetch
    } else if has(&["read", "list", "stat", "get", "show", "inspect", "view"]) {
        ToolKind::Read
    } else if has(&[
        "edit", "write", "create", "update", "set", "upsert", "patch", "replace", "insert",
        "enable", "disable",
    ]) {
        ToolKind::Edit
    } else if has(&["think", "plan", "todo"]) {
        ToolKind::Think
    } else if has(&["switch"]) {
        ToolKind::SwitchMode
    } else {
        ToolKind::Execute
    }
}

/// Text summary plus any image parts from a finished tool call, so
/// screenshots stay viewable instead of surfacing as
/// `No additional details available`.
///
/// Images over `MAX_TOOL_IMAGE_BASE64_LEN` are skipped: the engine already
/// drops images over ~5 MiB per tool result, and forwarding a larger payload
/// stalls the turn until the transcript repairs it as interrupted.
const MAX_TOOL_IMAGE_BASE64_LEN: usize = 6_000_000;

fn tool_result_content(
    data: &ToolCompletedData,
    mut summary: String,
    shell: Option<&Value>,
) -> Vec<ContentBlock> {
    let mut blocks = Vec::new();
    if let Some(shell) = shell {
        // A v1 tool update replaces its content. Send one bounded snapshot
        // per call so expanding a command reveals its actual output.
        for key in ["stdout", "stderr"] {
            if let Some(text) = shell_stream(shell, key) {
                summary.push_str(if key == "stderr" { "\nstderr:\n" } else { "\n" });
                summary.push_str(&text);
            }
        }
    }
    let trimmed = summary.trim();
    if !trimmed.is_empty() {
        blocks.push(protocol::text_block(trimmed));
    }
    if let Some(parts) = data.result.as_ref() {
        for part in parts {
            if let ContentPart::Image(image) = part
                && let (Some(base64), Some(media_type)) =
                    (image.base64.clone(), image.media_type.clone())
                && base64.len() <= MAX_TOOL_IMAGE_BASE64_LEN
            {
                blocks.push(ContentBlock::Image(ImageContent::new(base64, media_type)));
            }
        }
    }
    blocks
}

/// Parse the runtime's `{ "todos": [...] }` shape (used by both the
/// write_todos arguments and its result) into ACP plan entries.
fn plan_from_value(value: &Value) -> Option<Vec<PlanEntry>> {
    let todos = value.get("todos")?.as_array()?;
    let entries = todos
        .iter()
        .filter_map(|todo| {
            let content = todo.get("content").and_then(Value::as_str)?;
            if content.trim().is_empty() {
                return None;
            }
            let status = match todo.get("status").and_then(Value::as_str) {
                Some("completed") => PlanEntryStatus::Completed,
                Some("in_progress") => PlanEntryStatus::InProgress,
                _ => PlanEntryStatus::Pending,
            };
            Some(PlanEntry::new(content, PlanEntryPriority::Medium, status))
        })
        .collect::<Vec<_>>();
    Some(entries)
}

/// One stream of a shell result, bounded: a v1 tool update repeats its whole
/// content.
// Keep the diagnostic and stream limits intact. Never export an arbitrary tool payload.
fn structured_result(name: &str, result: &Value) -> Option<Value> {
    use serde_json::json;
    match name {
        "grep" | "grep_files" => {
            let hits = result["matches"]
                .as_array()?
                .iter()
                .filter_map(|hit| {
                    let (path, line) = if let Some(text) = hit.as_str() {
                        let mut pieces = text.splitn(3, ':');
                        (pieces.next()?, pieces.next()?.parse::<u32>().ok()?)
                    } else {
                        (
                            hit["path"].as_str()?,
                            u32::try_from(hit["line_number"].as_u64()?).ok()?,
                        )
                    };
                    (!path.is_empty() && path.len() <= 4096 && line > 0)
                        .then(|| json!({"path":path,"line":line}))
                })
                .take(64)
                .collect::<Vec<_>>();
            (!hits.is_empty()).then(|| json!({"matches":hits}))
        }
        "bash" => Some(json!({"exitCode": result["exit_code"].as_i64()?})),
        "web_fetch" => Some(json!({"status":result["status"].as_u64()?})),
        "web_search" | "search_web" | "duckduckgo_instant_answer" => {
            let rows = result
                .get("results")
                .or_else(|| result.get("sources"))
                .unwrap_or(result)
                .as_array()?;
            let sources = rows
                .iter()
                .filter_map(|row| {
                    let url = row["url"].as_str()?;
                    if url.len() > 2048
                        || !url.starts_with("https://") && !url.starts_with("http://")
                    {
                        return None;
                    }
                    let title = row
                        .get("title")
                        .unwrap_or(&row["text"])
                        .as_str()
                        .unwrap_or(url)
                        .chars()
                        .take(256)
                        .collect::<String>();
                    Some(json!({"url":url,"title":title}))
                })
                .take(32)
                .collect::<Vec<_>>();
            (!sources.is_empty()).then(|| json!({"sources":sources}))
        }
        _ => None,
    }
}
fn shell_stream(result: &Value, key: &str) -> Option<String> {
    const LIMIT: usize = 32 * 1024;
    let text = result.get(key)?.as_str()?.trim_end();
    (!text.is_empty()).then(|| truncated(text, LIMIT))
}

fn non_null(value: Value) -> Option<Value> {
    if value.is_null() { None } else { Some(value) }
}

#[cfg(test)]
#[path = "bridge_tests.rs"]
mod tests;
