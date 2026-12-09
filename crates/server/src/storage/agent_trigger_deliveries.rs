// Delivery log rows for the agent trigger event pipeline
// (`domains::agent_triggers::events`).

use chrono::{DateTime, Utc};
use everruns_contracts::typed_id::TriggerId;
use everruns_server_macros::Columns;
use sqlx::FromRow;
use uuid::Uuid;

/// One event delivery recorded by the trigger event pipeline.
#[derive(Debug, Clone, FromRow, Columns)]
pub struct AgentTriggerDeliveryRow {
    /// Version 1 distinguishes default manual fires from schedule ticks.
    pub source_version: i32,
    pub id: Uuid,
    pub org_id: i64,
    pub requested_by: Option<Uuid>,
    pub trigger_id: TriggerId,
    pub source: String,
    pub event_id: Option<String>,
    pub event_type: Option<String>,
    pub subject: Option<String>,
    pub status: String,
    pub reason: Option<String>,
    pub session_id: Option<Uuid>,
    pub input_message_id: Option<Uuid>,
    pub created_at: DateTime<Utc>,
    /// The person on the source who caused the event (a GitHub sender's
    /// end-user identity), when the source names one.
    pub sender_virtual_user_id: Option<Uuid>,
    /// Their relationship to the repository, as GitHub states it.
    pub sender_association: Option<String>,
}

#[derive(Debug, Clone)]
pub struct CreateAgentTriggerDeliveryRow {
    pub org_id: i64,
    pub requested_by: Option<Uuid>,
    pub trigger_id: TriggerId,
    pub source: String,
    pub event_id: Option<String>,
    pub event_type: Option<String>,
    pub subject: Option<String>,
    pub status: String,
    pub reason: Option<String>,
    pub sender_virtual_user_id: Option<Uuid>,
    pub sender_association: Option<String>,
}
