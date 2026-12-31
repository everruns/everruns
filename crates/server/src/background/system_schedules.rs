// Durable system schedules the server bootstraps on every start.
//
// Decision: each control-plane job is a declarative `ScheduleSpec`, kept in
// shape by `everruns_durable::ensure_schedule`, so adding a job is one spec,
// not another copy of find-compare-update-create. The durable scheduler then
// fires each schedule once per cluster per trigger.
//
// - `leased-resource-cleanup` (every 60 seconds, on the server's cluster job
//   pool, `worker_jobs.rs`): generic cleanup for leased provider resources,
//   so any subsystem that registers leased resources joins the same durable
//   cleanup and observability surface.
// - `session-task-reaper` is retired with data plane v1 (2026-12-10): it
//   failed the control plane's session tasks whose v1 worker went quiet, and
//   only v1 workers claimed it. Its schedule is disabled, never deleted, so
//   no task piles up unclaimed; a data plane keeps its own sessions' tasks.

use anyhow::Result;
use everruns_contracts::error_causes::WithCauses as _;
use everruns_durable::{
    Cadence, ScheduleSpec, WorkflowEventStore, disable_schedule, ensure_schedule,
};
use std::sync::Arc;

pub const LEASED_RESOURCE_CLEANUP_SCHEDULE: &str = "leased-resource-cleanup";
pub const LEASED_RESOURCE_CLEANUP_ACTIVITY: &str = "leased_resource_cleanup";
/// The retired v1 session task reaper's schedule.
pub const SESSION_TASK_REAPER_SCHEDULE: &str = "session-task-reaper";
/// Every 60 seconds, on the minute.
const EVERY_MINUTE: &str = "0 * * * * * *";

pub fn leased_resource_cleanup_spec() -> Result<ScheduleSpec> {
    let input = serde_json::to_value(
        crate::worker_runtime::leased_resource_cleanup::LeasedResourceCleanupInput::default(),
    )?;
    Ok(ScheduleSpec::activity(
        LEASED_RESOURCE_CLEANUP_SCHEDULE,
        LEASED_RESOURCE_CLEANUP_ACTIVITY,
        Cadence::Cron(EVERY_MINUTE.to_string()),
        input,
    )
    .with_description(
        "Generic cleanup for leased provider resources such as Daytona sandboxes and Browserless sessions.",
    ))
}

/// Ensure every system schedule, and disable the retired ones. A failure is
/// logged and does not stop the rest.
pub async fn ensure_system_schedules(store: &Arc<dyn WorkflowEventStore + Send + Sync>) {
    let ensured = match leased_resource_cleanup_spec() {
        Ok(spec) => ensure_schedule(store.as_ref(), &spec)
            .await
            .map(|_| ())
            .map_err(anyhow::Error::from),
        Err(error) => Err(error),
    };
    if let Err(error) = ensured {
        tracing::error!(error = %error.with_causes(), "Failed to bootstrap durable system schedule");
    }
    if let Err(error) = disable_schedule(store.as_ref(), SESSION_TASK_REAPER_SCHEDULE).await {
        tracing::error!(error = %error.with_causes(), "Failed to disable the retired session task reaper schedule");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use everruns_durable::{
        InMemoryWorkflowEventStore, Pagination, ScheduleFilter, ScheduleRow, ScheduleTargetType,
        Schedules,
    };

    async fn schedules(store: &InMemoryWorkflowEventStore) -> Vec<ScheduleRow> {
        store
            .list_schedules(
                ScheduleFilter::default(),
                Pagination {
                    offset: 0,
                    limit: 100,
                },
            )
            .await
            .expect("schedules should list")
    }

    #[tokio::test]
    async fn bootstraps_the_lease_sweep_once() {
        let store = Arc::new(InMemoryWorkflowEventStore::new());
        let dyn_store: Arc<dyn WorkflowEventStore + Send + Sync> = store.clone();

        ensure_system_schedules(&dyn_store).await;
        ensure_system_schedules(&dyn_store).await;

        let rows = schedules(&store).await;
        assert_eq!(rows.len(), 1, "idempotent: {rows:?}");
        let row = &rows[0];
        assert_eq!(row.name, LEASED_RESOURCE_CLEANUP_SCHEDULE);
        assert_eq!(row.cron_expression, EVERY_MINUTE);
        assert_eq!(row.timezone, "UTC");
        assert_eq!(row.target_type, ScheduleTargetType::Activity);
        assert_eq!(row.target_name, LEASED_RESOURCE_CLEANUP_ACTIVITY);
        assert!(row.enabled);
        assert_eq!(row.max_concurrent, Some(1));
        assert!(!row.catch_up_missed);
        assert_eq!(row.max_catch_up, Some(1));
        assert!(row.next_trigger_at.is_some());
        assert_eq!(
            row.target_input,
            serde_json::to_value(
                crate::worker_runtime::leased_resource_cleanup::LeasedResourceCleanupInput::default(
                )
            )
            .unwrap()
        );
        assert!(
            crate::worker_runtime::activities::CONTROL_PLANE
                .contains(&LEASED_RESOURCE_CLEANUP_ACTIVITY)
        );
    }

    /// An install upgraded from v1 keeps its reaper schedule row, disabled:
    /// nothing claims its tasks any more.
    #[tokio::test]
    async fn the_retired_reaper_schedule_is_disabled_not_deleted() {
        let store = Arc::new(InMemoryWorkflowEventStore::new());
        let dyn_store: Arc<dyn WorkflowEventStore + Send + Sync> = store.clone();
        let retired = ScheduleSpec::activity(
            SESSION_TASK_REAPER_SCHEDULE,
            "session_task_reaper",
            Cadence::Cron(EVERY_MINUTE.to_string()),
            serde_json::json!({}),
        );
        ensure_schedule(store.as_ref(), &retired).await.unwrap();

        ensure_system_schedules(&dyn_store).await;

        let rows = schedules(&store).await;
        let reaper = rows
            .iter()
            .find(|row| row.name == SESSION_TASK_REAPER_SCHEDULE)
            .expect("kept");
        assert!(!reaper.enabled);
    }
}
