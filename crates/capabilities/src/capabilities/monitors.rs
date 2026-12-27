// Monitor task executor
//
// A monitor is a long-lived task (`running` until canceled) linked to a session
// schedule. It is created by `spawn_background` when a `schedule` argument is
// supplied, and its spec carries the `schedule_id` of the backing schedule.
//
// Canceling a monitor via `cancel_task` cancels the linked schedule (so it
// stops firing) and transitions the task to `Canceled`.
//
// Decision: the executor is stateless — no in-process handle is needed because
// the schedule poller fires externally and the task record is the durable link.

use std::sync::Arc;

use everruns_core::session_task::{
    SessionTaskState, SessionTaskUpdate, TASK_KIND_MONITOR, TaskExecutor, TaskExecutorPlugin,
};

/// Executor for `monitor` tasks. Lifecycle is driven by the schedule poller
/// (server-side); the executor's only active role is cooperative cancellation.
pub struct MonitorTaskExecutor;

#[async_trait::async_trait]
impl TaskExecutor for MonitorTaskExecutor {
    fn kind(&self) -> &str {
        TASK_KIND_MONITOR
    }

    /// Disable future runs before settling the tracked monitor. Already admitted
    /// work has its own lifecycle and is not retracted by schedule cancellation.
    async fn cancel(
        &self,
        task: &everruns_core::session_task::SessionTask,
        context: &everruns_core::tool_context::ToolContext,
    ) -> everruns_contracts::error::Result<()> {
        cancel_monitor(task, context).await.map(|_| ())
    }
}

/// Return evidence of disarming, never infer it from a terminal task snapshot.
/// Shared with cancel_task so API/executor and tool callers use the same controls.
/// Retrying a terminal task still repairs a schedule left armed by an older host.
pub(super) async fn cancel_monitor(
    task: &everruns_core::session_task::SessionTask,
    context: &everruns_core::tool_context::ToolContext,
) -> everruns_contracts::error::Result<(
    everruns_core::session_task::SessionTask,
    everruns_core::session_schedule::SessionSchedule,
)> {
    use everruns_contracts::{error::AgentLoopError, typed_id::ScheduleId};

    let pending = |detail: &str| {
        AgentLoopError::Refused(format!(
            "Monitor {} {detail}; cancellation remains pending. Retry cancel_task after correcting the schedule controls.",
            task.id
        ))
    };
    if task.session_id != context.session_id {
        return Err(AgentLoopError::Refused(
            "Monitor task not found in this session".into(),
        ));
    }
    let registry = context
        .session_task_registry
        .as_ref()
        .ok_or_else(|| pending("requires a task registry"))?;
    let store = context
        .schedule_store
        .as_ref()
        .ok_or_else(|| pending("cannot be disarmed without a schedule store"))?;
    let schedule_id = task
        .spec
        .get("schedule_id")
        .and_then(|value| value.as_str())
        .and_then(|raw| ScheduleId::parse(raw).ok())
        .ok_or_else(|| pending("has no valid linked schedule_id"))?;

    // THREAT[TM-TENANT-001]: a spec link is data, not authority. Some schedule
    // stores scope cancel by org only, so establish session ownership first.
    if !store
        .list_schedules(context.session_id)
        .await?
        .iter()
        .any(|schedule| schedule.id == schedule_id && schedule.session_id == context.session_id)
    {
        return Err(pending("has no linked schedule in this session"));
    }
    let schedule = store
        .cancel_schedule(context.session_id, schedule_id)
        .await
        .map_err(|error| match error {
            AgentLoopError::ToolExecution(_) | AgentLoopError::Refused(_) => {
                pending("could not be disarmed")
            }
            error => error,
        })?;
    if schedule.id != schedule_id || schedule.session_id != context.session_id || schedule.enabled {
        return Err(pending("did not confirm a disabled linked schedule"));
    }
    let current = if task.state.is_terminal() {
        task.clone()
    } else {
        registry
            .update(
                context.session_id,
                &task.id,
                SessionTaskUpdate {
                    state: Some(SessionTaskState::Canceled),
                    summary: Some("Monitor canceled".into()),
                    ..Default::default()
                },
            )
            .await?
            .ok_or_else(|| pending("was disarmed but its task disappeared"))?
    };
    if !current.state.is_terminal() {
        return Err(pending("was disarmed but its task has not settled"));
    }
    Ok((current, schedule))
}

inventory::submit! {
    TaskExecutorPlugin {
        executor: || Arc::new(MonitorTaskExecutor),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capabilities::session_tasks::tests::InMemorySessionTaskRegistry;
    use everruns_contracts::typed_id::{ScheduleId, SessionId};
    use everruns_core::session_schedule::SessionSchedule;
    use everruns_core::session_task::{
        CreateSessionTask, SessionTaskRegistry, SessionTaskState, TaskLinks, TaskWakePolicy,
    };
    use everruns_core::{session_services::SessionScheduleStore, tool_context::ToolContext};
    use std::sync::{Arc, Mutex};

    // -------------------------------------------------------------------------
    // Stub SessionScheduleStore
    // -------------------------------------------------------------------------

    #[derive(Default)]
    struct StubScheduleStore {
        canceled: Mutex<Vec<ScheduleId>>,
        schedule_id: Option<ScheduleId>,
    }

    fn stub_schedule(session_id: SessionId, schedule_id: ScheduleId) -> SessionSchedule {
        SessionSchedule {
            id: schedule_id,
            session_id,
            owner_principal_id: everruns_contracts::typed_id::PrincipalId::new(),
            resolved_owner_user_id: None,
            owner: None,
            effective_owner: None,
            description: String::new(),
            cron_expression: None,
            scheduled_at: None,
            timezone: "UTC".into(),
            enabled: false,
            schedule_type: everruns_core::session_schedule::ScheduleType::OneShot,
            next_trigger_at: None,
            last_triggered_at: None,
            trigger_count: 0,
            created_at: chrono::Utc::now(),
            updated_at: chrono::Utc::now(),
            deleted_at: None,
            ends_at: None,
            max_runs: None,
            stop_when: None,
            stop_reason: None,
            budget: None,
            check: None,
        }
    }

    #[async_trait::async_trait]
    impl SessionScheduleStore for StubScheduleStore {
        async fn create_schedule(
            &self,
            session_id: SessionId,
            description: String,
            cron_expression: Option<String>,
            scheduled_at: Option<chrono::DateTime<chrono::Utc>>,
            timezone: String,
        ) -> everruns_contracts::error::Result<SessionSchedule> {
            let _ = (
                session_id,
                description,
                cron_expression,
                scheduled_at,
                timezone,
            );
            unimplemented!("not needed by cancel test")
        }

        async fn cancel_schedule(
            &self,
            session_id: SessionId,
            schedule_id: ScheduleId,
        ) -> everruns_contracts::error::Result<SessionSchedule> {
            self.canceled.lock().unwrap().push(schedule_id);
            Ok(stub_schedule(session_id, schedule_id))
        }

        async fn count_active_schedules(
            &self,
            _session_id: SessionId,
        ) -> everruns_contracts::error::Result<u32> {
            Ok(0)
        }

        async fn count_active_org_schedules(&self) -> everruns_contracts::error::Result<u32> {
            Ok(0)
        }

        async fn list_schedules(
            &self,
            session_id: SessionId,
        ) -> everruns_contracts::error::Result<Vec<SessionSchedule>> {
            Ok(self
                .schedule_id
                .map(|id| stub_schedule(session_id, id))
                .into_iter()
                .collect())
        }
    }

    #[tokio::test]
    async fn cancel_reads_schedule_id_and_transitions_to_canceled() {
        let session_id = SessionId::new();
        let schedule_id = ScheduleId::new();
        let registry = Arc::new(InMemorySessionTaskRegistry::default());
        let schedule_store = Arc::new(StubScheduleStore {
            schedule_id: Some(schedule_id),
            ..Default::default()
        });

        // Create a monitor task with a schedule_id in its spec.
        let task = registry
            .create(CreateSessionTask {
                session_id,
                id: None,
                kind: TASK_KIND_MONITOR.to_string(),
                display_name: "Test Monitor".to_string(),
                spec: serde_json::json!({
                    "schedule_id": schedule_id.to_string(),
                }),
                state: SessionTaskState::Running,
                links: TaskLinks::default(),
                wake_policy: TaskWakePolicy::Silent,
            })
            .await
            .unwrap();

        let context = ToolContext::new(session_id)
            .with_session_task_registry(registry.clone())
            .with_schedule_store(schedule_store.clone());

        let executor = MonitorTaskExecutor;
        executor.cancel(&task, &context).await.unwrap();

        // cancel_schedule was called with the correct schedule_id.
        // Drop the guard before any await.
        {
            let canceled = schedule_store.canceled.lock().unwrap();
            assert_eq!(canceled.len(), 1);
            assert_eq!(canceled[0], schedule_id);
        }

        // Task is now Canceled.
        let updated = registry
            .get(session_id, &task.id)
            .await
            .unwrap()
            .expect("task should exist");
        assert_eq!(updated.state, SessionTaskState::Canceled);
        assert_eq!(updated.summary.as_deref(), Some("Monitor canceled"));
    }

    #[tokio::test]
    async fn cancel_refuses_to_settle_without_schedule_store() {
        let session_id = SessionId::new();
        let schedule_id = ScheduleId::new();
        let registry = Arc::new(InMemorySessionTaskRegistry::default());

        let task = registry
            .create(CreateSessionTask {
                session_id,
                id: None,
                kind: TASK_KIND_MONITOR.to_string(),
                display_name: "Test Monitor".to_string(),
                spec: serde_json::json!({ "schedule_id": schedule_id.to_string() }),
                state: SessionTaskState::Running,
                links: TaskLinks::default(),
                wake_policy: TaskWakePolicy::Silent,
            })
            .await
            .unwrap();

        // Missing schedule control must not falsely settle the task.
        let context = ToolContext::new(session_id).with_session_task_registry(registry.clone());

        assert!(MonitorTaskExecutor.cancel(&task, &context).await.is_err());

        let updated = registry
            .get(session_id, &task.id)
            .await
            .unwrap()
            .expect("task should exist");
        assert_eq!(updated.state, SessionTaskState::Running);
    }
}
