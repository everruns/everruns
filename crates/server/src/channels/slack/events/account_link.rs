//! Slack half of self-service account linking
//! (api/user_connections/actor_links.rs): a person who started linking in the
//! console sends the one-time code to any agent in a direct message. The
//! signed event proves they own the sending Slack account, so the code is
//! consumed here and never reaches the agent.
use super::SlackState;
use crate::domains::agent_channels::record::slack_channel::SlackChannelConfig;
use crate::storage::runtime_identity::links::{LinkProofKey, link_code_hash};
use everruns_contracts::error_causes::WithCauses as _;
use serde_json::{Value, json};

/// A link code sent in a direct message: who sent it, where, and the code.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct LinkCodeMessage {
    pub team: String,
    pub user: String,
    pub channel: String,
    pub code: String,
    /// `link ABCD-EFGH` (with the word) is unmistakably meant for linking.
    pub explicit: bool,
}

/// The link code in an `event_callback` body, when it is a person's plain
/// direct message that holds nothing else.
pub(crate) fn link_code_message(body: &Value) -> Option<LinkCodeMessage> {
    let event = &body["event"];
    if event["type"] != "message"
        || event["channel_type"] != "im"
        || event.get("subtype").is_some_and(|s| !s.is_null())
        || event.get("bot_id").is_some_and(|b| !b.is_null())
    {
        return None;
    }
    let text = event["text"].as_str()?.trim();
    let (explicit, rest) = match text.get(..5) {
        Some(prefix) if prefix.eq_ignore_ascii_case("link ") => (true, text[5..].trim()),
        _ => (false, text),
    };
    let compact: String = rest.chars().filter(|c| *c != '-').collect();
    if compact.len() != 8 || !compact.chars().all(|c| c.is_ascii_alphanumeric()) {
        return None;
    }
    Some(LinkCodeMessage {
        team: body["team_id"]
            .as_str()
            .or_else(|| body["team"]["id"].as_str())?
            .to_string(),
        user: event["user"].as_str()?.to_string(),
        channel: event["channel"].as_str()?.to_string(),
        code: rest.to_string(),
        explicit,
    })
}

/// Consume a link code. Returns `true` when the message was a link code (the
/// caller then does not hand it to the agent).
pub(crate) async fn try_link_code(
    state: &SlackState,
    org_id: i64,
    config: &SlackChannelConfig,
    body: &Value,
) -> bool {
    let Some(message) = link_code_message(body) else {
        return false;
    };
    // Only a workspace this channel is bound to can prove a Slack account.
    if config.team_id.as_deref() != Some(message.team.as_str()) {
        return false;
    }
    let name = state
        .user_name_cache
        .get(&message.user)
        .flatten()
        .unwrap_or_else(|| format!("Slack {}", message.user));
    let proved = state
        .db
        .prove_actor_link_request(
            org_id,
            LinkProofKey::Code(&link_code_hash(&message.code)),
            "slack",
            &message.team,
            &message.user,
            &name,
        )
        .await;
    let reply = match proved {
        Ok(Some(_)) => "Got it. Go back to the console and confirm the link to finish.",
        Ok(None) if message.explicit => {
            "That link code is unknown or expired. Start linking again from your account settings in the console."
        }
        Ok(None) => return false,
        Err(error) => {
            tracing::warn!(error = %error.with_causes(), "could not record a Slack link proof");
            "Linking failed on our side. Try again in a minute."
        }
    };
    if !config.bot_token.trim().is_empty()
        && let Err(error) = everruns_integrations::slack_channel::web_api::slack_api_call(
            super::SLACK_API_BASE,
            &config.bot_token,
            "chat.postMessage",
            json!({ "channel": message.channel, "text": reply }),
        )
        .await
    {
        tracing::warn!(error = %error.with_causes(), "could not answer a Slack link code");
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dm(text: &str) -> Value {
        json!({
            "type": "event_callback",
            "team_id": "T1",
            "event": {"type": "message", "channel_type": "im", "user": "U1", "channel": "D1", "text": text}
        })
    }

    #[test]
    fn a_code_in_a_direct_message_is_recognised_with_or_without_the_word() {
        let m = link_code_message(&dm("link ABCD-EFGH")).unwrap();
        assert_eq!(
            m,
            LinkCodeMessage {
                team: "T1".into(),
                user: "U1".into(),
                channel: "D1".into(),
                code: "ABCD-EFGH".into(),
                explicit: true,
            }
        );
        let bare = link_code_message(&dm(" abcdefgh ")).unwrap();
        assert!(!bare.explicit);
        assert_eq!(bare.code, "abcdefgh");
    }

    #[test]
    fn anything_else_goes_to_the_agent() {
        assert!(link_code_message(&dm("link my repo please")).is_none());
        assert!(link_code_message(&dm("hello there")).is_none());
        assert!(link_code_message(&dm("ABCD-EFGH and more")).is_none());
        let mut channel = dm("ABCD-EFGH");
        channel["event"]["channel_type"] = json!("channel");
        assert!(link_code_message(&channel).is_none());
        let mut bot = dm("ABCD-EFGH");
        bot["event"]["bot_id"] = json!("B1");
        assert!(link_code_message(&bot).is_none());
        let mut edited = dm("ABCD-EFGH");
        edited["event"]["subtype"] = json!("message_changed");
        assert!(link_code_message(&edited).is_none());
    }
}
