//! Wake checks on triggers (`knowledge/runtime-resources/wake-checks.md`):
//! the trigger's `script` and `wake_if`, checked in the session the event
//! starts, before the agent's model.
//!
//! Decisions:
//! - A trigger without `wake_if` keeps the plain script run
//!   (`script_target`); only a question, or a script in front of a channel
//!   conversation, makes a check.
//! - A checked event counts as `dispatched`, since its session ran, so
//!   dedupe, cooldown and the hourly ceilings treat it as any run. What the
//!   check decided is a separate row (`wake_check_results`), read beside the
//!   delivery.
//! - A trigger that speaks in a channel conversation is checked in a small
//!   session of the trigger's own, so skipped events never enter the
//!   conversation. The rendered message waits on the delivery and the session
//!   scheduler, which owns the channel host, posts it once the check passed
//!   or broke ([`hand_off`]).
//! - A check whose turn never reported (it failed before the check, or the
//!   session was stopped) is posted after [`HAND_OFF_PATIENCE_MINUTES`]: a
//!   fault must not hide an event.

use everruns_contracts::error_causes::WithCauses as _;
use std::sync::Arc;

use everruns_contracts::runtime::events::{EventData, WAKE_CHECKED, WakeCheckedData, WakeOutcome};
use everruns_contracts::runtime::saved_scripts::ScriptRun;
use everruns_contracts::runtime::wake_check::{WakeCheck, WakeIf};
use everruns_contracts::typed_id::MessageId;
use everruns_core::Event;

use super::events::{ChannelHost, failure_reason};
use super::record::{AgentTriggerType, ScheduleTriggerTarget, TriggerDeliveryStatus};
use crate::domains::common::{CommandError, CommandErrorKind};
use crate::storage::StorageBackend;
use crate::storage::agent_trigger_deliveries::PendingHandOffRow;

/// Checked events passed on per scheduler poll.
const HAND_OFFS_PER_POLL: i64 = 20;
/// How long a hand-off waits for its check before it is posted unchecked.
pub const HAND_OFF_PATIENCE_MINUTES: i32 = 30;
/// How long a hand-off whose channel keeps failing is retried.
const HAND_OFF_RETRY_MINUTES: i64 = 120;

/// The question a request asks for; an empty one clears it.
pub(super) fn requested(wake_if: Option<WakeIf>) -> Result<Option<WakeIf>, CommandError> {
    wake_if
        .filter(|wake_if| !wake_if.question.trim().is_empty())
        .map(WakeIf::validated)
        .transpose()
        .map_err(CommandError::bad_request)
}

/// The question after an update: none in the request keeps the stored one.
pub(super) fn updated(
    wake_if: Option<WakeIf>,
    stored: Option<WakeIf>,
) -> Result<Option<WakeIf>, CommandError> {
    match wake_if {
        None => Ok(stored),
        requested_wake_if => requested(requested_wake_if),
    }
}

/// A script in front of a channel conversation must be able to pass an event
/// on; otherwise nothing would ever be posted.
pub(super) fn validate_target(
    target: Option<&ScheduleTriggerTarget>,
    script: Option<&ScriptRun>,
    wake_if: Option<&WakeIf>,
) -> Result<(), CommandError> {
    let silent = script.is_some_and(|run| !run.wake_agent_on_output && !run.wake_agent_on_failure);
    if target.is_some() && silent && wake_if.is_none() {
        return Err(CommandError::bad_request(
            "A trigger that runs in a channel conversation can use a script only as a check: \
             set the script's wake_agent_on_output or wake_agent_on_failure, or add wake_if",
        ));
    }
    Ok(())
}

/// The check an event of this trigger runs, if it has one. `script` is
/// already rendered against the event.
pub(super) fn check(
    script: Option<ScriptRun>,
    wake_if: Option<&WakeIf>,
    in_conversation: bool,
) -> Option<WakeCheck> {
    if wake_if.is_none() && !(in_conversation && script.is_some()) {
        return None;
    }
    Some(WakeCheck {
        script,
        wake_when: None,
        wake_if: wake_if.cloned(),
        hand_off: in_conversation,
    })
}

/// Keep what a `wake.checked` event says. Idempotent: the first result of a
/// message stands.
pub async fn record(db: &StorageBackend, event: &Event) -> anyhow::Result<()> {
    let EventData::WakeChecked(data) = &event.data else {
        return Ok(());
    };
    let Some(input) = event.context.input_message_id else {
        return Ok(());
    };
    let Some(org_id) = db.session_org_id(event.session_id).await? else {
        return Ok(());
    };
    db.record_wake_check_result(
        org_id,
        input,
        event.session_id,
        &serde_json::to_value(data)?,
    )
    .await
}

/// Records checks of sessions the platform's workers run. A data plane's
/// come through the feed (`data_plane::event_tap::deliver`), which retries.
pub struct WakeCheckListener {
    db: Arc<StorageBackend>,
}

impl WakeCheckListener {
    pub fn new(db: Arc<StorageBackend>) -> Self {
        Self { db }
    }
}

#[async_trait::async_trait]
impl everruns_core::event_listeners::EventListener for WakeCheckListener {
    fn name(&self) -> &'static str {
        "wake_checks"
    }

    fn event_types(&self) -> Option<Vec<&'static str>> {
        Some(vec![WAKE_CHECKED])
    }

    async fn on_event(&self, event: &Event) {
        if let Err(error) = record(&self.db, event).await {
            tracing::warn!(session_id = %event.session_id, error = %error.with_causes(), "could not record a wake check");
        }
    }
}

/// Post the checked events whose check passed or broke into their channel
/// conversations, and drop the skipped ones.
pub async fn hand_off(db: &Arc<StorageBackend>, host: ChannelHost<'_>) {
    let pending = match db
        .claim_trigger_hand_offs(HAND_OFFS_PER_POLL, HAND_OFF_PATIENCE_MINUTES)
        .await
    {
        Ok(pending) => pending,
        Err(error) => {
            everruns_core::report_repeated_failure!(
                error,
                error = %error.with_causes(),
                "checked trigger events not claimed"
            );
            return;
        }
    };
    for row in pending {
        if let Err(error) = pass_on(db, host, &row).await {
            let late = chrono::Utc::now() - row.created_at
                > chrono::Duration::minutes(HAND_OFF_RETRY_MINUTES);
            if matches!(error.kind, CommandErrorKind::Internal(_)) && !late {
                tracing::warn!(delivery_id = %row.id, error = %error.with_causes(), "checked trigger event not posted; retrying");
                continue;
            }
            let reason = failure_reason(&error, row.trigger_id);
            if let Err(error) = db
                .finish_agent_trigger_delivery(
                    row.id,
                    TriggerDeliveryStatus::Failed.as_str(),
                    Some(&reason),
                    None,
                    None,
                )
                .await
            {
                tracing::warn!(delivery_id = %row.id, error = %error.with_causes(), "failed hand-off not recorded");
                continue;
            }
        }
        if let Err(error) = db.end_trigger_hand_off(row.id).await {
            tracing::warn!(delivery_id = %row.id, error = %error.with_causes(), "hand-off not closed");
        }
    }
}

async fn pass_on(
    db: &Arc<StorageBackend>,
    host: ChannelHost<'_>,
    row: &PendingHandOffRow,
) -> Result<(), CommandError> {
    let result: Option<WakeCheckedData> = row
        .result
        .clone()
        .and_then(|result| serde_json::from_value(result).ok());
    if result
        .as_ref()
        .is_some_and(|result| result.outcome == WakeOutcome::Skipped)
    {
        return Ok(());
    }
    let gone = || CommandError::bad_request("The trigger no longer posts into this conversation");
    let trigger = db
        .get_agent_trigger(row.org_id, row.trigger_id)
        .await?
        .filter(|trigger| trigger.enabled)
        .ok_or_else(gone)?;
    let agent = db
        .get_agent(row.org_id, trigger.agent_id)
        .await?
        .ok_or_else(gone)?;
    let public = super::queries::row_to_trigger(
        trigger.clone(),
        super::commands::parse_agent_id(&agent.public_id)?,
        None,
    );
    let target = match public.trigger_type {
        AgentTriggerType::Schedule => public.schedule_config().ok().and_then(|c| c.target),
        AgentTriggerType::GitHub => public.github_config().ok().and_then(|c| c.target),
        _ => None,
    };
    let channel = host.run_in(target.as_ref()).ok_or_else(gone)?;
    super::channel_target::run(
        db,
        &channel,
        &agent,
        trigger.id,
        message(&row.text, result.as_ref()),
        None,
        // One input per delivery, however often the post is retried.
        Some(MessageId::from_uuid(row.id)),
        trigger.owner_actor_id,
    )
    .await?;
    Ok(())
}

/// The message as the conversation gets it: the trigger's own, then what the
/// check found.
fn message(text: &str, result: Option<&WakeCheckedData>) -> String {
    let Some(result) = result else {
        return format!("{text}\n\nThe wake check on this event did not finish.");
    };
    let mut message = match result.outcome {
        WakeOutcome::Failed => format!("{text}\n\nThe wake check broke: {}.", result.reason),
        _ => text.to_string(),
    };
    if let Some(output) = &result.output {
        message.push_str("\n\nThe check's script printed:\n");
        message.push_str(output);
    }
    message
}

#[cfg(test)]
mod tests;
