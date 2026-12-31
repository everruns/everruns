use super::*;

// ============================================================================
// SSE Streaming
// ============================================================================

/// SSE snapshot data for global durable state
#[derive(Debug, Serialize)]
struct DurableSnapshot {
    health: HealthResponse,
    workers: Vec<WorkerResponse>,
    workflows: WorkflowsListResponse,
    tasks: TasksListResponse,
    dlq: DlqListResponse,
    circuit_breakers: CircuitBreakersListResponse,
    metrics_history: Vec<MetricsPoint>,
}

/// SSE snapshot data for a single workflow
#[derive(Debug, Serialize)]
struct WorkflowSnapshot {
    workflow: WorkflowResponse,
    events: Vec<WorkflowEventResponse>,
}

/// GET /v1/platform/durable/sse - Stream global durable state (SSE)
///
/// Establishes a Server-Sent Events (SSE) connection for real-time durable system monitoring.
///
/// ## Connection Lifecycle Events
///
/// - **connected**: Sent immediately when the stream is established.
/// - **snapshot**: Sent when system state changes (health, workers, workflows, tasks, DLQ, circuit breakers).
/// - **disconnecting**: Sent before the server closes the connection for graceful cycling.
///   Data: `{"reason":"connection_cycle","retry_ms":1000}`
///
/// ## Connection Cycling
///
/// Connections are automatically cycled every 10 minutes. Before closing, the server sends
/// a `disconnecting` event so clients can reconnect.
///
/// ## Retry Hints
///
/// Each SSE event includes a `retry:` field (in milliseconds) that hints reconnection timing:
/// - During active updates: 1000ms
/// - During idle periods: increases with backoff up to 20000ms
/// - After `disconnecting` event: 1000ms
#[utoipa::path(
    get,
    path = "/v1/platform/durable/sse",
    responses(
        (status = 200, description = "SSE event stream with 'connected', 'snapshot', and 'disconnecting' events", content_type = "text/event-stream"),
        (status = 503, description = "Durable store not available")
    ),
    tag = "durable"
)]
pub async fn stream_durable_sse(
    _auth: PlatformUser,
    State(state): State<AppState>,
) -> Result<Sse<impl Stream<Item = Result<SseEvent, Infallible>>>, StatusCode> {
    // Verify store is available
    let _ = state
        .get_store()
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;

    tracing::info!("Starting global durable SSE stream");

    // Use monitoring config (relaxed polling for dashboards)
    let config = SseStreamConfig::monitoring();
    let connection_start = Instant::now();

    // Stream state machine
    #[derive(Clone)]
    enum StreamPhase {
        SendConnected,
        Polling,
        SendDisconnecting,
        Closed,
    }

    #[derive(Clone)]
    struct StreamState {
        phase: StreamPhase,
        backoff_ms: u64,
        config: SseStreamConfig,
        connection_start: Instant,
        /// Jittered max connection duration (prevents thundering herd reconnections)
        max_duration: std::time::Duration,
        // Track last snapshot hash to detect changes
        last_hash: Option<u64>,
        // Reason for disconnection (used when phase is SendDisconnecting)
        disconnect_reason: DisconnectReason,
    }

    let initial_state = StreamState {
        phase: StreamPhase::SendConnected,
        backoff_ms: config.min_backoff_ms,
        max_duration: config.jittered_max_connection_duration(),
        config,
        connection_start,
        last_hash: None,
        disconnect_reason: DisconnectReason::ConnectionCycle,
    };

    let stream = stream::unfold((state, initial_state), |(state, stream_state)| async move {
        match stream_state.phase {
            StreamPhase::Closed => None,

            StreamPhase::SendDisconnecting => {
                tracing::info!(
                    duration_secs = stream_state.connection_start.elapsed().as_secs(),
                    reason = stream_state.disconnect_reason.as_str(),
                    "Durable SSE: sending disconnecting event"
                );
                let disconnecting_event = Ok(disconnecting_event(
                    stream_state.disconnect_reason,
                    &stream_state.config,
                ));

                let new_state = StreamState {
                    phase: StreamPhase::Closed,
                    ..stream_state
                };
                Some((stream::iter(vec![disconnecting_event]), (state, new_state)))
            }

            StreamPhase::SendConnected => {
                tracing::debug!("Durable SSE: sending connected event");
                let connected_event = Ok(SseEvent::default()
                    .event("connected")
                    .data(r#"{"status":"connected"}"#)
                    .retry(stream_state.config.retry_hint(stream_state.backoff_ms)));
                let new_state = StreamState {
                    phase: StreamPhase::Polling,
                    ..stream_state
                };
                Some((stream::iter(vec![connected_event]), (state, new_state)))
            }

            StreamPhase::Polling => {
                // Helper macro to handle errors with graceful disconnect
                macro_rules! fetch_or_disconnect {
                    ($result:expr, $msg:literal) => {
                        match $result {
                            Ok(v) => v,
                            Err(e) => {
                                tracing::error!(error = %e.with_causes(), $msg);
                                let new_state = StreamState {
                                    phase: StreamPhase::SendDisconnecting,
                                    disconnect_reason: DisconnectReason::Error,
                                    ..stream_state
                                };
                                return Some((stream::iter(vec![]), (state, new_state)));
                            }
                        }
                    };
                }

                // Check for connection cycling (uses jittered duration)
                if stream_state.connection_start.elapsed() > stream_state.max_duration {
                    let new_state = StreamState {
                        phase: StreamPhase::SendDisconnecting,
                        disconnect_reason: DisconnectReason::ConnectionCycle,
                        ..stream_state
                    };
                    return Some((stream::iter(vec![]), (state, new_state)));
                }

                // Fetch current state
                let store = match state.get_store() {
                    Ok(s) => s,
                    Err(_) => {
                        tracing::error!("Durable store not available");
                        let new_state = StreamState {
                            phase: StreamPhase::SendDisconnecting,
                            disconnect_reason: DisconnectReason::Error,
                            ..stream_state
                        };
                        return Some((stream::iter(vec![]), (state, new_state)));
                    }
                };

                // Fetch all data - disconnect gracefully on any error
                let health = HealthResponse::from(fetch_or_disconnect!(
                    store.get_system_health().await,
                    "Failed to fetch health"
                ));

                let workers: Vec<WorkerResponse> = fetch_or_disconnect!(
                    store.list_workers(WorkerFilter::default()).await,
                    "Failed to fetch workers"
                )
                .into_iter()
                .map(WorkerResponse::from)
                .collect();

                let workflows_data = fetch_or_disconnect!(
                    store
                        .list_workflows(
                            WorkflowFilter::default(),
                            Pagination {
                                offset: 0,
                                limit: 100,
                            },
                        )
                        .await,
                    "Failed to fetch workflows"
                );
                let workflows = WorkflowsListResponse {
                    total: workflows_data.len(),
                    data: workflows_data
                        .into_iter()
                        .map(WorkflowResponse::from)
                        .collect(),
                };

                let tasks_data = fetch_or_disconnect!(
                    store
                        .list_tasks(
                            TaskFilter::default(),
                            Pagination {
                                offset: 0,
                                limit: 100,
                            },
                        )
                        .await,
                    "Failed to fetch tasks"
                );
                let tasks = TasksListResponse {
                    total: tasks_data.len(),
                    data: tasks_data.into_iter().map(TaskResponse::from).collect(),
                };

                let dlq_data = fetch_or_disconnect!(
                    store
                        .list_dlq(
                            DlqFilter::default(),
                            Pagination {
                                offset: 0,
                                limit: 100,
                            },
                        )
                        .await,
                    "Failed to fetch DLQ"
                );
                let dlq = DlqListResponse {
                    total: dlq_data.len(),
                    data: dlq_data.into_iter().map(DlqEntryResponse::from).collect(),
                };

                let cb_data = fetch_or_disconnect!(
                    store.list_circuit_breakers().await,
                    "Failed to fetch circuit breakers"
                );
                let circuit_breakers = CircuitBreakersListResponse {
                    total: cb_data.len(),
                    data: cb_data
                        .into_iter()
                        .map(CircuitBreakerResponse::from)
                        .collect(),
                };

                // Fetch metrics history (always succeeds, no store needed)
                let metrics_history = state.metrics.get_points().await;

                let snapshot = DurableSnapshot {
                    health,
                    workers,
                    workflows,
                    tasks,
                    dlq,
                    circuit_breakers,
                    metrics_history,
                };

                // Simple hash based on key metrics to detect changes
                let current_hash = {
                    use std::hash::{Hash, Hasher};
                    let mut hasher = std::collections::hash_map::DefaultHasher::new();
                    snapshot.health.status.hash(&mut hasher);
                    snapshot.health.active_workers.hash(&mut hasher);
                    snapshot.health.running_workflows.hash(&mut hasher);
                    snapshot.health.pending_tasks.hash(&mut hasher);
                    snapshot.health.claimed_tasks.hash(&mut hasher);
                    snapshot.health.completed_tasks.hash(&mut hasher);
                    snapshot.health.completed_workflows.hash(&mut hasher);
                    snapshot.health.dlq_size.hash(&mut hasher);
                    snapshot.workers.len().hash(&mut hasher);
                    snapshot.workflows.total.hash(&mut hasher);
                    snapshot.tasks.total.hash(&mut hasher);
                    snapshot.dlq.total.hash(&mut hasher);
                    snapshot.circuit_breakers.total.hash(&mut hasher);
                    hasher.finish()
                };

                // Only send if changed or first snapshot
                let has_changes = stream_state.last_hash != Some(current_hash);

                if has_changes {
                    // Push a metrics point for extra granularity while dashboard is open
                    // Use DB-based cumulative counts (reliable even when workers go stale)
                    state
                        .metrics
                        .push(MetricsPoint {
                            timestamp: Utc::now(),
                            running_workflows: snapshot.health.running_workflows,
                            pending_workflows: snapshot.health.pending_workflows,
                            pending_tasks: snapshot.health.pending_tasks,
                            claimed_tasks: snapshot.health.claimed_tasks,
                            active_workers: snapshot.health.active_workers,
                            load_percentage: snapshot.health.load_percentage,
                            dlq_size: snapshot.health.dlq_size,
                            tasks_completed_total: snapshot.health.completed_tasks as u64,
                            tasks_failed_total: snapshot.health.failed_tasks as u64,
                            tasks_started_total: snapshot.health.started_tasks as u64,
                            workflows_completed_total: snapshot.health.completed_workflows as u64,
                            workflows_failed_total: snapshot.health.failed_workflows as u64,
                            workflows_started_total: snapshot.health.started_workflows as u64,
                        })
                        .await;

                    let json =
                        serde_json::to_string(&snapshot).unwrap_or_else(|_| "{}".to_string());
                    let new_backoff = stream_state.config.min_backoff_ms;
                    let event = Ok(SseEvent::default()
                        .event("snapshot")
                        .data(json)
                        .retry(stream_state.config.retry_hint(new_backoff)));

                    let new_state = StreamState {
                        phase: StreamPhase::Polling,
                        backoff_ms: new_backoff,
                        last_hash: Some(current_hash),
                        ..stream_state
                    };
                    Some((stream::iter(vec![event]), (state, new_state)))
                } else {
                    // No changes, wait with backoff
                    tokio::time::sleep(Duration::from_millis(stream_state.backoff_ms)).await;
                    let new_backoff = stream_state.config.next_backoff(stream_state.backoff_ms);
                    let new_state = StreamState {
                        backoff_ms: new_backoff,
                        ..stream_state
                    };
                    Some((stream::iter(vec![]), (state, new_state)))
                }
            }
        }
    })
    .flatten();

    let keep_alive = KeepAlive::new()
        .interval(config.heartbeat_interval())
        .text("heartbeat");
    Ok(Sse::new(super::super::sse::end_on_shutdown(stream, &config)).keep_alive(keep_alive))
}

/// GET /v1/platform/durable/workflows/:workflow_id/sse - Stream workflow state (SSE)
///
/// Establishes a Server-Sent Events (SSE) connection for real-time workflow monitoring.
///
/// ## Connection Lifecycle Events
///
/// - **connected**: Sent immediately when the stream is established.
/// - **snapshot**: Sent when workflow state or events change.
/// - **disconnecting**: Sent before the server closes the connection for graceful cycling.
///   Data: `{"reason":"connection_cycle","retry_ms":1000}`
///
/// ## Connection Cycling
///
/// Connections are automatically cycled every 10 minutes. Before closing, the server sends
/// a `disconnecting` event so clients can reconnect.
///
/// ## Retry Hints
///
/// Each SSE event includes a `retry:` field (in milliseconds) that hints reconnection timing.
#[utoipa::path(
    get,
    path = "/v1/platform/durable/workflows/{workflow_id}/sse",
    params(
        ("workflow_id" = Uuid, Path, description = "Workflow ID")
    ),
    responses(
        (status = 200, description = "SSE event stream with 'connected', 'snapshot', and 'disconnecting' events", content_type = "text/event-stream"),
        (status = 404, description = "Workflow not found"),
        (status = 503, description = "Durable store not available")
    ),
    tag = "durable"
)]
pub async fn stream_workflow_sse(
    _auth: PlatformUser,
    State(state): State<AppState>,
    Path(workflow_id): Path<Uuid>,
) -> Result<Sse<impl Stream<Item = Result<SseEvent, Infallible>>>, StatusCode> {
    // Verify store is available
    let store = state
        .get_store()
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;

    // EVE-455: direct id lookup; do not scan the first page of
    // `list_workflows`, which silently 404s for older workflows once a
    // deployment crosses the page limit.
    let workflow_exists = store
        .get_workflow_extended(workflow_id)
        .await
        .map_err(|e| {
            tracing::error!(workflow_id = %workflow_id, error = %e.with_causes(), "Failed to look up workflow");
            StatusCode::INTERNAL_SERVER_ERROR
        })?
        .is_some();
    if !workflow_exists {
        return Err(StatusCode::NOT_FOUND);
    }

    tracing::info!(workflow_id = %workflow_id, "Starting workflow SSE stream");

    // Use monitoring config
    let config = SseStreamConfig::monitoring();
    let connection_start = Instant::now();

    // Stream state machine
    #[derive(Clone)]
    enum StreamPhase {
        SendConnected,
        Polling,
        SendDisconnecting,
        Closed,
    }

    #[derive(Clone)]
    struct StreamState {
        phase: StreamPhase,
        workflow_id: Uuid,
        backoff_ms: u64,
        config: SseStreamConfig,
        connection_start: Instant,
        /// Jittered max connection duration (prevents thundering herd reconnections)
        max_duration: std::time::Duration,
        last_event_count: usize,
        last_status: Option<String>,
        disconnect_reason: DisconnectReason,
    }

    let initial_state = StreamState {
        phase: StreamPhase::SendConnected,
        workflow_id,
        backoff_ms: config.min_backoff_ms,
        max_duration: config.jittered_max_connection_duration(),
        config,
        connection_start,
        last_event_count: 0,
        last_status: None,
        disconnect_reason: DisconnectReason::ConnectionCycle,
    };

    let stream = stream::unfold((state, initial_state), |(state, stream_state)| async move {
        match stream_state.phase {
            StreamPhase::Closed => None,

            StreamPhase::SendDisconnecting => {
                tracing::info!(
                    workflow_id = %stream_state.workflow_id,
                    duration_secs = stream_state.connection_start.elapsed().as_secs(),
                    reason = stream_state.disconnect_reason.as_str(),
                    "Workflow SSE: sending disconnecting event"
                );
                let disconnect_data = format!(
                    r#"{{"reason":"{}","retry_ms":{}}}"#,
                    stream_state.disconnect_reason.as_str(),
                    stream_state.config.disconnect_retry_ms
                );
                let disconnecting_event = Ok(SseEvent::default()
                    .event("disconnecting")
                    .data(disconnect_data)
                    .retry(stream_state.config.disconnect_retry()));

                let new_state = StreamState {
                    phase: StreamPhase::Closed,
                    ..stream_state
                };
                Some((stream::iter(vec![disconnecting_event]), (state, new_state)))
            }

            StreamPhase::SendConnected => {
                tracing::debug!(workflow_id = %stream_state.workflow_id, "Workflow SSE: sending connected event");
                let connected_event = Ok(SseEvent::default()
                    .event("connected")
                    .data(r#"{"status":"connected"}"#)
                    .retry(stream_state.config.retry_hint(stream_state.backoff_ms)));
                let new_state = StreamState {
                    phase: StreamPhase::Polling,
                    ..stream_state
                };
                Some((stream::iter(vec![connected_event]), (state, new_state)))
            }

            StreamPhase::Polling => {
                // Helper macro to handle errors with graceful disconnect
                macro_rules! fetch_or_disconnect {
                    ($result:expr, $msg:literal) => {
                        match $result {
                            Ok(v) => v,
                            Err(e) => {
                                tracing::error!(error = %e.with_causes(), $msg);
                                let new_state = StreamState {
                                    phase: StreamPhase::SendDisconnecting,
                                    disconnect_reason: DisconnectReason::Error,
                                    ..stream_state
                                };
                                return Some((stream::iter(vec![]), (state, new_state)));
                            }
                        }
                    };
                }

                // Check for connection cycling (uses jittered duration)
                if stream_state.connection_start.elapsed() > stream_state.max_duration {
                    let new_state = StreamState {
                        phase: StreamPhase::SendDisconnecting,
                        disconnect_reason: DisconnectReason::ConnectionCycle,
                        ..stream_state
                    };
                    return Some((stream::iter(vec![]), (state, new_state)));
                }

                let store = match state.get_store() {
                    Ok(s) => s,
                    Err(_) => {
                        tracing::error!("Durable store not available");
                        let new_state = StreamState {
                            phase: StreamPhase::SendDisconnecting,
                            disconnect_reason: DisconnectReason::Error,
                            ..stream_state
                        };
                        return Some((stream::iter(vec![]), (state, new_state)));
                    }
                };

                // EVE-455: direct id lookup so the SSE stream keeps working
                // for workflows that fall off the first 1000-row page.
                let workflow_lookup = fetch_or_disconnect!(
                    store.get_workflow_extended(stream_state.workflow_id).await,
                    "Failed to fetch workflow"
                );

                let workflow = match workflow_lookup {
                    Some(w) => WorkflowResponse::from(w),
                    None => {
                        // Workflow deleted, send graceful disconnect
                        tracing::info!(workflow_id = %stream_state.workflow_id, "Workflow deleted, closing SSE stream");
                        let new_state = StreamState {
                            phase: StreamPhase::SendDisconnecting,
                            disconnect_reason: DisconnectReason::Error,
                            ..stream_state
                        };
                        return Some((stream::iter(vec![]), (state, new_state)));
                    }
                };

                // Detect changes using COUNT(*) — avoids materializing all events
                let event_count = fetch_or_disconnect!(
                    store.count_workflow_events(stream_state.workflow_id).await,
                    "Failed to count workflow events"
                ) as usize;
                let status_changed = stream_state.last_status.as_ref() != Some(&workflow.status);
                let events_changed = event_count != stream_state.last_event_count;
                let has_changes = status_changed || events_changed;

                if has_changes {
                    // Only fetch full events when changes detected
                    let events: Vec<WorkflowEventResponse> = fetch_or_disconnect!(
                        store.get_workflow_events(stream_state.workflow_id).await,
                        "Failed to fetch workflow events"
                    )
                    .into_iter()
                    .map(WorkflowEventResponse::from)
                    .collect();

                    let new_status = workflow.status.clone();
                    let new_backoff = stream_state.config.min_backoff_ms;
                    let snapshot = WorkflowSnapshot { workflow, events };
                    let json = serde_json::to_string(&snapshot).unwrap_or_else(|_| "{}".to_string());
                    let event = Ok(SseEvent::default()
                        .event("snapshot")
                        .data(json)
                        .retry(stream_state.config.retry_hint(new_backoff)));

                    let new_state = StreamState {
                        phase: StreamPhase::Polling,
                        backoff_ms: new_backoff,
                        last_event_count: event_count,
                        last_status: Some(new_status),
                        ..stream_state
                    };
                    Some((stream::iter(vec![event]), (state, new_state)))
                } else {
                    // No changes, wait with backoff
                    tokio::time::sleep(Duration::from_millis(stream_state.backoff_ms)).await;
                    let new_backoff = stream_state.config.next_backoff(stream_state.backoff_ms);
                    let new_state = StreamState {
                        backoff_ms: new_backoff,
                        ..stream_state
                    };
                    Some((stream::iter(vec![]), (state, new_state)))
                }
            }
        }
    })
    .flatten();

    let keep_alive = KeepAlive::new()
        .interval(config.heartbeat_interval())
        .text("heartbeat");
    Ok(Sse::new(super::super::sse::end_on_shutdown(stream, &config)).keep_alive(keep_alive))
}

pub(super) fn disconnecting_event(reason: DisconnectReason, config: &SseStreamConfig) -> SseEvent {
    let data = format!(
        r#"{{"reason":"{}","retry_ms":{}}}"#,
        reason.as_str(),
        config.disconnect_retry_ms
    );
    SseEvent::default()
        .event("disconnecting")
        .data(data)
        .retry(config.disconnect_retry())
}
