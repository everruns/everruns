//! The seam a Slack-native capability acts through (EVE-1024).
//!
//! # Why the action crosses a seam instead of the token
//!
//! A Slack endpoint's `bot_token` lives in `SlackChannelConfig`, encrypted at
//! rest and resolved by the control plane. The obvious shape — hand the worker
//! the token and let the capability speak HTTP — would put a long-lived
//! workspace credential in the process that also runs model-chosen tool
//! arguments, and would need a second Slack HTTP path beside the one
//! `channels::slack::delivery` already maintains.
//!
//! So the *action* travels and the credential does not. The capability names
//! what it wants done; the implementor (the control plane, which already holds
//! the endpoint row and the retry/`Retry-After` handling) resolves the
//! session's Slack endpoint, performs the call, and returns an outcome. The
//! worker never sees `bot_token`.
//!
//! # Fail closed
//!
//! Resolution keys off the Slack channel the session came in through (its
//! channel FK; archival sessions, its App and Slack routing tag). A session
//! without one — started from the API, a schedule, or another channel — has no
//! Slack endpoint to act as, and every action must fail with
//! [`SlackActionError::NoSlackSession`](crate::slack_action::SlackActionError::NoSlackSession) rather than falling back to some other
//! endpoint's credential.
//!
//! Resolution deliberately goes through the **endpoint**, not the app: since
//! EVE-1008 the endpoint owns Slack bot identity, so one agent can carry two
//! Slack endpoints with different bots and resolving via `slack:app:{id}` would
//! pick the wrong one.

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

/// One thing an agent can ask its own Slack endpoint to do.
///
/// Kept deliberately small. Each variant is a single Slack Web API call whose
/// blast radius is the conversation the agent is already in; anything wider
/// (posting to an arbitrary channel, opening a DM) is not in this enum, so a
/// model cannot reach it by choosing arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum SlackAction {
    /// Post to the trusted conversation of a persisted input invocation.
    /// IDs are executor-supplied; the model does not select a destination.
    PostMessage {
        input_message_id: String,
        tool_call_id: String,
        text: String,
        /// Files shared into the same conversation right after the text.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        files: Vec<SlackFile>,
        /// Answer an earlier Slack message of this conversation in its
        /// thread: that message's `ts`, as the model saw it. The host only
        /// accepts a message one of this session's own signed inputs carried,
        /// so the model still cannot pick an arbitrary destination.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reply_to: Option<String>,
    },
    /// `reactions.add` — acknowledge a message with an emoji.
    AddReaction {
        /// Channel the message lives in.
        channel: String,
        /// The message's `ts`.
        timestamp: String,
        /// Emoji name without colons (e.g. `eyes`).
        name: String,
    },
    /// `chat.update` — rewrite a message the bot posted.
    UpdateMessage {
        channel: String,
        /// The `ts` of the message to rewrite.
        timestamp: String,
        /// Replacement text, rendered as Markdown blocks.
        text: String,
    },
    /// `users.info` — resolve a Slack user ID to a profile.
    LookupUser { user_id: String },
    /// `files.getUploadURLExternal` + `files.completeUploadExternal` — share a
    /// file into the conversation. The legacy `files.upload` is retired.
    UploadFile {
        /// `None` shares into this session's own conversation, chosen by the
        /// host (the tool's default). `Some` is checked against it.
        #[serde(default)]
        channel: Option<String>,
        /// Thread to share into, when the conversation is threaded. Ignored
        /// when `channel` is `None`.
        thread_ts: Option<String>,
        filename: String,
        /// The file's bytes.
        content: Vec<u8>,
        /// Optional message posted alongside the file.
        initial_comment: Option<String>,
    },
}

/// One file attached to a posted message.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlackFile {
    /// Filename shown in Slack, including its extension.
    pub filename: String,
    /// The file's bytes.
    pub content: Vec<u8>,
}

impl std::fmt::Debug for SlackFile {
    // Bytes stay out of logs.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SlackFile")
            .field("filename", &self.filename)
            .field("bytes", &self.content.len())
            .finish()
    }
}

impl SlackAction {
    /// Stable short name for logs and error messages.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::PostMessage { .. } => "post_message",
            Self::AddReaction { .. } => "add_reaction",
            Self::UpdateMessage { .. } => "update_message",
            Self::LookupUser { .. } => "lookup_user",
            Self::UploadFile { .. } => "upload_file",
        }
    }
}

/// What an action produced, shaped for a tool result.
///
/// Slack's own response bodies are not forwarded wholesale: they carry fields
/// the model has no use for and, in the case of `users.info`, more personal
/// data than an agent needs to address someone. Each variant carries the
/// narrow answer instead.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum SlackActionOutcome {
    /// Message accepted by Slack, with its reference for later edits.
    MessagePosted { channel: String, timestamp: String },
    /// The reaction is on the message (including when it already was).
    ReactionAdded { already_reacted: bool },
    /// The message was rewritten; `timestamp` echoes the message acted on.
    MessageUpdated { channel: String, timestamp: String },
    /// A resolved user. Fields are `None` when the workspace withholds them.
    User {
        user_id: String,
        display_name: Option<String>,
        real_name: Option<String>,
        is_bot: bool,
        /// Workspace-local timezone identifier, when published.
        tz: Option<String>,
    },
    /// The file is shared into the conversation.
    FileUploaded {
        file_id: String,
        permalink: Option<String>,
    },
}

/// Why an action did not happen.
///
/// Serializable so the control plane's Slack server can carry it back
/// intact.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, Serialize, Deserialize)]
#[serde(tag = "error", content = "detail", rename_all = "snake_case")]
pub enum SlackActionError {
    /// This session did not come from Slack, so there is no endpoint to act as.
    ///
    /// The one case that is a capability configuration story rather than a
    /// fault: the agent has the capability enabled and is running somewhere the
    /// capability cannot apply.
    #[error(
        "this session did not originate from Slack, so there is no Slack endpoint to act as; \
         Slack tools only work in a session created by a Slack message"
    )]
    NoSlackSession,

    /// The session's endpoint is gone, disabled, or belongs to another org.
    #[error("the Slack endpoint for this session is no longer available")]
    ChannelUnavailable,

    /// The endpoint exists but carries no bot token yet.
    #[error("the Slack endpoint for this session has no bot token configured")]
    NotConfigured,

    /// Slack refused in a way retrying cannot fix (bad scope, unknown channel).
    #[error("Slack rejected the request: {0}")]
    Rejected(String),

    /// Slack asked us to slow down.
    #[error("Slack rate limited the request{}", match .retry_after_secs {
        Some(secs) => format!(" (retry after {secs}s)"),
        None => String::new(),
    })]
    RateLimited { retry_after_secs: Option<u64> },

    /// The argument the model chose cannot be used.
    #[error("{0}")]
    InvalidArgument(String),

    /// Network trouble, a 5xx, or a store failure.
    #[error("Slack request failed: {0}")]
    Transient(String),

    /// Slack may have accepted the write. Repeating it can duplicate the effect.
    #[error("Slack acceptance is unknown; reconcile confirmed references before sending again")]
    DeliveryUnknown { confirmed: Vec<String> },

    /// Some parts were accepted; the remaining operation needs reconciliation.
    #[error("Slack partially accepted the operation: {reason}; do not resend accepted parts")]
    PartialDelivery {
        confirmed: Vec<String>,
        retry_after_secs: Option<u64>,
        reason: String,
    },
}

impl SlackActionError {
    /// Whether the model should see this as a tool error it can reason about,
    /// rather than an internal fault.
    ///
    /// Everything except [`Self::Transient`] is the model's to act on: it can
    /// stop offering Slack actions, correct an argument, or back off. A
    /// transient failure is infrastructure and is reported as such.
    pub fn is_tool_error(&self) -> bool {
        !matches!(self, Self::Transient(_))
    }
}

/// Performs [`SlackAction`]s as one session's own Slack endpoint bot.
///
/// Implemented by the control plane. An instance is **bound to one org and one
/// session** at construction, the same way `platform_store(org_id, session_id)`
/// is: the tenant and the session are the implementor's to fix, not an argument
/// a caller supplies. A capability holds only the handle it was given, so there
/// is no argument it could vary to reach another session's endpoint.
#[async_trait]
pub trait SlackActionInvoker: Send + Sync {
    /// Resolve this session's Slack endpoint and perform `action` as its bot.
    ///
    /// Returns [`SlackActionError::NoSlackSession`] when the bound session did
    /// not come through a Slack endpoint. Implementations must fail closed
    /// there rather than falling back to any other endpoint's credential.
    async fn invoke(&self, action: SlackAction) -> Result<SlackActionOutcome, SlackActionError>;
}

/// `ToolContextExtensions` handle for [`SlackActionInvoker`].
///
/// Core carries the generic extension bag but does not name this service: a
/// Slack-native capability is a hosted product capability, so the capability
/// uses the shared contract without depending on the private worker protocol.
#[derive(Clone)]
pub struct SlackActionInvokerExt(pub std::sync::Arc<dyn SlackActionInvoker>);
