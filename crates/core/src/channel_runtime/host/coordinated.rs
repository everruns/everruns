//! Coordinated channels: which session takes a message ("one agent, with
//! threads", `channel_conversation`).
//!
//! Decisions:
//! - The coordinator is the session the channel's binding key names, found
//!   and created exactly as a channel-bound session is. Routing happens after
//!   admission and the duplicate check, so the relevance policy and retries
//!   behave as they do for any channel.
//! - A conversation with no linked work goes to the coordinator without a
//!   routing call. Only a real choice asks the driver's router.
//! - A router may only pick work linked to the conversation. Anything else
//!   (an id it made up, work since unlinked) goes to the coordinator.
//! - Routing must never lose a message: a store failure while reading or
//!   saving a record logs and falls back to the coordinator with no context.
//! - A message routed to a thread leaves a one-line notice in the
//!   coordinator's quiet inbox; the coordinator's next routed input drains
//!   the inbox into its context. Nothing here wakes the coordinator.

use everruns_contracts::error_causes::WithCauses as _;
use everruns_contracts::runtime::channel_conversation::{
    CONVERSATION_CONTEXT_KEY, COORDINATOR_INBOX_CAP, COORDINATOR_INBOX_KEY, ConversationRecord,
    ConversationRoute, RouteChoice, conversation_context, conversation_key,
};

use super::*;

/// Routing metadata a driver sets on a direct message: the conversation
/// belongs to its sender.
pub const CONVERSATION_PRIVATE: &str = "conversation_private";

/// Where one message of a coordinated channel goes, and what it carries.
pub(super) struct Routed {
    pub session_id: String,
    pub context: Option<Value>,
}

impl Routed {
    /// The input with its conversation context, when it has one.
    pub(super) fn with_context(&self, input: InputMessage) -> InputMessage {
        match &self.context {
            Some(context) => input.with_metadata(CONVERSATION_CONTEXT_KEY, context.clone()),
            None => input,
        }
    }

    /// Name the coordinator on a response whose message went to a thread.
    pub(super) fn annotate(&self, response: &mut ChannelResponse, coordinator: &str) {
        if self.session_id != coordinator {
            response.body["coordinator_session_id"] = json!(coordinator);
        }
    }
}

impl ChannelHost {
    /// The session that takes a message: the binding's session, or for a
    /// coordinated channel whichever of the coordinator and its threads the
    /// conversation routes to.
    pub(super) async fn route(
        &self,
        channel: &ResolvedChannel,
        driver: &Arc<dyn ChannelDriver>,
        binding: SessionBinding,
        session_id: &str,
        message: &InboundMessage,
    ) -> Routed {
        if binding != SessionBinding::Coordinated {
            return Routed {
                session_id: session_id.to_string(),
                context: None,
            };
        }
        self.route_coordinated(channel, driver, session_id, message)
            .await
    }

    async fn route_coordinated(
        &self,
        channel: &ResolvedChannel,
        driver: &Arc<dyn ChannelDriver>,
        coordinator: &str,
        message: &InboundMessage,
    ) -> Routed {
        match self
            .try_route_coordinated(channel, driver, coordinator, message)
            .await
        {
            Ok(routed) => routed,
            Err(error) => {
                warn!(channel = %channel.name(), error = %error.with_causes(), "channel: could not route a coordinated message; the coordinator takes it");
                Routed {
                    session_id: coordinator.to_string(),
                    context: None,
                }
            }
        }
    }

    async fn try_route_coordinated(
        &self,
        channel: &ResolvedChannel,
        driver: &Arc<dyn ChannelDriver>,
        coordinator: &str,
        message: &InboundMessage,
    ) -> Result<Routed, ChannelError> {
        let store = self.inner.store.as_ref();
        let name = channel.name();
        let key = conversation_key(channel.platform(), &message.reply_to);
        let mut record = store
            .conversation(name, &key)
            .await?
            .unwrap_or_else(|| ConversationRecord::new(&key));
        record.target = Some(message.reply_to.clone());
        let event = &message.event;
        if record.private_to.is_none()
            && event
                .routing_metadata
                .get(CONVERSATION_PRIVATE)
                .is_some_and(|value| value == "true")
        {
            record.private_to = Some(event.actor.actor_id.clone());
        }
        let author = event
            .actor
            .actor_name
            .clone()
            .unwrap_or_else(|| event.actor.actor_id.clone());
        let choice = if record.work.is_empty() {
            RouteChoice::Coordinator
        } else {
            driver
                .route_conversation(&ConversationRoute {
                    coordinator,
                    record: &record,
                    text: &event.text,
                    author: &author,
                })
                .await
        };
        let session_id = match choice {
            RouteChoice::Work(id) if record.work.iter().any(|work| work.session_id == id) => id,
            _ => coordinator.to_string(),
        };
        let reference = event
            .message_metadata
            .get(CHANNEL_MESSAGE_KEY)
            .and_then(Value::as_str);
        let seq = record.append(&author, &event.text, Some(&session_id), reference);
        let missed: Vec<_> = record
            .missed_by(&session_id, seq)
            .into_iter()
            .cloned()
            .collect();
        record.mark_seen(&session_id, seq);

        let mut inbox = store
            .conversation(name, COORDINATOR_INBOX_KEY)
            .await?
            .unwrap_or_else(|| ConversationRecord::new(COORDINATOR_INBOX_KEY));
        let notices = if session_id == coordinator {
            std::mem::take(&mut inbox.log)
        } else {
            let title = record
                .work
                .iter()
                .find(|work| work.session_id == session_id)
                .and_then(|work| work.title.clone())
                .unwrap_or_else(|| session_id.clone());
            let place = match message.reply_to.thread_ref.as_str() {
                "" => message.reply_to.channel_id.clone(),
                thread => format!("{} thread {thread}", message.reply_to.channel_id),
            };
            let line: String = event.text.chars().take(120).collect();
            inbox.append(
                "platform",
                &format!("{author} in {place} -> {title}: {line}"),
                None,
                None,
            );
            if inbox.log.len() > COORDINATOR_INBOX_CAP {
                let drop = inbox.log.len() - COORDINATOR_INBOX_CAP;
                inbox.log.drain(..drop);
            }
            Vec::new()
        };
        let missed_refs: Vec<_> = missed.iter().collect();
        let context =
            conversation_context(&record, &session_id, coordinator, &missed_refs, &notices);
        store.save_conversation(name, &record).await?;
        if session_id != coordinator || !notices.is_empty() {
            store.save_conversation(name, &inbox).await?;
        }
        debug!(channel = %name, conversation = %key, %session_id, "channel: routed a coordinated message");
        Ok(Routed {
            session_id,
            context: Some(context),
        })
    }
}
