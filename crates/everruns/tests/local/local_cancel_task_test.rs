//! Exercise the capability's public tool with durable task and schedule stores.
use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use everruns::local::{LocalScheduleStore, LocalSessionTaskRegistry, SqliteDb};
use everruns_capabilities::capabilities::SessionTasksCapability;
use everruns_contracts::{
    error::{AgentLoopError, Result},
    typed_id::{PrincipalId, ScheduleId, SessionId},
};
use everruns_core::{
    Capability, ToolContext, ToolExecutionResult,
    session_schedule::SessionSchedule,
    session_services::SessionScheduleStore,
    session_task::{
        CreateSessionTask, SessionTaskRegistry, SessionTaskState, SessionTaskUpdate,
        TASK_KIND_MONITOR, TaskWakePolicy,
    },
};
use serde_json::{Value, json};

struct Fixture {
    session: SessionId,
    registry: Arc<LocalSessionTaskRegistry>,
    schedules: Arc<LocalScheduleStore>,
    schedule: SessionSchedule,
    task_id: String,
}

impl Fixture {
    async fn new() -> Self {
        let db = SqliteDb::open_in_memory().unwrap();
        Self::with_db(db).await
    }

    async fn with_db(db: SqliteDb) -> Self {
        let session = SessionId::from_seed(42);
        let registry = Arc::new(LocalSessionTaskRegistry::new(db.clone()).unwrap());
        let schedules =
            Arc::new(LocalScheduleStore::new(db, 1, PrincipalId::from_seed(1)).unwrap());
        let schedule = schedules
            .create_schedule(
                session,
                "check".into(),
                Some("* * * * *".into()),
                None,
                "UTC".into(),
            )
            .await
            .unwrap();
        let task = registry
            .create(CreateSessionTask {
                session_id: session,
                id: Some("task_monitor".into()),
                kind: TASK_KIND_MONITOR.into(),
                display_name: "check".into(),
                spec: json!({"schedule_id": schedule.id}),
                state: SessionTaskState::Running,
                links: Default::default(),
                wake_policy: TaskWakePolicy::Silent,
            })
            .await
            .unwrap();
        Self {
            session,
            registry,
            schedules,
            schedule,
            task_id: task.id,
        }
    }

    fn context(&self) -> ToolContext {
        ToolContext::new(self.session)
            .with_session_task_registry(self.registry.clone())
            .with_schedule_store(self.schedules.clone())
    }

    async fn task(&self) -> everruns_core::session_task::SessionTask {
        self.registry
            .get(self.session, &self.task_id)
            .await
            .unwrap()
            .unwrap()
    }

    async fn cancel(&self, context: &ToolContext) -> ToolExecutionResult {
        SessionTasksCapability
            .tools()
            .into_iter()
            .find(|tool| tool.name() == "cancel_task")
            .unwrap()
            .execute_with_context(json!({"task_id": self.task_id}), context)
            .await
    }

    async fn success(&self) -> Value {
        let result = self.cancel(&self.context()).await;
        let ToolExecutionResult::Success(value) = result else {
            panic!("{result:?}")
        };
        value
    }
}

#[tokio::test]
async fn cancel_monitor_disarms_durably_and_retries_terminal_records() {
    let f = Fixture::new().await;
    // Old executors could leave a terminal task with an enabled schedule.
    f.registry
        .update(
            f.session,
            &f.task_id,
            SessionTaskUpdate {
                state: Some(SessionTaskState::Canceled),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    for _ in 0..2 {
        let value = f.success().await;
        assert_eq!(value["disarmed"], true);
        assert_eq!(value["cancellation_pending"], false);
        assert_eq!(value["terminal"], true);
        assert_eq!(value["state"], "canceled");
        assert_eq!(value["schedule_id"], json!(f.schedule.id));
        assert_eq!(value["schedule_enabled"], false);
        assert!(value["messages"].is_array());
        assert_eq!(value["task"]["state"], value["state"]);
        assert_eq!(
            f.schedules.count_active_schedules(f.session).await.unwrap(),
            0
        );
    }
}

struct UnreliableSchedules {
    inner: Arc<LocalScheduleStore>,
    fail: bool,
    leave_enabled: bool,
}

#[async_trait]
impl SessionScheduleStore for UnreliableSchedules {
    async fn create_schedule(
        &self,
        _: SessionId,
        _: String,
        _: Option<String>,
        _: Option<DateTime<Utc>>,
        _: String,
    ) -> Result<SessionSchedule> {
        unreachable!()
    }
    async fn cancel_schedule(&self, session: SessionId, id: ScheduleId) -> Result<SessionSchedule> {
        if self.fail {
            return Err(AgentLoopError::tool("injected disarm failure"));
        }
        if self.leave_enabled {
            return Ok(self
                .inner
                .list_schedules(session)
                .await?
                .into_iter()
                .find(|s| s.id == id)
                .unwrap());
        }
        self.inner.cancel_schedule(session, id).await
    }
    async fn list_schedules(&self, session: SessionId) -> Result<Vec<SessionSchedule>> {
        self.inner.list_schedules(session).await
    }
    async fn count_active_schedules(&self, session: SessionId) -> Result<u32> {
        self.inner.count_active_schedules(session).await
    }
    async fn count_active_org_schedules(&self) -> Result<u32> {
        self.inner.count_active_org_schedules().await
    }
}

#[tokio::test]
async fn cancel_monitor_failed_disarm_preserves_intent_for_retry() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("monitor.sqlite");
    let f = Fixture::with_db(SqliteDb::open(&path).unwrap()).await;
    let schedules = Arc::new(UnreliableSchedules {
        inner: f.schedules.clone(),
        fail: true,
        leave_enabled: false,
    });
    let context = f.context().with_schedule_store(schedules.clone());
    assert!(matches!(
        f.cancel(&context).await,
        ToolExecutionResult::ToolError(_)
    ));
    let before = f.task().await;
    assert_eq!(before.state, SessionTaskState::Running);
    assert!(before.cancel_requested_at.is_some());
    assert_eq!(
        f.schedules.count_active_schedules(f.session).await.unwrap(),
        1
    );
    // Reconstruct the controls, as after a process restart, before retrying.
    let db = SqliteDb::open(&path).unwrap();
    let reopened = ToolContext::new(f.session)
        .with_session_task_registry(Arc::new(LocalSessionTaskRegistry::new(db.clone()).unwrap()))
        .with_schedule_store(Arc::new(
            LocalScheduleStore::new(db, 1, PrincipalId::from_seed(1)).unwrap(),
        ));
    let ToolExecutionResult::Success(value) = f.cancel(&reopened).await else {
        panic!("retry should succeed")
    };
    assert_eq!(value["disarmed"], true);
    assert_eq!(
        f.task().await.cancel_requested_at,
        before.cancel_requested_at
    );
    assert_eq!(
        f.schedules.count_active_schedules(f.session).await.unwrap(),
        0
    );
}

#[tokio::test]
async fn cancel_monitor_without_store_leaves_cancellation_pending() {
    let f = Fixture::new().await;
    let context = ToolContext::new(f.session).with_session_task_registry(f.registry.clone());
    assert!(matches!(
        f.cancel(&context).await,
        ToolExecutionResult::ToolError(_)
    ));
    assert!(f.task().await.cancel_requested_at.is_some());
    assert_eq!(f.task().await.state, SessionTaskState::Running);
    assert_eq!(
        f.schedules.count_active_schedules(f.session).await.unwrap(),
        1
    );
}

#[tokio::test]
async fn cancel_monitor_without_valid_schedule_does_not_settle_task() {
    for spec in [
        json!({}),
        json!({"schedule_id": "invalid"}),
        json!({"schedule_id": ScheduleId::from_seed(99)}),
    ] {
        let mut f = Fixture::new().await;
        f.task_id = f
            .registry
            .create(CreateSessionTask {
                session_id: f.session,
                id: None,
                kind: TASK_KIND_MONITOR.into(),
                display_name: "broken link".into(),
                spec,
                state: SessionTaskState::Running,
                links: Default::default(),
                wake_policy: TaskWakePolicy::Silent,
            })
            .await
            .unwrap()
            .id;
        assert!(matches!(
            f.cancel(&f.context()).await,
            ToolExecutionResult::ToolError(_)
        ));
        assert_eq!(f.task().await.state, SessionTaskState::Running);
        assert!(f.task().await.cancel_requested_at.is_some());
    }
}

#[tokio::test]
async fn cancel_other_kinds_reports_pending_until_terminal() {
    for state in [
        SessionTaskState::Queued,
        SessionTaskState::Running,
        SessionTaskState::AwaitingInput,
        SessionTaskState::Succeeded,
        SessionTaskState::Failed,
        SessionTaskState::Canceled,
    ] {
        let mut f = Fixture::new().await;
        f.task_id = f
            .registry
            .create(CreateSessionTask {
                session_id: f.session,
                id: None,
                kind: "external_without_executor".into(),
                display_name: "remote work".into(),
                spec: json!({}),
                state,
                links: Default::default(),
                wake_policy: TaskWakePolicy::Silent,
            })
            .await
            .unwrap()
            .id;
        let value = f.success().await;
        assert_eq!(value["state"], json!(state));
        assert_eq!(value["terminal"], state.is_terminal());
        assert_eq!(value["cancellation_pending"], !state.is_terminal());
        assert_eq!(
            value["cancel_requested_at"],
            value["task"]["cancel_requested_at"]
        );
        assert!(value.get("disarmed").is_none());
    }
}

#[tokio::test]
async fn cancel_monitor_rejects_enabled_disarm_response() {
    let f = Fixture::new().await;
    let context = f
        .context()
        .with_schedule_store(Arc::new(UnreliableSchedules {
            inner: f.schedules.clone(),
            fail: false,
            leave_enabled: true,
        }));
    assert!(matches!(
        f.cancel(&context).await,
        ToolExecutionResult::ToolError(_)
    ));
    assert_eq!(f.task().await.state, SessionTaskState::Running);
    assert_eq!(
        f.schedules.count_active_schedules(f.session).await.unwrap(),
        1
    );
}

#[tokio::test]
async fn cancel_monitor_refuses_foreign_session_and_foreign_schedule() {
    let mut f = Fixture::new().await;
    let other = SessionId::from_seed(43);
    let foreign_context = ToolContext::new(other)
        .with_session_task_registry(f.registry.clone())
        .with_schedule_store(f.schedules.clone());
    assert!(matches!(
        f.cancel(&foreign_context).await,
        ToolExecutionResult::ToolError(_)
    ));
    assert!(f.task().await.cancel_requested_at.is_none());
    // A corrupted/forged link may not disable another session's schedule.
    let foreign = f
        .schedules
        .create_schedule(
            other,
            "foreign".into(),
            Some("* * * * *".into()),
            None,
            "UTC".into(),
        )
        .await
        .unwrap();
    let forged = f
        .registry
        .create(CreateSessionTask {
            session_id: f.session,
            id: Some("task_forged".into()),
            kind: TASK_KIND_MONITOR.into(),
            display_name: "forged link".into(),
            spec: json!({"schedule_id": foreign.id}),
            state: SessionTaskState::Running,
            links: Default::default(),
            wake_policy: TaskWakePolicy::Silent,
        })
        .await
        .unwrap();
    f.task_id = forged.id;
    assert!(matches!(
        f.cancel(&f.context()).await,
        ToolExecutionResult::ToolError(_)
    ));
    assert_eq!(f.schedules.count_active_schedules(other).await.unwrap(), 1);
    assert_eq!(f.task().await.state, SessionTaskState::Running);
}
