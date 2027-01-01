//! Tells people in Slack that an agent is stuck: it waits for a permission,
//! stopped on something only a person can fix, or has recorded nothing for
//! half an hour.
//!
//! Spec: `knowledge/runtime-resources/stuck-agents.md`.
//!
//! Decisions:
//! - One message per problem, reserved in the database before it is sent, and
//!   edited in place when the problem ends. A crash or an unclear answer from
//!   Slack can lose a notice, never repeat one.
//! - A cluster job reads what is due (`sessions::turn_watch`) instead of the
//!   listener posting: a stop and a silence only show after a wait, and one
//!   place then decides, posts and closes.
//! - A turn the Slack channel itself delivers already shows its permission
//!   cards and its failure in the conversation, so those two notices are for
//!   the runs nobody sees: helpers, and turns started by a trigger or a
//!   wake-up. Silence shows nowhere, so its notice covers every run.
//! - The notice goes where the work was asked for: the conversation the
//!   run's first session is bound to. A run started by a trigger uses the
//!   agent's Slack channel when there is exactly one, never a direct
//!   message. Runs from the console or the API have no conversation.
//! - THREAT[TM-SLACK-018]: titles, details and reasons are written by agents
//!   and by what they read. They are escaped, so they cannot mention people,
//!   call the whole channel or link elsewhere.

mod clicks;
mod message;
mod sweep;

pub(crate) use clicks::handle;
pub(crate) use sweep::job;

use everruns_contracts::typed_id::SessionId;
use everruns_integrations::slack_channel::web_api::{SlackApiError, slack_api_call};

use super::events::SlackState;
use super::scheduled::SlackConversation;
use crate::domains::agent_channels::ingress::{channel_liveness, row_to_ingress};
use crate::domains::agent_channels::record::slack_channel::SlackChannelConfig;
use crate::domains::agent_channels::record::{ChannelType, SessionBinding};
use crate::storage::{ChannelInputTargetRow, SessionRow, TurnWatchRow};

/// Every button of a notice.
pub(crate) const ACTION_PREFIX: &str = "everruns_stuck_";

const PERMISSION: &str = "permission";
const STOPPED: &str = "stopped";
const SILENT: &str = "silent";

/// Turns of the first session read back to find who asked for the work.
const ASKING_TURNS: i32 = 40;

/// Where a run's notices go, and who they are for.
#[derive(Debug, Clone)]
struct Audience {
    channel_id: uuid::Uuid,
    config: SlackChannelConfig,
    slack_channel: String,
    thread_ts: String,
    /// The Slack user whose message started the work.
    requester: Option<String>,
    /// The Everruns user who set the channel up.
    owner: Option<uuid::Uuid>,
    /// The channel delivers this turn itself.
    delivers_turn: bool,
}

/// A Slack channel that may post now, with who set it up.
async fn live_channel(
    state: &SlackState,
    org_id: i64,
    channel: uuid::Uuid,
) -> anyhow::Result<Option<(SlackChannelConfig, Option<uuid::Uuid>)>> {
    let Some(row) = state.db.get_ingress_channel_by_id(channel).await? else {
        return Ok(None);
    };
    let (context, channel) = row_to_ingress(state.encryption.as_ref(), row)?;
    if context.org_id != org_id
        || channel.channel_type != ChannelType::Slack
        || !channel.enabled
        || channel_liveness(&context, &channel).is_err()
    {
        return Ok(None);
    }
    Ok(channel
        .slack_config()
        .filter(|config| !config.bot_token.trim().is_empty())
        .map(|config| (config, context.resolved_owner_user_id)))
}

/// Where notices about `session` go; `None` when the run has no Slack
/// conversation, or its channel turned them off.
async fn audience(
    state: &SlackState,
    session: &SessionRow,
    watch: &TurnWatchRow,
) -> anyhow::Result<Option<Audience>> {
    let db = &state.db;
    let root_id = db.get_run_root(session.id).await?.unwrap_or(session.id);
    for (channel_id, key) in db.channel_bindings_for_session(root_id.uuid()).await? {
        let Some((config, owner)) = live_channel(state, session.org_id, channel_id).await? else {
            continue;
        };
        if !config.stuck_agent_notices {
            return Ok(None);
        }
        let own_input = match &watch.input_message_id {
            Some(input) => {
                db.channel_input_target(session.id.uuid(), channel_id, input)
                    .await?
            }
            None => None,
        };
        let asked = match (&own_input, session.id == root_id) {
            (Some(_), _) | (None, true) => own_input.clone(),
            (None, false) => asking_input(state, root_id, channel_id, watch.started_at).await?,
        };
        let requester = asked
            .as_ref()
            .and_then(|row| row.target["extra"][super::delivery::SLACK_RECIPIENT_USER_ID].as_str())
            .map(str::to_string)
            .filter(|user| message::is_slack_user(user));
        let place = place(state, session, root_id, channel_id, &key, &config, asked).await?;
        let Some((slack_channel, thread_ts)) = place else {
            continue;
        };
        return Ok(Some(Audience {
            channel_id,
            config,
            slack_channel,
            thread_ts,
            requester,
            owner,
            delivers_turn: own_input.is_some(),
        }));
    }
    // A run nobody asked for in a conversation: the agent's own channel, when
    // it is clear which one that is.
    let root = match root_id == session.id {
        true => session.clone(),
        false => match db.get_session(session.org_id, root_id).await? {
            Some(root) => root,
            None => return Ok(None),
        },
    };
    let (Some(_), Some(agent)) = (root.trigger_id, root.agent_id) else {
        return Ok(None);
    };
    let conversations = db
        .agent_slack_conversations(session.org_id, agent.uuid())
        .await?;
    let [(channel_id, key)] = conversations.as_slice() else {
        return Ok(None);
    };
    let Some(SlackConversation::Channel(slack_channel)) = SlackConversation::parse(key) else {
        return Ok(None);
    };
    let Some((config, owner)) = live_channel(state, session.org_id, *channel_id).await? else {
        return Ok(None);
    };
    if !config.stuck_agent_notices {
        return Ok(None);
    }
    Ok(Some(Audience {
        channel_id: *channel_id,
        config,
        slack_channel,
        thread_ts: String::new(),
        requester: None,
        owner,
        delivers_turn: false,
    }))
}

/// The Slack message the first session was answering when it handed out the
/// work running since `at`; `None` when something else had woken it.
async fn asking_input(
    state: &SlackState,
    root: SessionId,
    channel: uuid::Uuid,
    at: chrono::DateTime<chrono::Utc>,
) -> anyhow::Result<Option<ChannelInputTargetRow>> {
    let turns = crate::domains::sessions::events::list(
        &state.db,
        root,
        None,
        None,
        &["turn.started".to_string()],
        &[],
        None,
        Some(ASKING_TURNS),
    )
    .await?;
    let Some(input) = turns
        .iter()
        .rev()
        .find(|turn| turn.ts <= at)
        .and_then(|turn| turn.data["input_message_id"].as_str())
    else {
        return Ok(None);
    };
    state
        .db
        .channel_input_target(root.uuid(), channel, input)
        .await
}

/// The conversation and thread a notice about `session` belongs in.
async fn place(
    state: &SlackState,
    session: &SessionRow,
    root: SessionId,
    channel_id: uuid::Uuid,
    binding_key: &str,
    config: &SlackChannelConfig,
    asked: Option<ChannelInputTargetRow>,
) -> anyhow::Result<Option<(String, String)>> {
    let threaded = matches!(
        config.session_strategy,
        SessionBinding::Thread | SessionBinding::Coordinated
    );
    // A coordinated channel knows which conversation each piece of work
    // speaks in.
    let linked = state
        .db
        .channel_conversations_of_work(channel_id, &session.id.to_string())
        .await?
        .into_iter()
        .find_map(|record| {
            let target = &record["target"];
            Some((
                target["channel_id"].as_str()?.to_string(),
                target["thread_ref"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
            ))
        });
    if linked.is_some() {
        return Ok(linked);
    }
    let asked = match asked {
        // A session per Slack thread has only that thread.
        None if config.session_strategy == SessionBinding::Thread => {
            state
                .db
                .latest_channel_input_target(root.uuid(), channel_id)
                .await?
        }
        asked => asked,
    };
    if let Some(row) = asked
        && let Some(channel) = row.target["channel_id"].as_str().filter(|c| !c.is_empty())
    {
        let thread = if threaded {
            row.thread_ref
        } else {
            String::new()
        };
        return Ok(Some((channel.to_string(), thread)));
    }
    if let Some(SlackConversation::Channel(channel)) = SlackConversation::parse(binding_key) {
        return Ok(Some((channel, String::new())));
    }
    // A direct message: the conversation its latest message came from.
    Ok(state
        .db
        .latest_channel_input_target(root.uuid(), channel_id)
        .await?
        .and_then(|row| row.target["channel_id"].as_str().map(str::to_string))
        .map(|channel| (channel, String::new())))
}

/// Replace a posted notice's message.
async fn edit(
    api_base: &str,
    token: &str,
    notice: &crate::storage::StuckNoticeRow,
    outcome: &str,
) -> Result<(), SlackApiError> {
    let Some(ts) = &notice.message_ts else {
        return Ok(());
    };
    slack_api_call(
        api_base,
        token,
        "chat.update",
        message::solved(notice, ts, outcome),
    )
    .await
    .map(|_| ())
}

#[cfg(test)]
mod tests;
