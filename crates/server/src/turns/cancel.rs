//! Cancelling a session's in-flight turn on a person's behalf.

use std::sync::Arc;

use everruns_core::events::{TURN_CANCELLED, TURN_COMPLETED, TURN_FAILED};

use crate::domains::messages::MessageService;
use crate::storage::StorageBackend;

/// Cancel a session's in-flight turn and record it as cancelled.
///
/// Shared by every internal caller that cancels on a user's behalf — the Agent
/// API, the Slack stop button (EVE-976) and Poppy — so the terminal-state race
/// guard below cannot drift between them.
///
/// `reason` names the caller and reaches only the stored event, never the user;
/// the Slack notice EVE-966 posts is a fixed string.
pub async fn cancel_session_turn_for(
    db: &Arc<StorageBackend>,
    message_service: &Arc<MessageService>,
    session_id: everruns_contracts::typed_id::SessionId,
    reason: &str,
) -> anyhow::Result<()> {
    use everruns_contracts::typed_id::TurnId;
    use everruns_core::events::{EventRequest, TurnCancelledData};

    // A worker running the turn records the cancel itself; see
    // `crate::turns::ActorTurnBackend`.
    match message_service.runner().cancel(session_id).await {
        Ok(true) => return Ok(()),
        Ok(false) => {}
        Err(err) => {
            tracing::warn!(session_id = %session_id, error = %err, "{reason}: cancel failed");
            return Err(err.into());
        }
    }

    // Skip emission if the turn already reached a terminal state, so a real
    // completed/failed turn is not race-flipped to canceled.
    if last_turn_finished(db, session_id).await? {
        return Ok(());
    }

    // The open turn is the one cancelled; a session whose message had not
    // started a turn yet falls back to ids derived from the session.
    let context = crate::turns::open_turn_context(db, session_id).await?;
    let turn_id = context
        .turn_id
        .unwrap_or_else(|| TurnId::from_uuid(session_id.uuid()));
    let event_service = message_service.event_service();
    let cancelled_event = EventRequest::new(
        session_id,
        context.clone(),
        TurnCancelledData {
            turn_id,
            reason: Some(reason.to_string()),
            usage: None,
        },
    );
    if let Err(err) = event_service.emit(cancelled_event).await {
        tracing::warn!(session_id = %session_id, error = %err, "{reason}: emit turn.cancelled failed");
    }
    Ok(())
}

/// Whether the session's latest turn event is a terminal one. A session with
/// no turn events, or whose latest is `turn.started`, still has work to cancel.
async fn last_turn_finished(
    db: &Arc<StorageBackend>,
    session_id: everruns_contracts::typed_id::SessionId,
) -> anyhow::Result<bool> {
    use everruns_core::events::TURN_STARTED;
    let filter_types = [TURN_STARTED, TURN_COMPLETED, TURN_FAILED, TURN_CANCELLED]
        .map(str::to_string)
        .to_vec();
    let events = crate::domains::sessions::events::list(
        db,
        session_id,
        None,
        None,
        &filter_types,
        &[],
        None,
        Some(500),
    )
    .await?;
    Ok(events.last().is_some_and(|event| {
        matches!(
            event.event_type.as_str(),
            TURN_COMPLETED | TURN_FAILED | TURN_CANCELLED
        )
    }))
}
