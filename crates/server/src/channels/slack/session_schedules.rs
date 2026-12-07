//! Session schedules in a Slack session: the fire goes through the channel
//! host, so its replies reach the Slack conversation the session is bound to.
//!
//! Decisions:
//! - A session schedule's fire used to reach Slack only through the
//!   `send_message` sender a v1 worker installs, which posts where the
//!   session's latest signed Slack input came from. A session on a data plane
//!   has no such sender (its `send_message` only records the message), and a
//!   moved session carries no signed inputs, so its scheduled briefings were
//!   written and never posted (prod, Kids Duties, 2026-12-05 and 07). The
//!   fire now goes through the channel host, as a schedule trigger with a
//!   channel target does (`agent_triggers::channel_target`): the host
//!   delivers the turn's replies like an inbound message's, on either plane.
//! - The conversation is the one the session is bound to on the channel
//!   (`slack:user:{U}` or `slack:channel:{C}`), never anything the schedule's
//!   text says (THREAT[TM-SLACK-005]). A session bound to a thread, or to no
//!   Slack conversation, fires as before.
//! - The input keeps the scheduler's id, so the schedule's budget and
//!   invocation records still name it (`client_message_id`, see
//!   [`SCHEDULED_MESSAGE_ID`]).
//! - A channel that is disabled, not live or misconfigured fires as before:
//!   the turn still runs, it just is not posted.

use std::collections::HashMap;
use std::sync::Arc;

use everruns_contracts::runtime::message_retriever::InputMessage;
use everruns_contracts::typed_id::{MessageId, SessionId};
use serde_json::Value;
use uuid::Uuid;

use super::scheduled::{SlackConversation, scheduled_delivery, target_problem};
use crate::channels::host::{ServerChannelScope, ServerChannels};
use crate::domains::agent_channels::ingress::{channel_liveness, row_to_ingress};
use crate::domains::agent_channels::record::ChannelType;
use crate::storage::{EncryptionService, StorageBackend};

/// Metadata naming the id a scheduled input must be stored under. Read and
/// removed by the channel port, and only on an input whose `source` is
/// `schedule`: a Slack event never carries either key.
pub(crate) const SCHEDULED_MESSAGE_ID: &str = "_scheduled_message_id";

/// The Slack conversation of the first binding that names one.
pub(crate) fn slack_conversation(bindings: &[(Uuid, String)]) -> Option<(Uuid, SlackConversation)> {
    bindings.iter().find_map(|(channel, key)| {
        SlackConversation::parse(key).map(|conversation| (*channel, conversation))
    })
}

/// The id a scheduled input carries for its own storage, taken out of its
/// metadata: `None` for any input that is not a schedule's.
pub(crate) fn take_scheduled_message_id(
    metadata: &mut Option<HashMap<String, Value>>,
) -> Option<Uuid> {
    let metadata = metadata.as_mut()?;
    let id = metadata.remove(SCHEDULED_MESSAGE_ID)?;
    if metadata.get("source").and_then(Value::as_str) != Some("schedule") {
        return None;
    }
    id.as_str()?.parse::<MessageId>().ok().map(|id| id.uuid())
}

/// Fire `text` into `session` through the Slack conversation it is bound to.
/// `Ok(false)` when the session has no live Slack conversation to post in;
/// the caller then fires it as before.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn fire(
    db: &Arc<StorageBackend>,
    channels: &ServerChannels,
    encryption: Option<&Arc<EncryptionService>>,
    org_id: i64,
    session: SessionId,
    message_id: MessageId,
    text: &str,
    metadata: &HashMap<String, Value>,
) -> anyhow::Result<bool> {
    let bindings = db.channel_bindings_for_session(session.uuid()).await?;
    let Some((channel_id, conversation)) = slack_conversation(&bindings) else {
        return Ok(false);
    };
    let Some(row) = db.get_ingress_channel_by_id(channel_id).await? else {
        return Ok(false);
    };
    let (context, channel) = row_to_ingress(encryption, row)?;
    if context.org_id != org_id
        || channel.channel_type != ChannelType::Slack
        || !channel.enabled
        || channel_liveness(&context, &channel).is_err()
    {
        return Ok(false);
    }
    let Some(config) = channel.slack_config() else {
        return Ok(false);
    };
    if let Some(problem) = target_problem(&config, &conversation) {
        tracing::warn!(%session, %problem, "Scheduled message not posted to Slack");
        return Ok(false);
    }
    let Some(resolved) = channels
        .resolver
        .channel_for(ServerChannelScope::new(context.clone(), channel.clone()))
    else {
        return Ok(false);
    };
    let delivery = scheduled_delivery(
        db,
        &context,
        &channel,
        &config,
        &conversation,
        Some(session),
    )
    .await;
    let mut message = InputMessage::user(text);
    for (key, value) in metadata.iter().chain(delivery.metadata.iter()) {
        message = message.with_metadata(key.clone(), value.clone());
    }
    message = message.with_metadata(SCHEDULED_MESSAGE_ID, Value::String(message_id.to_string()));
    channels
        .host
        .send(&resolved, &session.to_string(), message, delivery.target)
        .await?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_slack_binding_names_the_conversation() {
        let channel = Uuid::now_v7();
        let bindings = vec![
            (Uuid::now_v7(), "work_chat:share:abc".to_string()),
            (channel, "slack:user:U0B2B53JJMC".to_string()),
        ];
        assert_eq!(
            slack_conversation(&bindings),
            Some((channel, SlackConversation::User("U0B2B53JJMC".into())))
        );
    }

    #[test]
    fn a_thread_binding_is_no_conversation_to_post_in() {
        let bindings = vec![(Uuid::now_v7(), "slack:thread:1700000000.000200".to_string())];
        assert_eq!(slack_conversation(&bindings), None);
    }

    #[test]
    fn only_a_schedule_input_chooses_its_id() {
        let id = MessageId::from_uuid(Uuid::now_v7());
        let scheduled = |source: &str| {
            Some(HashMap::from([
                ("source".to_string(), Value::String(source.into())),
                (
                    SCHEDULED_MESSAGE_ID.to_string(),
                    Value::String(id.to_string()),
                ),
            ]))
        };

        let mut metadata = scheduled("schedule");
        assert_eq!(take_scheduled_message_id(&mut metadata), Some(id.uuid()));
        assert!(!metadata.unwrap().contains_key(SCHEDULED_MESSAGE_ID));

        // Any other input loses the key and keeps a fresh id.
        let mut metadata = scheduled("slack");
        assert_eq!(take_scheduled_message_id(&mut metadata), None);
        assert!(!metadata.unwrap().contains_key(SCHEDULED_MESSAGE_ID));

        assert_eq!(take_scheduled_message_id(&mut None), None);
    }
}
