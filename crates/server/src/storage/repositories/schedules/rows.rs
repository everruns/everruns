// Rows the schedules repository reads and writes.

use crate::kernel_imports::contracts::typed_id::{
    LeasedResourceId, PrincipalId, ScheduleId, SessionId,
};
use crate::storage::UpdateField;
use chrono::{DateTime, Utc};
use sqlx::FromRow;
use uuid::Uuid;

/// How long a session schedule claim is honoured before another instance may
/// take it over.
///
/// Short on purpose: the claim only has to survive until the poller advances
/// `next_trigger_at`, which is the first thing it does with a claimed row. A
/// long lease would instead mean an instance that died mid-fire stranded its
/// schedules for that long.
pub const SESSION_SCHEDULE_CLAIM_LEASE_SECONDS: i32 = 30;

/// The claim data plane v2 holds while it adopts a moved session's schedule
/// into the session's shard (`domains::data_plane::schedules`). Unlike a
/// scheduler's claim it does not age out: a create whose answer was lost may
/// have reached the shard, and the control plane firing the row meanwhile
/// would fire it twice. The adoption itself retries the row until the shard
/// confirms it, or certainly refused it and the claim is released.
pub const SESSION_SCHEDULE_ADOPTION_CLAIM: &str = "data-plane-adoption";

#[derive(Debug, Clone, FromRow, serde::Serialize)]
pub struct SessionScheduleRow {
    pub id: ScheduleId,
    pub public_id: String,
    pub org_id: i64,
    pub session_id: SessionId,
    pub owner_principal_id: PrincipalId,
    #[sqlx(default)]
    pub resolved_owner_user_id: Option<Uuid>,
    pub description: String,
    pub cron_expression: Option<String>,
    pub scheduled_at: Option<DateTime<Utc>>,
    pub timezone: String,
    pub enabled: bool,
    pub next_trigger_at: Option<DateTime<Utc>>,
    pub last_triggered_at: Option<DateTime<Utc>>,
    pub trigger_count: i32,
    /// Scheduler instance holding the current claim lease, if any.
    #[sqlx(default)]
    pub claimed_by: Option<String>,
    /// When the current claim was taken. A claim older than the claim lease
    /// (see `SESSION_SCHEDULE_CLAIM_LEASE_SECONDS`) is reclaimable by any
    /// instance, so an instance that dies mid-fire does not strand a schedule.
    #[sqlx(default)]
    pub claimed_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    /// Set when the schedule was deleted. The row is kept for the session
    /// recording; live queries exclude it.
    pub deleted_at: Option<DateTime<Utc>>,
    /// The schedule stops firing after this time.
    #[sqlx(default)]
    pub ends_at: Option<DateTime<Utc>>,
    /// The schedule stops after this many fires.
    #[sqlx(default)]
    pub max_runs: Option<i32>,
    /// When the work is done, in the agent's words.
    #[sqlx(default)]
    pub stop_when: Option<String>,
    /// Why the schedule stopped on its own.
    #[sqlx(default)]
    pub stop_reason: Option<String>,
    /// What must hold at each fire before the agent wakes
    /// (`contracts::runtime::wake_check::WakeCheck`).
    #[sqlx(default)]
    pub wake_check: Option<serde_json::Value>,
}

#[derive(Debug, Clone)]
pub struct CreateSessionScheduleRow {
    pub org_id: i64,
    pub session_id: SessionId,
    pub owner_principal_id: PrincipalId,
    pub resolved_owner_user_id: Option<Uuid>,
    pub description: String,
    pub cron_expression: Option<String>,
    pub scheduled_at: Option<DateTime<Utc>>,
    pub timezone: String,
    pub next_trigger_at: Option<DateTime<Utc>>,
    pub ends_at: Option<DateTime<Utc>>,
    pub max_runs: Option<i32>,
    pub stop_when: Option<String>,
    pub wake_check: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Default)]
pub struct UpdateSessionScheduleRow {
    pub enabled: Option<bool>,
    pub next_trigger_at: UpdateField<DateTime<Utc>>,
    pub last_triggered_at: Option<DateTime<Utc>>,
    pub trigger_count_increment: bool,
    pub ends_at: UpdateField<DateTime<Utc>>,
    pub max_runs: UpdateField<i32>,
    /// Why the schedule stopped, or `Clear` when a person resumes it.
    pub stop_reason: UpdateField<String>,
}

#[derive(Debug, Clone, FromRow)]
pub struct LeasedResourceRow {
    pub id: LeasedResourceId,
    pub public_id: String,
    pub org_id: i64,
    pub session_id: Option<SessionId>,
    pub provider: String,
    pub resource_type: String,
    pub external_id: String,
    pub display_name: Option<String>,
    pub status: String,
    pub owner_user_id: Option<Uuid>,
    pub connection_id: Option<Uuid>,
    pub lease_duration_seconds: i32,
    pub last_touched_at: DateTime<Utc>,
    pub lease_expires_at: DateTime<Utc>,
    pub cleanup_started_at: Option<DateTime<Utc>>,
    pub cleanup_completed_at: Option<DateTime<Utc>>,
    pub cleanup_attempts: i32,
    pub last_cleanup_error: Option<String>,
    pub metadata: serde_json::Value,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub struct UpsertLeasedResourceRow {
    /// The id a new row takes: a data plane's own lease id when the row
    /// mirrors one (`data_plane/session_records.rs`), else a new one.
    pub id: Option<LeasedResourceId>,
    pub org_id: i64,
    pub session_id: SessionId,
    pub provider: String,
    pub resource_type: String,
    pub external_id: String,
    pub display_name: Option<String>,
    pub owner_user_id: Option<Uuid>,
    pub connection_id: Option<Uuid>,
    pub lease_duration_seconds: i32,
    pub lease_expires_at: DateTime<Utc>,
    pub metadata: serde_json::Value,
}

#[derive(Debug, Clone)]
pub struct ReleaseLeasedResourceRow {
    pub org_id: i64,
    pub session_id: SessionId,
    pub provider: String,
    pub resource_type: String,
    pub external_id: String,
}
