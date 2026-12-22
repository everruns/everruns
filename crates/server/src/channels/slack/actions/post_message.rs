//! Explicit posting binds to the signed ingress of one invocation. Session-wide
//! thread context is insufficient for per-user and per-channel session reuse.
use super::*;
use crate::domains::agent_channels::record::SessionBinding;

/// The channel a server-authored event provenance names as initiator, or
/// `None` when the provenance is not channel-initiated.
///
/// Only server-authored channel provenance can authorize a post.
fn initiator_channel_id(provenance: &serde_json::Value) -> Option<&str> {
    let initiator = &provenance["initiator"];
    match initiator["type"].as_str() {
        Some("channel") => initiator["channel_id"].as_str(),
        Some("endpoint") => initiator["endpoint_id"].as_str(),
        _ => None,
    }
}

/// The Slack conversation `(channel, thread_ts)` a persisted input came from,
/// when its server-authored provenance binds it to this channel.
/// `Ok(None)` is a bound input without a thread reference.
pub(crate) fn slack_target(
    input: &crate::storage::EventRow,
    ingress_public_id: &str,
    endpoint_public_id: &str,
) -> Result<Option<(String, String)>, SlackActionError> {
    let provenance = input
        .metadata
        .as_ref()
        .ok_or(SlackActionError::NoSlackSession)?;
    // MessageService records the external participant as runtime subject
    // and nests the server-authored channel provenance under `source`.
    // `virtual_user`: messages recorded before the actor rename.
    let provenance = if provenance["type"] == "actor" || provenance["type"] == "virtual_user" {
        &provenance["source"]
    } else {
        provenance
    };
    let metadata = &input.data["message"]["metadata"];
    // THREAT[TM-SLACK-005]: bind posts to this invocation's signed ingress.
    // Event provenance is server-authored; message metadata alone is
    // caller-controlled on ordinary API inputs and cannot authorize a post.
    if initiator_channel_id(provenance) != Some(ingress_public_id)
        || metadata["_channel_id"].as_str() != Some(endpoint_public_id)
    {
        return Err(SlackActionError::NoSlackSession);
    }
    let channel = metadata["slack_channel"]
        .as_str()
        .filter(|v| !v.is_empty())
        .ok_or(SlackActionError::NoSlackSession)?;
    // A top-level DM message is answered in the DM itself (empty thread).
    if metadata[crate::channels::slack::host::SLACK_REPLY_INLINE] == true {
        return Ok(Some((channel.to_string(), String::new())));
    }
    Ok(metadata["slack_thread_ts"]
        .as_str()
        .filter(|v| !v.is_empty())
        .map(|thread_ts| (channel.to_string(), thread_ts.to_string())))
}

impl DbSlackActionInvoker {
    pub(crate) async fn resolve_action_channel(
        &self,
        session: &crate::storage::SessionRow,
    ) -> Result<(everruns_contracts::typed_id::AgentChannelId, AgentChannel), SlackActionError>
    {
        use crate::api::channel_ingress::{channel_liveness, resolve_channel};

        // The structural channel FK is authoritative.
        let public_id = match session.channel_id {
            Some(channel_id) => self
                .db
                .get_agent_channel_public_id(self.org_id, channel_id)
                .await
                .map_err(|e| SlackActionError::Transient(e.to_string()))?
                .ok_or(SlackActionError::ChannelUnavailable)?,
            None => return Err(SlackActionError::NoSlackSession),
        };
        let (context, channel) = resolve_channel(&self.db, self.encryption.as_ref(), &public_id)
            .await
            .map_err(|e| SlackActionError::Transient(e.to_string()))?
            .ok_or(SlackActionError::ChannelUnavailable)?;

        // THREAT[TM-SLACK-005]: require the same tenant, agent and channel.
        if context.org_id != self.org_id
            || channel.channel_type != ChannelType::Slack
            || session
                .channel_id
                .is_some_and(|id| id != channel.internal_id)
            || match session.agent_id {
                Some(id) => id.uuid() != context.agent_internal_id,
                None => true,
            }
        {
            return Err(SlackActionError::NoSlackSession);
        }
        channel_liveness(&context, &channel).map_err(|_| SlackActionError::ChannelUnavailable)?;
        Ok((context.public_id, channel.into_channel()))
    }

    pub(super) async fn resolve_post_context(
        &self,
        input_message_id: &str,
        reply_to: Option<&str>,
        ingress_public_id: everruns_contracts::typed_id::AgentChannelId,
        endpoint: &AgentChannel,
        config: crate::domains::agent_channels::record::slack_channel::SlackChannelConfig,
    ) -> Result<SlackActionContext, SlackActionError> {
        let message_id: everruns_contracts::typed_id::MessageId =
            input_message_id.parse().map_err(|_| {
                SlackActionError::InvalidArgument("Invalid input message reference".into())
            })?;
        let ingress_id = ingress_public_id.to_string();
        let endpoint_id = endpoint.public_id.to_string();
        // Decision (2026-12-18): `reply_to: "channel"` starts new talk at the
        // top of the conversation. Housekeeping wrote its daily report in a
        // turn a threaded message had started, so the report landed in that
        // thread; nothing let the agent say "not a reply". Only a session
        // bound to the whole conversation may: in a per-thread session a new
        // top-level message would start a thread no session listens to.
        if reply_to.map(str::trim) == Some(TOP_OF_CONVERSATION) {
            if config.session_strategy == SessionBinding::Thread {
                return Err(SlackActionError::InvalidArgument(
                    "reply_to \"channel\" needs a session bound to the whole channel; this session follows one thread, so leave reply_to out".into(),
                ));
            }
            let (channel, _) = self
                .conversation_target(&ingress_id, endpoint, SessionBinding::Conversation)
                .await?;
            if config.channel_id.as_deref().is_some_and(|id| id != channel) {
                return Err(SlackActionError::ChannelUnavailable);
            }
            return Ok(SlackActionContext {
                channel_id: endpoint.internal_id,
                channel_revision: endpoint.updated_at,
                installation: endpoint.public_id.to_string(),
                team: config.team_id,
                bot_token: config.bot_token,
                channel,
                thread_ts: String::new(),
                lent_to: None,
                speaker: None,
            });
        }
        if let Some(reply_to) = reply_to {
            let (channel, thread_ts) = self.reply_target(reply_to, &ingress_id, endpoint).await?;
            if config.channel_id.as_deref().is_some_and(|id| id != channel) {
                return Err(SlackActionError::ChannelUnavailable);
            }
            return Ok(SlackActionContext {
                channel_id: endpoint.internal_id,
                channel_revision: endpoint.updated_at,
                installation: endpoint.public_id.to_string(),
                team: config.team_id,
                bot_token: config.bot_token,
                channel,
                thread_ts,
                lent_to: None,
                speaker: None,
            });
        }
        // Decision (2026-12-15): an input the platform delivered had its
        // reply target recorded when it arrived (`channel_input_targets`,
        // written only for platform inputs on this channel, so the record
        // carries the signed-ingress check of THREAT[TM-SLACK-005]). A post
        // reads that record instead of searching the session's history; only
        // turns no platform message started (schedules, wake-ups) and inputs
        // from before the record existed read the input from the log.
        let recorded = self
            .db
            .channel_input_target(
                self.session_id.uuid(),
                endpoint.internal_id,
                &message_id.to_string(),
            )
            .await
            .map_err(|e| SlackActionError::Transient(e.to_string()))?;
        let target = match recorded {
            Some(row) => Some(recorded_target(&row)?),
            None => {
                let input = self
                    .canonical_input(message_id)
                    .await
                    .map_err(|e| SlackActionError::Transient(e.to_string()))?
                    .ok_or(SlackActionError::NoSlackSession)?;
                self.input_target(&input, &ingress_id, endpoint, config.session_strategy)
                    .await?
            }
        };
        let (channel, thread_ts) = target.ok_or_else(|| {
            SlackActionError::InvalidArgument(
                "The input has no Slack thread reference; send a new Slack message before posting"
                    .into(),
            )
        })?;
        // Decision (2026-12-18, replaces the 2026-10-11 steering redirect): a
        // post with no reply_to went to the session's newest Slack input when
        // it was newer than the turn's own, on the guess that the newest
        // message is the question being answered. When that message came from
        // another thread the guess was wrong: Housekeeping answered a
        // question from one thread under a different person's question. A
        // newer input from the SAME thread changes nothing. One from another
        // thread makes the target ambiguous, so the post is refused with both
        // threads named and the agent says which one it answers (reply_to
        // takes a thread ts). Same signed-ingress check as before: an input
        // without it cannot make a post ambiguous.
        if let Some(latest) = self
            .canonical_newest()
            .await
            .map_err(|e| SlackActionError::Transient(e.to_string()))?
            .filter(|latest| input_message_id_of(latest) != Some(message_id.to_string()))
            && let Ok(Some((other_channel, other_thread))) =
                slack_target(&latest, &ingress_id, &endpoint_id)
            && (other_channel != channel || other_thread != thread_ts)
        {
            return Err(SlackActionError::InvalidArgument(two_threads_message(
                &thread_ts,
                &other_thread,
            )));
        }
        if config.channel_id.as_deref().is_some_and(|id| id != channel) {
            return Err(SlackActionError::ChannelUnavailable);
        }
        Ok(SlackActionContext {
            channel_id: endpoint.internal_id,
            channel_revision: endpoint.updated_at,
            installation: endpoint.public_id.to_string(),
            team: config.team_id,
            bot_token: config.bot_token,
            channel,
            thread_ts,
            lent_to: None,
            speaker: None,
        })
    }

    /// Where a turn whose input has no recorded target speaks: a schedule's
    /// or the platform's own turn speaks to the conversation, an input from
    /// Slack to its own thread.
    async fn input_target(
        &self,
        input: &crate::storage::EventRow,
        ingress_id: &str,
        endpoint: &AgentChannel,
        binding: SessionBinding,
    ) -> Result<Option<(String, String)>, SlackActionError> {
        let endpoint_id = endpoint.public_id.to_string();
        Ok(
            match self
                .scheduled_target(input, ingress_id, endpoint, binding)
                .await?
            {
                Some(target) => Some(target),
                None => match slack_target(input, ingress_id, &endpoint_id) {
                    Ok(target) => target,
                    // Decision (2026-12-08): a turn the platform started (a
                    // thread result, a wake-up, a continuation) used to fail here
                    // as "not from Slack", so the agent's report stayed in the
                    // session while the tool said it was sent. It now speaks to
                    // the conversation the way a schedule does.
                    // Decision (2026-12-18): a turn that carries on earlier
                    // talk (a thread result, a completion check's
                    // continuation, a reaction, a platform notice) answers in
                    // the thread of the newest Slack message, whatever the
                    // binding. Posting it top-level in a channel-bound
                    // session split Housekeeping's follow-ups away from the
                    // thread they belonged to. Schedules, triggers and
                    // webhooks start new talk and keep speaking top-level.
                    Err(SlackActionError::NoSlackSession) if continues_talk(input) => Some(
                        self.conversation_target(ingress_id, endpoint, SessionBinding::Thread)
                            .await?,
                    ),
                    Err(SlackActionError::NoSlackSession) if is_automatic_input(input) => Some(
                        self.conversation_target(ingress_id, endpoint, binding)
                            .await?,
                    ),
                    Err(error) => return Err(error),
                },
            },
        )
    }

    /// The Slack conversation a session-schedule turn speaks to, or `None`
    /// when `input` is not a scheduled input.
    ///
    /// Decision (schedules in Slack sessions, D1): resolved here at post time
    /// rather than stamped onto the input when the schedule fires. The input
    /// keeps its `schedule` provenance and `schedule_id`, so the trace still
    /// says "scheduled", and no Slack-shaped provenance is ever written for a
    /// message Slack did not send. The target comes only from the session's
    /// latest input that passes the same signed-ingress check
    /// (THREAT[TM-SLACK-005]); the schedule's text never chooses a channel, and
    /// without such an input the post fails as before (`NoSlackSession`).
    ///
    /// Where it lands: a thread-bound session is that thread, so it keeps it.
    /// Any other binding posts top-level, which for a DM is the DM itself, so a
    /// scheduled post never lands in whichever thread happened to be last.
    async fn scheduled_target(
        &self,
        input: &crate::storage::EventRow,
        ingress_id: &str,
        endpoint: &AgentChannel,
        binding: SessionBinding,
    ) -> Result<Option<(String, String)>, SlackActionError> {
        let initiator = input
            .metadata
            .as_ref()
            .and_then(|provenance| provenance["initiator"]["type"].as_str());
        if initiator != Some("schedule") {
            return Ok(None);
        }
        self.conversation_target(ingress_id, endpoint, binding)
            .await
            .map(Some)
    }

    /// Where a turn no Slack message started speaks: a thread-bound session
    /// keeps its thread, any other binding posts top-level (a DM is the DM).
    /// Only the session's own inputs that pass the signed-ingress check
    /// (THREAT[TM-SLACK-005]) can name the conversation.
    async fn conversation_target(
        &self,
        ingress_id: &str,
        endpoint: &AgentChannel,
        binding: SessionBinding,
    ) -> Result<(String, String), SlackActionError> {
        let recorded = self
            .db
            .latest_channel_input_target(self.session_id.uuid(), endpoint.internal_id)
            .await
            .map_err(|e| SlackActionError::Transient(e.to_string()))?;
        let (channel, thread_ts) = match recorded {
            Some(row) => recorded_target(&row)?,
            // A session with no recorded input yet (its inputs arrived before
            // the record existed) searches its newest inputs.
            None => {
                let endpoint_id = endpoint.public_id.to_string();
                let candidates = self
                    .canonical_recent(&endpoint_id)
                    .await
                    .map_err(|e| SlackActionError::Transient(e.to_string()))?;
                candidates
                    .iter()
                    .find_map(|row| slack_target(row, ingress_id, &endpoint_id).ok().flatten())
                    .ok_or(SlackActionError::NoSlackSession)?
            }
        };
        Ok(match binding {
            SessionBinding::Thread => (channel, thread_ts),
            _ => (channel, String::new()),
        })
    }

    /// The thread of the earlier Slack message `reply_to` names.
    ///
    /// Decision (2026-12-08): an agent that reports a result turns later
    /// (after a thread finished, a wake-up) answers the person where they
    /// asked. The reference is model-supplied, so it only selects among this
    /// session's own inputs that pass the signed-ingress check
    /// (THREAT[TM-SLACK-005]); the post goes exactly where the reply to that
    /// input went.
    async fn reply_target(
        &self,
        reply_to: &str,
        ingress_id: &str,
        endpoint: &AgentChannel,
    ) -> Result<(String, String), SlackActionError> {
        let reply_to = reply_to.trim();
        let not_found = || {
            SlackActionError::InvalidArgument(format!(
                "reply_to `{reply_to}` is not a Slack message of this conversation; use the timestamp shown on the person's message, or leave reply_to out"
            ))
        };
        if !valid_slack_ts(reply_to) {
            return Err(not_found());
        }
        if let Some(row) = self
            .db
            .channel_input_target_for_reference(
                self.session_id.uuid(),
                endpoint.internal_id,
                reply_to,
            )
            .await
            .map_err(|e| SlackActionError::Transient(e.to_string()))?
        {
            return recorded_target(&row);
        }
        // Not recorded: an input from before the record existed, or one that
        // steered a running turn (no record of its own).
        self.canonical_reply_target(reply_to, ingress_id, &endpoint.public_id.to_string())
            .await?
            .ok_or_else(not_found)
    }
}

/// `reply_to` value that posts at the top of the conversation, not in a
/// thread.
pub(super) const TOP_OF_CONVERSATION: &str = "channel";

/// The tool error for a post whose turn holds Slack messages from two
/// threads: names both so the agent can pass the one it answers.
fn two_threads_message(own_thread: &str, other_thread: &str) -> String {
    let name = |thread: &str| {
        if thread.is_empty() {
            "the top-level conversation".to_string()
        } else {
            format!("thread {thread}")
        }
    };
    format!(
        "This turn started from a Slack message in {own}, and a newer message arrived in {other}. \
         Pass reply_to with the thread you are answering ({own_ts} or {other_ts}); \
         to answer both, post once to each.",
        own = name(own_thread),
        other = name(other_thread),
        own_ts = if own_thread.is_empty() {
            "the person's message ts"
        } else {
            own_thread
        },
        other_ts = if other_thread.is_empty() {
            "the person's message ts"
        } else {
            other_thread
        },
    )
}

/// The `(channel, thread_ts)` a recorded reply target names.
fn recorded_target(
    row: &crate::storage::ChannelInputTargetRow,
) -> Result<(String, String), SlackActionError> {
    let channel = row.target["channel_id"]
        .as_str()
        .filter(|channel| !channel.is_empty())
        .ok_or(SlackActionError::NoSlackSession)?;
    Ok((channel.to_string(), row.thread_ref.clone()))
}

/// The message id an `input.message` event carries.
fn input_message_id_of(input: &crate::storage::EventRow) -> Option<String> {
    input.data["message"]["id"].as_str().map(str::to_string)
}

/// Whether the platform, not a person or a client, wrote this input: a
/// thread result, a wake-up, a continuation, a trigger. The origin key is
/// platform-only (`strip_reserved_message_metadata`), so a client cannot
/// claim it.
fn is_automatic_input(input: &crate::storage::EventRow) -> bool {
    input.data["message"]["metadata"]
        .get(everruns_core::message::MESSAGE_ORIGIN_METADATA_KEY)
        .is_some_and(|origin| !origin.is_null())
}

/// Whether an automatic input carries on earlier talk rather than starting
/// new talk: a thread result (`task_wake`, also the legacy string form), a
/// completion check's continuation, a reaction, or a platform notice.
fn continues_talk(input: &crate::storage::EventRow) -> bool {
    let origin =
        &input.data["message"]["metadata"][everruns_core::message::MESSAGE_ORIGIN_METADATA_KEY];
    let kind = origin["kind"].as_str().or_else(|| origin.as_str());
    matches!(
        kind,
        Some("task_wake" | "turn_continuation" | "reaction" | "system")
    )
}

/// A Slack `ts`: digits, a dot, digits.
fn valid_slack_ts(value: &str) -> bool {
    value.len() <= 32
        && value.split_once('.').is_some_and(|(seconds, fraction)| {
            !seconds.is_empty()
                && !fraction.is_empty()
                && seconds
                    .bytes()
                    .chain(fraction.bytes())
                    .all(|b| b.is_ascii_digit())
        })
}

pub(super) async fn post_message(
    api_base: &str,
    session_id: SessionId,
    context: &SlackActionContext,
    provider_context: &everruns_contracts::runtime::channel::DeliveryContext,
    input_message_id: String,
    tool_call_id: String,
    text: String,
) -> Result<SlackActionOutcome, SlackActionError> {
    use everruns_core::conversation::MAX_MESSAGE_CHARS;
    if tool_call_id.trim().is_empty()
        || text.trim().is_empty()
        || text.chars().count() > MAX_MESSAGE_CHARS
    {
        return Err(SlackActionError::InvalidArgument(
            "Posting requires a tool call reference and 1–12000 characters of text".into(),
        ));
    }
    let options = channelkit_slack::SlackPostOptions {
        metadata: Some(channelkit_slack::SlackMessageMetadata {
            event_type: "everruns_agent_reply".into(),
            event_payload: [
                ("session_id".into(), json!(session_id.to_string())),
                ("input_message_id".into(), json!(input_message_id)),
                ("tool_call_id".into(), json!(tool_call_id)),
            ]
            .into(),
        }),
    };
    // Durable Act owns at-most-once claims. Do not retry an ambiguous
    // HTTP failure here: Slack may already have accepted the post.
    let factory = everruns_integrations::slack_channel::bridge::direct_factory()
        .map_err(everruns_integrations::slack_channel::web_api::provider_error)
        .map_err(super::action_error)?;
    let client = factory
        .for_context(provider_context, api_base)
        .await
        .map_err(everruns_integrations::slack_channel::web_api::provider_error)
        .map_err(super::action_error)?;
    let target = everruns_integrations::slack_channel::bridge::target(&client, provider_context)
        .map_err(everruns_integrations::slack_channel::web_api::provider_error)
        .map_err(super::action_error)?;
    let neutralize = |part: &str| {
        everruns_integrations::slack_channel::markdown::neutralize_broadcasts(part).into_owned()
    };
    let session = session_id.to_string();
    // A rich message is used only when it stays one Slack message: this action
    // reports exactly one timestamp.
    let rich =
        everruns_integrations::channelkit_ui::rich_message(&text, Some(&session), &neutralize)
            .filter(|ui| channelkit_slack::ui_payloads(ui).is_ok_and(|parts| parts.len() == 1));
    let posted = match rich {
        Some(ui) => client.post_ui(&target, &ui, &options, None).await,
        None => {
            client
                .post_markdown_single(&target, &neutralize(&text), &options, None)
                .await
        }
    };
    let receipt = posted
        .map_err(everruns_integrations::slack_channel::web_api::provider_error)
        .map_err(super::action_error)?;
    let timestamp = receipt
        .messages
        .into_iter()
        .next()
        .ok_or_else(|| SlackActionError::DeliveryUnknown { confirmed: vec![] })?
        .id;
    Ok(SlackActionOutcome::MessagePosted {
        channel: context.channel.clone(),
        timestamp,
    })
}

#[cfg(test)]
mod initiator_provenance_tests {
    use super::initiator_channel_id;
    use serde_json::json;

    #[test]
    fn channel_shaped_provenance_names_its_channel() {
        let p = json!({"initiator": {"type": "channel", "channel_id": "appchan_01"}});
        assert_eq!(initiator_channel_id(&p), Some("appchan_01"));
    }

    #[test]
    fn endpoint_shaped_provenance_still_names_its_channel() {
        // Persisted by the short-lived `endpoint` writer.
        let p = json!({"initiator": {"type": "endpoint", "endpoint_id": "appchan_01"}});
        assert_eq!(initiator_channel_id(&p), Some("appchan_01"));
    }

    #[test]
    fn other_initiators_authorize_nothing() {
        // THREAT[TM-SLACK-005]: only channel ingress authorizes a post. A
        // user- or trigger-initiated turn must not, and neither must a
        // caller-shaped object that merely carries an id.
        for p in [
            json!({"initiator": {"type": "user", "user_id": "user_01"}}),
            json!({"initiator": {"type": "agent_trigger", "trigger_id": "trg_01"}}),
            json!({"initiator": {"type": "channel"}}),
            json!({"initiator": {"channel_id": "appchan_01"}}),
            json!({"initiator": {"type": "endpoint"}}),
            json!({"initiator": {"endpoint_id": "appchan_01"}}),
            json!({}),
        ] {
            assert_eq!(initiator_channel_id(&p), None, "authorized: {p}");
        }
    }
}
