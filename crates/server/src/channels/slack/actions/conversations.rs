//! Slack actions of a coordinated channel ("one agent, with threads",
//! `channel_conversation`).
//!
//! Decisions:
//! - A work thread is a child session of the channel's coordinator: same
//!   org, same agent, created by `start_thread`. It has no channel of its
//!   own (`sessions.channel_id` stays the coordinator's), so it borrows the
//!   coordinator's after the same checks: the parent is this channel's
//!   session (THREAT[TM-SLACK-005]), the agents match, the channel is live
//!   and coordinated.
//! - A thread speaks only in conversations the coordinator heard: one it is
//!   linked to, one whose message the host routed to it, or (to begin with)
//!   the conversation the coordinator was in when it started the thread.
//!   `reply_to` may name any thread the coordinator received a message from;
//!   nothing else. `reply_to: "channel"` stays the coordinator's.
//! - Speaking links: a thread's post makes it the conversation's owner, so
//!   the conversation's next message is routed to it. A coordinator's post
//!   changes no ownership (relaying a thread's result must not take the
//!   conversation back).
//! - Every post adds a line to the conversation, so a session that did not
//!   say it hears it next time.
//! - Once more than one thread spoke in a conversation, a thread's posts
//!   start with "↳ <thread title>" so people can tell the work apart.

use everruns_contracts::error_causes::WithCauses as _;
use everruns_contracts::runtime::channel::DeliveryTarget;
use everruns_contracts::runtime::channel_conversation::{ConversationRecord, conversation_key};
use everruns_contracts::slack_action::SlackActionError;

use super::post_message::TOP_OF_CONVERSATION;
use super::{DbSlackActionInvoker, SlackActionContext};
use crate::domains::agent_channels::record::SessionBinding;
use crate::storage::SessionRow;

/// Who is posting in a coordinated channel.
#[derive(Debug, Clone)]
pub(super) struct Speaker {
    /// The channel row.
    pub channel_id: uuid::Uuid,
    /// A work thread's title; `None` for the coordinator.
    pub work: Option<String>,
}

impl Speaker {
    pub(super) fn coordinator(channel_id: uuid::Uuid) -> Self {
        Self {
            channel_id,
            work: None,
        }
    }
}

const SLACK: &str = "slack";

fn transient(error: impl std::fmt::Display) -> SlackActionError {
    SlackActionError::Transient(error.to_string())
}

impl DbSlackActionInvoker {
    /// The coordinator's channel, for a work thread of a coordinated
    /// channel; `None` for any other session.
    pub(super) async fn work_thread_context(
        &self,
        session: &SessionRow,
        input_message_id: Option<&str>,
        reply_to: Option<&str>,
    ) -> Result<Option<SlackActionContext>, SlackActionError> {
        let Some(parent_id) = session.parent_session_id else {
            return Ok(None);
        };
        let Some(parent) = self
            .db
            .get_session(self.org_id, parent_id)
            .await
            .map_err(transient)?
        else {
            return Ok(None);
        };
        if parent.channel_id.is_none()
            || parent.agent_id.is_none()
            || parent.agent_id != session.agent_id
        {
            return Ok(None);
        }
        let (_, channel) = self.resolve_action_channel(&parent).await?;
        let Some(config) = channel.slack_config() else {
            return Ok(None);
        };
        if config.session_strategy != SessionBinding::Coordinated {
            return Ok(None);
        }
        if !channel.enabled || !channel.status.is_live() {
            return Err(SlackActionError::ChannelUnavailable);
        }
        if config.bot_token.trim().is_empty() {
            return Err(SlackActionError::NotConfigured);
        }
        let target = self
            .work_thread_target(
                session,
                &parent,
                channel.internal_id,
                input_message_id,
                reply_to,
            )
            .await?;
        if config
            .channel_id
            .as_deref()
            .is_some_and(|id| id != target.channel_id)
        {
            return Err(SlackActionError::ChannelUnavailable);
        }
        let title = session
            .title
            .clone()
            .filter(|title| !title.trim().is_empty())
            .unwrap_or_else(|| "Thread".to_string());
        Ok(Some(SlackActionContext {
            channel_id: channel.internal_id,
            channel_revision: channel.updated_at,
            installation: channel.public_id.to_string(),
            team: config.team_id,
            bot_token: config.bot_token,
            channel: target.channel_id,
            thread_ts: target.thread_ref,
            lent_to: None,
            speaker: Some(Speaker {
                channel_id: channel.internal_id,
                work: Some(title),
            }),
        }))
    }

    /// Where a work thread's action goes.
    async fn work_thread_target(
        &self,
        session: &SessionRow,
        parent: &SessionRow,
        channel_id: uuid::Uuid,
        input_message_id: Option<&str>,
        reply_to: Option<&str>,
    ) -> Result<DeliveryTarget, SlackActionError> {
        let me = session.id.to_string();
        let linked: Vec<ConversationRecord> = self
            .db
            .channel_conversations_of_work(channel_id, &me)
            .await
            .map_err(transient)?
            .into_iter()
            .filter_map(|record| serde_json::from_value(record).ok())
            .collect();
        if let Some(reply_to) = reply_to.map(str::trim) {
            if reply_to == TOP_OF_CONVERSATION {
                return Err(SlackActionError::InvalidArgument(
                    "A thread answers in its conversations; posting at the top of the channel is the coordinator's. Leave reply_to out, or pass a thread ts.".into(),
                ));
            }
            if let Some(target) = linked
                .iter()
                .filter_map(|record| record.target.clone())
                .find(|target| target.thread_ref == reply_to)
            {
                return Ok(target);
            }
            // A conversation the coordinator heard.
            for heard_by in [session.id, parent.id] {
                if let Some(row) = self
                    .db
                    .channel_input_target_for_reference(heard_by.uuid(), channel_id, reply_to)
                    .await
                    .map_err(transient)?
                {
                    return target_of(&row);
                }
            }
            return Err(SlackActionError::InvalidArgument(format!(
                "reply_to `{reply_to}` is not a Slack conversation of this channel; use the thread ts of a message the coordinator received, or leave reply_to out"
            )));
        }
        // The message the host routed to this thread started this turn.
        if let Some(input) = input_message_id
            && let Some(row) = self
                .db
                .channel_input_target(session.id.uuid(), channel_id, input)
                .await
                .map_err(transient)?
        {
            return target_of(&row);
        }
        // The conversation this thread spoke in last.
        if let Some(target) = linked.into_iter().find_map(|record| record.target) {
            return Ok(target);
        }
        // A new thread starts in the conversation its coordinator was in.
        let row = self
            .db
            .channel_input_target_before(parent.id.uuid(), channel_id, session.created_at)
            .await
            .map_err(transient)?
            .ok_or_else(|| {
                SlackActionError::InvalidArgument(
                    "This thread has no Slack conversation yet; pass reply_to with the thread ts the coordinator received the request in".into(),
                )
            })?;
        target_of(&row)
    }

    /// Record a post in its conversation: a line for the others, and a
    /// thread's ownership. Best effort: the post already happened.
    pub(super) async fn record_post(&self, context: &SlackActionContext, text: &str) {
        let Some(speaker) = &context.speaker else {
            return;
        };
        let target = DeliveryTarget::new(&context.channel, &context.thread_ts);
        let key = conversation_key(SLACK, &target);
        let mut record = match self.db.channel_conversation(speaker.channel_id, &key).await {
            Ok(Some(record)) => {
                serde_json::from_value(record).unwrap_or_else(|_| ConversationRecord::new(&key))
            }
            Ok(None) => ConversationRecord::new(&key),
            Err(error) => {
                tracing::warn!(error = %error.with_causes(), "slack: could not read a conversation to record a post");
                return;
            }
        };
        let me = self.session_id.to_string();
        if record.target.is_none() {
            record.target = Some(target);
        }
        let author = match &speaker.work {
            Some(title) => {
                record.link(&me, Some(title), true);
                format!("you, in thread \"{title}\"")
            }
            None => "you, as coordinator".to_string(),
        };
        let seq = record.append(&author, text, Some(&me), None);
        record.mark_seen(&me, seq);
        if let Err(error) =
            crate::channels::host::save_conversation(&self.db, speaker.channel_id, &record).await
        {
            tracing::warn!(error = %error.with_causes(), "slack: could not record a post in its conversation");
        }
    }

    /// The "↳ <title>" label a thread's post starts with once its
    /// conversation is shared by more than one thread.
    pub(super) async fn work_label(&self, context: &SlackActionContext) -> Option<String> {
        let speaker = context.speaker.as_ref()?;
        let title = speaker.work.as_ref()?;
        let key = conversation_key(
            SLACK,
            &DeliveryTarget::new(&context.channel, &context.thread_ts),
        );
        let record: ConversationRecord = self
            .db
            .channel_conversation(speaker.channel_id, &key)
            .await
            .ok()
            .flatten()
            .and_then(|record| serde_json::from_value(record).ok())?;
        let me = self.session_id.to_string();
        let others = record.work.iter().any(|work| work.session_id != me);
        others.then(|| format!("_↳ {title}_"))
    }
}

fn target_of(
    row: &crate::storage::ChannelInputTargetRow,
) -> Result<DeliveryTarget, SlackActionError> {
    let channel = row.target["channel_id"]
        .as_str()
        .filter(|channel| !channel.is_empty())
        .ok_or(SlackActionError::NoSlackSession)?;
    Ok(DeliveryTarget::new(channel, &row.thread_ref))
}
