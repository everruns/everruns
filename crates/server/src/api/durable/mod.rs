// Durable Execution API routes
//
// Provides monitoring and management endpoints for the durable execution engine:
// - System health
// - Worker management
// - Workflow inspection
// - Task queue monitoring
// - Dead letter queue management
// - Circuit breaker status
// - SSE streaming for real-time updates

use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::StatusCode,
    response::sse::{Event as SseEvent, KeepAlive, Sse},
    routing::{get, post},
};
use chrono::{DateTime, Utc};
use everruns_contracts::error_causes::WithCauses as _;
use everruns_core::{Caller, Policy, ResourceConfigResponse, Rule, evaluate_policies_with};
use everruns_durable::{
    CircuitBreakerState, CircuitState, DlqEntry, DlqFilter, Pagination, SystemHealth, TaskFilter,
    TaskInfo, TaskStatus, WorkerFilter, WorkerInfo, WorkflowEventInfo, WorkflowEventStore,
    WorkflowFilter, WorkflowInfoExtended, WorkflowStatus,
};
use futures::{
    StreamExt,
    stream::{self, Stream},
};
use serde::{Deserialize, Serialize};
use std::{collections::VecDeque, convert::Infallible, sync::Arc, time::Duration};
use tokio::sync::RwLock;
use tokio::time::Instant;
use utoipa::ToSchema;
use uuid::Uuid;

use super::common::{ApiResult, ErrorResponse, impl_auth_state};
use super::sse::{DisconnectReason, SseStreamConfig};
use crate::auth::{AuthState, PlatformUser, ResolvedOrg};

pub const DURABLE_VIEW: Policy = Policy {
    id: "durable.view",
    rules: &[Rule::IsPlatformUser],
};

pub const DURABLE_MANAGE: Policy = Policy {
    id: "durable.manage",
    rules: &[Rule::IsPlatformUser],
};

/// App state for durable routes
/// TM-DURABLE-010: All durable endpoints require platform-user auth, not tenant admin inference.
#[derive(Clone)]
pub struct AppState {
    store: Option<Arc<dyn WorkflowEventStore + Send + Sync>>,
    metrics: MetricsCollector,
    auth: AuthState,
    /// Task notification broadcaster for NATS publish on enqueue (optional)
    task_broadcaster: Option<Arc<crate::live_updates::task_notifications::TaskBroadcaster>>,
    /// Event delivery backend name for health endpoint
    event_delivery_backend: String,
    event_delivery: Option<crate::live_updates::event_delivery::EventDelivery>,
}

impl_auth_state!(AppState);

/// Map a system health snapshot to a metrics sample point. Shared by the
/// background sampler and the SSE polling loop (and their tests) so the
/// mapping is exercised for real rather than re-derived in the test.
fn metrics_point_from_health(health: &SystemHealth) -> MetricsPoint {
    let load_percentage = if health.total_capacity > 0 {
        (health.current_load as f64 / health.total_capacity as f64) * 100.0
    } else {
        0.0
    };
    MetricsPoint {
        timestamp: Utc::now(),
        running_workflows: health.running_workflows,
        pending_workflows: health.pending_workflows,
        pending_tasks: health.pending_tasks,
        claimed_tasks: health.claimed_tasks,
        active_workers: health.active_workers,
        load_percentage,
        dlq_size: health.dlq_size,
        // Use DB-based cumulative counts (reliable even when workers go stale)
        tasks_completed_total: health.completed_tasks as u64,
        tasks_failed_total: health.failed_tasks as u64,
        tasks_started_total: health.started_tasks as u64,
        workflows_completed_total: health.completed_workflows as u64,
        workflows_failed_total: health.failed_workflows as u64,
        workflows_started_total: health.started_workflows as u64,
    }
}

impl AppState {
    /// Create new state with an optional workflow event store
    ///
    /// Collector holds 360 points = 1 hour at 10s intervals.
    pub fn new(
        store: Option<Arc<dyn WorkflowEventStore + Send + Sync>>,
        auth: AuthState,
        task_broadcaster: Option<Arc<crate::live_updates::task_notifications::TaskBroadcaster>>,
        event_delivery_backend: String,
    ) -> Self {
        Self {
            store,
            metrics: MetricsCollector::new(360),
            auth,
            task_broadcaster,
            event_delivery_backend,
            event_delivery: None,
        }
    }

    /// Track backend recovery instead of keeping only the startup backend name.
    pub fn with_event_delivery(
        mut self,
        delivery: crate::live_updates::event_delivery::EventDelivery,
    ) -> Self {
        self.event_delivery = Some(delivery);
        self
    }

    /// Get a reference to the metrics collector (for Prometheus bridge).
    pub fn metrics_collector(&self) -> &MetricsCollector {
        &self.metrics
    }

    /// Get the store, returning an error response if not available
    fn get_store(
        &self,
    ) -> Result<&Arc<dyn WorkflowEventStore + Send + Sync>, (StatusCode, Json<ErrorResponse>)> {
        self.store.as_ref().ok_or_else(|| {
            ErrorResponse::new("Durable execution store not available".to_string())
                .into_response(StatusCode::SERVICE_UNAVAILABLE)
        })
    }

    /// Spawn background task that samples health metrics every 10 seconds
    pub fn spawn_metrics_sampler(&self) {
        let store = self.store.clone();
        let metrics = self.metrics.clone();

        tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_secs(10));

            tracing::info!(
                "Started metrics sampler background task (10s interval, 360 max points)"
            );

            loop {
                interval.tick().await;

                let point = match &store {
                    Some(s) => {
                        let health = match s.get_system_health().await {
                            Ok(h) => h,
                            Err(e) => {
                                everruns_core::report_repeated_failure!(error, error = %e.with_causes(), "Metrics sampler: failed to get health");
                                continue;
                            }
                        };
                        metrics_point_from_health(&health)
                    }
                    None => {
                        // Dev mode without store: push zeroed data
                        MetricsPoint {
                            timestamp: Utc::now(),
                            running_workflows: 0,
                            pending_workflows: 0,
                            pending_tasks: 0,
                            claimed_tasks: 0,
                            active_workers: 0,
                            load_percentage: 0.0,
                            dlq_size: 0,
                            tasks_completed_total: 0,
                            tasks_failed_total: 0,
                            tasks_started_total: 0,
                            workflows_completed_total: 0,
                            workflows_failed_total: 0,
                            workflows_started_total: 0,
                        }
                    }
                };

                metrics.push(point).await;
            }
        });
    }
}

/// Create durable routes
pub fn routes(state: AppState) -> Router {
    Router::new()
        .route("/v1/platform/durable/config", get(durable_config))
        // SSE streaming
        .route("/v1/platform/durable/sse", get(stream_durable_sse))
        .route(
            "/v1/platform/durable/workflows/{workflow_id}/sse",
            get(stream_workflow_sse),
        )
        // System health
        .route("/v1/platform/durable/health", get(get_health))
        // Workers
        .route("/v1/platform/durable/workers", get(list_workers))
        .route(
            "/v1/platform/durable/workers/{worker_id}/drain",
            post(drain_worker),
        )
        .route(
            "/v1/platform/durable/workers/{worker_id}/resume",
            post(resume_worker),
        )
        // Workflows
        .route("/v1/platform/durable/workflows", get(list_workflows))
        .route(
            "/v1/platform/durable/workflows/{workflow_id}",
            get(get_workflow),
        )
        .route(
            "/v1/platform/durable/workflows/{workflow_id}/events",
            get(get_workflow_events),
        )
        .route(
            "/v1/platform/durable/workflows/{workflow_id}/cancel",
            post(cancel_workflow),
        )
        // Tasks
        .route(
            "/v1/platform/durable/tasks",
            get(list_tasks).post(enqueue_task),
        )
        // DLQ
        .route("/v1/platform/durable/dlq", get(list_dlq))
        .route("/v1/platform/durable/dlq/{dlq_id}/retry", post(retry_dlq))
        // Metrics
        .route(
            "/v1/platform/durable/metrics/timeseries",
            get(get_metrics_timeseries),
        )
        // Circuit breakers
        .route(
            "/v1/platform/durable/circuit-breakers",
            get(list_circuit_breakers),
        )
        .route(
            "/v1/platform/durable/circuit-breakers/{key}",
            get(get_circuit_breaker),
        )
        .route(
            "/v1/platform/durable/circuit-breakers/{key}/open",
            post(force_open_circuit_breaker),
        )
        .route(
            "/v1/platform/durable/circuit-breakers/{key}/close",
            post(force_close_circuit_breaker),
        )
        .route(
            "/v1/platform/durable/circuit-breakers/{key}",
            axum::routing::delete(delete_circuit_breaker),
        )
        .with_state(state)
}

mod sse;
mod types;

pub use sse::*;
pub use types::*;

// ============================================================================
// Route handlers
// ============================================================================

/// GET /v1/platform/durable/config - Durable policy results for UI gating.
#[utoipa::path(
    get,
    path = "/v1/platform/durable/config",
    responses(
        (status = 200, description = "Resource config for durable surfaces", body = ResourceConfigResponse),
    ),
    tag = "durable"
)]
pub async fn durable_config(
    org: ResolvedOrg,
    State(state): State<AuthState>,
) -> Json<ResourceConfigResponse> {
    let caller = Caller::from(&org);
    let policies = evaluate_policies_with(
        state.permission_resolver.as_ref(),
        &caller,
        &[&DURABLE_VIEW, &DURABLE_MANAGE],
    );
    Json(ResourceConfigResponse { policies })
}

/// GET /v1/platform/durable/health - Get system health
#[utoipa::path(
    get,
    path = "/v1/platform/durable/health",
    responses(
        (status = 200, description = "System health", body = HealthResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse)
    ),
    tag = "durable"
)]
pub async fn get_health(
    _auth: PlatformUser,
    State(state): State<AppState>,
) -> ApiResult<HealthResponse> {
    let store = state.get_store()?;
    let health = store.get_system_health().await.map_err(|e| {
        everruns_core::report_repeated_failure!(error, error = %e.with_causes(), "Failed to get system health");
        ErrorResponse::new("Internal server error".to_string())
            .into_response(StatusCode::INTERNAL_SERVER_ERROR)
    })?;

    Ok(Json(
        HealthResponse::from(health).with_event_delivery(
            state
                .event_delivery
                .as_ref()
                .map(|delivery| delivery.backend_name().to_string())
                .unwrap_or_else(|| state.event_delivery_backend.clone()),
        ),
    ))
}

/// GET /v1/platform/durable/metrics/timeseries - Get metrics time series
#[utoipa::path(
    get,
    path = "/v1/platform/durable/metrics/timeseries",
    responses(
        (status = 200, description = "Metrics time series", body = MetricsTimeSeriesResponse),
    ),
    tag = "durable"
)]
pub async fn get_metrics_timeseries(
    _auth: PlatformUser,
    State(state): State<AppState>,
) -> ApiResult<MetricsTimeSeriesResponse> {
    let points = state.metrics.get_points().await;
    let instance_count: u32 = std::env::var("EXPECTED_INSTANCES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1)
        .max(1);
    Ok(Json(MetricsTimeSeriesResponse {
        points,
        resolution_seconds: 10,
        instance_count,
    }))
}

/// GET /v1/platform/durable/workers - List workers
#[utoipa::path(
    get,
    path = "/v1/platform/durable/workers",
    params(
        ("status" = Option<String>, Query, description = "Filter by status"),
        ("worker_group" = Option<String>, Query, description = "Filter by worker group")
    ),
    responses(
        (status = 200, description = "List of workers", body = WorkersListResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse)
    ),
    tag = "durable"
)]
pub async fn list_workers(
    _auth: PlatformUser,
    State(state): State<AppState>,
    Query(query): Query<ListWorkersQuery>,
) -> ApiResult<WorkersListResponse> {
    let store = state.get_store()?;
    let filter = WorkerFilter {
        status: query.status,
        worker_group: query.worker_group,
    };

    let workers = store.list_workers(filter).await.map_err(|e| {
        tracing::error!(error = %e.with_causes(), "Failed to list workers");
        ErrorResponse::new("Internal server error".to_string())
            .into_response(StatusCode::INTERNAL_SERVER_ERROR)
    })?;

    let total = workers.len();
    let data: Vec<WorkerResponse> = workers.into_iter().map(WorkerResponse::from).collect();
    let summary = workers_summary(&data);

    Ok(Json(WorkersListResponse {
        data,
        total,
        summary,
    }))
}

/// POST /v1/platform/durable/workers/:worker_id/drain - Drain a worker
#[utoipa::path(
    post,
    path = "/v1/platform/durable/workers/{worker_id}/drain",
    params(
        ("worker_id" = String, Path, description = "Worker ID")
    ),
    responses(
        (status = 200, description = "Worker drained"),
        (status = 500, description = "Internal server error", body = ErrorResponse)
    ),
    tag = "durable"
)]
pub async fn drain_worker(
    _auth: PlatformUser,
    State(state): State<AppState>,
    Path(worker_id): Path<String>,
) -> Result<StatusCode, (StatusCode, Json<ErrorResponse>)> {
    let store = state.get_store()?;
    store.drain_worker(&worker_id).await.map_err(|e| {
        tracing::error!(error = %e.with_causes(), "Failed to drain worker");
        ErrorResponse::new("Internal server error".to_string())
            .into_response(StatusCode::INTERNAL_SERVER_ERROR)
    })?;

    Ok(StatusCode::OK)
}

/// POST /v1/platform/durable/workers/:worker_id/resume - Resume a draining worker
#[utoipa::path(
    post,
    path = "/v1/platform/durable/workers/{worker_id}/resume",
    params(
        ("worker_id" = String, Path, description = "Worker ID")
    ),
    responses(
        (status = 200, description = "Worker resumed"),
        (status = 500, description = "Internal server error", body = ErrorResponse)
    ),
    tag = "durable"
)]
pub async fn resume_worker(
    _auth: PlatformUser,
    State(state): State<AppState>,
    Path(worker_id): Path<String>,
) -> Result<StatusCode, (StatusCode, Json<ErrorResponse>)> {
    let store = state.get_store()?;
    store.resume_worker(&worker_id).await.map_err(|e| {
        tracing::error!(error = %e.with_causes(), "Failed to resume worker");
        ErrorResponse::new("Internal server error".to_string())
            .into_response(StatusCode::INTERNAL_SERVER_ERROR)
    })?;

    Ok(StatusCode::OK)
}

/// GET /v1/platform/durable/workflows - List workflows
#[utoipa::path(
    get,
    path = "/v1/platform/durable/workflows",
    params(
        ("status" = Option<String>, Query, description = "Filter by status"),
        ("workflow_type" = Option<String>, Query, description = "Filter by workflow type"),
        ("offset" = Option<u32>, Query, description = "Pagination offset"),
        ("limit" = Option<u32>, Query, description = "Pagination limit")
    ),
    responses(
        (status = 200, description = "List of workflows", body = WorkflowsListResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse)
    ),
    tag = "durable"
)]
pub async fn list_workflows(
    _auth: PlatformUser,
    State(state): State<AppState>,
    Query(query): Query<ListWorkflowsQuery>,
) -> ApiResult<WorkflowsListResponse> {
    let store = state.get_store()?;
    let status = query.status.and_then(|s| match s.as_str() {
        "pending" => Some(WorkflowStatus::Pending),
        "running" => Some(WorkflowStatus::Running),
        "completed" => Some(WorkflowStatus::Completed),
        "failed" => Some(WorkflowStatus::Failed),
        "cancelled" => Some(WorkflowStatus::Cancelled),
        "continued_as_new" => Some(WorkflowStatus::ContinuedAsNew),
        _ => None,
    });

    let filter = WorkflowFilter {
        status,
        workflow_type: query.workflow_type,
    };

    let pagination = Pagination {
        offset: query.offset.unwrap_or(0),
        limit: query.limit.unwrap_or(100),
    };

    let workflows = store
        .list_workflows(filter, pagination)
        .await
        .map_err(|e| {
            tracing::error!(error = %e.with_causes(), "Failed to list workflows");
            ErrorResponse::new("Internal server error".to_string())
                .into_response(StatusCode::INTERNAL_SERVER_ERROR)
        })?;

    let total = workflows.len();
    let data: Vec<WorkflowResponse> = workflows.into_iter().map(WorkflowResponse::from).collect();

    Ok(Json(WorkflowsListResponse { data, total }))
}

/// GET /v1/platform/durable/workflows/:workflow_id - Get workflow details
#[utoipa::path(
    get,
    path = "/v1/platform/durable/workflows/{workflow_id}",
    params(
        ("workflow_id" = Uuid, Path, description = "Workflow ID")
    ),
    responses(
        (status = 200, description = "Workflow details", body = WorkflowResponse),
        (status = 404, description = "Workflow not found", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse)
    ),
    tag = "durable"
)]
pub async fn get_workflow(
    _auth: PlatformUser,
    State(state): State<AppState>,
    Path(workflow_id): Path<Uuid>,
) -> ApiResult<WorkflowResponse> {
    let store = state.get_store()?;
    // EVE-455: direct id lookup; do not scan the first page of
    // `list_workflows`, which falsely 404s for older workflows.
    let workflow = store
        .get_workflow_extended(workflow_id)
        .await
        .map_err(|e| {
            tracing::error!(workflow_id = %workflow_id, error = %e.with_causes(), "Failed to get workflow");
            ErrorResponse::new("Internal server error".to_string())
                .into_response(StatusCode::INTERNAL_SERVER_ERROR)
        })?
        .ok_or(
            ErrorResponse::new("Workflow not found".to_string())
                .into_response(StatusCode::NOT_FOUND),
        )?;

    Ok(Json(WorkflowResponse::from(workflow)))
}

/// GET /v1/platform/durable/workflows/:workflow_id/events - Get workflow events
#[utoipa::path(
    get,
    path = "/v1/platform/durable/workflows/{workflow_id}/events",
    params(
        ("workflow_id" = Uuid, Path, description = "Workflow ID")
    ),
    responses(
        (status = 200, description = "List of workflow events", body = WorkflowEventsListResponse),
        (status = 404, description = "Workflow not found", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse)
    ),
    tag = "durable"
)]
pub async fn get_workflow_events(
    _auth: PlatformUser,
    State(state): State<AppState>,
    Path(workflow_id): Path<Uuid>,
) -> ApiResult<WorkflowEventsListResponse> {
    let store = state.get_store()?;
    let events = store.get_workflow_events(workflow_id).await.map_err(|e| {
        tracing::error!(error = %e.with_causes(), "Failed to get workflow events");
        ErrorResponse::new("Internal server error".to_string())
            .into_response(StatusCode::INTERNAL_SERVER_ERROR)
    })?;

    let total = events.len();
    let data: Vec<WorkflowEventResponse> = events
        .into_iter()
        .map(WorkflowEventResponse::from)
        .collect();

    Ok(Json(WorkflowEventsListResponse { data, total }))
}

/// POST /v1/platform/durable/workflows/:workflow_id/cancel - Cancel a workflow
#[utoipa::path(
    post,
    path = "/v1/platform/durable/workflows/{workflow_id}/cancel",
    params(
        ("workflow_id" = Uuid, Path, description = "Workflow ID")
    ),
    responses(
        (status = 200, description = "Workflow cancelled"),
        (status = 404, description = "Workflow not found", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse)
    ),
    tag = "durable"
)]
pub async fn cancel_workflow(
    _auth: PlatformUser,
    State(state): State<AppState>,
    Path(workflow_id): Path<Uuid>,
) -> Result<StatusCode, (StatusCode, Json<ErrorResponse>)> {
    let store = state.get_store()?;
    store
        .cancel_workflow(workflow_id)
        .await
        .map_err(|e| match e {
            everruns_durable::StoreError::WorkflowNotFound(_) => {
                ErrorResponse::new("Workflow not found".to_string())
                    .into_response(StatusCode::NOT_FOUND)
            }
            _ => {
                tracing::error!(error = %e.with_causes(), "Failed to cancel workflow");
                ErrorResponse::new("Internal server error".to_string())
                    .into_response(StatusCode::INTERNAL_SERVER_ERROR)
            }
        })?;

    Ok(StatusCode::OK)
}

/// GET /v1/platform/durable/tasks - List tasks
#[utoipa::path(
    get, operation_id = "list_durable_tasks",
    path = "/v1/platform/durable/tasks",
    params(
        ("status" = Option<String>, Query, description = "Filter by status"),
        ("activity_type" = Option<String>, Query, description = "Filter by activity type"),
        ("workflow_id" = Option<Uuid>, Query, description = "Filter by workflow ID"),
        ("offset" = Option<u32>, Query, description = "Pagination offset"),
        ("limit" = Option<u32>, Query, description = "Pagination limit")
    ),
    responses(
        (status = 200, description = "List of tasks", body = TasksListResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse)
    ),
    tag = "durable"
)]
pub async fn list_tasks(
    _auth: PlatformUser,
    State(state): State<AppState>,
    Query(query): Query<ListTasksQuery>,
) -> ApiResult<TasksListResponse> {
    let store = state.get_store()?;
    let status = query.status.and_then(|s| match s.as_str() {
        "pending" => Some(TaskStatus::Pending),
        "claimed" => Some(TaskStatus::Claimed),
        "completed" => Some(TaskStatus::Completed),
        "failed" => Some(TaskStatus::Failed),
        "dead" => Some(TaskStatus::Dead),
        "cancelled" => Some(TaskStatus::Cancelled),
        _ => None,
    });

    let filter = TaskFilter {
        status,
        activity_type: query.activity_type,
        workflow_id: query.workflow_id,
        standalone_only: query.standalone_only.unwrap_or(false),
    };

    let pagination = Pagination {
        offset: query.offset.unwrap_or(0),
        limit: query.limit.unwrap_or(100),
    };

    let tasks = store.list_tasks(filter, pagination).await.map_err(|e| {
        tracing::error!(error = %e.with_causes(), "Failed to list tasks");
        ErrorResponse::new("Internal server error".to_string())
            .into_response(StatusCode::INTERNAL_SERVER_ERROR)
    })?;

    let total = tasks.len();
    let data: Vec<TaskResponse> = tasks.into_iter().map(TaskResponse::from).collect();

    Ok(Json(TasksListResponse { data, total }))
}

/// Request body for enqueuing a standalone task (generic queue)
#[derive(Debug, Deserialize, ToSchema)]
pub struct EnqueueTaskRequest {
    /// Activity type (determines which worker handles this task)
    #[schema(example = "leased_resource_cleanup")]
    pub activity_type: String,
    /// Task input payload (activity-specific JSON; any shape — object, array, string, etc.).
    /// Example for `leased_resource_cleanup`: `{"batch_size": 25, "stale_after_seconds": 300, "retry_after_seconds": 60}`.
    pub input: serde_json::Value,
    /// Retry policy options
    #[serde(default)]
    pub options: Option<EnqueueTaskOptions>,
}

/// Options for enqueuing a standalone task
#[derive(Debug, Deserialize, ToSchema)]
pub struct EnqueueTaskOptions {
    /// Maximum retry attempts (default: 3)
    #[schema(example = 3)]
    pub max_attempts: Option<u32>,
    /// Priority (higher = claimed first, default: 0)
    #[schema(example = 10)]
    pub priority: Option<i32>,
}

/// Response for enqueued task
#[derive(Debug, Serialize, ToSchema)]
pub struct EnqueueTaskResponse {
    /// Durable task's identifier.
    pub task_id: Uuid,
}

/// POST /v1/platform/durable/tasks - Enqueue a standalone task (generic queue)
#[utoipa::path(
    post,
    path = "/v1/platform/durable/tasks",
    request_body = EnqueueTaskRequest,
    responses(
        (status = 201, description = "Task enqueued", body = EnqueueTaskResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse)
    ),
    tag = "durable"
)]
pub async fn enqueue_task(
    _auth: PlatformUser,
    State(state): State<AppState>,
    Json(body): Json<EnqueueTaskRequest>,
) -> Result<(StatusCode, Json<EnqueueTaskResponse>), (StatusCode, Json<ErrorResponse>)> {
    let store = state.get_store()?;

    let mut options = everruns_durable::ActivityOptions::default();
    if let Some(opts) = &body.options {
        if let Some(max) = opts.max_attempts {
            options.retry_policy.max_attempts = max;
        }
        if let Some(pri) = opts.priority {
            options.priority = pri;
        }
    }

    let activity_type = body.activity_type;
    let task = everruns_durable::TaskDefinition {
        workflow_id: None,
        activity_id: Uuid::now_v7().to_string(),
        activity_type: activity_type.clone(),
        input: body.input,
        options,
    };

    let task_id = store.enqueue_task(task).await.map_err(|e| {
        tracing::error!(error = %e.with_causes(), "Failed to enqueue standalone task");
        ErrorResponse::new(format!("Failed to enqueue task: {e}"))
            .into_response(StatusCode::INTERNAL_SERVER_ERROR)
    })?;

    // Notify NATS subscribers (no-op for PG backend)
    if let Some(broadcaster) = &state.task_broadcaster {
        broadcaster.notify_task_available(&activity_type).await;
    }

    Ok((StatusCode::CREATED, Json(EnqueueTaskResponse { task_id })))
}

/// GET /v1/platform/durable/dlq - List dead letter queue entries
#[utoipa::path(
    get,
    path = "/v1/platform/durable/dlq",
    params(
        ("workflow_id" = Option<Uuid>, Query, description = "Filter by workflow ID"),
        ("activity_type" = Option<String>, Query, description = "Filter by activity type"),
        ("offset" = Option<u32>, Query, description = "Pagination offset"),
        ("limit" = Option<u32>, Query, description = "Pagination limit")
    ),
    responses(
        (status = 200, description = "List of DLQ entries", body = DlqListResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse)
    ),
    tag = "durable"
)]
pub async fn list_dlq(
    _auth: PlatformUser,
    State(state): State<AppState>,
    Query(query): Query<ListDlqQuery>,
) -> ApiResult<DlqListResponse> {
    let store = state.get_store()?;
    let filter = DlqFilter {
        workflow_id: query.workflow_id,
        activity_type: query.activity_type,
    };

    let pagination = Pagination {
        offset: query.offset.unwrap_or(0),
        limit: query.limit.unwrap_or(100),
    };

    let entries = store.list_dlq(filter, pagination).await.map_err(|e| {
        tracing::error!(error = %e.with_causes(), "Failed to list DLQ");
        ErrorResponse::new("Internal server error".to_string())
            .into_response(StatusCode::INTERNAL_SERVER_ERROR)
    })?;

    let total = entries.len();
    let data: Vec<DlqEntryResponse> = entries.into_iter().map(DlqEntryResponse::from).collect();

    Ok(Json(DlqListResponse { data, total }))
}

/// POST /v1/platform/durable/dlq/:dlq_id/retry - Retry a DLQ entry
#[utoipa::path(
    post,
    path = "/v1/platform/durable/dlq/{dlq_id}/retry",
    params(
        ("dlq_id" = Uuid, Path, description = "DLQ entry ID")
    ),
    responses(
        (status = 200, description = "Task requeued", body = Uuid),
        (status = 404, description = "DLQ entry not found", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse)
    ),
    tag = "durable"
)]
pub async fn retry_dlq(
    _auth: PlatformUser,
    State(state): State<AppState>,
    Path(dlq_id): Path<Uuid>,
) -> ApiResult<Uuid> {
    let store = state.get_store()?;
    let task_id = store.requeue_from_dlq(dlq_id).await.map_err(|e| match e {
        everruns_durable::StoreError::TaskNotFound(_) => {
            ErrorResponse::new("DLQ entry not found".to_string())
                .into_response(StatusCode::NOT_FOUND)
        }
        _ => {
            tracing::error!(error = %e.with_causes(), "Failed to retry DLQ entry");
            ErrorResponse::new("Internal server error".to_string())
                .into_response(StatusCode::INTERNAL_SERVER_ERROR)
        }
    })?;

    Ok(Json(task_id))
}

/// GET /v1/platform/durable/circuit-breakers - List circuit breakers
#[utoipa::path(
    get,
    path = "/v1/platform/durable/circuit-breakers",
    responses(
        (status = 200, description = "List of circuit breakers", body = CircuitBreakersListResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse)
    ),
    tag = "durable"
)]
pub async fn list_circuit_breakers(
    _auth: PlatformUser,
    State(state): State<AppState>,
) -> ApiResult<CircuitBreakersListResponse> {
    let store = state.get_store()?;
    let circuit_breakers = store.list_circuit_breakers().await.map_err(|e| {
        tracing::error!(error = %e.with_causes(), "Failed to list circuit breakers");
        ErrorResponse::new("Internal server error".to_string())
            .into_response(StatusCode::INTERNAL_SERVER_ERROR)
    })?;

    let total = circuit_breakers.len();
    let data: Vec<CircuitBreakerResponse> = circuit_breakers
        .into_iter()
        .map(CircuitBreakerResponse::from)
        .collect();

    Ok(Json(CircuitBreakersListResponse { data, total }))
}

/// GET /v1/platform/durable/circuit-breakers/:key - Get a single circuit breaker
#[utoipa::path(
    get,
    path = "/v1/platform/durable/circuit-breakers/{key}",
    params(
        ("key" = String, Path, description = "Circuit breaker key")
    ),
    responses(
        (status = 200, description = "Circuit breaker details", body = CircuitBreakerResponse),
        (status = 404, description = "Circuit breaker not found", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse)
    ),
    tag = "durable"
)]
pub async fn get_circuit_breaker(
    _auth: PlatformUser,
    State(state): State<AppState>,
    Path(key): Path<String>,
) -> ApiResult<CircuitBreakerResponse> {
    let store = state.get_store()?;
    let circuit_breakers = store.list_circuit_breakers().await.map_err(|e| {
        tracing::error!(error = %e.with_causes(), "Failed to list circuit breakers");
        ErrorResponse::new("Internal server error".to_string())
            .into_response(StatusCode::INTERNAL_SERVER_ERROR)
    })?;

    let breaker = circuit_breakers
        .into_iter()
        .find(|cb| cb.key == key)
        .ok_or(
            ErrorResponse::new("Circuit breaker not found".to_string())
                .into_response(StatusCode::NOT_FOUND),
        )?;

    Ok(Json(CircuitBreakerResponse::from(breaker)))
}

/// POST /v1/platform/durable/circuit-breakers/:key/open - Force open a circuit breaker
#[utoipa::path(
    post,
    path = "/v1/platform/durable/circuit-breakers/{key}/open",
    params(
        ("key" = String, Path, description = "Circuit breaker key")
    ),
    responses(
        (status = 200, description = "Circuit breaker opened"),
        (status = 500, description = "Internal server error", body = ErrorResponse)
    ),
    tag = "durable"
)]
pub async fn force_open_circuit_breaker(
    _auth: PlatformUser,
    State(state): State<AppState>,
    Path(key): Path<String>,
) -> Result<StatusCode, (StatusCode, Json<ErrorResponse>)> {
    let store = state.get_store()?;
    store.force_open_circuit_breaker(&key).await.map_err(|e| {
        tracing::error!(error = %e.with_causes(), "Failed to force open circuit breaker");
        ErrorResponse::new("Internal server error".to_string())
            .into_response(StatusCode::INTERNAL_SERVER_ERROR)
    })?;

    tracing::info!(key = %key, "Force opened circuit breaker");
    Ok(StatusCode::OK)
}

/// POST /v1/platform/durable/circuit-breakers/:key/close - Force close a circuit breaker
#[utoipa::path(
    post,
    path = "/v1/platform/durable/circuit-breakers/{key}/close",
    params(
        ("key" = String, Path, description = "Circuit breaker key")
    ),
    responses(
        (status = 200, description = "Circuit breaker closed"),
        (status = 404, description = "Circuit breaker not found", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse)
    ),
    tag = "durable"
)]
pub async fn force_close_circuit_breaker(
    _auth: PlatformUser,
    State(state): State<AppState>,
    Path(key): Path<String>,
) -> Result<StatusCode, (StatusCode, Json<ErrorResponse>)> {
    let store = state.get_store()?;
    store
        .force_close_circuit_breaker(&key)
        .await
        .map_err(|e| match e {
            everruns_durable::StoreError::CircuitBreakerNotFound(_) => {
                ErrorResponse::new("Circuit breaker not found".to_string())
                    .into_response(StatusCode::NOT_FOUND)
            }
            _ => {
                tracing::error!(error = %e.with_causes(), "Failed to force close circuit breaker");
                ErrorResponse::new("Internal server error".to_string())
                    .into_response(StatusCode::INTERNAL_SERVER_ERROR)
            }
        })?;

    tracing::info!(key = %key, "Force closed circuit breaker");
    Ok(StatusCode::OK)
}

/// DELETE /v1/platform/durable/circuit-breakers/:key - Delete/reset a circuit breaker
#[utoipa::path(
    delete,
    path = "/v1/platform/durable/circuit-breakers/{key}",
    params(
        ("key" = String, Path, description = "Circuit breaker key")
    ),
    responses(
        (status = 200, description = "Circuit breaker deleted"),
        (status = 404, description = "Circuit breaker not found", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse)
    ),
    tag = "durable"
)]
pub async fn delete_circuit_breaker(
    _auth: PlatformUser,
    State(state): State<AppState>,
    Path(key): Path<String>,
) -> Result<StatusCode, (StatusCode, Json<ErrorResponse>)> {
    let store = state.get_store()?;
    store
        .delete_circuit_breaker(&key)
        .await
        .map_err(|e| match e {
            everruns_durable::StoreError::CircuitBreakerNotFound(_) => {
                ErrorResponse::new("Circuit breaker not found".to_string())
                    .into_response(StatusCode::NOT_FOUND)
            }
            _ => {
                tracing::error!(error = %e.with_causes(), "Failed to delete circuit breaker");
                ErrorResponse::new("Internal server error".to_string())
                    .into_response(StatusCode::INTERNAL_SERVER_ERROR)
            }
        })?;

    tracing::info!(key = %key, "Deleted circuit breaker");
    Ok(StatusCode::OK)
}

#[cfg(test)]
mod tests;
