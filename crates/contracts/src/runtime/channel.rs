// Multi-platform channel abstractions
//
// Design Decision: Channel adapters are the boundary between platform-specific
// protocols (Slack, Discord, Teams, Telegram) and the platform-agnostic core.
// Each adapter translates inbound platform events into InboundChannelEvent and
// receives OutboundChannelMessage for delivery. The core never imports
// platform-specific types.
//
// Design Decision: ThreadContext carries participant tracking across all
// platforms. Multi-user threads (e.g. a Slack thread with 3 people, a Discord
// channel) share a single session with per-message ExternalActor attribution.
// ThreadContext is the "who's in this conversation" view; ExternalActor is the
// "who sent this message" view.
//
// Design Decision: Async agent invocations are first-class. The
// ChannelDeliveryAdapter trait models the webhook→ack→async-response pattern
// generically. Platform adapters implement `deliver()` to post results back
// when the agent finishes (minutes to hours later).
//
// Design Decision: Platform-contributed tools (e.g. slack_add_reaction,
// discord_create_thread) are a known gap. The Capability trait already supports
// tools(), but no channel adapter contributes tools yet. Tracked for future
// work — see TODO(platform-tools) below.

use crate::error_causes::WithCauses as _;
pub use crate::runtime::channel_driver::{
    ChannelAttachmentResolver, ChannelDriver, ChannelError, ChannelRequest, ChannelResponse,
    ControlAction, Inbound, InboundControl, InboundDecision, InboundMessage, InboundReaction,
    InboundRoute,
};
pub use crate::runtime::message::ExternalActor;
use crate::runtime::typed_id::SessionId;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use std::collections::HashMap;
#[cfg(feature = "openapi")]
use utoipa::ToSchema;

// ============================================
// Thread & Participant tracking
// ============================================

/// A participant in a multi-user thread.
///
/// Wraps ExternalActor with thread-level metadata (when they joined,
/// their role in the thread). Participants are accumulated over the
/// lifetime of a session.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Participant {
    /// The external actor identity (platform user ID, display name, source).
    pub actor: ExternalActor,
    /// When this participant first appeared in the thread.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_seen_at: Option<chrono::DateTime<chrono::Utc>>,
    /// Platform-specific role (e.g. "owner", "member", "guest").
    /// Not all platforms expose this.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
}

/// Thread-level context for multi-user conversations.
///
/// A ThreadContext is created when a session is bound to a platform thread
/// and accumulates participants as messages arrive. Platform adapters update
/// this when new users join a thread.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ThreadContext {
    /// Platform-specific thread identifier (e.g. Slack thread_ts, Discord channel_id).
    pub thread_ref: String,
    /// Source platform (e.g. "slack", "discord", "teams").
    pub platform: String,
    /// Platform-specific channel/workspace context.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub platform_metadata: HashMap<String, String>,
    /// Known participants in this thread, keyed by actor_id for O(1) lookup.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub participants: HashMap<String, Participant>,
    /// What the user is currently looking at on the platform, when it reports
    /// that (Slack: `app_context_changed`). Last write wins — it is a current
    /// position, not a history.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_view: Option<ChannelViewContext>,
}

/// Session KV key holding the persisted [`ThreadContext`].
///
/// One key per session, not a prefix: a session belongs to exactly one channel
/// thread. `session_storage` reserves it from the user-facing `kv_store` tool
/// (see `is_internal_session_kv_key`) so a session or tool actor cannot forge
/// its own participant list or the "user is viewing" hint — both of which reach
/// the model as context (TM-TOOL/TM-AGENT).
pub const THREAD_CONTEXT_KV_KEY: &str = "channel:thread_context";

/// Where the user's attention is on the platform, as the platform reports it.
///
/// Deliberately opaque ids and nothing resolved. The agent has not been granted
/// access to whatever the user happens to be looking at, so this is a hint that
/// it should ask about, not a fact it can act on — see [`ThreadContext::view_summary`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelViewContext {
    /// Platform channel/conversation id the user is viewing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel_id: Option<String>,
    /// Platform team/workspace id, when reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team_id: Option<String>,
    /// When the platform reported this position.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_at: Option<chrono::DateTime<chrono::Utc>>,
}

impl ChannelViewContext {
    /// True when there is nothing worth telling the model.
    pub fn is_empty(&self) -> bool {
        self.channel_id.is_none() && self.team_id.is_none()
    }
}

impl ThreadContext {
    /// Create a new thread context for a platform thread.
    pub fn new(thread_ref: impl Into<String>, platform: impl Into<String>) -> Self {
        Self {
            thread_ref: thread_ref.into(),
            platform: platform.into(),
            platform_metadata: HashMap::new(),
            participants: HashMap::new(),
            current_view: None,
        }
    }

    /// Record a participant. Updates first_seen_at only if new.
    /// Returns true if this is a newly seen participant.
    pub fn track_participant(&mut self, actor: &ExternalActor) -> bool {
        use std::collections::hash_map::Entry;
        match self.participants.entry(actor.actor_id.clone()) {
            Entry::Vacant(entry) => {
                entry.insert(Participant {
                    actor: actor.clone(),
                    first_seen_at: Some(chrono::Utc::now()),
                    role: None,
                });
                true
            }
            Entry::Occupied(mut entry) => {
                // Update display name if it changed (user renamed)
                if actor.actor_name != entry.get().actor.actor_name {
                    entry.get_mut().actor.actor_name = actor.actor_name.clone();
                }
                false
            }
        }
    }

    /// Number of distinct participants.
    pub fn participant_count(&self) -> usize {
        self.participants.len()
    }

    /// Build a summary line for LLM context injection.
    /// e.g. "Thread participants: Alice (slack:U1), Bob (slack:U2)"
    pub fn participants_summary(&self) -> String {
        if self.participants.is_empty() {
            return String::new();
        }
        let mut names: Vec<String> = self
            .participants
            .values()
            .map(|p| p.actor.speaker_label())
            .collect();
        names.sort();
        format!("Thread participants: {}", names.join(", "))
    }

    /// Record where the user is now looking. Last write wins.
    ///
    /// Returns true when this actually changed the stored position, so callers
    /// can skip a write when the platform re-reports the same place. Observation
    /// time is metadata and does not make an otherwise identical position new.
    pub fn set_current_view(&mut self, view: ChannelViewContext) -> bool {
        let view = (!view.is_empty()).then_some(view);
        let same_position = match (&self.current_view, &view) {
            (Some(current), Some(next)) => {
                current.channel_id == next.channel_id && current.team_id == next.team_id
            }
            (None, None) => true,
            _ => false,
        };
        if same_position {
            return false;
        }
        self.current_view = view;
        true
    }

    /// One line describing where the user is looking, for model context.
    ///
    /// Phrased as a hint the agent must ask about rather than a fact it can act
    /// on. The platform reports what the *user* is viewing, which the agent may
    /// have no access to and no tool for; stating it as available context would
    /// invite the model to claim knowledge of a channel it cannot read. The id
    /// stays opaque for the same reason — resolving it to a name would mean
    /// fetching a channel the agent was never granted.
    pub fn view_summary(&self) -> String {
        let Some(view) = self.current_view.as_ref() else {
            return String::new();
        };
        let Some(channel_id) = view.channel_id.as_deref() else {
            return String::new();
        };
        format!(
            "The user is currently viewing {} channel {}. You have not been given \
             access to it — ask before assuming you can read it.",
            self.platform, channel_id
        )
    }
}

/// Decode a persisted thread context record.
///
/// A malformed record decodes to `None` rather than erroring: losing
/// accumulated participants degrades the prompt, but failing a turn over it
/// would take the whole conversation down for a context line.
///
/// The codec is shared by both writers (the channel webhook, through whatever
/// storage handle it has) and the reader (prompt assembly, through
/// `SessionStorageStore`), so the two cannot drift on shape.
pub fn decode_thread_context(raw: &str) -> Option<ThreadContext> {
    match serde_json::from_str(raw) {
        Ok(ctx) => Some(ctx),
        Err(error) => {
            tracing::warn!(error = %error.with_causes(), "Discarding malformed thread context record");
            None
        }
    }
}

/// Encode a thread context for persistence. See [`decode_thread_context`].
pub fn encode_thread_context(context: &ThreadContext) -> crate::runtime::error::Result<String> {
    serde_json::to_string(context)
        .map_err(|e| crate::runtime::error::AgentLoopError::store(e.to_string()))
}

/// Load the persisted thread context for a session, if any.
///
/// An unreadable record is treated as absent, for the reason in
/// [`decode_thread_context`].
pub async fn load_thread_context(
    store: &dyn crate::runtime::session_services::SessionStorageStore,
    session_id: SessionId,
) -> Option<ThreadContext> {
    match store.get_value(session_id, THREAD_CONTEXT_KV_KEY).await {
        Ok(Some(raw)) => decode_thread_context(&raw),
        Ok(None) => None,
        Err(error) => {
            tracing::warn!(%session_id, error = %error.with_causes(), "Failed to read persisted thread context");
            None
        }
    }
}

/// Persist the thread context for a session, replacing any previous record.
pub async fn save_thread_context(
    store: &dyn crate::runtime::session_services::SessionStorageStore,
    session_id: SessionId,
    context: &ThreadContext,
) -> crate::runtime::error::Result<()> {
    let encoded = encode_thread_context(context)?;
    store
        .set_value(session_id, THREAD_CONTEXT_KV_KEY, &encoded)
        .await
}

// ============================================
// Inbound channel events
// ============================================

/// A platform-agnostic inbound event from a channel.
///
/// Platform adapters parse their native webhook payloads into this type.
/// The server routes it to the correct session and creates the appropriate
/// input.message event.
#[derive(Debug, Clone)]
pub struct InboundChannelEvent {
    /// Who sent this message.
    pub actor: ExternalActor,
    /// Message text content (may be empty for attachment-only messages).
    pub text: String,
    /// Attached content (images, files) as platform-agnostic parts.
    pub attachments: Vec<InboundAttachment>,
    /// Platform-specific dedup key (e.g. Slack event_ts, Discord message_id).
    /// Used to prevent duplicate processing on webhook retries.
    pub dedup_key: String,
    /// Thread reference for routing to the correct session.
    /// None for DMs or platforms without threading.
    pub thread_ref: Option<String>,
    /// Platform-specific metadata for session tag construction.
    pub routing_metadata: HashMap<String, String>,
    /// Platform facts kept on the input message's metadata (Slack's
    /// `slack_ts`, `slack_thread_ts`), for history, approvals and recovery
    /// to read from one place.
    pub message_metadata: serde_json::Map<String, serde_json::Value>,
}

/// Attachment from an inbound platform message.
#[derive(Debug, Clone)]
pub enum InboundAttachment {
    /// Image with a fetchable URL.
    Image {
        url: String,
        alt_text: Option<String>,
    },
    /// Non-image file described as text.
    FileDescription {
        name: String,
        mime_type: Option<String>,
    },
    /// File bytes the platform delivered with the message. The host stores
    /// them as an attachment.
    Bytes {
        name: Option<String>,
        media_type: Option<String>,
        data: Vec<u8>,
    },
    /// Provider-owned file identifier, resolved only after host admission and
    /// intake limits. Contains no private URL or credential. The owning driver
    /// validates its installation scope and performs the provider download.
    ProviderFile {
        reference: String,
        name: Option<String>,
        media_type: Option<String>,
        size: Option<u64>,
    },
    /// A file the host downloads and stores as an attachment, such as a Slack
    /// file behind the bot token.
    Remote {
        url: String,
        name: Option<String>,
        media_type: Option<String>,
        /// Size the platform reported, to skip a download over the limit.
        size: Option<u64>,
        credential: Option<RemoteCredential>,
    },
}

impl From<crate::execution_api::MessageFile> for InboundAttachment {
    /// A caller's file as intake input: its bytes, a download, or a note when
    /// it carries neither or both, or bytes that are not base64.
    fn from(file: crate::execution_api::MessageFile) -> Self {
        use base64::Engine as _;
        let crate::execution_api::MessageFile {
            name,
            media_type,
            data,
            url,
        } = file;
        let note = |why: &str| InboundAttachment::FileDescription {
            name: format!("{} ({why})", name.as_deref().unwrap_or("file")),
            mime_type: media_type.clone(),
        };
        match (data, url) {
            (Some(data), None) => {
                match base64::engine::general_purpose::STANDARD.decode(data.trim()) {
                    Ok(data) => InboundAttachment::Bytes {
                        name,
                        media_type,
                        data,
                    },
                    Err(_) => note("not valid base64"),
                }
            }
            (None, Some(url)) => InboundAttachment::Remote {
                url,
                name,
                media_type,
                size: None,
                credential: None,
            },
            _ => note("needs exactly one of data and url"),
        }
    }
}

/// An `Authorization` header a [`InboundAttachment::Remote`] download sends,
/// only to `host`.
#[derive(Clone)]
pub struct RemoteCredential {
    /// The only host the header is sent to, such as `files.slack.com`.
    pub host: String,
    pub authorization: String,
}

impl RemoteCredential {
    pub fn bearer(host: impl Into<String>, token: &str) -> Self {
        Self {
            host: host.into(),
            authorization: format!("Bearer {token}"),
        }
    }
}

impl std::fmt::Debug for RemoteCredential {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RemoteCredential")
            .field("host", &self.host)
            .field("authorization", &"[redacted]")
            .finish()
    }
}

// ============================================
// Outbound channel messages
// ============================================

/// A platform-agnostic outbound message to deliver to a channel.
///
/// The delivery adapter translates this into platform-specific API calls
/// (e.g. Slack chat.postMessage, Discord channel message create).
#[derive(Debug, Clone)]
pub struct OutboundChannelMessage {
    /// The session this message belongs to.
    pub session_id: SessionId,
    /// Text content to deliver.
    pub text: String,
    /// Thread reference for reply targeting.
    pub thread_ref: String,
    /// Id of the input message this reply answers, when the platform can stamp
    /// it onto the posted message for later correlation. `None` leaves the
    /// message unstamped rather than inventing a key.
    pub correlation_id: Option<String>,
}

// ============================================
// Channel delivery adapter (async agent responses)
// ============================================

/// Trait for platform-specific delivery of agent responses.
///
/// Implementations handle the "last mile" of posting messages back to
/// Slack, Discord, Teams, etc. The generic delivery dispatcher calls
/// these methods; platform adapters implement them.
///
/// Lifecycle:
/// 1. Webhook arrives → adapter parses InboundChannelEvent
/// 2. Server routes to session, creates input.message, triggers agent
/// 3. Core delivery dispatcher records a pending delivery for this session/turn
/// 4. Agent runs asynchronously (seconds to hours)
/// 5. When agent output is ready, the delivery dispatcher calls `deliver()`
/// 6. When the turn completes or is cancelled, the dispatcher clears the pending delivery
#[async_trait]
pub trait ChannelDeliveryAdapter: Send + Sync {
    /// Platform identifier (e.g. "slack", "discord").
    fn platform(&self) -> &str;

    /// Require a host-owned, fenced output checkpoint before provider writes.
    fn requires_checkpoint(&self) -> bool {
        false
    }

    /// Email-like transports deliver a successful turn's completed answer as
    /// one message. Explicit conversation messages still send individually.
    /// Working notes, partial failed turns and automatic notices stay private.
    /// Whether repeating the same reply after an interrupted receipt is safe.
    /// Implementations must persist a stable deduplication key before returning.
    fn idempotent_replies(&self) -> bool {
        false
    }

    fn aggregate_replies(&self) -> bool {
        false
    }

    /// A durable inbox can replay a stable runtime input after a handoff crash.
    fn durable_intake(&self) -> bool {
        false
    }

    /// Idempotent host bookkeeping once a turn's reply handling finishes.
    async fn turn_finished(&self, _context: &DeliveryContext, _event_type: &str) -> DeliveryResult {
        DeliveryResult::Ok
    }

    /// Deliver a message to the platform channel.
    ///
    /// Called by the generic delivery dispatcher when agent output is ready.
    /// Implementations should handle retries internally for transient failures.
    async fn deliver(
        &self,
        message: &OutboundChannelMessage,
        context: &DeliveryContext,
    ) -> DeliveryResult;

    /// Send an immediate acknowledgement to the channel.
    ///
    /// Called right after webhook ingestion for async agent invocations.
    /// e.g. Slack's "On it." message in tool_only mode.
    /// Platforms that don't need an ack can return Ok(()).
    async fn send_ack(
        &self,
        thread_ref: &str,
        text: &str,
        context: &DeliveryContext,
    ) -> DeliveryResult;

    /// Progressive delivery, when the platform supports it.
    ///
    /// A capability probe rather than three more required methods: `None` — the
    /// default — means the dispatcher uses discrete delivery, so a platform
    /// without streaming stays honest instead of stubbing an API it does not
    /// have (EVE-974).
    fn streaming(&self) -> Option<&dyn ChannelStreamDelivery> {
        None
    }

    /// Live status and thread title, when the platform has an agent surface.
    ///
    /// Same capability-probe shape as `streaming`, for the same reason: `None`
    /// — the default — means the dispatcher skips status and title entirely,
    /// rather than every adapter stubbing methods for affordances its platform
    /// does not have (EVE-975).
    fn agent_surface(&self) -> Option<&dyn ChannelAgentSurface> {
        None
    }

    /// Approval prompts, when the platform draws them.
    ///
    /// `None`, the default, leaves a `request_approval` pause to the agent's
    /// own reply: the model asks, the person answers in the thread.
    fn approvals(&self) -> Option<&dyn ChannelApprovalPrompt> {
        None
    }

    /// One task-progress message per turn, edited in place, when the platform
    /// can edit a message. `None`, the default, reports no task progress.
    fn progress(&self) -> Option<&dyn ChannelProgressSurface> {
        None
    }

    /// Emoji reactions on the platform's messages, when it has them. `None`,
    /// the default, keeps reactions inside Everruns.
    fn reactions(&self) -> Option<&dyn ChannelReactionSurface> {
        None
    }

    /// Views (MCP Apps) a tool call produced, when the platform can show a
    /// stand-in for one, such as a picture and a link. `None`, the default,
    /// leaves the agent's reply to say what the view showed.
    fn app_views(&self) -> Option<&dyn ChannelAppViewSurface> {
        None
    }

    /// Sign-in prompts, when the platform can show one: a tool call stopped
    /// because an MCP server or connection needs someone to sign in. `None`,
    /// the default, leaves it to the agent's reply.
    fn connections(&self) -> Option<&dyn ChannelConnectionPrompt> {
        None
    }
}

/// Who must sign in for a [`ConnectionPrompt`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectionPromptSubject {
    /// The agent's own login: someone who manages the agent signs it in.
    Agent,
    /// The person in the conversation connects their own account.
    User,
}

/// A tool call that stopped for want of a sign-in, as a channel shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectionPrompt {
    /// The server or service, as people know it (an MCP server's name).
    pub server: String,
    /// The connection provider the sign-in is for.
    pub provider: String,
    /// Who must sign in.
    pub subject: ConnectionPromptSubject,
    /// Console-relative route where the sign-in is done, when the tool named
    /// one. A channel makes it absolute against the console's address.
    pub setup_url: Option<String>,
}

impl ConnectionPrompt {
    /// The prompt as plain text, for a platform that cannot draw a button.
    pub fn text(&self) -> String {
        match self.subject {
            ConnectionPromptSubject::Agent => format!(
                "`{}` needs to be signed in again. Someone who manages this agent can do it on \
                 the agent's MCP tab in Everruns.",
                self.server
            ),
            ConnectionPromptSubject::User => format!(
                "`{}` is not connected for you. Connect your account in Everruns (Settings, \
                 Connections), then ask again.",
                self.server
            ),
        }
    }
}

/// Shows a sign-in prompt in a conversation. The person signs in in their
/// browser and asks again; no answer path is needed here.
#[async_trait]
pub trait ChannelConnectionPrompt: Send + Sync {
    async fn prompt(
        &self,
        session_id: SessionId,
        prompt: &ConnectionPrompt,
        context: &DeliveryContext,
    ) -> DeliveryResult;
}

/// A view an MCP server shipped for a tool call (MCP Apps), as a channel
/// without a browser gets it.
#[derive(Debug, Clone, PartialEq)]
pub struct ChannelAppView {
    /// The view and the data the call returned for it.
    pub app: crate::runtime::mcp_apps::McpAppCallDetails,
    /// The call the view belongs to.
    pub tool_call_id: String,
    /// The call's text result, for a fallback.
    pub text: String,
}

/// Shows a stand-in for an MCP App view in a conversation: a rendered
/// picture, a link to the interactive view, or both. Advisory, like status:
/// a failure never fails the turn.
#[async_trait]
pub trait ChannelAppViewSurface: Send + Sync {
    async fn show(
        &self,
        session_id: SessionId,
        view: &ChannelAppView,
        context: &DeliveryContext,
    ) -> DeliveryResult;
}

/// Input message metadata key holding the platform's key for the message, in
/// the form [`ChannelReactionSurface`] names messages by (Slack:
/// `{channel}:{ts}`). The host links it to the stored message, so a reaction
/// the platform reports on it finds its way back.
pub const CHANNEL_MESSAGE_KEY: &str = "channel_message_key";

/// Emoji reactions on platform messages, both ways: the host links each
/// message it posts to its platform key, and mirrors the agent's reactions
/// onto those messages. Reactions people add on the platform come in as
/// `Inbound::Reaction`.
#[async_trait]
pub trait ChannelReactionSurface: Send + Sync {
    /// The key of the message a stream handle opened.
    fn stream_message_key(&self, handle: &str, context: &DeliveryContext) -> String;

    /// Post a reply like `deliver`, and return the posted message's key.
    async fn post_keyed(
        &self,
        message: &OutboundChannelMessage,
        context: &DeliveryContext,
    ) -> Result<Option<String>, DeliveryResult>;

    /// Add (`add = true`) or remove the agent's reaction on a message.
    /// `emoji` is the stored form: one Unicode emoji, or `:name:`.
    async fn react(
        &self,
        message_key: &str,
        emoji: &str,
        add: bool,
        context: &DeliveryContext,
    ) -> DeliveryResult;
}

/// A `request_approval` pause, as a channel shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalPrompt {
    /// What the agent wants to do.
    pub action: String,
    /// The agent's question, when it asked one beyond the action.
    pub question: Option<String>,
    /// The turn that raised the pause, when the tool result names it.
    pub turn_id: Option<String>,
}

impl ApprovalPrompt {
    /// The prompt as plain text, for a platform or a thread that cannot draw
    /// buttons.
    pub fn text(&self) -> String {
        match &self.question {
            Some(question) => format!("Approval needed: {}\n{question}", self.action),
            None => format!("Approval needed: {}", self.action),
        }
    }
}

/// A permission the turn waits for a person to allow, as a channel shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct PermissionPrompt {
    /// The open request an answer names.
    pub request_id: String,
    /// The call it holds back.
    pub tool: String,
    pub request: crate::permissions::PermissionRequest,
}

impl PermissionPrompt {
    /// The facts and the agent's note as plain text, for a platform that
    /// draws them as one block. The note is always marked as the agent's.
    pub fn text(&self) -> String {
        use crate::permissions::PermissionDetail as D;
        let request = &self.request;
        let mut lines = vec![match &request.target {
            Some(target) => format!("{} on {}", request.title, target.id),
            None => request.title.clone(),
        }];
        if let Some(person) = &request.requested_for {
            lines.push(format!("Asked for by: {person}"));
        }
        for detail in &request.details {
            match detail {
                D::Fields { fields } => lines.extend(
                    fields
                        .iter()
                        .map(|field| format!("{}: {}", field.label, field.value)),
                ),
                D::Text { text } => lines.push(text.clone()),
                D::List { title, items } => {
                    lines.extend(title.clone());
                    lines.extend(items.iter().map(|item| format!("• {item}")));
                }
                D::Link { url, label } => lines.push(format!("{label}: {url}")),
                D::File { path, name } => {
                    lines.push(format!("File: {}", name.as_ref().unwrap_or(path)));
                }
                // Better read on the full card than squeezed into a line.
                D::Table { .. } | D::Diff { .. } | D::Image { .. } => {}
            }
        }
        if let Some(reason) = &request.reason {
            lines.push(format!("The agent says: {reason}"));
        }
        if !request.approvers.roles.is_empty() {
            lines.push(format!(
                "Can be allowed by: {}",
                request.approvers.roles.join(", ")
            ));
        }
        lines.join("\n")
    }
}

/// Draws an approval prompt in a conversation. An answer comes back as the
/// next user message on the session, so no answer path is needed here.
#[async_trait]
pub trait ChannelApprovalPrompt: Send + Sync {
    /// Show a permission the turn waits on. The answer names the request; the
    /// default shows nothing and leaves it to the console.
    async fn permission(
        &self,
        _session_id: SessionId,
        _prompt: &PermissionPrompt,
        _context: &DeliveryContext,
    ) -> DeliveryResult {
        DeliveryResult::Ok
    }

    async fn prompt(
        &self,
        session_id: SessionId,
        prompt: &ApprovalPrompt,
        context: &DeliveryContext,
    ) -> DeliveryResult;
}

/// One message a delivery posts once and then edits, such as a turn's task
/// progress.
#[async_trait]
pub trait ChannelProgressSurface: Send + Sync {
    /// Post the message. Returns a handle for later edits.
    async fn post(&self, text: &str, context: &DeliveryContext) -> Result<String, String>;

    /// Preserve ambiguous acceptance and provider retry advice when opening a message.
    /// Legacy string errors cannot prove refusal, so the default fails closed.
    async fn post_checked(
        &self,
        text: &str,
        context: &DeliveryContext,
    ) -> Result<String, DeliveryResult> {
        self.post(text, context)
            .await
            .map_err(|_| DeliveryResult::Unknown {
                confirmed: Vec::new(),
            })
    }

    /// Replace the text of a posted message.
    async fn update(&self, handle: &str, text: &str, context: &DeliveryContext) -> DeliveryResult;
}

/// The agent-pane affordances a platform may offer alongside the reply itself:
/// a live status line while a turn runs, and a thread title.
///
/// Both are advisory. A failure here must never fail the turn — the reply is the
/// product and the status is decoration — so the dispatcher logs and continues.
#[async_trait]
pub trait ChannelAgentSurface: Send + Sync {
    /// Set the live status line for a thread. An empty `status` clears it.
    async fn set_status(&self, status: &str, context: &DeliveryContext) -> DeliveryResult;

    /// Set the thread's title.
    async fn set_title(&self, title: &str, context: &DeliveryContext) -> DeliveryResult;
}

/// Progressive delivery of one message as it is produced.
///
/// A stream is per *output message*, not per turn: a turn that produces three
/// messages with tool calls between them is three streams, so the reader sees
/// three replies rather than one concatenated blob.
#[async_trait]
pub trait ChannelStreamDelivery: Send + Sync {
    /// Open a stream. The returned handle identifies it until `stop`.
    async fn start(&self, context: &DeliveryContext) -> Result<String, String>;

    /// Preserve ambiguous acceptance and provider retry advice when opening a stream.
    /// Override to retain definite refusal/rate advice; legacy strings are uncertain.
    async fn start_checked(&self, context: &DeliveryContext) -> Result<String, DeliveryResult> {
        self.start(context)
            .await
            .map_err(|_| DeliveryResult::Unknown {
                confirmed: Vec::new(),
            })
    }

    /// Append newly produced text to an open stream.
    async fn append(&self, handle: &str, text: &str, context: &DeliveryContext) -> DeliveryResult;

    /// Replace all text already delivered to the stream, then close it.
    ///
    /// Platforms advertising streaming must implement this operation because
    /// output guardrails can retract text after an earlier delta was displayed.
    async fn replace(&self, handle: &str, text: &str, context: &DeliveryContext) -> DeliveryResult;

    /// Close the stream.
    ///
    /// Must run for every `start`, including on failure and cancellation: an
    /// unstopped stream is a message left spinning in the client forever, which
    /// is worse than never having streamed at all.
    async fn stop(&self, handle: &str, context: &DeliveryContext) -> DeliveryResult;
}

/// Where one conversation's replies go, without credentials.
///
/// A driver derives it from an inbound message and turns it back into a
/// [`DeliveryContext`] when posting. It is the part of a delivery that is safe
/// to persist: a pending delivery survives a restart by its target, and the
/// driver re-supplies the token.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct DeliveryTarget {
    /// Platform channel or conversation id.
    pub channel_id: String,
    /// Thread reference for reply targeting; empty for a top-level post.
    #[serde(default)]
    pub thread_ref: String,
    /// Platform extras (team id, recipient user id).
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub extra: HashMap<String, String>,
}

impl DeliveryTarget {
    /// A target in `channel_id`, threaded under `thread_ref` when non-empty.
    pub fn new(channel_id: impl Into<String>, thread_ref: impl Into<String>) -> Self {
        Self {
            channel_id: channel_id.into(),
            thread_ref: thread_ref.into(),
            extra: HashMap::new(),
        }
    }

    /// The delivery context for this target.
    pub fn context(&self, auth_token: impl Into<String>) -> DeliveryContext {
        DeliveryContext {
            auth_token: auth_token.into(),
            channel_id: self.channel_id.clone(),
            thread_ref: self.thread_ref.clone(),
            extra: self.extra.clone(),
            receipts: None,
            egress: None,
        }
    }
}

/// Context needed by a delivery adapter to post messages.
///
/// Stored when a delivery is registered, consumed when events arrive.
/// Platform adapters extend this with platform-specific fields via `extra`.
#[derive(Clone)]
pub struct DeliveryContext {
    /// Bot/app authentication token for the platform API.
    pub auth_token: String,
    /// Platform-specific channel/conversation ID.
    pub channel_id: String,
    /// Thread reference for reply targeting.
    pub thread_ref: String,
    /// Platform-specific extra context (e.g. team_id, workspace URL).
    pub extra: HashMap<String, String>,
    /// Host-scoped receipt recorder. Contains no credentials and is never serialized.
    /// An adapter records every accepted split part before attempting the next one.
    pub receipts: Option<std::sync::Arc<dyn DeliveryReceiptSink>>,
    /// Host-owned scoped provider egress. Runtime-only; never persisted or logged.
    pub egress: Option<std::sync::Arc<dyn super::egress::EgressService>>,
}

/// Durable receipts for the operation the host has already checkpointed.
#[async_trait]
pub trait DeliveryReceiptSink: Send + Sync {
    /// Record only a scoped provider message reference, never tokens or response URLs.
    /// A failure stops the operation before another part is sent.
    async fn confirmed(&self, reference: &str) -> Result<(), ChannelError>;
}

impl std::fmt::Debug for DeliveryContext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeliveryContext")
            .field("auth_token", &"[REDACTED]")
            .field("channel_id", &self.channel_id)
            .field("thread_ref", &self.thread_ref)
            .field("extra", &self.extra)
            .finish()
    }
}

/// Result of a delivery attempt.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum DeliveryResult {
    /// Message delivered successfully.
    Ok,
    /// Transient failure — caller should retry with backoff.
    TransientError(String),
    /// Permanent failure — do not retry (e.g. invalid token, channel deleted).
    PermanentError(String),
    /// Definite refusal; no output was accepted. Honor the provider's retry advice.
    RateLimited { retry_after: std::time::Duration },
    /// Acceptance is unknown. Keep the intent pending; never resend it blindly.
    Unknown { confirmed: Vec<String> },
    /// Earlier parts were accepted. Keep all their references and the final cause.
    Partial {
        confirmed: Vec<String>,
        cause: Box<DeliveryResult>,
    },
}

impl DeliveryResult {
    pub fn is_uncertain(&self) -> bool {
        match self {
            Self::Unknown { .. } => true,
            Self::Partial { cause, .. } => cause.is_uncertain(),
            _ => false,
        }
    }

    pub fn confirmed(&self) -> &[String] {
        match self {
            Self::Unknown { confirmed } | Self::Partial { confirmed, .. } => confirmed,
            _ => &[],
        }
    }

    pub fn retry_after(&self) -> Option<std::time::Duration> {
        match self {
            Self::RateLimited { retry_after } => Some(*retry_after),
            Self::Partial { cause, .. } => cause.retry_after(),
            _ => None,
        }
    }
}

impl std::fmt::Display for DeliveryResult {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Ok => f.write_str("delivered"),
            Self::TransientError(message) | Self::PermanentError(message) => f.write_str(message),
            Self::RateLimited { .. } => f.write_str("provider rate limited delivery"),
            Self::Unknown { .. } => f.write_str("provider acceptance requires reconciliation"),
            Self::Partial { .. } => f.write_str("partial delivery requires reconciliation"),
        }
    }
}

// Every result but `Ok` is returned as the failure of a delivery.
impl std::error::Error for DeliveryResult {}

// ============================================
// Session strategy (generalized from Slack)
// ============================================

/// Channel-agnostic session routing tag builder.
///
/// Given platform metadata from an InboundChannelEvent, produces the
/// session tags used to find or create the correct session.
///
/// The tag segment is deliberately NOT the binding's name: these tags key live
/// sessions, so `Thread` must keep emitting `thread`, `Conversation` `channel`,
/// and `Requester` `user`. Renaming a segment silently orphans every session
/// routed under the old one (EVE-1005).
///
/// `Shared` and `Ephemeral` return `None`: they are not keyed off inbound
/// message metadata at all. Their tags come from the exposure that owns the
/// invocation — see `trigger_session_tags` in the agent-triggers domain.
pub fn build_session_routing_tag(
    platform: &str,
    binding: &SessionBinding,
    metadata: &HashMap<String, String>,
) -> Option<String> {
    match binding {
        SessionBinding::Thread => metadata
            .get("thread_ref")
            .map(|t| format!("{}:thread:{}", platform, t)),
        // A coordinated channel's coordinator is keyed like a channel-bound
        // session, so switching a channel to `coordinated` keeps its session.
        SessionBinding::Conversation | SessionBinding::Coordinated => metadata
            .get("channel_id")
            .map(|c| format!("{}:channel:{}", platform, c)),
        SessionBinding::Requester => metadata
            .get("user_id")
            .map(|u| format!("{}:user:{}", platform, u)),
        SessionBinding::Shared | SessionBinding::Ephemeral => None,
    }
}

/// Resolve the binding actually used for one inbound event.
///
/// The declared binding is a default the transport may override per event,
/// because the surface is a property of the event rather than of configuration.
/// Slack's assistant pane is the existing case: a pane is inherently one thread,
/// so `Conversation` and `Requester` have no meaning there — but rejecting them
/// at write time would be wrong, since the same exposure also serves channels
/// where they are legitimate.
///
/// Expressing that as one function keeps the pane from being a special case in
/// the Slack adapter, and gives the next transport somewhere to put the same
/// rule instead of re-deriving it (EVE-1005).
pub fn resolve_session_binding(
    declared: SessionBinding,
    event_override: Option<SessionBinding>,
) -> SessionBinding {
    event_override.unwrap_or(declared)
}

/// What identity keys a session, for every exposure and every transport.
///
/// One enum replaces the former `SessionStrategy` (messaging channels) and
/// `InvocationSessionMode` (triggers and request/reply endpoints), which asked
/// the same question with disjoint vocabularies and forced every new surface to
/// pick a side (EVE-1005).
///
/// **The serialized values are deliberately the legacy ones.** Every variant
/// renames in Rust but serializes exactly as it did before, with the new name
/// accepted as a read alias. Persisted `channel_config` JSONB therefore needs no
/// migration, and the API and UI keep exchanging the values they already do.
/// Moving the wire vocabulary is a separate, migration-bearing change.
///
/// `Requester` keys on the **transport's own external actor id** — the Slack
/// user id, for example — never on an Everruns principal. Those
/// actors are unrelated to Everruns accounts. The caller may be anonymous
/// or signed in, so there is one consistent answer rather than a split
/// variant: whatever the transport calls the requester, scoped by the
/// `{platform}:` tag prefix that already namespaces it.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[cfg_attr(feature = "openapi", derive(ToSchema))]
#[cfg_attr(feature = "openapi", schema(example = "per_thread"))]
pub enum SessionBinding {
    /// One session per thread. Was `per_thread`.
    #[default]
    #[serde(rename = "per_thread", alias = "thread")]
    Thread,
    /// One session per channel/conversation/room. Was `per_channel`.
    #[serde(rename = "per_channel", alias = "conversation")]
    Conversation,
    /// One session per external actor. Was `per_user`.
    #[serde(rename = "per_user", alias = "requester")]
    Requester,
    /// One durable session shared by every invocation of the exposure.
    /// Was `shared_session`.
    #[serde(rename = "shared_session", alias = "endpoint")]
    Shared,
    /// A fresh session per invocation. Was `session_per_invocation`.
    #[serde(rename = "session_per_invocation", alias = "ephemeral")]
    Ephemeral,
    /// One agent, with threads: one coordinator session for the whole
    /// channel, and each piece of work in a thread (a child session) that
    /// answers in the conversations it took on. Every message is routed to
    /// the coordinator or to the thread that owns its conversation
    /// (`channel_conversation`).
    #[serde(rename = "coordinated")]
    Coordinated,
}

impl SessionBinding {
    /// Bindings keyed off an inbound message's metadata.
    pub const MESSAGE_KEYED: [SessionBinding; 4] = [
        SessionBinding::Thread,
        SessionBinding::Conversation,
        SessionBinding::Requester,
        SessionBinding::Coordinated,
    ];

    /// Bindings available where nothing is listening on a thread — triggers and
    /// request/reply endpoints.
    pub const INVOCATION_KEYED: [SessionBinding; 2] =
        [SessionBinding::Shared, SessionBinding::Ephemeral];

    /// Whether this binding is keyed off inbound message metadata.
    pub fn is_message_keyed(self) -> bool {
        Self::MESSAGE_KEYED.contains(&self)
    }
}

// TODO(platform-tools): Channel adapters should optionally contribute
// platform-specific tools via the Capability trait. Examples:
// - Slack: add_reaction, post_to_channel, create_thread, upload_file
// - Discord: create_thread, add_reaction, pin_message
// - Teams: send_adaptive_card, create_tab
// The plumbing exists (Capability::tools()), but no adapter uses it yet.
// When implementing, tools should receive platform context via ToolContext
// (which already has session access for looking up channel config).

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_thread_context_track_participant() {
        let mut ctx = ThreadContext::new("1234.5678", "slack");
        let mut actor = ExternalActor {
            actor_id: "U001".into(),
            actor_name: Some("Alice".into()),
            source: "slack".into(),
            metadata: Some(HashMap::from([("team".into(), "T1".into())])),
        };
        assert!(ctx.track_participant(&actor));
        let participant = &ctx.participants["U001"];
        assert_eq!(participant.actor, actor);
        assert!(participant.first_seen_at.is_some());
        assert!(!ctx.track_participant(&actor));
        assert_eq!(ctx.participant_count(), 1);

        // A fixed earlier instant detects timestamp replacement without sleeps.
        let first_seen = chrono::DateTime::from_timestamp(1_700_000_000, 0).unwrap();
        let participant = ctx.participants.get_mut("U001").unwrap();
        participant.first_seen_at = Some(first_seen);
        participant.role = Some("owner".into());
        actor.actor_name = Some("Alice B.".into());
        assert!(!ctx.track_participant(&actor));
        assert_eq!(ctx.participant_count(), 1);
        assert_eq!(
            ctx.participants["U001"],
            Participant {
                actor,
                first_seen_at: Some(first_seen),
                role: Some("owner".into()),
            }
        );
    }

    #[test]
    fn test_thread_context_participants_summary() {
        let mut ctx = ThreadContext::new("thread_1", "discord");
        assert_eq!(ctx.participants_summary(), "");
        for (actor_id, name) in [
            ("U003", Some("Zoe")),
            ("U002", None),
            ("U001", Some("Alice")),
        ] {
            ctx.track_participant(&ExternalActor {
                actor_id: actor_id.into(),
                actor_name: name.map(str::to_string),
                source: "discord".into(),
                metadata: None,
            });
        }
        assert_eq!(
            ctx.participants_summary(),
            "Thread participants: Alice (discord:U001), Zoe (discord:U003), discord:U002"
        );
    }

    #[test]
    fn test_build_session_routing_tags() {
        let metadata = HashMap::from([
            ("thread_ref".into(), "1234.5678".into()),
            ("channel_id".into(), "C0123".into()),
            ("user_id".into(), "U999".into()),
        ]);
        for (binding, platform, key, expected) in [
            (
                SessionBinding::Thread,
                "slack",
                "thread_ref",
                "slack:thread:1234.5678",
            ),
            (
                SessionBinding::Conversation,
                "discord",
                "channel_id",
                "discord:channel:C0123",
            ),
            (
                SessionBinding::Requester,
                "teams",
                "user_id",
                "teams:user:U999",
            ),
        ] {
            assert_eq!(
                build_session_routing_tag(platform, &binding, &metadata).as_deref(),
                Some(expected)
            );
            let mut missing = metadata.clone();
            missing.remove(key);
            assert_eq!(
                build_session_routing_tag(platform, &binding, &missing),
                None
            );
            assert_eq!(
                build_session_routing_tag(platform, &binding, &HashMap::new()),
                None
            );
        }
    }

    /// EVE-1005: the tag segment is the old strategy word, not the new binding
    /// name. A rename here silently orphans every live session keyed under it,
    /// so the exact strings are pinned rather than derived.
    #[test]
    fn session_binding_tags_keep_their_legacy_segments() {
        let metadata = HashMap::from([
            ("thread_ref".into(), "T1".into()),
            ("channel_id".into(), "C1".into()),
            ("user_id".into(), "U1".into()),
        ]);
        for (binding, expected) in [
            (SessionBinding::Thread, Some("slack:thread:T1")),
            (SessionBinding::Conversation, Some("slack:channel:C1")),
            (SessionBinding::Requester, Some("slack:user:U1")),
            // Not keyed off inbound metadata: the exposure that owns the
            // invocation supplies these tags.
            (SessionBinding::Shared, None),
            (SessionBinding::Ephemeral, None),
        ] {
            assert_eq!(
                build_session_routing_tag("slack", &binding, &metadata).as_deref(),
                expected,
                "{binding:?}"
            );
        }
    }

    /// EVE-1005: the declared binding is a default the event may override.
    #[test]
    fn resolve_session_binding_lets_the_event_override_the_declaration() {
        // No override: configuration wins, whatever it says.
        for declared in SessionBinding::MESSAGE_KEYED {
            assert_eq!(resolve_session_binding(declared, None), declared);
        }
        // The Slack pane case: a one-thread surface forces Thread even though
        // the exposure legitimately declares Conversation for its channels.
        assert_eq!(
            resolve_session_binding(SessionBinding::Conversation, Some(SessionBinding::Thread)),
            SessionBinding::Thread
        );
        assert_eq!(
            resolve_session_binding(SessionBinding::Requester, Some(SessionBinding::Thread)),
            SessionBinding::Thread
        );
    }

    #[test]
    fn test_session_binding_wire_contract() {
        assert_eq!(SessionBinding::default(), SessionBinding::Thread);
        for (binding, wire) in [
            // Legacy `SessionBinding` values.
            (SessionBinding::Thread, "\"per_thread\""),
            (SessionBinding::Conversation, "\"per_channel\""),
            (SessionBinding::Requester, "\"per_user\""),
            // Legacy `SessionBinding` values.
            (SessionBinding::Shared, "\"shared_session\""),
            (SessionBinding::Ephemeral, "\"session_per_invocation\""),
        ] {
            assert_eq!(
                serde_json::to_string(&binding).unwrap(),
                wire,
                "{binding:?} must still serialize to its legacy value"
            );
            assert_eq!(
                serde_json::from_str::<SessionBinding>(wire).unwrap(),
                binding,
                "{wire} must still deserialize"
            );
        }
    }

    /// The new vocabulary is accepted on read, so a config written with the
    /// binding names is understood even though nothing emits them yet.
    #[test]
    fn test_session_binding_accepts_new_names_as_aliases() {
        for (alias, binding) in [
            ("\"thread\"", SessionBinding::Thread),
            ("\"conversation\"", SessionBinding::Conversation),
            ("\"requester\"", SessionBinding::Requester),
            ("\"endpoint\"", SessionBinding::Shared),
            ("\"ephemeral\"", SessionBinding::Ephemeral),
        ] {
            assert_eq!(
                serde_json::from_str::<SessionBinding>(alias).unwrap(),
                binding
            );
        }
    }
    // ============================================
    // Persisted thread context (EVE-977)
    // ============================================

    fn actor(id: &str, name: &str) -> ExternalActor {
        ExternalActor {
            actor_id: id.to_string(),
            actor_name: Some(name.to_string()),
            source: "slack".to_string(),
            metadata: None,
        }
    }

    /// The bug: a ThreadContext built per message only ever saw one speaker, so
    /// the summary never named the thread. Accumulation is the whole point.
    #[test]
    fn participants_accumulate_across_a_round_trip() {
        let mut ctx = ThreadContext::new("1700.1", "slack");
        assert!(ctx.track_participant(&actor("U1", "Alice")));

        // Survive a restart: encode, drop, decode.
        let encoded = encode_thread_context(&ctx).expect("encode");
        let mut restored = decode_thread_context(&encoded).expect("decode");

        assert!(restored.track_participant(&actor("U2", "Bob")));
        assert!(
            !restored.track_participant(&actor("U1", "Alice")),
            "re-seen actor is not new"
        );

        assert_eq!(restored.participant_count(), 2);
        assert_eq!(
            restored.participants_summary(),
            "Thread participants: Alice (slack:U1), Bob (slack:U2)"
        );
    }

    /// A malformed record degrades to "no context", never an error: losing the
    /// participant line must not take the conversation down with it.
    #[test]
    fn malformed_record_decodes_to_none() {
        assert!(decode_thread_context("not json").is_none());
        assert!(decode_thread_context("").is_none());
    }

    /// Re-reporting the same position is not a change, so it does not cause a write.
    #[test]
    fn setting_the_same_view_twice_reports_no_change() {
        let mut ctx = ThreadContext::new("1700.1", "slack");
        let view = ChannelViewContext {
            channel_id: Some("C123".to_string()),
            team_id: Some("T1".to_string()),
            observed_at: Some(chrono::Utc::now()),
        };

        assert!(
            ctx.set_current_view(view.clone()),
            "first report is a change"
        );
        let repeated = ChannelViewContext {
            observed_at: Some(chrono::Utc::now() + chrono::Duration::seconds(1)),
            ..view
        };
        assert!(
            !ctx.set_current_view(repeated),
            "a new observation time does not make the same location a change"
        );

        let moved = ChannelViewContext {
            channel_id: Some("C999".to_string()),
            team_id: Some("T1".to_string()),
            observed_at: None,
        };
        assert!(ctx.set_current_view(moved), "a real move is a change");
    }

    /// An empty report clears rather than storing a hollow record.
    #[test]
    fn empty_view_clears_the_current_position() {
        let mut ctx = ThreadContext::new("1700.1", "slack");
        ctx.set_current_view(ChannelViewContext {
            channel_id: Some("C123".to_string()),
            ..Default::default()
        });
        assert!(ctx.current_view.is_some());

        assert!(ctx.set_current_view(ChannelViewContext::default()));
        assert!(ctx.current_view.is_none());
        assert_eq!(ctx.view_summary(), "");
    }

    /// The view line must read as a hint to ask about, not as granted access —
    /// the agent has no tool for a channel the user merely happens to be in.
    #[test]
    fn view_summary_does_not_imply_access() {
        let mut ctx = ThreadContext::new("1700.1", "slack");
        ctx.set_current_view(ChannelViewContext {
            channel_id: Some("C123".to_string()),
            team_id: None,
            observed_at: None,
        });

        let summary = ctx.view_summary();
        assert!(summary.contains("C123"), "{summary}");
        assert!(summary.contains("slack"), "{summary}");
        assert!(
            summary.contains("have not been given access"),
            "must not present the channel as readable: {summary}"
        );
        assert!(summary.contains("ask before"), "{summary}");
    }

    /// Round-tripping keeps the reported position, not just the participants.
    #[test]
    fn current_view_survives_encoding() {
        let mut ctx = ThreadContext::new("1700.1", "slack");
        ctx.set_current_view(ChannelViewContext {
            channel_id: Some("C123".to_string()),
            team_id: Some("T1".to_string()),
            observed_at: None,
        });

        let restored = decode_thread_context(&encode_thread_context(&ctx).unwrap()).unwrap();
        assert_eq!(restored.current_view, ctx.current_view);
    }
}
