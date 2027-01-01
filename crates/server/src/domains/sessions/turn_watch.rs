//! What the latest turn of a watched session is doing, from its turn events.
//!
//! Spec: `knowledge/runtime-resources/stuck-agents.md`.
//!
//! Decisions:
//! - A session on a data plane reports its status only when a turn ends, so
//!   the control plane never learned that one waits for a person or runs. The
//!   turn events say it on both planes: in process on v1, through the event
//!   tap on v2, always requested.
//! - Only sessions somebody can ask about are recorded: a run's helpers,
//!   triggered runs, and sessions bound to a Slack channel
//!   (`Database::watch_turn`).
//! - Nothing here decides that an agent is stuck. A row says when to look
//!   again (`check_at`), and `channels::slack::stuck_agents` looks.

use std::sync::Arc;

use chrono::{DateTime, Duration, Utc};
use everruns_contracts::error_causes::WithCauses as _;
use everruns_contracts::runtime::events::{
    TOOL_CALL_REQUESTED, TURN_CANCELLED, TURN_COMPLETED, TURN_FAILED, TURN_SEALED, TURN_STARTED,
};
use everruns_core::Event;
use serde_json::{Value, json};

use crate::storage::{StorageBackend, TurnWatchChange};

pub const EVENT_TYPES: [&str; 6] = [
    TURN_STARTED,
    TOOL_CALL_REQUESTED,
    TURN_COMPLETED,
    TURN_FAILED,
    TURN_SEALED,
    TURN_CANCELLED,
];

/// The code recorded for a turn the platform ended itself; its reason
/// (`no_progress`, `budget`) is in the fields.
pub const SEALED: &str = "sealed";

/// How long a run may record nothing before it counts as silent.
pub fn silent_after() -> Duration {
    Duration::minutes(30)
}

/// How long the agent that handed out the work gets to react to a stop:
/// it often retries, or tells the person itself.
pub fn stopped_grace() -> Duration {
    Duration::seconds(45)
}

pub struct TurnWatchListener {
    db: Arc<StorageBackend>,
}

impl TurnWatchListener {
    pub const NAME: &'static str = "turn_watch";

    pub fn new(db: Arc<StorageBackend>) -> Self {
        Self { db }
    }
}

/// What a turn is doing, why it stopped, and when to look.
type Reading = (&'static str, Option<Value>, Option<DateTime<Utc>>);

/// What `event_type` says about its turn.
fn reading(event_type: &str, data: &Value, at: DateTime<Utc>) -> Option<Reading> {
    Some(match event_type {
        TURN_STARTED => ("running", None, Some(at + silent_after())),
        TOOL_CALL_REQUESTED => ("waiting", None, Some(at)),
        TURN_COMPLETED | TURN_CANCELLED => ("ended", None, None),
        TURN_FAILED => (
            "stopped",
            Some(json!({"code": data["error_code"], "fields": data["error_fields"]})),
            Some(at + stopped_grace()),
        ),
        TURN_SEALED => (
            "stopped",
            Some(json!({"code": SEALED, "fields": {"reason": data["reason"]}})),
            Some(at + stopped_grace()),
        ),
        _ => return None,
    })
}

#[async_trait::async_trait]
impl everruns_core::event_listeners::EventListener for TurnWatchListener {
    fn name(&self) -> &'static str {
        Self::NAME
    }

    fn event_types(&self) -> Option<Vec<&'static str>> {
        Some(EVENT_TYPES.to_vec())
    }

    async fn on_event(&self, event: &Event) {
        let Some(sequence) = event.sequence else {
            return;
        };
        let data = serde_json::to_value(&event.data).unwrap_or_default();
        let Some((state, error, check_at)) = reading(&event.event_type, &data, event.ts) else {
            return;
        };
        let text = |value: &Value| value.as_str().map(str::to_string);
        let change = TurnWatchChange {
            session_id: event.session_id.uuid(),
            turn_id: event
                .context
                .turn_id
                .map(|id| id.to_string())
                .or_else(|| text(&data["turn_id"])),
            input_message_id: event
                .context
                .input_message_id
                .map(|id| id.to_string())
                .or_else(|| text(&data["input_message_id"])),
            state,
            sequence,
            at: event.ts,
            error,
            check_at,
        };
        if let Err(error) = self.db.watch_turn(&change).await {
            tracing::warn!(session_id = %event.session_id, error = %error.with_causes(), "could not record what a turn is doing");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stop_keeps_its_reason_and_waits_for_the_agent_that_asked() {
        let at = Utc::now();
        let (state, error, check) = reading(
            TURN_FAILED,
            &json!({"error": "x", "error_code": "provider_quota_exhausted",
                    "error_fields": {"provider": "openrouter"}}),
            at,
        )
        .unwrap();
        assert_eq!(state, "stopped");
        assert_eq!(error.unwrap()["fields"]["provider"], "openrouter");
        assert_eq!(check, Some(at + stopped_grace()));
        let (_, error, _) = reading(TURN_SEALED, &json!({"reason": "budget"}), at).unwrap();
        assert_eq!(error.unwrap()["code"], SEALED);
        assert_eq!(
            reading(TURN_COMPLETED, &json!({}), at),
            Some(("ended", None, None))
        );
    }
}
