// Database-backed SessionScheduleStore implementation
//
// Adapts the storage backend to the core SessionScheduleStore trait,
// allowing scheduling tools to create/cancel/list schedules.

use crate::kernel_imports::{
    contracts::error::AgentLoopError,
    contracts::error::Result,
    contracts::error::StoreResultExt,
    contracts::typed_id::ScheduleId,
    contracts::typed_id::SessionId,
    session_schedule::{
        DEFAULT_MAX_SCHEDULES_PER_ORG, DEFAULT_MIN_INTERVAL_SECONDS,
        MAX_ACTIVE_SCHEDULES_PER_SESSION, ScheduleBounds, ScheduleBudget, ScheduleLimitError,
        SessionSchedule, resolve_agent_schedule_bounds, validate_cron_min_interval_with,
        validate_schedule_create_limits,
    },
    session_services::SessionScheduleStore,
};
use async_trait::async_trait;
use chrono::{DateTime, Utc};

use crate::domains::session_schedules::compute_next_trigger;
use crate::storage::backend::StorageBackend;
use crate::storage::{CreateSessionScheduleRow, SessionScheduleRow, UpdateSessionScheduleRow};

use std::sync::Arc;

fn schedule_limits() -> (i64, i64) {
    let min_interval = std::env::var("SESSION_SCHEDULE_MIN_INTERVAL_SECONDS")
        .ok()
        .and_then(|value| value.parse().ok())
        .filter(|value| *value > 0)
        .unwrap_or(DEFAULT_MIN_INTERVAL_SECONDS);
    let max_per_org = std::env::var("RESOURCE_LIMIT_MAX_SESSION_SCHEDULES_PER_ORG")
        .ok()
        .and_then(|value| value.parse().ok())
        .filter(|value| *value > 0)
        .unwrap_or(DEFAULT_MAX_SCHEDULES_PER_ORG);
    (min_interval, max_per_org)
}

/// Convert a storage row to the domain type.
pub fn row_to_domain(row: &SessionScheduleRow) -> SessionSchedule {
    SessionSchedule {
        id: row.id,
        session_id: row.session_id,
        owner_principal_id: row.owner_principal_id,
        resolved_owner_user_id: row.resolved_owner_user_id,
        owner: None,
        effective_owner: None,
        description: row.description.clone(),
        schedule_type: SessionSchedule::derive_type(&row.cron_expression),
        cron_expression: row.cron_expression.clone(),
        scheduled_at: row.scheduled_at,
        timezone: row.timezone.clone(),
        enabled: row.enabled,
        next_trigger_at: row.next_trigger_at,
        last_triggered_at: row.last_triggered_at,
        trigger_count: row.trigger_count as u32,
        created_at: row.created_at,
        updated_at: row.updated_at,
        deleted_at: row.deleted_at,
        ends_at: row.ends_at,
        max_runs: row.max_runs.and_then(|runs| u32::try_from(runs).ok()),
        stop_when: row.stop_when.clone(),
        stop_reason: row.stop_reason.clone(),
        // Filled by the schedule service from the schedule's budget row.
        budget: None,
        // A check this version cannot read leaves the schedule without one:
        // it then wakes the agent, as a check that breaks does.
        check: row
            .wake_check
            .clone()
            .and_then(|check| serde_json::from_value(check).ok()),
    }
}

/// Database-backed session schedule store.
///
/// Used by scheduling tools (create_schedule, cancel_schedule, list_schedules).
/// Requires org_id for multitenancy — callers must provide the correct org_id.
#[derive(Clone)]
pub struct DbSessionScheduleStore {
    db: Arc<StorageBackend>,
    org_id: i64,
}

impl DbSessionScheduleStore {
    pub fn new(db: Arc<StorageBackend>, org_id: i64) -> Self {
        Self { db, org_id }
    }
}

#[async_trait]
impl SessionScheduleStore for DbSessionScheduleStore {
    async fn create_schedule(
        &self,
        session_id: SessionId,
        description: String,
        cron_expression: Option<String>,
        scheduled_at: Option<DateTime<Utc>>,
        timezone: String,
    ) -> Result<SessionSchedule> {
        let next_trigger =
            compute_next_trigger(cron_expression.as_deref(), scheduled_at, &timezone)
                .map_err(|e| AgentLoopError::tool(e.to_string()))?;
        let session = self
            .db
            .get_session(self.org_id, session_id)
            .await
            .store_err()?
            .ok_or_else(|| AgentLoopError::tool("Session not found".to_string()))?;

        let row = self
            .db
            .create_session_schedule(CreateSessionScheduleRow {
                org_id: self.org_id,
                session_id,
                owner_principal_id: session.owner_principal_id,
                resolved_owner_user_id: session.resolved_owner_user_id,
                description,
                cron_expression,
                scheduled_at,
                timezone,
                next_trigger_at: next_trigger,
                ends_at: None,
                max_runs: None,
                stop_when: None,
                wake_check: None,
            })
            .await
            .store_err()?;

        Ok(row_to_domain(&row))
    }

    async fn create_schedule_enforcing_limits(
        &self,
        session_id: SessionId,
        description: String,
        cron_expression: Option<String>,
        scheduled_at: Option<DateTime<Utc>>,
        timezone: String,
        bounds: ScheduleBounds,
    ) -> std::result::Result<SessionSchedule, ScheduleLimitError> {
        if let Some(cron) = cron_expression.as_deref() {
            validate_cron_min_interval_with(cron, schedule_limits().0)
                .map_err(ScheduleLimitError::Rejected)?;
        }
        // The agent states how long the schedule runs and when it is done,
        // within the org's Settings → Limits (knowledge/operations/background-limits.md).
        let limits = self
            .db
            .org_background_limits(self.org_id)
            .await
            .store_err()
            .map_err(ScheduleLimitError::Store)?;
        let bounds =
            resolve_agent_schedule_bounds(&bounds, &limits, cron_expression.is_some(), Utc::now())
                .map_err(ScheduleLimitError::Rejected)?;

        // compute_next_trigger fails only on an invalid cron or timezone: the
        // caller's input, which the tool reports back so the model can fix it.
        let next_trigger =
            compute_next_trigger(cron_expression.as_deref(), scheduled_at, &timezone)
                .map_err(|e| ScheduleLimitError::Rejected(e.to_string()))?;
        let session = self
            .db
            .get_session(self.org_id, session_id)
            .await
            .store_err()
            .map_err(ScheduleLimitError::Store)?
            .ok_or_else(|| ScheduleLimitError::Store(AgentLoopError::tool("Session not found")))?;

        let max_per_org = schedule_limits().1;
        let row = self
            .db
            .create_session_schedule_with_limits(
                CreateSessionScheduleRow {
                    org_id: self.org_id,
                    session_id,
                    owner_principal_id: session.owner_principal_id,
                    resolved_owner_user_id: session.resolved_owner_user_id,
                    description,
                    cron_expression,
                    scheduled_at,
                    timezone,
                    next_trigger_at: next_trigger,
                    ends_at: bounds.ends_at,
                    max_runs: bounds.max_runs.map(|runs| runs.min(i32::MAX as u32) as i32),
                    stop_when: bounds.stop_when.clone(),
                    wake_check: bounds
                        .check
                        .as_ref()
                        .and_then(|check| serde_json::to_value(check).ok()),
                },
                MAX_ACTIVE_SCHEDULES_PER_SESSION,
                max_per_org,
            )
            .await
            .store_err()
            .map_err(ScheduleLimitError::Store)?;

        match row {
            Some(row) => {
                let mut schedule = row_to_domain(&row);
                let limit_usd = bounds.budget_usd.unwrap_or(limits.schedule_budget_usd);
                // A schedule without its budget would spend without limit, so
                // a failed budget means no schedule.
                match self
                    .db
                    .create_schedule_budget(self.org_id, &row.public_id, limit_usd)
                    .await
                {
                    Ok(budget) => {
                        schedule.budget = Some(ScheduleBudget {
                            limit_usd: budget.limit,
                            spent_usd: 0.0,
                            status: budget.status,
                        });
                        Ok(schedule)
                    }
                    Err(error) => {
                        let _ = self.db.delete_session_schedule(self.org_id, row.id).await;
                        Err(ScheduleLimitError::Store(AgentLoopError::store(format!(
                            "Failed to create the schedule's budget: {error}"
                        ))))
                    }
                }
            }
            None => validate_schedule_create_limits(self, session_id, None).await.and_then(|()| {
                Err(ScheduleLimitError::Rejected(format!(
                    "Maximum {max_per_org} active schedules per org reached. Cancel an existing schedule first."
                )))
            }),
        }
    }

    async fn cancel_schedule(
        &self,
        _session_id: SessionId,
        schedule_id: ScheduleId,
    ) -> Result<SessionSchedule> {
        let row = self
            .db
            .update_session_schedule(
                self.org_id,
                schedule_id,
                UpdateSessionScheduleRow {
                    enabled: Some(false),
                    ..Default::default()
                },
            )
            .await
            .store_err()?
            .ok_or_else(|| AgentLoopError::tool("Schedule not found".to_string()))?;

        Ok(row_to_domain(&row))
    }

    async fn list_schedules(&self, session_id: SessionId) -> Result<Vec<SessionSchedule>> {
        let rows = self
            .db
            .list_session_schedules(self.org_id, session_id)
            .await
            .store_err()?;

        Ok(rows.iter().map(row_to_domain).collect())
    }

    async fn count_active_schedules(&self, session_id: SessionId) -> Result<u32> {
        self.db
            .count_active_session_schedules(session_id)
            .await
            .map_err(|e| AgentLoopError::store(e.to_string()))
    }

    async fn count_active_org_schedules(&self) -> Result<u32> {
        self.db
            .count_active_org_session_schedules(self.org_id)
            .await
            .map_err(|e| AgentLoopError::store(e.to_string()))
    }
}
