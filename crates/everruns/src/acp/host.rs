//! The parts a host supplies to serve its own sessions over ACP.
//!
//! [`AcpServer`](super::AcpServer) is enough to serve an [`Agent`](crate::Agent).
//! Implement [`AcpHost`] and [`AcpSession`] when the application already owns
//! its sessions: how they are built, stored and configured, which commands
//! they answer and how it words failures. [`serve`] speaks the protocol for
//! both; [`AcpServer`](super::AcpServer) is one implementation of these traits.
//!
//! These traits use the runtime's own event and message types, which can
//! change in a patch release. Yolop is built on them.

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use agent_client_protocol::v1::schema::{
    AuthMethod, AuthStatusResponse, Meta, SessionConfigOption, SessionModeState,
};
use async_trait::async_trait;
use everruns_contracts::runtime::session_task::SessionTask;
use everruns_core::events::Event;
use everruns_core::{ContentPart, OutputMessageCompletedData, ScopedMcpServers, ToolCompletedData};

#[cfg(feature = "builtins")]
use super::approvals::AcpApprover;
use super::questions::AcpQuestions;
use super::text::PlainText;
use crate::{CancellationToken, CommandArgument, CommandOutput, McpServer, Session, Turn};
use crate::{InputMessage, MessageId, SessionId, ToolCall};

pub use super::bridge::Translator;
pub use super::client::ClientHandle;
pub use super::commands::{AcpCommand, CommandCall, CommandKind};
pub use super::feed::{EventFeed, FeedItem};
pub use super::server::serve;

/// An error a host reports. Its text reaches the client.
pub type HostError = Box<dyn std::error::Error + Send + Sync>;

/// Sees every tool call of a session just before it runs.
pub type ToolObserver = Arc<dyn Fn(SessionId, &ToolCall) + Send + Sync>;

/// The agent as clients see it.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct AgentInfo {
    /// Program name, for example `my-agent`.
    pub name: String,
    /// Name shown to people.
    pub title: String,
    /// Version of the program.
    pub version: String,
}

impl AgentInfo {
    /// An agent called `name`, which is also its title until
    /// [`title`](Self::title) sets another.
    pub fn new(name: impl Into<String>, version: impl Into<String>) -> Self {
        let name = name.into();
        Self {
            title: name.clone(),
            name,
            version: version.into(),
        }
    }

    /// The name shown to people.
    pub fn title(mut self, title: impl Into<String>) -> Self {
        self.title = title.into();
        self
    }
}

/// Optional parts of the protocol a host supports. All off by default.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct HostFeatures {
    /// Saved sessions can be opened again (v1 `session/load`).
    pub load_sessions: bool,
    /// The host supplies history for forks and supports checkpoint cursors.
    pub history: bool,
    /// Project registered child sessions and allow cancelling them.
    pub children: bool,
    /// Observe edits for bounded v1 diffs and report tool progress.
    pub editor_activity: bool,
    /// Saved sessions can be deleted (v2 `session/delete`).
    pub delete_sessions: bool,
    /// The client may add to or replace the system prompt (v2).
    pub system_prompt: bool,
    /// The client may add workspace folders (v2).
    pub additional_directories: bool,
}

impl HostFeatures {
    /// Enable conversation history operations.
    pub fn history(mut self, enabled: bool) -> Self {
        self.history = enabled;
        self
    }
    /// Enable subagent sessions.
    pub fn children(mut self, enabled: bool) -> Self {
        self.children = enabled;
        self
    }
    /// Enable editor activity.
    pub fn editor_activity(mut self, enabled: bool) -> Self {
        self.editor_activity = enabled;
        self
    }

    /// Nothing beyond the required parts.
    pub fn new() -> Self {
        Self::default()
    }

    /// Set [`load_sessions`](Self::load_sessions).
    pub fn load_sessions(mut self, enabled: bool) -> Self {
        self.load_sessions = enabled;
        self
    }

    /// Set [`delete_sessions`](Self::delete_sessions).
    pub fn delete_sessions(mut self, enabled: bool) -> Self {
        self.delete_sessions = enabled;
        self
    }

    /// Set [`system_prompt`](Self::system_prompt).
    pub fn system_prompt(mut self, enabled: bool) -> Self {
        self.system_prompt = enabled;
        self
    }

    /// Set [`additional_directories`](Self::additional_directories).
    pub fn additional_directories(mut self, enabled: bool) -> Self {
        self.additional_directories = enabled;
        self
    }
}

/// What the client said about itself in `initialize`.
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct ClientInfo {
    /// Program name and version, when the client sent them.
    pub name: Option<String>,
    /// Version of the client program.
    pub version: Option<String>,
    /// The request's `_meta` object.
    pub meta: Option<Meta>,
}

/// The system prompt a v2 client sent for a session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClientSystemPrompt {
    /// Add to the agent's own instructions.
    Append(String),
    /// Use instead of the agent's own instructions.
    Override(String),
}

/// A saved session, as `session/list` reports it.
#[derive(Debug, Clone)]
pub struct SavedSession {
    /// Session id.
    pub session_id: SessionId,
    /// Absolute path of its workspace.
    pub cwd: PathBuf,
    /// When it last changed.
    pub updated_at: Option<SystemTime>,
    /// Display title, if known.
    pub title: Option<String>,
}

/// One session a client asks to open: where it works, and the ways to reach
/// the person using the client.
///
/// [`AcpServer`](super::AcpServer) hands it to the function that builds the
/// agent, [`AcpHost::open`] receives it directly.
pub struct OpenSession {
    pub(super) cwd: PathBuf,
    pub(super) resume: Option<SessionId>,
    pub(super) mcp_servers: ScopedMcpServers,
    pub(super) questions: AcpQuestions,
    #[cfg(feature = "builtins")]
    pub(super) approver: AcpApprover,
    pub(super) tool_observer: Option<ToolObserver>,
    pub(super) system_prompt: Option<ClientSystemPrompt>,
    pub(super) additional_directories: Vec<PathBuf>,
}

impl OpenSession {
    /// The folder the client opened. The agent works here.
    pub fn cwd(&self) -> &Path {
        &self.cwd
    }

    /// The saved session to open again; `None` starts a new one.
    pub fn resume(&self) -> Option<SessionId> {
        self.resume
    }

    /// Asks the person through a form in their client, for
    /// [`AgentBuilder::ask_user`](crate::AgentBuilder::ask_user). A client
    /// that cannot show forms declines every question.
    pub fn questions(&self) -> AcpQuestions {
        self.questions.clone()
    }

    /// Asks the person in their client before a tool runs, for
    /// [`AgentBuilder::approver`](crate::AgentBuilder::approver) and
    /// [`AgentBuilder::permission_approver`](crate::AgentBuilder::permission_approver).
    #[cfg(feature = "builtins")]
    pub fn approver(&self) -> AcpApprover {
        self.approver.clone()
    }

    /// MCP servers the client configured for this session.
    ///
    /// [`AcpServer`](super::AcpServer) adds them to the session itself; use
    /// this to look at them.
    pub fn mcp_servers(&self) -> Vec<McpServer> {
        self.mcp_servers
            .iter()
            .map(|(name, inner)| McpServer {
                name: name.clone(),
                inner: inner.clone(),
            })
            .collect()
    }

    /// The same servers as the runtime's own map.
    pub fn scoped_mcp_servers(&self) -> &ScopedMcpServers {
        &self.mcp_servers
    }

    /// Call this before every tool call, so that file changes can be shown as
    /// diffs. `None` when the client cannot show them.
    pub fn tool_observer(&self) -> Option<ToolObserver> {
        self.tool_observer.clone()
    }

    /// The client's system prompt, with [`HostFeatures::system_prompt`].
    pub fn system_prompt(&self) -> Option<&ClientSystemPrompt> {
        self.system_prompt.as_ref()
    }

    /// More folders to work in, with
    /// [`HostFeatures::additional_directories`]. Each one exists.
    pub fn additional_directories(&self) -> &[PathBuf] {
        &self.additional_directories
    }
}

impl fmt::Debug for OpenSession {
    // MCP servers can carry credentials in their headers and environment.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("OpenSession")
            .field("cwd", &self.cwd)
            .field("resume", &self.resume)
            .field("mcp_servers", &self.mcp_servers.keys())
            .field("additional_directories", &self.additional_directories)
            .finish_non_exhaustive()
    }
}

/// Why a session could not be opened.
#[derive(Debug)]
pub enum OpenError {
    /// There is no saved session with the requested id.
    NotFound,
    /// Anything else. The text reaches the client.
    Failed(HostError),
}

impl<E: Into<HostError>> From<E> for OpenError {
    fn from(error: E) -> Self {
        Self::Failed(error.into())
    }
}

/// An application that serves its sessions over ACP.
#[async_trait]
pub trait AcpHost: Send + Sync + 'static {
    /// Name and version reported to clients.
    fn info(&self) -> AgentInfo;

    /// Which optional parts of the protocol work here.
    fn features(&self) -> HostFeatures {
        HostFeatures::default()
    }

    /// The `_meta` object of the advertised capabilities.
    fn capabilities_meta(&self) -> Option<Meta> {
        None
    }

    /// A client connected.
    fn client_connected(&self, client: &ClientInfo) {
        let _ = client;
    }

    /// Ways to sign in that the client may offer. Terminal methods, which the
    /// client runs by starting this program with more arguments, reach only
    /// clients that can show one, and never [`authenticate`](Self::authenticate).
    fn auth_methods(&self) -> Vec<AuthMethod> {
        Vec::new()
    }

    /// Sign in with one of [`auth_methods`](Self::auth_methods).
    async fn authenticate(&self, method_id: &str) -> Result<(), HostError> {
        Err(format!("unknown authentication method `{method_id}`").into())
    }

    /// Forget what [`authenticate`](Self::authenticate) stored.
    async fn logout(&self) -> Result<(), HostError> {
        Ok(())
    }

    /// Who is signed in. `None` leaves the client without that information.
    /// Answer from local state: clients ask before any session exists. With
    /// [`config_refresh_interval`](Self::config_refresh_interval), changes
    /// are sent to the client as they are noticed.
    fn auth_status(&self) -> Option<AuthStatusResponse> {
        None
    }

    /// Whether a saved session can be opened. Return `true` when only opening
    /// it can tell; [`OpenError::NotFound`] then gives the answer.
    async fn session_exists(&self, session_id: SessionId) -> bool {
        let _ = session_id;
        true
    }

    /// Saved sessions, newest first, optionally only those working in `cwd`.
    async fn list_sessions(&self, cwd: Option<&Path>) -> Vec<SavedSession> {
        let _ = cwd;
        Vec::new()
    }

    /// Delete a saved session. It is closed already.
    async fn delete_session(&self, session_id: SessionId) -> Result<(), HostError> {
        let _ = session_id;
        Err("deleting sessions is not supported".into())
    }

    /// Open a new session, or a saved one when `open` names it.
    async fn open(&self, open: OpenSession) -> Result<Arc<dyn AcpSession>, OpenError>;

    /// How often to look for settings that changed outside the client. The
    /// client then hears about new [`AcpSession::config_options`].
    fn config_refresh_interval(&self) -> Option<Duration> {
        None
    }
}

/// One turn to run.
#[non_exhaustive]
pub struct TurnRequest {
    /// The message that starts it.
    pub input: InputMessage,
    /// Set when [`AcpSession::admit`] accepted the message already: wait for
    /// its turn instead of sending the message again.
    pub admission: Option<MessageId>,
    /// Cancelled when the client stops the turn.
    pub cancellation: CancellationToken,
}

/// How a failed turn is told to the person.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TurnFailure {
    /// One line, for clients that show a turn's error by itself.
    pub summary: String,
    /// Chat messages, sent in order.
    pub messages: Vec<String>,
}

/// Work that reached the session without a prompt from the client, for
/// example a background task that finished.
#[async_trait]
pub trait WakeSource: Send {
    /// Wait for the next wake. `false` ends the source.
    async fn ready(&mut self) -> bool;

    /// Read the wake. No other turn of the session runs until it is handled.
    async fn take(&mut self) -> Wake;
}

/// What a wake does.
#[derive(Default)]
pub struct Wake {
    /// Chat message for the person.
    pub notice: Option<String>,
    /// Message that starts a turn.
    pub input: Option<InputMessage>,
    /// Set when the session accepted that message already: its turn is
    /// followed from the message on, instead of sending it again.
    pub admission: Option<MessageId>,
}

/// Words the text of one turn. Made fresh for every turn and replay.
///
/// Every method has a default, so implement only what should read differently.
pub trait TurnText: Send {
    /// The model began a message.
    fn message_started(&mut self) {}

    /// Hold back a streaming message whose text so far is `text`. Held text
    /// is sent as soon as this returns `false`; a message held to its end is
    /// sent through [`message_completed`](Self::message_completed).
    fn hold(&mut self, text: &str) -> bool {
        let _ = text;
        false
    }

    /// The model finished a message. Returns its text for the person, used
    /// when none of it was streamed; `None` sends nothing.
    fn message_completed(&mut self, message: &OutputMessageCompletedData) -> Option<String> {
        default_message_text(message)
    }

    /// Chat text for an event the protocol has no update for.
    fn notice(&mut self, event: &Event) -> Option<String> {
        let _ = event;
        None
    }

    /// The person already read why the turn failed with `error`. Returns the
    /// summary for [`TurnFailure::summary`]; no further message is sent.
    fn explains(&self, error: &str) -> Option<String> {
        let _ = error;
        None
    }

    /// Text shown for a finished tool call, without the output of a shell.
    fn tool_summary(&mut self, result: &ToolCompletedData) -> String {
        super::text::tool_summary(result)
    }
}

pub(super) fn default_message_text(message: &OutputMessageCompletedData) -> Option<String> {
    message
        .message
        .text()
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
}

/// One open session.
///
/// Only [`session`](Self::session) is required.
#[async_trait]
pub trait AcpSession: Send + Sync + 'static {
    /// Active checkpoint IDs keyed by user input event sequence.
    fn checkpoints(&self) -> std::collections::BTreeMap<i32, String> {
        Default::default()
    }
    /// Restore the conversation at a previously announced checkpoint.
    async fn rewind(&self, _checkpoint: &str) -> Result<(), agent_client_protocol::Error> {
        Err(super::invalid_params("rewind unavailable"))
    }
    /// Visible history, optionally stopping before a user message.
    async fn fork_history(
        &self,
        _before: Option<String>,
    ) -> Result<Vec<everruns_core::RuntimeMessage>, agent_client_protocol::Error> {
        Err(super::invalid_params("fork unavailable"))
    }
    /// Seed a new session before it is registered with the client.
    async fn seed_history(
        &self,
        _messages: Vec<everruns_core::RuntimeMessage>,
    ) -> Result<(), HostError> {
        Err("fork unavailable".into())
    }
    /// Events for a direct child linked to a registered task.
    async fn child_events(&self, _child: SessionId) -> Result<Vec<Event>, HostError> {
        Ok(Vec::new())
    }
    /// Cancel a direct child by its task ID.
    async fn cancel_child(&self, _task: &str) -> Result<(), HostError> {
        Err("child cancellation unavailable".into())
    }
    /// Context occupancy and capacity, in tokens.
    fn context_usage(&self, _event: &Event) -> Option<(u64, u64)> {
        None
    }
    /// Whether to report long running tools.
    fn show_progress(&self) -> bool {
        true
    }

    /// The Framework session behind it.
    fn session(&self) -> &Session;

    /// The folder relative paths in tool calls belong to.
    fn workspace_root(&self) -> Option<PathBuf> {
        None
    }

    /// The client received the new session. Not called for a loaded one.
    async fn opened(&self, client: ClientHandle) {
        let _ = client;
    }

    /// The client received a saved session it opened again.
    async fn reopened(&self, client: ClientHandle) {
        let _ = client;
    }

    /// The person signed in: through [`AcpHost::authenticate`] with
    /// `method_id`, or elsewhere (`None`), noticed by a changed
    /// [`AcpHost::auth_status`]. Called before the client hears about changed
    /// [`config_options`](Self::config_options). One sign-in can be reported
    /// both ways.
    async fn signed_in(&self, method_id: Option<&str>, client: &ClientHandle) {
        let _ = (method_id, client);
    }

    /// The session ends or the connection closed. Flush what must not be lost.
    async fn close(&self) {}

    // --- Events ---------------------------------------------------------

    /// Follow the session's events from now on.
    async fn watch_events(&self) -> Box<dyn EventFeed> {
        super::feed::watch(self.session()).await
    }

    /// Where the persisted events end now, for
    /// [`events_since`](Self::events_since).
    async fn log_position(&self) -> u64 {
        super::feed::position(self.session()).await
    }

    /// Persisted events after a position, oldest first. Zero reads all.
    async fn events_since(&self, position: u64) -> Result<Vec<Event>, HostError> {
        super::feed::since(self.session(), position).await
    }

    // --- Turns ----------------------------------------------------------

    /// Make the message for a prompt.
    fn prompt_input(&self, text: String, images: Vec<ContentPart>) -> InputMessage {
        let mut input = InputMessage::user(text);
        input.content.extend(images);
        input
    }

    /// Refuse a prompt before anything of it is kept or shown, for example
    /// one with a key in it. Returns why: a v1 client shows it as a chat
    /// message, a v2 client as the request's error.
    fn reject_prompt(&self, text: &str) -> Option<String> {
        let _ = text;
        None
    }

    /// Whether messages for the model have to wait, for example until the
    /// person picked a model. Nothing is [admitted](Self::admit) meanwhile;
    /// [`hold_prompt`](Self::hold_prompt) receives each message instead.
    fn holds_prompts(&self) -> bool {
        false
    }

    /// Keep a message that was not admitted instead of running its turn, and
    /// tell the person. `false` runs it. [`command_prompt`](Self::command_prompt)
    /// can send it later.
    async fn hold_prompt(&self, input: &InputMessage, client: &ClientHandle) -> bool {
        let _ = (input, client);
        false
    }

    /// Whether [`admit`](Self::admit) keeps messages under their id, so that
    /// a client can safely send one twice.
    fn keeps_admissions(&self) -> bool {
        self.session().has_hosted_execution()
    }

    /// Accept a message under `id` without waiting for its turn.
    async fn admit(&self, id: MessageId, input: InputMessage) -> Result<(), HostError> {
        self.session().send_with_id(id, input).await?;
        Ok(())
    }

    /// Text to show before a prompt runs, for example background work that
    /// finished since the last one.
    async fn before_prompt(&self) -> Vec<String> {
        Vec::new()
    }

    /// Run one turn to its end. `say` sends a chat message meanwhile; call it
    /// when the turn also changed [`config_options`](Self::config_options).
    async fn run_turn(
        &self,
        turn: TurnRequest,
        say: &(dyn Fn(String) + Send + Sync),
    ) -> Result<Turn, HostError> {
        let _ = say;
        let session = self.session();
        if let Some(id) = turn.admission {
            let admission = session
                .admission(id)
                .await?
                .ok_or("the accepted message was not found")?;
            return Ok(admission.wait().await?);
        }
        let options = crate::RunOptions::new().cancel_token(turn.cancellation);
        Ok(session.run_with(turn.input, options).await?)
    }

    /// Make the message that continues a turn after the provider's connection
    /// broke off.
    fn continuation_input(&self, text: &str) -> InputMessage {
        InputMessage::user(text)
    }

    /// Words for the next turn or replay.
    fn turn_text(&self) -> Box<dyn TurnText> {
        Box::new(PlainText::default())
    }

    /// A chat message to send once the turn ended.
    fn take_notice(&self) -> Option<String> {
        None
    }

    /// Tell the person why a turn failed.
    fn failure(&self, error: &str) -> TurnFailure {
        let summary = error.trim().to_string();
        TurnFailure {
            messages: vec![format!("\n\nturn error: {summary}\n\n")],
            summary,
        }
    }

    /// A turn ran to its end.
    async fn turn_finished(&self, turn: &Turn) {
        let _ = turn;
    }

    /// The client stopped a turn.
    async fn turn_cancelled(&self) {}

    /// Wakes that need the client while no prompt runs. Asked once.
    fn wakes(&self) -> Option<Box<dyn WakeSource>> {
        None
    }

    // --- Background tasks -----------------------------------------------

    /// The session's background tasks, finished ones included. `None` when it
    /// does not track them.
    async fn tasks(&self) -> Option<Vec<SessionTask>> {
        None
    }

    /// Ask running background tasks to stop. Returns how many still run; it
    /// is called again until none do.
    async fn stop_tasks(&self) -> Result<usize, HostError> {
        Ok(0)
    }

    // --- Settings -------------------------------------------------------

    /// Settings the client shows as selectors, such as the model.
    async fn config_options(&self) -> Vec<SessionConfigOption> {
        Vec::new()
    }

    /// Change one of [`config_options`](Self::config_options).
    async fn set_config_option(
        &self,
        config_id: &str,
        value: &str,
    ) -> Result<(), agent_client_protocol::Error> {
        let _ = value;
        Err(super::invalid_params(format!(
            "unknown session config option `{config_id}`"
        )))
    }

    /// Session modes for v1 clients that do not read config options.
    fn modes(&self) -> Option<SessionModeState> {
        None
    }

    /// Switch to one of [`modes`](Self::modes).
    fn set_mode(&self, mode_id: &str) -> Result<(), agent_client_protocol::Error> {
        Err(super::invalid_params(format!(
            "unknown session mode `{mode_id}`"
        )))
    }

    // --- Commands -------------------------------------------------------

    /// Slash commands the client can offer.
    async fn commands(&self) -> Result<Vec<AcpCommand>, HostError> {
        Ok(self
            .session()
            .commands()
            .await?
            .into_iter()
            .map(AcpCommand::from)
            .collect())
    }

    /// The `_meta` object sent with [`commands`](Self::commands).
    fn commands_meta(&self) -> Option<Meta> {
        None
    }

    /// Read a prompt as a command. By default only `/name` of a known
    /// command is one; anything else goes to the model.
    fn parse_command(&self, prompt: &str, commands: &[AcpCommand]) -> Option<CommandCall> {
        CommandCall::parse(prompt)
            .filter(|call| commands.iter().any(|command| command.name == call.name))
    }

    /// Answer a command here instead. `false` runs it as usual.
    async fn handle_command(&self, call: &CommandCall, client: &ClientHandle) -> bool {
        let _ = (call, client);
        false
    }

    /// The message a command sends to the model, for a command that
    /// [`handle_command`](Self::handle_command) left alone. `None` runs the
    /// command as usual.
    async fn command_prompt(&self, call: &CommandCall) -> Option<InputMessage> {
        let _ = call;
        None
    }

    /// Run a command of kind [`CommandKind::Run`].
    async fn run_command(
        &self,
        name: &str,
        arguments: Option<&str>,
    ) -> Result<CommandOutput, HostError> {
        Ok(self.session().run_command(name, arguments).await?)
    }

    /// Whether a command can change the settings of every open session.
    fn command_changes_all_sessions(&self, name: &str) -> bool {
        let _ = name;
        false
    }
}

impl From<crate::CommandInfo> for AcpCommand {
    fn from(command: crate::CommandInfo) -> Self {
        Self {
            arguments: command.arguments,
            ..Self::new(command.name, command.description)
        }
    }
}

pub(super) fn arguments_missing(arguments: &[CommandArgument], given: &str) -> Option<String> {
    let required: Vec<&str> = arguments
        .iter()
        .filter(|argument| argument.required)
        .map(|argument| argument.name.as_str())
        .collect();
    (given.is_empty() && !required.is_empty()).then(|| required.join(", "))
}
