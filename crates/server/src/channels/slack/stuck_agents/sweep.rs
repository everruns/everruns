//! Looks at the runs that are due a look, posts what is stuck, and closes the
//! notices whose problem is over.

use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use everruns_contracts::error_causes::WithCauses as _;
use everruns_contracts::runtime::channel::PermissionPrompt;
use everruns_contracts::runtime::events::{
    CONVERSATION_MESSAGE, TOOL_CALL_REQUESTED, TOOL_COMPLETED, TOOL_STARTED,
};
use everruns_contracts::typed_id::SessionId;
use serde_json::{Value, json};

use super::message::{self, About, Stop};
use super::*;
use crate::api::tool_approvals::{PendingApproval, pending_approvals_from_events};
use crate::background::cluster_jobs::ClusterJob;
use crate::domains::data_plane::session_plane::SessionPlane;
use crate::domains::sessions::events;
use crate::domains::sessions::run_requests::open_request;
use crate::domains::sessions::turn_watch::silent_after;
use crate::storage::{EventRow, NewStuckNotice, StuckNoticeRow};

const PERIOD: Duration = Duration::from_secs(15);
/// Runs and notices looked at per pass; the next pass takes the rest.
const BATCH: i64 = 50;
/// How long the agent that handed out the work may take to react to a stop.
const REACTION: chrono::Duration = chrono::Duration::minutes(5);
/// Tools an agent speaks to its channel with.
const SPEAKING_TOOLS: [&str; 3] = ["send_message", "channel_post_message", "slack_post_message"];

/// The look as a cluster-once job.
pub(crate) fn job(state: Arc<SlackState>) -> ClusterJob {
    ClusterJob::every(
        "stuck-agent-notices",
        "stuck_agent_notices",
        "Tells people in Slack about agents that wait for a permission, stopped or went silent.",
        PERIOD,
        move || {
            let state = state.clone();
            Box::pin(async move {
                if let Err(error) =
                    crate::domains::data_plane::event_tap::resync_outdated(&state.db).await
                {
                    tracing::warn!(error = %error.with_causes(), "could not refresh data plane event policies");
                }
                let base = everruns_integrations::slack_channel::web_api::SLACK_API_BASE;
                if let Err(error) = sweep(&state, base).await {
                    tracing::warn!(error = %error.with_causes(), "Looking for stuck agents failed");
                }
            })
        },
    )
}

/// One pass. A run that cannot be looked at now keeps its lease and comes up
/// again when that ends.
pub(super) async fn sweep(state: &SlackState, api_base: &str) -> anyhow::Result<()> {
    for watch in state.db.take_due_turn_watches(BATCH).await? {
        if let Err(error) = look(state, api_base, &watch).await {
            tracing::warn!(session_id = %watch.session_id, error = %error.with_causes(), "could not look at a run");
        }
    }
    for notice in state.db.take_open_stuck_notices(BATCH).await? {
        if let Err(error) = close_if_over(state, api_base, &notice).await {
            tracing::warn!(session_id = %notice.session_id, error = %error.with_causes(), "could not check a notice");
        }
    }
    Ok(())
}

async fn look(state: &SlackState, api_base: &str, watch: &TurnWatchRow) -> anyhow::Result<()> {
    let id = SessionId::from_uuid(watch.session_id);
    let settle = async |to: &str, check_at| {
        state
            .db
            .settle_turn_watch(watch.session_id, watch.sequence, to, check_at)
            .await
    };
    let Some(session) = state.db.get_session(watch.org_id, id).await? else {
        return settle("ended", None).await;
    };
    let now = Utc::now();
    match watch.state.as_str() {
        "waiting" => {
            let Some(requested) = open_request(&state.db, id).await? else {
                // Answered: it runs again, in the same turn.
                return settle("running", Some(now + silent_after())).await;
            };
            let mut again = false;
            for pending in pending_approvals_from_events(std::slice::from_ref(&requested)) {
                again |= permission(state, api_base, &session, watch, &requested, pending).await?;
            }
            let age = now - watch.changed_at;
            let wait = match again {
                true => chrono::Duration::minutes(1),
                false => {
                    (age / 4).clamp(chrono::Duration::seconds(15), chrono::Duration::minutes(15))
                }
            };
            settle("waiting", Some(now + wait)).await
        }
        "stopped" => {
            let next = stopped(state, api_base, &session, watch).await?;
            settle("stopped", next.map(|wait| now + wait)).await
        }
        "running" => {
            let next = running(state, api_base, &session, watch).await?;
            settle("running", Some(next)).await
        }
        _ => settle("ended", None).await,
    }
}

/// A permission somebody has to give. True when it is to be tried again.
async fn permission(
    state: &SlackState,
    api_base: &str,
    session: &SessionRow,
    watch: &TurnWatchRow,
    requested: &EventRow,
    pending: PendingApproval,
) -> anyhow::Result<bool> {
    let Some(request) = pending.request.permission else {
        return Ok(false);
    };
    let Some(audience) = audience(state, session, watch).await? else {
        return Ok(false);
    };
    if audience.delivers_turn {
        return Ok(false);
    }
    let people = request.approvers.people.clone();
    let prompt = PermissionPrompt {
        request_id: pending.request_call_id,
        tool: pending.request.tool,
        request: *request,
    };
    let title = message::permission_title(&prompt);
    let private = audience.config.private_approvals;
    let problem = Problem {
        kind: PERMISSION,
        key: prompt.request_id.clone(),
        // A private channel shows nobody what is asked.
        title: if private { work_title(session) } else { title },
        sequence: requested.sequence,
        people: Some(people),
    };
    post(state, api_base, session, &audience, problem, |about| {
        about.permission(&prompt, private)
    })
    .await
}

/// A turn that ended without finishing. How long until the next look, if any.
async fn stopped(
    state: &SlackState,
    api_base: &str,
    session: &SessionRow,
    watch: &TurnWatchRow,
) -> anyhow::Result<Option<chrono::Duration>> {
    let Some(stop) = watch.error.as_ref().and_then(Stop::read) else {
        return Ok(None);
    };
    let Some(audience) = audience(state, session, watch).await? else {
        return Ok(None);
    };
    if audience.delivers_turn {
        return Ok(None);
    }
    let root = state
        .db
        .get_run_root(session.id)
        .await?
        .unwrap_or(session.id);
    if root != session.id {
        if spoke_since(state, root, watch.changed_at).await? {
            return Ok(None);
        }
        // It may be about to say so, or to send the work out again.
        let reacting = state
            .db
            .turn_watch(root.uuid())
            .await?
            .is_some_and(|root| root.state == "running");
        if reacting && Utc::now() - watch.changed_at < REACTION {
            return Ok(Some(chrono::Duration::seconds(30)));
        }
    }
    // An agent and its helpers stop on the same thing: one message says it.
    if state
        .db
        .stop_is_posted(root.uuid(), session.id.uuid())
        .await?
    {
        return Ok(None);
    }
    let ran = watch.changed_at - watch.started_at;
    let problem = Problem {
        kind: STOPPED,
        key: watch
            .turn_id
            .clone()
            .unwrap_or_else(|| watch.sequence.to_string()),
        title: work_title(session),
        sequence: watch.sequence,
        people: Some(Vec::new()),
    };
    let again = post(state, api_base, session, &audience, problem, |about| {
        about.stopped(&stop, ran)
    })
    .await?;
    Ok(again.then(|| chrono::Duration::minutes(1)))
}

/// A turn that runs. When to look at it again.
async fn running(
    state: &SlackState,
    api_base: &str,
    session: &SessionRow,
    watch: &TurnWatchRow,
) -> anyhow::Result<chrono::DateTime<Utc>> {
    let now = Utc::now();
    let later = now + silent_after();
    let Some(last) = last_event(state, session.id, &[]).await? else {
        return Ok(later);
    };
    let silence = now - last.ts;
    if silence < silent_after() {
        return Ok(last.ts + silent_after());
    }
    // Waiting for its own helpers is not silence; theirs is noticed for them.
    if state.db.has_helper_at_work(session.id.uuid()).await? || !at_work(state, session).await? {
        return Ok(later);
    }
    let Some(audience) = audience(state, session, watch).await? else {
        return Ok(later);
    };
    let step = last_event(state, session.id, &[TOOL_STARTED]).await?;
    let step = step
        .as_ref()
        .filter(|step| step.ts >= watch.started_at)
        .and_then(|step| Some((step_name(&step.data)?, step.ts)));
    let problem = Problem {
        kind: SILENT,
        key: last.sequence.to_string(),
        title: work_title(session),
        sequence: last.sequence,
        // Nobody has to do something about it, so nobody is called.
        people: None,
    };
    let again = post(state, api_base, session, &audience, problem, |about| {
        about.silent(silence, step)
    })
    .await?;
    Ok(match again {
        true => now + chrono::Duration::minutes(1),
        false => later,
    })
}

fn step_name(data: &Value) -> Option<&str> {
    data["narration"]
        .as_str()
        .or(data["display_name"].as_str())
        .or(data["tool_call"]["name"].as_str())
        .filter(|name| !name.trim().is_empty())
}

fn work_title(session: &SessionRow) -> String {
    session
        .title
        .as_deref()
        .or(session.goal.as_deref())
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .unwrap_or("Untitled work")
        .chars()
        .take(200)
        .collect()
}

/// Whether a turn or a detached tool call of `session` runs right now, as the
/// place that runs it says.
async fn at_work(state: &SlackState, session: &SessionRow) -> anyhow::Result<bool> {
    let Some(plane) = SessionPlane::of(&state.db, session.org_id, session.id).await? else {
        return Ok(session.status == "active");
    };
    let report = plane
        .read(&everruns_contracts::session_commands::SANDBOX)
        .await?;
    let is = |name: &str| report["work"][name].as_bool().unwrap_or(false);
    Ok(is("turn_running") || is("detached"))
}

/// The newest event of `session`, of `types` when there are any.
async fn last_event(
    state: &SlackState,
    session: SessionId,
    types: &[&str],
) -> anyhow::Result<Option<EventRow>> {
    let types: Vec<String> = types.iter().map(|kind| kind.to_string()).collect();
    Ok(
        events::list(&state.db, session, None, None, &types, &[], None, Some(1))
            .await?
            .pop(),
    )
}

/// Whether `session` wrote to people since `at`.
async fn spoke_since(
    state: &SlackState,
    session: SessionId,
    at: chrono::DateTime<Utc>,
) -> anyhow::Result<bool> {
    let types = [CONVERSATION_MESSAGE, TOOL_COMPLETED].map(str::to_string);
    let said = events::list(&state.db, session, None, None, &types, &[], None, Some(50)).await?;
    Ok(said.iter().any(|event| {
        event.ts > at
            && (event.event_type == CONVERSATION_MESSAGE
                || (event.data["success"].as_bool() == Some(true)
                    && event.data["tool_name"]
                        .as_str()
                        .is_some_and(|name| SPEAKING_TOOLS.contains(&name))))
    }))
}

struct Problem {
    kind: &'static str,
    key: String,
    title: String,
    sequence: i32,
    /// The Everruns users the problem names; `None` mentions nobody at all.
    people: Option<Vec<String>>,
}

/// Post the one message about a problem. True when Slack asked to come back
/// later; a problem that has its message is left alone.
async fn post(
    state: &SlackState,
    api_base: &str,
    session: &SessionRow,
    audience: &Audience,
    problem: Problem,
    draw: impl FnOnce(&About<'_>) -> (Value, String),
) -> anyhow::Result<bool> {
    let agent = match session.agent_id {
        Some(agent) => state
            .db
            .get_agents_by_ids(session.org_id, &[agent])
            .await?
            .pop()
            .map(|agent| agent.display_name.unwrap_or(agent.name)),
        None => None,
    }
    .unwrap_or_else(|| "The agent".into());
    let Some(notice) = state
        .db
        .reserve_stuck_notice(&NewStuckNotice {
            org_id: session.org_id,
            session_id: session.id.uuid(),
            kind: problem.kind,
            problem_key: &problem.key,
            channel_id: audience.channel_id,
            slack_channel: &audience.slack_channel,
            thread_ts: &audience.thread_ts,
            title: &problem.title,
            agent_name: &agent,
            requester: audience.requester.as_deref(),
            sequence: problem.sequence,
        })
        .await?
    else {
        return Ok(false);
    };
    let mention = match &problem.people {
        Some(people) => mention(state, session.org_id, audience, people).await?,
        None => None,
    };
    let link = state.session_link(session.id);
    let work = work_title(session);
    let (blocks, text) = draw(&About {
        notice,
        agent: &agent,
        work: &work,
        link: link.as_deref(),
        mention: mention.as_deref(),
    });
    let mut payload = json!({
        "channel": audience.slack_channel,
        "text": text,
        "blocks": blocks,
        "unfurl_links": false,
        "unfurl_media": false,
    });
    if !audience.thread_ts.is_empty() {
        payload["thread_ts"] = json!(audience.thread_ts);
    }
    let sent = slack_api_call(
        api_base,
        &audience.config.bot_token,
        "chat.postMessage",
        payload,
    )
    .await;
    let (ts, retry) = match &sent {
        Ok(body) => (body["ts"].as_str(), false),
        Err(error) => {
            // Anything but a clear "later" may have posted it, or never will.
            let later = matches!(error, SlackApiError::RateLimited { .. })
                || error.code() == Some("service_unavailable");
            tracing::warn!(session_id = %session.id, kind = problem.kind, error = %error.with_causes(), later, "could not post a stuck agent notice");
            (None, later)
        }
    };
    state.db.finish_stuck_notice_post(notice, ts, retry).await?;
    Ok(retry)
}

/// Who to call: the people a request names, else whoever asked for the work,
/// else the person who set the channel up.
async fn mention(
    state: &SlackState,
    org_id: i64,
    audience: &Audience,
    people: &[String],
) -> anyhow::Result<Option<String>> {
    for person in people {
        let Ok(user) = person.parse::<uuid::Uuid>() else {
            continue;
        };
        if let Some(slack) = state.db.slack_user_of(org_id, user).await? {
            return Ok(Some(slack).filter(|id| message::is_slack_user(id)));
        }
    }
    if audience.requester.is_some() {
        return Ok(audience.requester.clone());
    }
    let Some(owner) = audience.owner else {
        return Ok(None);
    };
    Ok(state
        .db
        .slack_user_of(org_id, owner)
        .await?
        .filter(|id| message::is_slack_user(id)))
}

/// How a problem ended without a button of its notice; `None` while it lasts.
async fn ended(state: &SlackState, notice: &StuckNoticeRow) -> anyhow::Result<Option<String>> {
    let id = SessionId::from_uuid(notice.session_id);
    let agent = message::name(&notice.agent_name);
    let watch = state.db.turn_watch(notice.session_id).await?;
    let is_running = watch.as_ref().is_some_and(|watch| watch.state == "running");
    Ok(match notice.kind.as_str() {
        PERMISSION => {
            let open = open_request(&state.db, id).await?;
            let waits = open.is_some_and(|event| {
                event.data["tool_calls"].as_array().is_some_and(|calls| {
                    calls
                        .iter()
                        .any(|call| call["id"].as_str() == Some(&notice.problem_key))
                })
            });
            if waits {
                return Ok(None);
            }
            let settled = events::list(
                &state.db,
                id,
                Some(notice.sequence),
                None,
                &[TOOL_COMPLETED.to_string()],
                &[],
                None,
                None,
            )
            .await?
            .into_iter()
            .find(|event| event.data["tool_call_id"].as_str() == Some(&notice.problem_key));
            Some(match settled {
                None => "No longer needed.".into(),
                Some(settled) => match deadline(state, notice).await? {
                    Some(deadline) if settled.ts >= deadline => "Nobody answered in time.".into(),
                    _ => "Answered in Everruns.".into(),
                },
            })
        }
        STOPPED => watch
            .filter(|watch| {
                watch.state != "stopped"
                    || watch
                        .turn_id
                        .as_deref()
                        .is_some_and(|turn| turn != notice.problem_key)
            })
            .map(|_| format!("{agent} went on.")),
        _ => last_event(state, id, &[])
            .await?
            .filter(|last| last.sequence > notice.sequence)
            .map(|_| match is_running {
                true => format!("{agent} is working again."),
                false => format!("{agent} is no longer stuck."),
            }),
    })
}

/// Until when the request behind a permission notice waited.
async fn deadline(
    state: &SlackState,
    notice: &StuckNoticeRow,
) -> anyhow::Result<Option<chrono::DateTime<Utc>>> {
    let asked = events::list(
        &state.db,
        SessionId::from_uuid(notice.session_id),
        Some(notice.sequence - 1),
        None,
        &[TOOL_CALL_REQUESTED.to_string()],
        &[],
        Some(notice.sequence + 1),
        None,
    )
    .await?;
    Ok(pending_approvals_from_events(&asked)
        .into_iter()
        .find(|pending| pending.request_call_id == notice.problem_key)
        .and_then(|pending| pending.expires_at))
}

async fn close_if_over(
    state: &SlackState,
    api_base: &str,
    notice: &StuckNoticeRow,
) -> anyhow::Result<()> {
    let session = state
        .db
        .get_session(notice.org_id, SessionId::from_uuid(notice.session_id))
        .await?;
    let outcome = match session {
        Some(_) => ended(state, notice).await?,
        None => Some("The work was deleted.".into()),
    };
    let Some(outcome) = outcome else {
        return Ok(());
    };
    if !state.db.resolve_stuck_notice(notice.id, &outcome).await? {
        return Ok(());
    }
    let Some((config, _)) = live_channel(state, notice.org_id, notice.channel_id).await? else {
        return Ok(());
    };
    match edit(api_base, &config.bot_token, notice, &outcome).await {
        Ok(()) => {}
        // An edit can be repeated, so the next look tries again.
        Err(error) if !error.is_permanent() => state.db.reopen_stuck_notice(notice.id).await?,
        Err(error) => {
            tracing::warn!(error = %error.with_causes(), "could not close a stuck agent notice")
        }
    }
    Ok(())
}
