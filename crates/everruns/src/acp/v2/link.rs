//! The v2 side of a connection: updates out, requests to the person, and the
//! state v2 keeps for each session.

use everruns_contracts::error_causes::WithCauses as _;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex, Weak};

use agent_client_protocol::Client;
use agent_client_protocol::v1::schema as v1s;
use agent_client_protocol::v2::schema as s;
use agent_client_protocol::v2::{self as acp2, ConnectionTo};

use everruns_core::EventData;
use everruns_core::events::Event;
use serde_json::{Value, json};

use super::activity;
use super::prompts;
use super::translate::{convert, translate_update};
#[cfg(feature = "builtins")]
use crate::acp::approvals::{Question, Reply};
use crate::acp::host::AcpSession;
use crate::acp::internal_error;
use crate::acp::protocol::StopReason;
use crate::acp::text::result_value;
use crate::{CancellationToken, MessageId, ToolCall};

/// The v2 side of a connection: the SDK handle plus the per-session state v2
/// adds on top of v1 (message ids, foreground work behind `state_update`,
/// terminals, file snapshots, background work and usage).
pub(crate) struct Link {
    pub(super) cx: ConnectionTo<Client>,
    pub(super) sessions: StdMutex<HashMap<String, LinkSession>>,
    /// Ids only need to be unique per session and entity type; a process
    /// epoch keeps them unique across reconnects to the same saved session.
    epoch: u64,
    next_id: AtomicU64,
}

// Live-only command receipts cannot be evicted without allowing a retry to run
// twice. Refuse new keyed commands at the bound instead of growing forever.
const MAX_COMMAND_RECEIPTS: usize = 4096;

#[derive(Default)]
pub(super) struct LinkSession {
    pub(super) enqueue_gate: Arc<tokio::sync::Mutex<()>>,
    pub(super) prompts: VecDeque<prompts::PendingPrompt>,
    pub(super) prompt_responses: HashMap<(MessageId, u64), Vec<acp2::Responder<s::PromptResponse>>>,
    pub(super) command_messages: HashSet<MessageId>,
    pub(super) prompt_worker: bool,
    pub(super) cancel_generation: u64,
    pub(super) prompt_cancellation: CancellationToken,
    pub(super) worker_done: Arc<tokio::sync::Notify>,
    /// Id of the message the next chunk of each kind appends to. Any other
    /// update closes the open message, so text before and after a tool call
    /// stays two messages in the client, in order.
    pub(super) agent_message: Option<String>,
    pub(super) agent_thought: Option<String>,
    pub(super) user_message: Option<String>,
    /// The agent message a guardrail replacement revises.
    pub(super) last_agent_message: Option<String>,
    /// History replay in progress: each message starts with an empty
    /// whole-message update, as v2 asks of replayed chunked messages.
    pub(super) replaying: bool,
    /// Foreground work started and not yet finished. Held prompts are not
    /// active work. `idle` is reported before admitting the next one.
    pub(super) active: usize,
    /// Permission requests and forms in flight, so `requires_action` lasts
    /// until the last one is answered.
    pub(super) waiting: usize,
    /// Set by `register`: where terminal folders, edited paths and background
    /// tasks come from. Weak, because the session's agent holds this link.
    pub(super) host: Option<Weak<dyn AcpSession>>,
    /// Whether the session tracks background tasks.
    pub(super) tracks_tasks: bool,
    /// Background tasks listed in the last snapshot, by task id.
    pub(super) background: Vec<String>,
    pub(super) children: HashSet<String>,
    pub(super) detached: Vec<String>,
    /// Shell tool calls shown as terminals: output received so far.
    pub(super) terminals: HashMap<String, Vec<u8>>,
    /// Files each edit tool call is about to change, captured before it ran.
    pub(super) snapshots: HashMap<String, Vec<activity::FileSnapshot>>,
    /// Diff content waiting for the tool call's completion update.
    pub(super) diffs: HashMap<String, Value>,
    pub(super) failure: Option<String>,
    /// Tool calls the client cancelled: their final status is `cancelled`.
    pub(super) cancelled: HashSet<String>,
    /// The additional workspace folders the session was opened with.
    pub(super) directories: Vec<PathBuf>,
    pub(super) environment: Option<Value>,
}

/// A cancelled tool can drop its approval future without returning through the
/// code after `await`. Always release the wait count and let the SDK cancel the
/// abandoned outgoing request.
struct UserWait<'a> {
    link: &'a Link,
    session: &'a str,
    generation: u64,
}

impl<'a> UserWait<'a> {
    fn new(link: &'a Link, session: &'a str) -> Self {
        let generation = link.with_state(session, |state| state.cancel_generation);
        link.set_waiting(session, true);
        Self {
            link,
            session,
            generation,
        }
    }
}

impl Drop for UserWait<'_> {
    fn drop(&mut self) {
        let cancelled = self.link.with_state(self.session, |state| {
            if state.cancel_generation == self.generation {
                return false;
            }
            state.waiting = state.waiting.saturating_sub(1);
            true
        });
        if !cancelled {
            self.link.set_waiting(self.session, false);
        }
    }
}

impl Link {
    pub(super) fn new(cx: ConnectionTo<Client>) -> Self {
        let epoch = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_millis() as u64)
            .unwrap_or_default();
        Self {
            cx,
            sessions: StdMutex::new(HashMap::new()),
            epoch,
            next_id: AtomicU64::new(1),
        }
    }

    fn new_id(&self, prefix: &str) -> String {
        let n = self.next_id.fetch_add(1, Ordering::Relaxed);
        format!("{prefix}_{:x}_{n}", self.epoch)
    }

    pub(super) fn with_state<T>(
        &self,
        session_id: &str,
        f: impl FnOnce(&mut LinkSession) -> T,
    ) -> T {
        let mut sessions = self.sessions.lock().unwrap();
        f(sessions.entry(session_id.to_string()).or_default())
    }

    pub(in crate::acp) fn send(&self, session_id: &str, update: s::SessionUpdate) {
        let notification = s::UpdateSessionNotification::new(session_id.to_string(), update);
        if let Err(err) = self.cx.send_notification(notification) {
            tracing::warn!(error = %err.with_causes(), "acp v2: failed to send session update");
        }
    }

    /// Send an update written as v2 JSON. Every such shape is pinned by a test.
    fn send_json(&self, session_id: &str, update: Value) {
        match serde_json::from_value::<s::SessionUpdate>(update) {
            Ok(update) => self.send(session_id, update),
            Err(err) => tracing::warn!(error = %err.with_causes(), "acp v2: malformed update"),
        }
    }

    pub(in crate::acp) fn auth_status(&self, status: &v1s::AuthStatusResponse) {
        let sent = convert::<_, s::AuthStatusUpdateNotification>(status)
            .and_then(|update| self.cx.send_notification(update));
        if let Err(err) = sent {
            tracing::warn!(error = %err.with_causes(), "acp v2: failed to send auth status");
        }
    }

    /// Record the session behind an id, once it is open.
    pub(in crate::acp) fn register(&self, session_id: &str, host: &Arc<dyn AcpSession>) {
        self.with_state(session_id, |state| state.host = Some(Arc::downgrade(host)));
    }

    fn host(&self, session_id: &str) -> Option<Arc<dyn AcpSession>> {
        self.with_state(session_id, |state| state.host.as_ref()?.upgrade())
    }

    fn root(&self, session_id: &str) -> Option<PathBuf> {
        self.host(session_id)?.workspace_root()
    }

    pub(in crate::acp) fn session_update(&self, session_id: &str, update: v1s::SessionUpdate) {
        let translated = self.with_state(session_id, |state| {
            if let v1s::SessionUpdate::SubagentUpdate(child) = &update {
                state.children.insert(child.session_id.to_string());
            }
            translate_update(state, update, || self.new_id("msg"))
        });
        match translated {
            Ok(updates) => {
                for update in updates {
                    self.send(session_id, update);
                }
            }
            Err(err) => {
                tracing::warn!(error = %err.with_causes(), "acp v2: could not translate session update")
            }
        }
    }

    /// Send a complete user message, as the echo of an inserted prompt.
    pub(super) fn user_message(
        &self,
        session_id: &str,
        message_id: &str,
        content: Vec<s::ContentBlock>,
    ) {
        self.close_messages(session_id);
        self.send(
            session_id,
            s::SessionUpdate::UserMessage(
                s::UserMessage::new(message_id.to_string()).content(content),
            ),
        );
    }

    pub(super) fn close_messages(&self, session_id: &str) {
        self.with_state(session_id, LinkSession::close_messages);
    }

    pub(super) fn set_replaying(&self, session_id: &str, replaying: bool) {
        self.with_state(session_id, |state| {
            state.replaying = replaying;
            state.close_messages();
        });
    }

    /// Just before the v1 updates for `event`. A shell command's exit and an
    /// edit's diff are settled here, so the completion update carries them.
    pub(in crate::acp) fn before_event(&self, session_id: &str, event: &Event) {
        let EventData::ToolCompleted(data) = &event.data else {
            return;
        };
        let id = data.tool_call_id.clone();
        let (terminal, snapshots, cancelled) = self.with_state(session_id, |state| {
            (
                state.terminals.get(&id).cloned(),
                state.snapshots.remove(&id),
                state.cancelled.contains(&id),
            )
        });
        if let Some(streamed) = terminal {
            let result = result_value(data);
            let (captured, payload_exit) = activity::shell_result(result.as_ref());
            let exit_code = data
                .command_outcome
                .map(|outcome| i64::from(outcome.exit_code))
                .or(payload_exit);
            // The foreground shell can emit just a preview before settling.
            // Cancellation may leave that preview as the only output.
            let output = if captured.is_empty() {
                streamed
            } else {
                captured
            };
            let mut exit = json!({});
            if cancelled {
                // Unix kills the command's process group; elsewhere the exit
                // is only known to have happened.
                if cfg!(unix) {
                    exit["signal"] = json!("SIGKILL");
                }
            } else if let Some(code) = exit_code {
                exit["exitCode"] = json!(code);
            } else if !data.success {
                exit["exitCode"] = json!(1);
            }
            self.send_json(
                session_id,
                json!({
                    "sessionUpdate": "terminal_update",
                    "terminalId": id,
                    "output": { "data": activity::base64(&output) },
                    "exitStatus": exit,
                    "capabilities": null,
                }),
            );
        }
        if let Some(diff) = snapshots.as_deref().and_then(activity::diff_content) {
            self.with_state(session_id, |state| state.diffs.insert(id, diff));
        }
    }

    /// Just after the v1 updates for `event`: what v1 has no update for.
    pub(in crate::acp) fn after_event(&self, session_id: &str, event: &Event) {
        match &event.data {
            EventData::ToolStarted(data) => {
                let Some(command) =
                    activity::shell_command(&data.tool_call.name, &data.tool_call.arguments)
                else {
                    return;
                };
                let id = data.tool_call.id.clone();
                let cwd = self.root(session_id);
                self.with_state(session_id, |state| {
                    state.terminals.insert(id.clone(), Vec::new())
                });
                let mut terminal = json!({
                    "sessionUpdate": "terminal_update",
                    "terminalId": id,
                    "command": command,
                    "capabilities": { "cancel": {} },
                });
                if let Some(cwd) = cwd.filter(|cwd| cwd.is_absolute()) {
                    terminal["cwd"] = json!(cwd);
                }
                self.send_json(session_id, terminal);
                self.send_json(
                    session_id,
                    json!({
                        "sessionUpdate": "tool_call_update",
                        "toolCallId": id,
                        "name": "bash",
                        "content": [{ "type": "terminal", "terminalId": id }],
                        "capabilities": { "cancel": {} },
                    }),
                );
            }
            EventData::ToolOutputDelta(data) => {
                if data.delta.is_empty() {
                    return;
                }
                let terminal = self.with_state(session_id, |state| {
                    state.terminals.get_mut(&data.tool_call_id).map(|output| {
                        output.extend_from_slice(data.delta.as_bytes());
                    })
                });
                let update = if terminal.is_some() {
                    json!({
                        "sessionUpdate": "terminal_output_chunk",
                        "terminalId": data.tool_call_id,
                        "data": activity::base64(data.delta.as_bytes()),
                    })
                } else {
                    json!({
                        "sessionUpdate": "tool_call_content_chunk",
                        "toolCallId": data.tool_call_id,
                        "content": { "type": "content", "content": { "type": "text", "text": data.delta } },
                    })
                };
                self.send_json(session_id, update);
            }
            // One update for each model call. It is not part of the history.
            EventData::LlmGeneration(data)
                if !self.with_state(session_id, |state| state.replaying) =>
            {
                if let Some(usage) = &data.metadata.usage {
                    let update =
                        s::TokenUsage::new(token_usage(usage)).model(data.metadata.model.clone());
                    self.send(session_id, s::SessionUpdate::TokenUsage(update));
                }
            }
            EventData::OutputMessageReplaced(data) => {
                let id = self.with_state(session_id, |state| {
                    state
                        .agent_message
                        .clone()
                        .or_else(|| state.last_agent_message.clone())
                });
                if let Some(id) = id {
                    self.send_json(
                        session_id,
                        json!({
                            "sessionUpdate": "agent_message",
                            "messageId": id,
                            "content": [{ "type": "text", "text": data.replacement }],
                        }),
                    );
                }
            }
            _ => {}
        }
    }

    /// Capture the files an edit is about to
    /// change. Runs before the tool, unlike the event stream.
    pub(in crate::acp) fn before_tool(&self, session_id: &str, tool_call: &ToolCall) {
        let Some(root) = self.root(session_id) else {
            return;
        };
        let Some(paths) = activity::edited_paths(&tool_call.name, &tool_call.arguments, &root)
        else {
            return;
        };
        let snapshots = paths
            .into_iter()
            .map(|path| activity::FileSnapshot {
                before: activity::read_snapshot(&path),
                path,
            })
            .collect();
        self.with_state(session_id, |state| {
            state.snapshots.insert(tool_call.id.clone(), snapshots)
        });
    }

    /// Re-read the session's background tasks: announce new ones as tool
    /// calls and settle finished ones, so the next state update can list
    /// exactly what is still running.
    async fn refresh_background(&self, session_id: &str) {
        let Some(host) = self.host(session_id) else {
            return;
        };
        let Some(all) = host.tasks().await else {
            return;
        };
        let updates = self.with_state(session_id, |state| {
            state.tracks_tasks = true;
            let mut updates = Vec::new();
            let mut running = Vec::new();
            state.detached.clear();
            for task in all.iter().filter(|task| !task.state.is_terminal()) {
                if let Some(id) = task.links.child_session_id.map(|id| id.to_string())
                    && state.children.contains(&id)
                {
                    state.detached.push(id);
                } else {
                    running.push(task);
                }
            }
            for task in &running {
                updates.push(activity::task_update(task));
            }
            for listed in &state.background {
                if running.iter().any(|task| &task.id == listed) {
                    continue;
                }
                if let Some(task) = all.iter().find(|task| &task.id == listed) {
                    updates.push(activity::task_update(task));
                } else {
                    updates.push(json!({
                        "sessionUpdate": "tool_call_update",
                        "toolCallId": activity::task_tool_call_id(listed),
                        "status": "completed",
                    }));
                }
            }
            state.background = running.iter().map(|task| task.id.clone()).collect();
            updates
        });
        for update in updates {
            self.send_json(session_id, update);
        }
    }

    fn background(&self, session_id: &str) -> Option<Vec<s::BackgroundWork>> {
        self.with_state(session_id, |state| {
            state.tracks_tasks.then(|| {
                state
                    .background
                    .iter()
                    .map(|task| {
                        s::BackgroundWork::ToolCall(s::BackgroundToolCall::new(
                            activity::task_tool_call_id(task),
                        ))
                    })
                    .chain(state.detached.iter().map(|id| {
                        s::BackgroundWork::Subagent(s::BackgroundSubagent::new(id.clone()))
                    }))
                    .collect()
            })
        })
    }

    fn running(&self, session_id: &str) -> s::SessionUpdate {
        s::SessionUpdate::StateUpdate(s::StateUpdate::Running(
            s::RunningStateUpdate::new().background(self.background(session_id)),
        ))
    }

    fn requires_action(&self, session_id: &str) -> s::SessionUpdate {
        s::SessionUpdate::StateUpdate(s::StateUpdate::RequiresAction(
            s::RequiresActionStateUpdate::new().background(self.background(session_id)),
        ))
    }

    fn idle(&self, session_id: &str, stop: Option<StopReason>) -> s::SessionUpdate {
        let mut update = s::IdleStateUpdate::new().background(self.background(session_id));
        if let Some(stop) = stop {
            let failure = self.with_state(session_id, |state| state.failure.take());
            update = update.stop_reason(match (stop, failure) {
                (StopReason::Cancelled, _) => s::StopReason::Cancelled,
                (_, Some(error)) => s::StopReason::Error(
                    s::ErrorStopReason::new().error(s::Error::new(-32603, error)),
                ),
                (stop, _) => stop_reason(stop),
            });
        }
        s::SessionUpdate::StateUpdate(s::StateUpdate::Idle(update))
    }

    pub(in crate::acp) async fn work_started(&self, session_id: &str) {
        let first = self.with_state(session_id, |state| {
            state.active += 1;
            state.active == 1
        });
        if first {
            self.with_state(session_id, |state| state.failure = None);
            self.refresh_background(session_id).await;
            self.send(session_id, self.running(session_id));
        }
    }

    pub(in crate::acp) fn failed(&self, session_id: &str, error: String) {
        self.with_state(session_id, |state| state.failure = Some(error));
    }

    pub(in crate::acp) async fn work_finished(&self, session_id: &str, stop: StopReason) {
        let last = self.with_state(session_id, |state| {
            state.active = state.active.saturating_sub(1);
            if state.active == 0 {
                state.close_messages();
            }
            state.active == 0
        });
        if last {
            self.refresh_background(session_id).await;
            self.send(session_id, self.idle(session_id, Some(stop)));
        }
    }

    /// Background work changed outside foreground work (a task finished
    /// while the session was idle): report the new list.
    pub(in crate::acp) async fn background_changed(&self, session_id: &str) {
        self.refresh_background(session_id).await;
        let idle = self.with_state(session_id, |state| state.active == 0);
        if idle {
            self.send(session_id, self.idle(session_id, None));
        }
    }

    /// The current state, sent before a `session/resume` response.
    pub(super) async fn state_snapshot(&self, session_id: &str) {
        self.refresh_background(session_id).await;
        let (active, waiting) = self.with_state(session_id, |state| (state.active, state.waiting));
        let update = match (active, waiting) {
            (0, _) => self.idle(session_id, None),
            (_, 0) => self.running(session_id),
            _ => self.requires_action(session_id),
        };
        self.send(session_id, update);
    }

    fn set_waiting(&self, session_id: &str, waiting: bool) {
        let transition = self.with_state(session_id, |state| {
            if waiting {
                state.waiting += 1;
                (state.waiting == 1 && state.active > 0).then_some(true)
            } else {
                state.waiting = state.waiting.saturating_sub(1);
                (state.waiting == 0 && state.active > 0).then_some(false)
            }
        });
        match transition {
            Some(true) => self.send(session_id, self.requires_action(session_id)),
            Some(false) => self.send(session_id, self.running(session_id)),
            None => {}
        }
    }

    /// Form elicitation for `ask_user`. The v1 and v2 form payloads share
    /// their wire shape, so the request and its answer convert through JSON.
    pub(in crate::acp) async fn create_elicitation(
        &self,
        request: v1s::CreateElicitationRequest,
    ) -> Result<v1s::ElicitationAction, agent_client_protocol::Error> {
        let session_id = match &request.mode {
            v1s::ElicitationMode::Form(form) => match &form.scope {
                v1s::ElicitationScope::Session(scope) => Some(scope.session_id.to_string()),
                _ => None,
            },
            _ => None,
        };
        let request: s::CreateElicitationRequest = convert(&request)?;
        let _waiting = session_id.as_deref().map(|id| UserWait::new(self, id));
        let response = self.cx.send_request(request).block_task().await;
        convert(&response?.action)
    }

    /// Ask the person before a tool call runs.
    #[cfg(feature = "builtins")]
    pub(in crate::acp) async fn request_permission(
        &self,
        session_id: &str,
        question: Question,
    ) -> Reply {
        let options = question
            .choices
            .iter()
            .map(convert)
            .collect::<Result<Vec<s::PermissionOption>, _>>();
        let options = match options {
            Ok(options) => options,
            Err(error) => {
                tracing::warn!(error = %error.with_causes(), "acp v2: permission choices did not convert");
                return Reply::Unavailable;
            }
        };
        let call = s::ToolCallUpdate::new(question.call.id)
            .name(question.call.name)
            .raw_input(question.call.arguments);
        let request =
            s::RequestPermissionRequest::new(session_id.to_string(), question.title, options)
                .description(question.description)
                .subject(s::RequestPermissionSubject::from(
                    s::ToolCallPermissionSubject::new(call),
                ));
        let _waiting = UserWait::new(self, session_id);
        match self.cx.send_request(request).block_task().await {
            Ok(response) => match response.outcome {
                s::RequestPermissionOutcome::Selected(selected) => {
                    Reply::Chose(selected.option_id.to_string())
                }
                s::RequestPermissionOutcome::Cancelled(_) => Reply::Cancelled,
                _ => Reply::Unavailable,
            },
            Err(error) => {
                tracing::warn!(error = %error.with_causes(), "acp v2: the client did not answer a permission request");
                Reply::Unavailable
            }
        }
    }

    pub(super) fn forget(&self, session_id: &str) {
        let mut sessions = self.sessions.lock().unwrap();
        if let Some(state) = sessions.remove(session_id) {
            for child in state.children {
                sessions.remove(&child);
            }
        }
    }

    /// `tool_call/cancel` and `terminal/cancel` (a terminal's id is its
    /// call's). `false` when the call is unknown, final or not cancellable.
    ///
    /// Only shell calls can be cancelled, inline and detached ones alike.
    pub(super) fn cancel_call(&self, session_id: &str, tool_call_id: &str) -> bool {
        if !self.with_state(session_id, |state| {
            state.terminals.contains_key(tool_call_id)
        }) {
            return false;
        }
        let Some(host) = self.host(session_id) else {
            return false;
        };
        if !host.session().cancel_tool_call(tool_call_id) {
            return false;
        }
        self.with_state(session_id, |state| {
            state.cancelled.insert(tool_call_id.to_string())
        });
        true
    }

    pub(super) fn set_directories(&self, session_id: &str, directories: Vec<PathBuf>) {
        self.with_state(session_id, |state| state.directories = directories);
    }
}

impl LinkSession {
    pub(super) fn remember_command(
        &mut self,
        id: MessageId,
    ) -> Result<(), agent_client_protocol::Error> {
        if !self.command_messages.contains(&id)
            && self.command_messages.len() >= MAX_COMMAND_RECEIPTS
        {
            return Err(internal_error(
                "command key capacity reached; close and reopen the session",
            ));
        }
        self.command_messages.insert(id);
        Ok(())
    }

    pub(super) fn close_messages(&mut self) {
        if let Some(id) = self.agent_message.take() {
            self.last_agent_message = Some(id);
        }
        self.agent_thought = None;
        self.user_message = None;
    }
}

/// ACP counts cached input as part of the input; the runtime keeps them apart.
fn token_usage(usage: &everruns_core::TokenUsage) -> s::Usage {
    let read = usage.cache_read_tokens.map(u64::from);
    let write = usage.cache_creation_tokens.map(u64::from);
    let input =
        u64::from(usage.input_tokens) + read.unwrap_or_default() + write.unwrap_or_default();
    let output = u64::from(usage.output_tokens);
    s::Usage::new(input + output)
        .input_tokens(input)
        .output_tokens(output)
        .cached_read_tokens(read)
        .cached_write_tokens(write)
}

fn stop_reason(stop: StopReason) -> s::StopReason {
    match stop {
        StopReason::EndTurn => s::StopReason::EndTurn,
        StopReason::MaxTokens => s::StopReason::MaxTokens,
        StopReason::MaxTurnRequests => s::StopReason::MaxTurnRequests,
        StopReason::Refusal => s::StopReason::Refusal,
        StopReason::Cancelled => s::StopReason::Cancelled,
        _ => s::StopReason::EndTurn,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cached_input_is_part_of_the_reported_input() {
        let usage = token_usage(&everruns_core::TokenUsage {
            input_tokens: 10,
            output_tokens: 2,
            cache_read_tokens: Some(100),
            cache_creation_tokens: None,
            ..Default::default()
        });
        assert_eq!(usage.input_tokens, Some(110));
        assert_eq!(usage.total_tokens, 112);
        assert_eq!(usage.cached_read_tokens, Some(100));
    }

    #[test]
    fn command_receipts_refuse_growth_without_forgetting_existing_keys() {
        let mut state = LinkSession::default();
        for seed in 0..MAX_COMMAND_RECEIPTS {
            state
                .remember_command(MessageId::from_seed(seed as u128))
                .unwrap();
        }
        assert!(
            state
                .remember_command(MessageId::from_seed(MAX_COMMAND_RECEIPTS as u128))
                .is_err()
        );
        assert!(state.remember_command(MessageId::from_seed(0)).is_ok());
        assert_eq!(state.command_messages.len(), MAX_COMMAND_RECEIPTS);
    }
}
