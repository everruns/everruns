//! What the buttons of a notice do.
//!
//! Decision: a click claims the notice before it acts and gives it back when
//! the action fails, so two people pressing at once start one action. Allowing
//! or refusing follows the same rules as a permission card
//! (`permission_cards::answer`); Continue and Stop run as the Everruns user
//! linked to the Slack account, with that user's rights.

use std::sync::Arc;

use everruns_contracts::typed_id::SessionId;
use serde_json::Value;
use uuid::Uuid;

use super::message::{self, Press, PressKind, Stop};
use super::{PERMISSION, SILENT, STOPPED};
use crate::channels::slack::events::SlackState;
use crate::channels::slack::permission_cards::{PermissionBinding, answer, said};
use crate::domains::common::{Command, CommandError, CommandErrorKind, Ctx};
use crate::domains::messages::commands::CreateMessage;
use crate::domains::messages::types::InputMessage;
use crate::domains::sessions::commands::CancelSession;
use crate::storage::StuckNoticeRow;

const OVER: &str = "This is already taken care of.";

/// Act on a click by `clicker`. The `chat.update` that shows how it ended,
/// `None` for a button that is not ours, or what to tell the person.
pub(crate) async fn handle(
    state: &SlackState,
    org_id: i64,
    channel: Uuid,
    slack_channel: Option<&str>,
    value: &str,
    clicker: &str,
) -> Result<Option<Value>, String> {
    let Ok(press) = serde_json::from_str::<Press>(value) else {
        return Ok(None);
    };
    // THREAT[TM-TENANT-001]: the button names only the notice. It has to be
    // this org's, posted through this channel into this conversation; what it
    // is about comes from the row.
    let notice = state
        .db
        .stuck_notice(org_id, press.notice)
        .await
        .map_err(failed)?
        .filter(|notice| {
            notice.channel_id == channel && Some(notice.slack_channel.as_str()) == slack_channel
        });
    let Some(notice) = notice else {
        tracing::warn!(notice = %press.notice, "Slack click named a notice this channel does not have");
        return Ok(None);
    };
    let fits = matches!(
        (press.does, notice.kind.as_str()),
        (PressKind::Answer, PERMISSION)
            | (PressKind::Continue, STOPPED)
            | (PressKind::Restart, SILENT)
    );
    if !fits {
        return Ok(None);
    }
    let agent = message::name(&notice.agent_name);
    let outcome = match press.does {
        PressKind::Answer => {
            let said = said(press.allow.as_ref().map(|(_, scope)| *scope));
            match press.allow {
                Some(_) => format!("{said} by <@{clicker}>. {agent} went on."),
                None => format!("{said} by <@{clicker}>. {agent} was told."),
            }
        }
        PressKind::Continue => format!("Continued by <@{clicker}>."),
        PressKind::Restart => format!("Stopped and started again by <@{clicker}>."),
    };
    // Who may press is settled before the notice changes.
    let ctx = match press.does {
        PressKind::Answer => None,
        _ => Some(ctx_of(state, org_id, clicker).await?),
    };
    if !state
        .db
        .resolve_stuck_notice(notice.id, &outcome)
        .await
        .map_err(failed)?
    {
        return Err(OVER.into());
    }
    let session = SessionId::from_uuid(notice.session_id);
    let done = match (&ctx, press.does) {
        (None, _) => {
            let binding = PermissionBinding {
                session_id: session.to_string(),
                request_id: notice.problem_key.clone(),
                allow: press.allow,
                title: notice.title.clone(),
                requester: notice.requester.clone(),
                private: false,
            };
            answer(state, org_id, session, &binding, clicker)
                .await
                .map(|_| ())
        }
        (Some(ctx), PressKind::Continue) => go_on(state, ctx, &notice).await.map_err(refusal),
        (Some(ctx), _) => restart(ctx, session).await.map_err(refusal),
    };
    if let Err(reason) = done {
        state
            .db
            .reopen_stuck_notice(notice.id)
            .await
            .map_err(failed)?;
        return Err(reason);
    }
    let ts = notice.message_ts.as_deref().unwrap_or_default();
    Ok(Some(message::solved(&notice, ts, &outcome)))
}

/// The person who clicked, as the Everruns user their Slack account is linked
/// to.
async fn ctx_of(state: &SlackState, org_id: i64, clicker: &str) -> Result<Ctx, String> {
    let pool = state.db.pool();
    let users = match crate::domains::roles::store::user_by_binding(pool, org_id, "slack", clicker)
        .await
        .map_err(failed)?
    {
        Some(actor) => crate::domains::permissions::store::users_of(pool, org_id, actor)
            .await
            .map_err(failed)?,
        None => Vec::new(),
    };
    for user in users {
        // A login that has left the organization is not one to act as.
        if let Ok(caller) =
            crate::auth::caller_resolution::caller_for_user(&state.db, org_id, user).await
        {
            return Ok(Ctx::minimal(
                caller,
                state.db.clone(),
                state.encryption.clone(),
                state.permission_resolver.clone(),
            )
            .with_session_service(state.session_service.clone())
            .with_event_service(state.event_service.clone())
            .with_runner(state.message_service.runner().clone())
            .with_message_service(state.message_service.clone()));
        }
    }
    Err(
        "To do this, link your Slack account to your Everruns account in the console's account \
         settings, then click again."
            .into(),
    )
}

/// Let a stopped run go on. The agent that handed out the work is asked to
/// send it on: it holds the thread, and a helper that is woken behind its back
/// has nobody to report to.
async fn go_on(state: &SlackState, ctx: &Ctx, notice: &StuckNoticeRow) -> Result<(), CommandError> {
    let id = SessionId::from_uuid(notice.session_id);
    let session = state
        .db
        .get_session(notice.org_id, id)
        .await?
        .ok_or_else(|| CommandError::not_found("This work was deleted."))?;
    let why = state
        .db
        .turn_watch(notice.session_id)
        .await?
        .and_then(|watch| watch.error.as_ref().and_then(Stop::read))
        .map(|stop| stop.why)
        .unwrap_or_else(|| "it could not go on.".into());
    match session.parent_session_id {
        Some(parent) => {
            let text = format!(
                "The thread \"{}\" ({id}) stopped: {why} This is fixed now. Send that thread a \
                 message so that it goes on from where it stopped.",
                notice.title
            );
            tell(ctx, parent, text).await
        }
        None => {
            let text = format!(
                "You stopped: {why} This is fixed now. Go on from where you stopped, and first \
                 check what is already done."
            );
            tell(ctx, id, text).await
        }
    }
}

/// Stop a silent run and start it again.
async fn restart(ctx: &Ctx, session: SessionId) -> Result<(), CommandError> {
    CancelSession {
        session_id: session.to_string(),
    }
    .run(ctx)
    .await?;
    tell(
        ctx,
        session,
        "Nothing happened for a long time, so your last step was stopped. Check what is already \
         done, then go on. If the same step hangs again, do it another way."
            .into(),
    )
    .await
}

async fn tell(ctx: &Ctx, session: SessionId, text: String) -> Result<(), CommandError> {
    CreateMessage {
        session_id: session.to_string(),
        message: InputMessage {
            role: crate::api::messages::MessageRole::User,
            content: vec![everruns_core::InputContentPart::text(text)],
        },
        addressed_participant_id: None,
        controls: None,
        metadata: None,
        tags: None,
        external_actor: None,
        request_id: None,
        client_message_id: None,
    }
    .run(ctx)
    .await
    .map(|_| ())
}

fn failed(error: anyhow::Error) -> String {
    tracing::error!(%error, "could not act on a stuck agent notice");
    "Something went wrong on our side. Try again, or open it in Everruns.".into()
}

fn refusal(error: CommandError) -> String {
    match error.kind {
        CommandErrorKind::Internal(error) => failed(error),
        CommandErrorKind::Forbidden(_) => {
            "You need the right to use this agent's chats in Everruns to do this.".into()
        }
        other => other.to_string(),
    }
}
