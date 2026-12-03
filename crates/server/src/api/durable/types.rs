use super::*;

// ============================================================================
// Response types
// ============================================================================

pub use super::super::durable_health::HealthResponse;

/// Worker response
#[derive(Debug, Serialize, ToSchema)]
pub struct WorkerResponse {
    /// Opaque durable worker identifier (defaults to `worker-<uuid>`).
    #[schema(example = "worker-7f3a9b2e-1c4d-4a5f-8b6c-9d0e1f2a3b4c")]
    pub id: String,
    /// Logical group this worker belongs to (used for routing). `None` for ungrouped workers.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "session-agents")]
    pub worker_group: Option<String>,
    /// Activity types this worker accepts. Tasks with other activity types skip this worker.
    #[schema(example = json!(["agent_loop", "tool_call"]))]
    pub activity_types: Vec<String>,
    /// Maximum number of tasks the worker will run concurrently.
    #[schema(example = 8)]
    pub max_concurrency: u32,
    /// Number of tasks currently executing on this worker.
    #[schema(example = 3)]
    pub current_load: u32,
    /// Current lifecycle status (`running`, `draining`, `stopped`, etc.).
    #[schema(example = "running")]
    pub status: String,
    /// Whether the worker is currently accepting new task assignments. Disabled briefly during drains or backpressure.
    #[schema(example = true)]
    pub accepting_tasks: bool,
    /// Human-readable reason the worker is rejecting tasks, when `accepting_tasks` is `false`.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "draining for deploy")]
    pub backpressure_reason: Option<String>,
    /// Timestamp when this worker started accepting tasks (RFC 3339).
    #[schema(example = "2026-05-27T08:00:00Z")]
    pub started_at: DateTime<Utc>,
    /// Timestamp of the most recent heartbeat from this worker (RFC 3339).
    #[schema(example = "2026-05-27T15:30:42Z")]
    pub last_heartbeat_at: DateTime<Utc>,
    /// Hostname / pod name the worker is running on. Operator hint; not used for routing.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "worker-prod-7c8b9d-r2x4p")]
    pub hostname: Option<String>,
    /// Build version of the worker binary.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "0.8.35")]
    pub version: Option<String>,
    /// Free-form worker-reported metadata (deployment, capabilities flag set, etc.).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Object, example = json!({"region": "us-east-1", "build": "ci-7842"}))]
    pub metadata: Option<serde_json::Value>,
    /// Total tasks this worker has completed successfully.
    #[schema(example = 12_843u64)]
    pub tasks_completed: u64,
    /// Total tasks this worker has failed (including retries that were ultimately abandoned).
    #[schema(example = 17u64)]
    pub tasks_failed: u64,
    /// Average task duration in milliseconds across recent activity.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = 184u64)]
    pub avg_task_duration_ms: Option<u64>,
}

impl From<WorkerInfo> for WorkerResponse {
    fn from(w: WorkerInfo) -> Self {
        Self {
            id: w.id,
            worker_group: w.worker_group,
            activity_types: w.activity_types,
            max_concurrency: w.max_concurrency,
            current_load: w.current_load,
            status: w.status,
            accepting_tasks: w.accepting_tasks,
            backpressure_reason: w.backpressure_reason,
            started_at: w.started_at,
            last_heartbeat_at: w.last_heartbeat_at,
            hostname: w.hostname,
            version: w.version,
            metadata: w.metadata,
            tasks_completed: w.tasks_completed,
            tasks_failed: w.tasks_failed,
            avg_task_duration_ms: w.avg_task_duration_ms,
        }
    }
}

/// Workers summary stats
#[derive(Debug, Serialize, ToSchema)]
pub struct WorkersSummaryResponse {
    /// Workers in `running` state, accepting tasks.
    pub active: usize,
    /// Workers in `draining` state, finishing in-flight tasks but not accepting new ones.
    pub draining: usize,
    /// Workers in `stopped` state, neither running nor draining.
    pub stopped: usize,
    /// Sum of `max_concurrency` across `active` workers only.
    pub total_capacity: usize,
    /// Total tasks currently in flight across all workers.
    pub total_load: usize,
}

/// Workers list response
#[derive(Debug, Serialize, ToSchema)]
pub struct WorkersListResponse {
    /// Page of items returned by this query.
    pub data: Vec<WorkerResponse>,
    /// Total number of items matching the query, across all pages.
    pub total: usize,
    pub summary: WorkersSummaryResponse,
}

/// Compute the aggregate counts/capacity for a page of workers. Shared by the `list_workers`
/// handler and its tests so the summary rules are exercised for real, not re-derived in the test.
pub(super) fn workers_summary(workers: &[WorkerResponse]) -> WorkersSummaryResponse {
    WorkersSummaryResponse {
        active: workers.iter().filter(|w| w.status == "active").count(),
        draining: workers.iter().filter(|w| w.status == "draining").count(),
        stopped: workers.iter().filter(|w| w.status == "stopped").count(),
        total_capacity: workers
            .iter()
            .filter(|w| w.status == "active")
            .map(|w| w.max_concurrency as usize)
            .sum(),
        total_load: workers
            .iter()
            .filter(|w| w.status == "active")
            .map(|w| w.current_load as usize)
            .sum(),
    }
}

/// Workflow response
#[derive(Debug, Serialize, ToSchema)]
pub struct WorkflowResponse {
    /// UUID of the workflow.
    #[schema(example = "550e8400-e29b-41d4-a716-446655440000")]
    pub id: Uuid,
    /// Workflow type identifier registered with the durable executor.
    #[schema(example = "session_agent_loop")]
    pub workflow_type: String,
    /// Current lifecycle status.
    #[schema(example = "running")]
    pub status: String,
    /// Initial input the workflow was started with. Shape varies by `workflow_type`.
    #[schema(value_type = Object, example = json!({"session_id": "session_01933b5a000070008000000000000001"}))]
    pub input: serde_json::Value,
    /// Terminal result, populated when the workflow has completed successfully.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Object, example = json!({"final_message_id": "message_01933b5a000070008000000000000001"}))]
    pub result: Option<serde_json::Value>,
    /// Human-readable error message, populated when this resource is in a failed state.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Object, example = json!({"code": "tool_timeout", "message": "tool exceeded 30s budget"}))]
    pub error: Option<serde_json::Value>,
    /// Timestamp when this resource was created (RFC 3339).
    #[schema(example = "2026-05-27T15:24:00Z")]
    pub created_at: DateTime<Utc>,
    /// Timestamp when this resource started, if any (RFC 3339).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "2026-05-27T15:24:01Z")]
    pub started_at: Option<DateTime<Utc>>,
    /// Timestamp when this resource completed, if any (RFC 3339).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "2026-05-27T15:24:42Z")]
    pub completed_at: Option<DateTime<Utc>>,
}

impl From<WorkflowInfoExtended> for WorkflowResponse {
    fn from(w: WorkflowInfoExtended) -> Self {
        Self {
            id: w.id,
            workflow_type: w.workflow_type,
            status: w.status.to_string(),
            input: w.input,
            result: w.result,
            error: w.error.map(|e| serde_json::to_value(e).unwrap_or_default()),
            created_at: w.created_at,
            started_at: w.started_at,
            completed_at: w.completed_at,
        }
    }
}

/// Workflows list response
#[derive(Debug, Serialize, ToSchema)]
pub struct WorkflowsListResponse {
    /// Page of items returned by this query.
    pub data: Vec<WorkflowResponse>,
    /// Total number of items matching the query, across all pages.
    pub total: usize,
}

/// Workflow event response
#[derive(Debug, Serialize, ToSchema)]
pub struct WorkflowEventResponse {
    /// Monotonically-assigned internal event identifier.
    pub id: i64,
    /// Durable workflow's identifier.
    pub workflow_id: Uuid,
    pub sequence_num: i32,
    pub event_type: String,
    pub event_data: serde_json::Value,
    /// Timestamp when this resource was created (RFC 3339).
    pub created_at: DateTime<Utc>,
}

impl From<WorkflowEventInfo> for WorkflowEventResponse {
    fn from(e: WorkflowEventInfo) -> Self {
        Self {
            id: e.id,
            workflow_id: e.workflow_id,
            sequence_num: e.sequence_num,
            event_type: e.event_type,
            event_data: e.event_data,
            created_at: e.created_at,
        }
    }
}

/// Workflow events list response
#[derive(Debug, Serialize, ToSchema)]
pub struct WorkflowEventsListResponse {
    /// Page of items returned by this query.
    pub data: Vec<WorkflowEventResponse>,
    /// Total number of items matching the query, across all pages.
    pub total: usize,
}

/// Task response
#[derive(Debug, Serialize, ToSchema)]
pub struct TaskResponse {
    /// UUID of the task.
    #[schema(example = "550e8400-e29b-41d4-a716-446655440000")]
    pub id: Uuid,
    /// Owning workflow's identifier. `None` for one-off tasks not tied to a workflow.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "9a1b2c3d-4e5f-6789-abcd-ef0123456789")]
    pub workflow_id: Option<Uuid>,
    /// Stable per-workflow activity ID (used for deduplication within a workflow run).
    #[schema(example = "tool_call_0042")]
    pub activity_id: String,
    /// Activity type name, used by workers to route the task.
    #[schema(example = "tool_call")]
    pub activity_type: String,
    /// Current lifecycle status (`pending`, `claimed`, `completed`, `failed`, `dead`, `cancelled`).
    #[schema(example = "claimed")]
    pub status: String,
    /// Priority; higher values run first within the same activity type.
    #[schema(example = 10)]
    pub priority: i32,
    /// Attempt counter. `0` before the task has ever been claimed; incremented to `1` on the first claim and once more per retry.
    #[schema(example = 1)]
    pub attempt: u32,
    /// Maximum number of attempts before the task is sent to the DLQ.
    #[schema(example = 5)]
    pub max_attempts: u32,
    /// Worker ID that holds the current claim; `None` if pending or terminal.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "worker-7f3a9b2e-1c4d-4a5f-8b6c-9d0e1f2a3b4c")]
    pub claimed_by: Option<String>,
    /// Last error message recorded by the worker; `None` if the task has never failed.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "tool exceeded 30s budget")]
    pub last_error: Option<String>,
    /// Timestamp when this task was enqueued (RFC 3339).
    #[schema(example = "2026-05-27T15:24:00Z")]
    pub created_at: DateTime<Utc>,
    /// Timestamp when this task was last claimed by a worker (RFC 3339). `None` if never claimed.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "2026-05-27T15:24:03Z")]
    pub claimed_at: Option<DateTime<Utc>>,
}

impl From<TaskInfo> for TaskResponse {
    fn from(t: TaskInfo) -> Self {
        let status = match t.status {
            TaskStatus::Pending => "pending",
            TaskStatus::Claimed => "claimed",
            TaskStatus::Completed => "completed",
            TaskStatus::Failed => "failed",
            TaskStatus::Dead => "dead",
            TaskStatus::Cancelled => "cancelled",
        };

        Self {
            id: t.id,
            workflow_id: t.workflow_id,
            activity_id: t.activity_id,
            activity_type: t.activity_type,
            status: status.to_string(),
            priority: t.priority,
            attempt: t.attempt,
            max_attempts: t.max_attempts,
            claimed_by: t.claimed_by,
            last_error: t.last_error,
            created_at: t.created_at,
            claimed_at: t.claimed_at,
        }
    }
}

/// Tasks list response
#[derive(Debug, Serialize, ToSchema)]
pub struct TasksListResponse {
    /// Page of items returned by this query.
    pub data: Vec<TaskResponse>,
    /// Total number of items matching the query, across all pages.
    pub total: usize,
}

/// DLQ entry response
#[derive(Debug, Serialize, ToSchema)]
pub struct DlqEntryResponse {
    /// UUID of the DLQ entry.
    #[schema(example = "dead0000-0000-0000-0000-000000000001")]
    pub id: Uuid,
    /// Task ID that was originally retried and ultimately failed (matches the `tasks` record before its move to the DLQ).
    #[schema(example = "550e8400-e29b-41d4-a716-446655440000")]
    pub original_task_id: Uuid,
    /// Owning workflow's identifier, if the task was part of one.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "9a1b2c3d-4e5f-6789-abcd-ef0123456789")]
    pub workflow_id: Option<Uuid>,
    /// Per-workflow activity ID of the failed task.
    #[schema(example = "tool_call_0042")]
    pub activity_id: String,
    /// Activity type name of the failed task.
    #[schema(example = "tool_call")]
    pub activity_type: String,
    /// Task input payload at the time of failure (used for inspection and replay).
    #[schema(value_type = Object, example = json!({"tool": "github.create_pr", "args": {"repo": "everruns/everruns"}}))]
    pub input: serde_json::Value,
    /// Number of attempts made before the task was sent to the DLQ.
    #[schema(example = 5)]
    pub attempts: u32,
    /// Most recent error message (the one that pushed the task to the DLQ).
    #[schema(example = "upstream gateway timeout")]
    pub last_error: String,
    /// Full ordered history of error messages, one per attempt.
    #[schema(example = json!(["connection reset", "503 Service Unavailable", "upstream gateway timeout", "upstream gateway timeout", "upstream gateway timeout"]))]
    pub error_history: Vec<String>,
    /// Timestamp when the task was moved to the DLQ (RFC 3339).
    #[schema(example = "2026-05-27T15:26:11Z")]
    pub dead_at: DateTime<Utc>,
}

impl From<DlqEntry> for DlqEntryResponse {
    fn from(d: DlqEntry) -> Self {
        Self {
            id: d.id,
            original_task_id: d.original_task_id,
            workflow_id: d.workflow_id,
            activity_id: d.activity_id,
            activity_type: d.activity_type,
            input: d.input,
            attempts: d.attempts,
            last_error: d.last_error,
            error_history: d.error_history,
            dead_at: d.dead_at,
        }
    }
}

/// DLQ list response
#[derive(Debug, Serialize, ToSchema)]
pub struct DlqListResponse {
    /// Page of items returned by this query.
    pub data: Vec<DlqEntryResponse>,
    /// Total number of items matching the query, across all pages.
    pub total: usize,
}

/// Circuit breaker response
#[derive(Debug, Serialize, ToSchema)]
pub struct CircuitBreakerResponse {
    /// Stable key identifying the dependency the breaker guards (e.g. provider URL or activity type).
    #[schema(example = "anthropic_api")]
    pub key: String,
    /// Current breaker state (`closed`, `open`, or `half_open`).
    #[schema(example = "open")]
    pub state: String,
    /// Count of consecutive failures observed within the current rolling window.
    #[schema(example = 12)]
    pub failure_count: u32,
    /// Count of consecutive successes observed within the current rolling window.
    #[schema(example = 0)]
    pub success_count: u32,
    /// Timestamp of the most recent failure recorded against this breaker (RFC 3339).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "2026-05-27T15:25:00Z")]
    pub last_failure_at: Option<DateTime<Utc>>,
    /// Timestamp the breaker last transitioned to `open` (RFC 3339).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "2026-05-27T15:25:01Z")]
    pub opened_at: Option<DateTime<Utc>>,
    /// Timestamp the breaker is eligible to transition to `half_open` and probe again (RFC 3339).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "2026-05-27T15:30:01Z")]
    pub half_open_at: Option<DateTime<Utc>>,
    /// Timestamp when this breaker state was last updated (RFC 3339).
    #[schema(example = "2026-05-27T15:25:01Z")]
    pub updated_at: DateTime<Utc>,
}

impl From<CircuitBreakerState> for CircuitBreakerResponse {
    fn from(cb: CircuitBreakerState) -> Self {
        let state = match cb.state {
            CircuitState::Closed => "closed",
            CircuitState::Open => "open",
            CircuitState::HalfOpen => "half_open",
        };

        Self {
            key: cb.key,
            state: state.to_string(),
            failure_count: cb.failure_count,
            success_count: cb.success_count,
            last_failure_at: cb.last_failure_at,
            opened_at: cb.opened_at,
            half_open_at: cb.half_open_at,
            updated_at: cb.updated_at,
        }
    }
}

/// Circuit breakers list response
#[derive(Debug, Serialize, ToSchema)]
pub struct CircuitBreakersListResponse {
    /// Page of items returned by this query.
    pub data: Vec<CircuitBreakerResponse>,
    /// Total number of items matching the query, across all pages.
    pub total: usize,
}

/// Single metrics data point
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct MetricsPoint {
    /// Sampling timestamp for this data point (RFC 3339).
    #[schema(example = "2026-05-27T15:30:00Z")]
    pub timestamp: DateTime<Utc>,
    /// Number of workflows currently executing (gauge).
    #[schema(example = 42)]
    pub running_workflows: usize,
    /// Number of workflows waiting to be claimed by a worker (gauge).
    #[schema(example = 7)]
    pub pending_workflows: usize,
    /// Number of tasks waiting to be claimed by a worker (gauge).
    #[schema(example = 12)]
    pub pending_tasks: usize,
    /// Number of tasks currently claimed by a worker (gauge).
    #[schema(example = 28)]
    pub claimed_tasks: usize,
    /// Number of workers actively heartbeating (gauge).
    #[schema(example = 4)]
    pub active_workers: usize,
    /// Aggregate worker load as a percentage of total `max_concurrency` (0.0-100.0).
    #[schema(example = 62.5)]
    pub load_percentage: f64,
    /// Size of the dead-letter queue (gauge).
    #[schema(example = 3)]
    pub dlq_size: usize,
    /// Cumulative count of tasks completed successfully since process start (monotonic counter).
    #[schema(example = 12_843u64)]
    pub tasks_completed_total: u64,
    /// Cumulative count of tasks that failed or were sent to the DLQ (monotonic counter).
    #[schema(example = 17u64)]
    pub tasks_failed_total: u64,
    /// Cumulative count of tasks claimed at least once (monotonic counter).
    #[schema(example = 12_873u64)]
    pub tasks_started_total: u64,
    /// Cumulative count of workflows that completed successfully (monotonic counter).
    #[schema(example = 982u64)]
    pub workflows_completed_total: u64,
    /// Cumulative count of workflows that ended in failure (monotonic counter).
    #[schema(example = 3u64)]
    pub workflows_failed_total: u64,
    /// Cumulative count of workflows that started (monotonic counter).
    #[schema(example = 1_024u64)]
    pub workflows_started_total: u64,
}

/// Metrics time series response.
///
/// In multi-instance deployments, each instance maintains its own metrics
/// ring buffer. The `instance_count` field indicates how many instances
/// are expected so consumers can aggregate or label appropriately.
#[derive(Debug, Serialize, ToSchema)]
pub struct MetricsTimeSeriesResponse {
    pub points: Vec<MetricsPoint>,
    pub resolution_seconds: u64,
    /// Number of expected control-plane instances (from EXPECTED_INSTANCES env).
    /// When >1, these metrics represent only this instance's view.
    #[serde(skip_serializing_if = "is_one")]
    pub instance_count: u32,
}

fn is_one(v: &u32) -> bool {
    *v == 1
}

/// Background metrics collector maintaining a ring buffer of timestamped health snapshots
#[derive(Clone)]
pub struct MetricsCollector {
    points: Arc<RwLock<VecDeque<MetricsPoint>>>,
    max_points: usize,
}

impl MetricsCollector {
    pub fn new(max_points: usize) -> Self {
        Self {
            points: Arc::new(RwLock::new(VecDeque::with_capacity(max_points))),
            max_points,
        }
    }

    /// Push a new metrics point, removing oldest if at capacity
    pub async fn push(&self, point: MetricsPoint) {
        let mut points = self.points.write().await;
        if points.len() >= self.max_points {
            points.pop_front();
        }
        points.push_back(point);
    }

    /// Get all points
    pub async fn get_points(&self) -> Vec<MetricsPoint> {
        self.points.read().await.iter().cloned().collect()
    }

    /// Get the most recent point without cloning the entire buffer.
    pub async fn get_latest(&self) -> Option<MetricsPoint> {
        self.points.read().await.back().cloned()
    }
}

// ============================================================================
// Query parameters
// ============================================================================

#[derive(Debug, Deserialize)]
pub struct ListWorkersQuery {
    pub status: Option<String>,
    pub worker_group: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct ListWorkflowsQuery {
    pub status: Option<String>,
    pub workflow_type: Option<String>,
    pub offset: Option<u32>,
    pub limit: Option<u32>,
}

#[derive(Debug, Deserialize)]
pub struct ListTasksQuery {
    pub status: Option<String>,
    pub activity_type: Option<String>,
    pub workflow_id: Option<Uuid>,
    /// When true, only return standalone tasks (not linked to any workflow)
    pub standalone_only: Option<bool>,
    pub offset: Option<u32>,
    pub limit: Option<u32>,
}

#[derive(Debug, Deserialize)]
pub struct ListDlqQuery {
    pub workflow_id: Option<Uuid>,
    pub activity_type: Option<String>,
    pub offset: Option<u32>,
    pub limit: Option<u32>,
}
