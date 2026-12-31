//! Typed configuration for a Slack endpoint.
//!
// Split out of `app.rs` (EVE-1069): that file is on the size ratchet's debt
// list, and one-click install adds to this type rather than to the rest of it.

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use chrono::{DateTime, Utc};

use super::exposure::PublicToolVisibility;
use super::{SessionBinding, default_ag_ui_generic_tool_text, is_default_ag_ui_generic_tool_text};

/// When a Slack message may start an agent turn, independently of delivery style.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum SlackResponsePolicy {
    /// Every message in a joined channel starts a turn.
    ///
    /// Still the read default, so a stored config written before the field
    /// existed keeps answering everything. New channels get
    /// [`apply_new_slack_channel_defaults`] instead.
    #[default]
    AllMessages,
    /// Only explicit mentions and direct messages.
    MentionsOnly,
    /// Mentions, direct messages, and clearly warranted unmentioned requests.
    RelevantMessages,
}

/// How Slack reaches this channel.
///
/// Decision: Socket Mode is how a self-hosted Everruns without a public HTTPS
/// address talks to Slack. Everruns opens an outgoing WebSocket with the app's
/// `xapp-` token and Slack delivers events and button clicks over it, so
/// nothing has to reach the server. The Request URL stays the default for
/// channels created without a choice, since every channel before this used it.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum SlackConnection {
    /// Slack posts each event to this channel's Request URL (public HTTPS).
    #[default]
    RequestUrl,
    /// Everruns keeps a WebSocket open to Slack; no public address needed.
    SocketMode,
}

/// Typed Slack channel configuration.
/// Parsed from the `channel_config` JSON field on App.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SlackChannelConfig {
    /// Slack signing secret for verifying webhook requests.
    ///
    /// May be empty while the channel is being configured. An empty value
    /// causes all incoming requests to fail signature verification.
    #[serde(default)]
    pub signing_secret: String,
    /// Slack Bot OAuth token for sending responses.
    ///
    /// May be empty while the channel is being configured.
    #[serde(default)]
    pub bot_token: String,
    /// How Slack reaches this channel.
    #[serde(default)]
    pub connection: SlackConnection,
    /// App-level token (`xapp-`, scope `connections:write`) for Socket Mode.
    ///
    /// Write-only like the other secrets: API responses carry
    /// `app_token_configured` instead.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub app_token: String,
    /// Set when this deployment created the endpoint's Slack app (EVE-1069).
    /// Absent on a hand-configured endpoint.
    ///
    /// Never reaches an API response: `redact_channel_config` drops the whole
    /// object and surfaces `slack_app_provisioned: true` instead, so it carries
    /// no schema.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(ignore)]
    pub provisioned_app: Option<super::slack_provisioning::ProvisionedSlackApp>,
    /// Slack channel ID to listen on (e.g., "C0123456789").
    #[serde(skip_serializing_if = "Option::is_none")]
    pub channel_id: Option<String>,
    /// Slack team/workspace ID.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub team_id: Option<String>,
    /// What identity keys the session for incoming messages.
    #[serde(default)]
    pub session_strategy: SessionBinding,
    /// Decides whether an incoming message warrants starting an agent turn.
    #[serde(default)]
    pub response_policy: SlackResponsePolicy,
    /// Set when Slack successfully verifies the webhook URL (url_verification challenge).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub webhook_verified_at: Option<DateTime<Utc>>,
    /// Set when the first real message is received from Slack.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_message_received_at: Option<DateTime<Utc>>,
    /// Whether this app also serves Slack's agent surface (the assistant pane).
    ///
    /// One boolean, not a mode: enabling Slack's Agents feature does not replace
    /// the channel bot, it adds an assistant container alongside it. The same app
    /// answers `@mentions` in channels *and* messages in the pane, and which
    /// surface an event belongs to is read from the event at runtime rather than
    /// from config (EVE-973).
    #[serde(default)]
    pub agent_surface_enabled: bool,
    /// Show approval cards only to the requester using Slack ephemeral messages.
    #[serde(default)]
    pub private_approvals: bool,
    /// Post a message when a run of the agent waits for a permission, stopped
    /// on something only a person can fix, or went silent. On unless turned
    /// off.
    #[serde(default = "on", skip_serializing_if = "is_on")]
    pub stuck_agent_notices: bool,
    /// Tool activity visibility for the agent pane's live status line.
    ///
    /// The pane is a user-facing surface like a published AG-UI endpoint, so it
    /// answers to the same policy rather than a second, divergent one (EVE-975).
    #[serde(default)]
    pub tool_visibility: PublicToolVisibility,
    /// Status text shown while a tool runs, when `tool_visibility` is `generic`.
    #[serde(
        default = "default_ag_ui_generic_tool_text",
        skip_serializing_if = "is_default_ag_ui_generic_tool_text"
    )]
    pub generic_tool_text: String,
}

fn on() -> bool {
    true
}

fn is_on(value: &bool) -> bool {
    *value
}

/// Defaults written into a Slack channel's config when it is created.
///
/// Decision (2026-12-19): new Slack channels are coordinated ("one agent,
/// with threads", `channel_conversation`): one coordinator session per Slack
/// channel, each piece of work in a thread that answers where it was asked.
/// It replaces `per_channel` as the default; existing channels keep theirs.
///
/// Earlier decision: new Slack channels share one session per Slack channel and answer
/// only relevant messages (mentions, DMs, and clear requests within the
/// agent's purpose). That is how an agent behaves as a teammate in a room
/// rather than a bot that opens a fresh session for every thread and replies
/// to every line. The serde defaults on [`SlackChannelConfig`] stay
/// `per_thread` / `all_messages` on purpose: they also decide how stored
/// configs that never set these fields are read, and changing them would
/// silently change every existing channel. Writing the new values explicitly
/// at creation keeps existing records as they are.
pub(crate) fn apply_new_slack_channel_defaults(config: &mut serde_json::Value) {
    if config.is_null() {
        *config = serde_json::Value::Object(Default::default());
    }
    let Some(object) = config.as_object_mut() else {
        return;
    };
    object
        .entry("session_strategy")
        .or_insert_with(|| serde_json::json!(SessionBinding::Coordinated));
    object
        .entry("response_policy")
        .or_insert_with(|| serde_json::json!(SlackResponsePolicy::RelevantMessages));
}

/// OAuth consent must request the same bot scopes the manifest declares.
pub(crate) fn slack_bot_scopes(agent_surface_enabled: bool) -> Vec<&'static str> {
    let mut scopes = vec![
        "chat:write",
        "reactions:write",
        // Hears reactions people add on the agent's and their own messages.
        "reactions:read",
        "channels:history",
        "groups:history",
        "im:history",
        "mpim:history",
        "app_mentions:read",
        "users:read",
        "files:read",
        "files:write",
    ];
    if agent_surface_enabled {
        scopes.push("assistant:write");
    }
    scopes
}

#[cfg(test)]
mod tests {
    use super::super::DEFAULT_AG_UI_GENERIC_TOOL_TEXT;
    use super::*;
    #[test]
    fn private_approvals_are_opt_in() {
        let old: SlackChannelConfig = serde_json::from_value(serde_json::json!({})).unwrap();
        assert!(!old.private_approvals);
        let private: SlackChannelConfig =
            serde_json::from_value(serde_json::json!({"private_approvals": true})).unwrap();
        assert!(private.private_approvals);
        assert_eq!(
            serde_json::to_value(private).unwrap()["private_approvals"],
            true
        );
    }

    #[test]
    fn test_slack_channel_config_full() {
        let json = r#"{
            "signing_secret": "sec123",
            "bot_token": "xoxb-tok",
            "channel_id": "C123",
            "team_id": "T123",
            "session_strategy": "per_channel",
            "reply_mode": "tool_only"
        }"#;
        // `reply_mode` moved to the agent (`communication`); encrypted configs
        // written before that still carry it and must keep parsing.
        let config: SlackChannelConfig = serde_json::from_str(json).unwrap();
        assert_eq!(config.signing_secret, "sec123");
        assert_eq!(config.bot_token, "xoxb-tok");
        assert_eq!(config.channel_id.as_deref(), Some("C123"));
        assert_eq!(config.team_id.as_deref(), Some("T123"));
        assert_eq!(config.session_strategy, SessionBinding::Conversation);
        assert!(
            serde_json::to_value(&config)
                .unwrap()
                .get("reply_mode")
                .is_none()
        );
    }

    /// Channels stored before the agent surface existed have no such key, and
    /// must keep parsing with it off (EVE-973).
    #[test]
    fn test_slack_channel_config_defaults_agent_surface_off() {
        let json = r#"{"signing_secret":"s","bot_token":"t"}"#;
        let config: SlackChannelConfig = serde_json::from_str(json).unwrap();
        assert!(!config.agent_surface_enabled);
    }

    #[test]
    fn test_slack_channel_config_timestamps_skipped_when_none() {
        let config = SlackChannelConfig {
            signing_secret: "s".into(),
            bot_token: "t".into(),
            connection: Default::default(),
            app_token: String::new(),
            provisioned_app: None,
            channel_id: None,
            team_id: None,
            session_strategy: SessionBinding::Thread,
            response_policy: SlackResponsePolicy::default(),
            webhook_verified_at: None,
            first_message_received_at: None,
            agent_surface_enabled: false,
            private_approvals: false,
            stuck_agent_notices: true,
            tool_visibility: PublicToolVisibility::default(),
            generic_tool_text: DEFAULT_AG_UI_GENERIC_TOOL_TEXT.to_string(),
        };
        let json = serde_json::to_value(&config).unwrap();
        assert!(json.get("webhook_verified_at").is_none());
        // The default text is a knob nobody turned; serialising it into every
        // stored Slack config would be noise, same as the AG-UI config.
        assert!(json.get("generic_tool_text").is_none());
        assert!(json.get("first_message_received_at").is_none());
        // Absent on a hand-configured endpoint (EVE-1069).
        assert!(json.get("provisioned_app").is_none());
    }
}
