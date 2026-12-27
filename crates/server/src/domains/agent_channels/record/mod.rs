// Agent-owned channels. Serialized IDs and transport values remain stable.

pub mod api;
pub mod exposure;
pub mod pact_delegation;
pub mod poppy;
pub mod slack_channel;
pub mod slack_provisioning;
pub mod work_chat;

#[cfg(test)]
mod wire_names_tests;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use everruns_contracts::typed_id::{AgentChannelId, AgentId};
pub use everruns_core::channel::SessionBinding;
use exposure::{DEFAULT_PUBLIC_TOOL_ACTIVITY_TEXT, PublicToolVisibility};

use utoipa::ToSchema;

/// Per-channel lifecycle (EVE-1007).
///
/// Authoritative lifecycle for whether this channel accepts traffic.
///
/// Liveness also depends on agent-level conditions, which are folded in at
/// resolution time rather than stored here.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq, ToSchema)]
#[schema(example = "live")]
#[serde(rename_all = "lowercase")]
pub enum ChannelStatus {
    /// Configured but never published; refuses traffic.
    #[default]
    Draft,
    /// Published and accepting traffic, subject to the agent-level terms.
    Live,
    /// Explicitly turned off; refuses traffic.
    Disabled,
}

impl ChannelStatus {
    /// Whether the channel's own state permits traffic. Callers must still
    /// apply the agent-level terms.
    pub fn is_live(self) -> bool {
        matches!(self, ChannelStatus::Live)
    }
}

impl std::fmt::Display for ChannelStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ChannelStatus::Draft => write!(f, "draft"),
            ChannelStatus::Live => write!(f, "live"),
            ChannelStatus::Disabled => write!(f, "disabled"),
        }
    }
}

impl From<&str> for ChannelStatus {
    fn from(s: &str) -> Self {
        match s {
            "live" => ChannelStatus::Live,
            "disabled" => ChannelStatus::Disabled,
            _ => ChannelStatus::Draft,
        }
    }
}

/// Supported channel types for app distribution.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, ToSchema)]
#[schema(example = "webhook")]
#[serde(rename_all = "lowercase")]
pub enum ChannelType {
    Email,
    Discord,
    Slack,
    #[serde(rename = "ag_ui")]
    AgUi,
    Schedule,
    Webhook,
    /// Agent2Agent (A2A) protocol channel — JSON-RPC + API key.
    A2a,
    /// Free Communication Protocol channel — text-first HTTP ingress with an
    /// optional handshake.
    Fcp,
    /// Voice channel: callers talk to the agent; a speech model listens and
    /// speaks while the agent writes every answer (`VoiceChannelConfig`).
    Voice,
    /// Agent Execution API: the agent's base URL for code, called with agent
    /// keys (`api::AgentApiChannelConfig`).
    Api,
    /// Personal Agent Protocol front door: personal agents find the company,
    /// start sessions and talk to the agent (`poppy::PoppyChannelConfig`).
    Poppy,
    /// Authenticated hosted work experience.
    #[serde(rename = "work_chat")]
    WorkChat,
}

impl ChannelType {
    /// The bindings this transport can actually offer.
    ///
    /// A transport constrains the binding because of what it *is*, not because
    /// of a second enum: a schedule or webhook has no thread and no requester to
    /// key on, so only `Shared` and `Ephemeral` mean anything there, while a
    /// messaging channel has no single "the channel's session" to share. Before
    /// EVE-1005 this distinction was carried by having two enums, which is why
    /// every new surface had to pick a side.
    ///
    /// `AgUi` and `Fcp` carry no binding field
    /// today — their session handling is decided by the caller per request — so
    /// they offer none and reject every value.
    pub fn allowed_bindings(&self) -> &'static [SessionBinding] {
        match self {
            // Messaging: keyed off the inbound message.
            ChannelType::Slack => &SessionBinding::MESSAGE_KEYED,
            ChannelType::Discord => &[SessionBinding::Thread],
            ChannelType::Email => &[SessionBinding::Thread],
            // Nothing is listening on a thread; the exposure owns the session.
            ChannelType::Schedule | ChannelType::Webhook | ChannelType::A2a => {
                &SessionBinding::INVOCATION_KEYED
            }
            ChannelType::Api => &api::API_BINDINGS,
            // Poppy: one session per conversation, chosen by the caller.
            ChannelType::AgUi
            | ChannelType::Fcp
            | ChannelType::Voice
            | ChannelType::Poppy
            | ChannelType::WorkChat => &[],
        }
    }

    /// Whether this transport can offer `binding`.
    pub fn allows_binding(&self, binding: SessionBinding) -> bool {
        self.allowed_bindings().contains(&binding)
    }
}

impl std::fmt::Display for ChannelType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ChannelType::Email => write!(f, "email"),
            ChannelType::Slack => write!(f, "slack"),
            ChannelType::Discord => write!(f, "discord"),
            ChannelType::AgUi => write!(f, "ag_ui"),
            ChannelType::Schedule => write!(f, "schedule"),
            ChannelType::Webhook => write!(f, "webhook"),
            ChannelType::A2a => write!(f, "a2a"),
            ChannelType::Fcp => write!(f, "fcp"),
            ChannelType::Voice => write!(f, "voice"),
            ChannelType::Api => write!(f, "api"),
            ChannelType::Poppy => write!(f, "poppy"),
            ChannelType::WorkChat => write!(f, "work_chat"),
        }
    }
}

impl ChannelType {
    pub fn from_str_opt(s: &str) -> Option<Self> {
        match s {
            "email" => Some(ChannelType::Email),
            "slack" => Some(ChannelType::Slack),
            "discord" => Some(ChannelType::Discord),
            "ag_ui" => Some(ChannelType::AgUi),
            "schedule" => Some(ChannelType::Schedule),
            "webhook" => Some(ChannelType::Webhook),
            "a2a" => Some(ChannelType::A2a),
            "fcp" => Some(ChannelType::Fcp),
            "voice" => Some(ChannelType::Voice),
            "api" => Some(ChannelType::Api),
            "poppy" => Some(ChannelType::Poppy),
            "work_chat" => Some(ChannelType::WorkChat),
            _ => None,
        }
    }
}

/// An independently published communication channel owned by an Agent.
/// Each channel has its own type, config, and lifecycle status.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AgentChannel {
    /// External identifier (appchan_<32-hex>). Shown as "id" in API.
    #[serde(rename = "id")]
    #[schema(value_type = String, example = "appchan_01933b5a000070008000000000000001")]
    pub public_id: AgentChannelId,
    /// Internal UUID primary key. Never exposed in API.
    #[serde(skip, default = "Uuid::nil")]
    pub internal_id: Uuid,
    /// The agent that owns this channel. Also what lets responses carry a
    /// `view_url` to the channel's page (`/agents/{agent_id}/channels/{id}`),
    /// so a caller can hand out a direct link.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<String>, example = "agent_01933b5a000070008000000000000001")]
    pub agent_id: Option<AgentId>,
    /// Channel type (e.g. slack).
    pub channel_type: ChannelType,
    /// Channel-specific configuration (validated per channel type).
    #[serde(default)]
    pub channel_config: serde_json::Value,
    /// Authentication policy for this channel.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth: Option<Box<ChannelAuthConfig>>,
    /// Whether this channel is enabled.
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Per-channel lifecycle. Authoritative for ingress (EVE-1007); `enabled`
    /// is retained for the Channel API's existing shape.
    #[serde(default)]
    pub status: ChannelStatus,
    /// Timestamp when this channel was created.
    pub created_at: DateTime<Utc>,
    /// Timestamp when this channel was last updated.
    pub updated_at: DateTime<Utc>,
}

fn default_true() -> bool {
    true
}

impl AgentChannel {
    /// Parse channel_config as SlackChannelConfig. Returns None if not a Slack channel
    /// or if the config is invalid.
    pub fn slack_config(&self) -> Option<slack_channel::SlackChannelConfig> {
        if self.channel_type != ChannelType::Slack {
            return None;
        }
        serde_json::from_value(self.channel_config.clone()).ok()
    }

    /// Parse channel_config as AgUiChannelConfig. Returns None if not an AG-UI
    /// channel or if the config is invalid.
    pub fn ag_ui_config(&self) -> Option<AgUiChannelConfig> {
        if self.channel_type != ChannelType::AgUi {
            return None;
        }
        serde_json::from_value(self.channel_config.clone()).ok()
    }

    /// Parse channel_config as ScheduleChannelConfig. Returns None if not a
    /// schedule channel or if the config is invalid.
    pub fn schedule_config(&self) -> Option<ScheduleChannelConfig> {
        if self.channel_type != ChannelType::Schedule {
            return None;
        }
        serde_json::from_value(self.channel_config.clone()).ok()
    }

    /// Parse channel_config as WebhookChannelConfig. Returns None if not a
    /// webhook channel or if the config is invalid.
    pub fn webhook_config(&self) -> Option<WebhookChannelConfig> {
        if self.channel_type != ChannelType::Webhook {
            return None;
        }
        serde_json::from_value(self.channel_config.clone()).ok()
    }

    /// Parse channel_config as FcpChannelConfig. Returns None if not an FCP
    /// channel or if the config is invalid.
    pub fn fcp_config(&self) -> Option<FcpChannelConfig> {
        if self.channel_type != ChannelType::Fcp {
            return None;
        }
        serde_json::from_value(self.channel_config.clone()).ok()
    }

    /// Parse channel_config as A2aChannelConfig. Returns None if not an A2A
    /// channel or if the config is invalid.
    pub fn a2a_config(&self) -> Option<A2aChannelConfig> {
        if self.channel_type != ChannelType::A2a {
            return None;
        }
        serde_json::from_value(self.channel_config.clone()).ok()
    }

    /// Parse channel_config as a Poppy channel's config.
    pub fn poppy_config(&self) -> Option<poppy::PoppyChannelConfig> {
        (self.channel_type == ChannelType::Poppy)
            .then(|| serde_json::from_value(self.channel_config.clone()).ok())
            .flatten()
    }

    /// Parse channel_config as a voice channel's config.
    pub fn voice_config(&self) -> Option<everruns_contracts::voice::VoiceChannelConfig> {
        (self.channel_type == ChannelType::Voice)
            .then(|| serde_json::from_value(self.channel_config.clone()).ok())
            .flatten()
    }
}

// These accessors answer "which channel of this type does this app have",
// and deliberately filter on `enabled` rather than liveness. Liveness is
// applied separately by `channel_liveness` at the ingress gates, because
// non-ingress callers — Slack delivery recovery for sessions that are
// already running, for one — must keep working when an endpoint is
// unpublished or its agent is suspended. Folding liveness in here would
// orphan in-flight deliveries.

/// The binding a schedule, webhook or A2A exposure declares.
///
/// Those transports have no thread to key on, so they default to one durable
/// session shared by every invocation — the former `shared_session`. Spelled as
/// a function because `SessionBinding::default()` is `Thread`, which is the
/// right default for messaging and the wrong one here (EVE-1005).
pub(crate) fn default_invocation_binding() -> SessionBinding {
    SessionBinding::Shared
}

/// Default session expiration for public channel threads (6 hours).
pub const DEFAULT_SESSION_EXPIRATION_SECONDS: u32 = 6 * 60 * 60;

/// Default public AG-UI text shown while a tool call is running.
pub const DEFAULT_AG_UI_GENERIC_TOOL_TEXT: &str = DEFAULT_PUBLIC_TOOL_ACTIVITY_TEXT;

// Channel auth config is shared with serve, so it lives with the verifier in
// `everruns_core::channel_auth`; these paths stay for the server's call sites.
pub use everruns_core::channel_auth::{
    AGENTID_ISSUER, AGENTID_PROVIDER, ChannelAuthConfig, ChannelAuthMode,
    ChannelAuthProviderConfig, ChannelAuthRequirements,
};

/// Typed AG-UI channel configuration.
///
/// Parsed from the `channel_config` JSON field on Channel.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AgUiChannelConfig {
    /// Whether anonymous access is allowed for this channel (default on).
    #[serde(default = "default_true")]
    pub anonymous: bool,
    /// Optional shared bearer token for the public AG-UI endpoint.
    /// When set, requests must include the token in a supported header.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
    /// Seconds a thread stays resumable after its session was created; after
    /// that the `thread_id` starts a new session. `0` disables. Default 6 hours.
    #[serde(default = "default_session_expiration_seconds")]
    pub session_expiration_seconds: u32,
    /// Optional per-IP rate limit in requests per minute; `None` or `Some(0)`
    /// disables the per-channel limit (the global API limit still applies).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rate_limit_per_minute: Option<u32>,
    /// Public tool activity visibility for anonymous AG-UI streams.
    #[serde(default)]
    pub tool_visibility: PublicToolVisibility,
    /// Generic public text shown when `tool_visibility` is `generic`.
    #[serde(
        default = "default_ag_ui_generic_tool_text",
        skip_serializing_if = "is_default_ag_ui_generic_tool_text"
    )]
    pub generic_tool_text: String,
    /// Emit provider reasoning summaries; off because endpoints can be anonymous
    /// and summaries may derive from private prompts, tools, or retrieved data.
    #[serde(default, skip_serializing_if = "is_false")]
    pub reasoning_summary_visible: bool,
    /// Let the client answer tool-approval interrupts; off so anonymous visitors cannot (TM-TOOL-052).
    #[serde(default, skip_serializing_if = "is_false")]
    pub tool_approval_interrupts: bool,
    /// Report token usage on terminal run events; off because it reveals model and cost.
    #[serde(default, skip_serializing_if = "is_false")]
    pub usage_visible: bool,
    /// Stream subagent work as `SUBAGENT_*`; off because child output and errors reach the client.
    #[serde(default, skip_serializing_if = "is_false")]
    pub subagents_visible: bool,
    /// Stream the agent's todo list as AG-UI shared state; off because todos
    /// are `write_todos` arguments, which public tool visibility never shows.
    #[serde(default, skip_serializing_if = "is_false")]
    pub state_visible: bool,
    /// Optional inline auth config for this public endpoint. When omitted,
    /// legacy `anonymous` + `token` behavior applies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth: Option<ChannelAuthConfig>,
}

fn default_session_expiration_seconds() -> u32 {
    DEFAULT_SESSION_EXPIRATION_SECONDS
}

pub(crate) fn default_ag_ui_generic_tool_text() -> String {
    DEFAULT_AG_UI_GENERIC_TOOL_TEXT.to_string()
}

pub(crate) fn is_default_ag_ui_generic_tool_text(value: &str) -> bool {
    value == DEFAULT_AG_UI_GENERIC_TOOL_TEXT
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// Default FCP handshake body. Returned by `GET` when the channel config does
/// not override `handshake`. Kept generic so an unconfigured FCP endpoint
/// still satisfies the FCP `SHOULD` for handshake responses.
pub const DEFAULT_FCP_HANDSHAKE: &str = "FCP endpoint.\n\nPOST plain text or `application/json` (`{\"message\": \"...\"}`) to\nthis URL to talk to the agent. Replies are returned as `text/markdown`.\n\nSession state, when supported, is carried by the `fcp_session` cookie.";

/// Default response timeout for a blocking FCP POST, in seconds.
pub const DEFAULT_FCP_RESPONSE_TIMEOUT_SECONDS: u32 = 120;

/// Typed FCP channel configuration.
///
/// FCP is intentionally schema-free at the wire layer. The fields here only control server-side
/// behavior — handshake content, a single shared bearer token, session
/// reuse, rate limiting — and never constrain the body the actor sends in.
///
/// FCP deliberately exposes a **smaller** auth surface than AG-UI/A2A: it
/// supports anonymous access and a single shared bearer token, and nothing
/// else. Inline OIDC/HTTP-Basic/mTLS verifier modes are intentionally
/// **not** wired here so the FCP ingress path does not share authentication
/// machinery with other channels or with the main API's user auth stack.
/// Operators that need IdP-backed auth in front of an FCP endpoint should
/// terminate that at the edge (reverse proxy, IAP, mTLS) rather than asking
/// the FCP handler to grow another auth mode.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FcpChannelConfig {
    /// Whether anonymous access is allowed for this channel. When `false`
    /// a non-empty `token` must authenticate every `POST`.
    #[serde(default = "default_true")]
    pub anonymous: bool,
    /// Optional shared bearer token. When set, callers must send
    /// `Authorization: Bearer <token>` (or the `X-Everruns-FCP-Token`
    /// header). Validated by constant-time comparison inside the FCP
    /// handler — never via the shared channel auth verifier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
    /// Markdown body returned for `GET` requests (the FCP handshake). When
    /// omitted, a generic handshake derived from the agent's name and
    /// description is used.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handshake: Option<String>,
    /// How long (in seconds) the FCP session cookie keeps a session
    /// resumable. `0` disables expiration. Defaults to 6 hours so a
    /// long-running conversation expires on a sensible cadence.
    #[serde(default = "default_session_expiration_seconds")]
    pub session_expiration_seconds: u32,
    /// Optional per-IP rate limit (requests per minute) for the FCP endpoint.
    /// `None` or `Some(0)` disables the per-channel limit; the global API limit
    /// still applies. Counted in an FCP-specific limiter namespace so it
    /// cannot be shared or exhausted by other channels.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rate_limit_per_minute: Option<u32>,
    /// Maximum number of seconds the FCP endpoint waits for the agent to
    /// produce a reply before returning a `504`. Defaults to 120 s.
    #[serde(default = "default_fcp_response_timeout_seconds")]
    pub response_timeout_seconds: u32,
}

fn default_fcp_response_timeout_seconds() -> u32 {
    DEFAULT_FCP_RESPONSE_TIMEOUT_SECONDS
}

/// Typed schedule channel configuration.
///
/// `message` is also the template body. `{{path.to.value}}` placeholders are
/// expanded at invocation time.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ScheduleChannelConfig {
    /// Cron expression that drives the durable schedule.
    pub cron_expression: String,
    /// IANA timezone identifier for cron evaluation.
    #[serde(default = "default_timezone")]
    pub timezone: String,
    /// Whether invocations reuse a stable session or create a new one.
    #[serde(default = "default_invocation_binding")]
    pub session_mode: SessionBinding,
    /// Message content or template sent when the schedule fires.
    pub message: String,
}

/// Typed webhook channel configuration.
///
/// `message` is also the template body. `{{path.to.value}}` placeholders are
/// expanded against the incoming webhook payload and metadata.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct WebhookChannelConfig {
    /// Shared secret required from the incoming webhook request.
    pub token: String,
    /// Whether invocations reuse a stable session or create a new one.
    #[serde(default = "default_invocation_binding")]
    pub session_mode: SessionBinding,
    /// Message content or template sent when the webhook arrives.
    pub message: String,
    /// Optional per-IP rate limit applied to this agent's webhook endpoint, in
    /// requests per minute. `None` or `Some(0)` disables the per-channel limit
    /// (the global API limit still applies). Mirrors
    /// `A2aChannelConfig::rate_limit_per_minute` (EVE-627).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rate_limit_per_minute: Option<u32>,
}

fn default_timezone() -> String {
    "UTC".to_string()
}

/// Typed A2A (Agent2Agent) channel configuration.
///
/// The plaintext API key is **never** stored. Only the SHA-256 hex hash and a
/// non-secret display prefix are persisted. The plaintext is returned exactly
/// once at create / regenerate time.
///
/// `message` is the template body. `{{path.to.value}}` placeholders expand
/// against the incoming A2A request payload and metadata.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct A2aChannelConfig {
    /// SHA-256 hex digest of the API key.
    pub api_key_hash: String,
    /// Public, non-secret display prefix (e.g. `evra2a_abc1...`).
    pub api_key_prefix: String,
    /// Whether invocations reuse a stable session or create a new one.
    #[serde(default = "default_invocation_binding")]
    pub session_mode: SessionBinding,
    /// Message template rendered into the session per invocation.
    pub message: String,
    /// Optional human-readable agent name surfaced in the Agent Card.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_card_name: Option<String>,
    /// Optional description surfaced in the Agent Card.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_card_description: Option<String>,
    /// Optional per-IP rate limit applied to this agent's A2A endpoint, in
    /// requests per minute. `None` or `Some(0)` disables the per-channel
    /// limit (the global API limit still applies). Set a positive value to
    /// enforce a stricter cap on unattended agent-to-agent traffic for this
    /// app. Mirrors `AgUiChannelConfig::rate_limit_per_minute`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rate_limit_per_minute: Option<u32>,
    /// Optional inline auth config for this A2A endpoint. When omitted,
    /// legacy per-channel API-key behavior applies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth: Option<ChannelAuthConfig>,
    /// Optional shared HMAC signing secret. When set, requests must include
    /// `X-Everruns-A2A-Timestamp` + `X-Everruns-A2A-Signature` headers and
    /// the server verifies an HMAC-SHA256 signature over the exact
    /// basestring `v0:{timestamp}:{body}` (Slack-style, no whitespace
    /// between segments) plus a 5-minute timestamp window plus a
    /// signature-keyed dedup so a captured request cannot be replayed
    /// while the API key is still valid (TM-A2A-010). When `None`, the
    /// channel keeps the existing API-key-only behavior. Layered **on top
    /// of** `auth` — independent concerns: `auth` selects who can call,
    /// `signing_secret` adds replay protection on top.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signing_secret: Option<String>,
    /// Optional PACT Identity profile. When set, the endpoint is also served
    /// at `/v1/channels/{channel_id}/a2a/pact` to the personal agents listed here, which
    /// authenticate with JWTs they sign instead of the channel API key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pact: Option<PactProfileConfig>,
}

/// PACT Identity profile for an A2A endpoint (Personal Agent Consent and
/// Trust, <https://github.com/openpactprotocol/openpactprotocol>). Holds only
/// public data: issuers, audiences, and public keys.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema, PartialEq)]
pub struct PactProfileConfig {
    /// The `aud` every personal agent puts in its tokens, verbatim. One value
    /// per provider, never derived from the card URL.
    pub audience: String,
    /// Personal agents allowed to call. Any other issuer gets `401`.
    pub personal_agents: Vec<PactPersonalAgent>,
    /// Optional PACT Delegated profile: personal agents may act on the user's
    /// account with the company after the user signs in and consents.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delegation: Option<pact_delegation::PactDelegationConfig>,
}

/// A personal agent registered with a PACT endpoint.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema, PartialEq)]
pub struct PactPersonalAgent {
    /// Exact `iss` the personal agent signs with.
    pub issuer: String,
    /// HTTPS URL of the personal agent's JWKS. Set this or `jwks`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jwks_uri: Option<String>,
    /// The personal agent's public keys inline, as a JWKS document. Set this
    /// or `jwks_uri`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<Object>)]
    pub jwks: Option<serde_json::Value>,
    /// A disabled personal agent is refused with `401`.
    #[serde(default = "default_true")]
    pub enabled: bool,
}

#[cfg(test)]
mod tests;
