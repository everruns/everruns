//! Schedules of v2 sessions, from the session scheduler's loop
//! (`domains::data_plane::schedules`): the adoption sweep, and the fires a
//! shard sent back for its Slack sessions, sent through the channel host.
//!
//! Decisions:
//! - A fire goes through the Slack conversation the session is bound to
//!   (`channels::slack::session_schedules::fire`), under the shard's
//!   occurrence id, so the shard admits it once however often it is sent.
//!   A session with no live conversation (the channel was disabled, the
//!   binding removed) still runs the turn: the fire is admitted on the
//!   session plainly (`data_plane::sessions::scheduled_fire`).
//! - Pending channel delivery and the fire receipt commit together. Delivery
//!   starts after that commit, so a retry cannot recreate a completed delivery.
//! - An uncertain admission is retried under the same message id. Attempts
//!   remain diagnostic: a lost reply must not retire a possibly admitted input.

use everruns_contracts::error_causes::WithCauses as _;
use std::sync::Arc;

use everruns_contracts::typed_id::{MessageId, SessionId};

use super::SchedulerChannels;
use crate::domains::data_plane::{ControlPlane, schedules};
use crate::storage::StorageBackend;

/// Fires sent per poll.
const FIRES_PER_POLL: i64 = 50;

/// Run the adoption sweep once; failures are logged.
pub(super) async fn sweep(db: &Arc<StorageBackend>) {
    let cp = ControlPlane::from_env(db.clone());
    match schedules::sweep(&cp).await {
        Ok((0, 0)) => {}
        Ok((told, adopted)) => tracing::info!(
            told,
            adopted,
            "v2 schedules: Slack sessions told, control-plane schedules moved"
        ),
        Err(error) => everruns_core::report_repeated_failure!(
            error,
            error = %error.with_causes(),
            "v2 schedule sweep failed"
        ),
    }
}

/// Send the fires waiting in `dp_schedule_fires`.
pub(super) async fn send(db: &Arc<StorageBackend>, channels: Option<&SchedulerChannels>) {
    let cp = ControlPlane::from_env(db.clone());
    let fires = match schedules::claim_fires(&cp, FIRES_PER_POLL).await {
        Ok(fires) => fires,
        Err(error) => {
            everruns_core::report_repeated_failure!(
                error,
                error = %error.with_causes(),
                "v2 schedule fires not claimed"
            );
            return;
        }
    };
    for fire in fires {
        let via = match send_one(db, &cp, channels, &fire).await {
            Ok(via) => via,
            Err(error) => {
                tracing::warn!(
                    message_id = %fire.message_id,
                    session_id = %fire.session_id,
                    attempts = fire.attempts,
                    error = %error.with_causes(),
                    "v2 schedule fire not handed off; retained for retry"
                );
                continue;
            }
        };
        // A reply-bearing channel fire has already committed this marker
        // together with its pending delivery. Other paths owe no channel task.
        if let Err(error) = schedules::fire_sent(&cp, &fire.message_id, via).await {
            tracing::warn!(message_id = %fire.message_id, error = %error.with_causes(), "v2 schedule fire not marked sent");
        }
    }
}

async fn send_one(
    db: &Arc<StorageBackend>,
    cp: &ControlPlane,
    channels: Option<&SchedulerChannels>,
    fire: &schedules::PendingFire,
) -> anyhow::Result<&'static str> {
    let session: SessionId = fire.session_id.parse()?;
    let message: MessageId = fire.message_id.parse()?;
    let metadata: std::collections::HashMap<String, serde_json::Value> = fire
        .metadata
        .as_object()
        .map(|m| m.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
        .unwrap_or_default();
    if let Some(channels) = channels
        && crate::channels::slack::session_schedules::fire(
            db,
            &channels.channels,
            channels.encryption.as_ref(),
            fire.org_id,
            session,
            message,
            &fire.text,
            &metadata,
        )
        .await?
    {
        return Ok("channel");
    }
    let origin = metadata
        .get(everruns_core::message::MESSAGE_ORIGIN_METADATA_KEY)
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_else(|| {
            everruns_core::message::MessageOrigin::schedule(fire.schedule_id.clone(), &fire.text)
        });
    let sent = crate::domains::data_plane::sessions::scheduled_fire(
        cp,
        fire.org_id,
        session,
        message,
        &fire.text,
        &origin,
        fire.metadata.clone(),
    )
    .await?;
    anyhow::ensure!(sent, "the session is no longer on a data plane");
    Ok("session")
}

#[cfg(test)]
mod tests;
