// Event streaming HTTP routes (SSE)
// Events are notifications streamed to clients, NOT primary data storage
// Routes use ResolvedOrg: org derived from auth context (API key or cookie)

use crate::auth::{AuthState, ResolvedOrg};
use crate::domains::common::{Command, Ctx};
pub use crate::domains::events::types::EventsQuery;
use crate::domains::events::types::validate_event_type_list;
use crate::domains::events::{EventsSummaryCmd, EventsSummaryResult, ListEvents};
use crate::storage::StorageBackend;
use axum::{
    Json, Router,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{
        IntoResponse, Response,
        sse::{Event as SseEvent, KeepAlive, Sse},
    },
    routing::get,
};
use everruns_contracts::error_causes::WithCauses as _;
// Use axum_extra::extract::Query (backed by serde_html_form) instead of axum's
// built-in Query (backed by serde_urlencoded) because serde_urlencoded does not
// support deserializing repeated query keys (?exclude=a&exclude=b) into Vec<String>.
use axum_extra::extract::Query;
use everruns_contracts::typed_id::{EventId, SessionId};
use everruns_core::{Caller, Event, EventListener};
use serde::Deserialize;

use super::command_http::CommandRouterExt;
use super::common::{ErrorResponse, ListResponse, impl_auth_state};
use super::sse::{DisconnectReason, SseConnectionTracker, SseStreamConfig};
use crate::services::EventService;

use futures::{
    StreamExt,
    stream::{self, Stream},
};
use std::{convert::Infallible, sync::Arc, time::Duration};
use tokio::time::Instant;
use uuid::Uuid;

use crate::domains::sessions::SessionService;
use utoipa::{IntoParams, ToSchema};

/// Query parameters accepted by the JSON `/events` endpoint.
///
/// Includes the SSE filter set plus pagination and the debug-only filters used
/// by the events_summary tool and ad-hoc debugging.
#[derive(Debug, Default, Deserialize, ToSchema, IntoParams)]
pub struct ListEventsQuery {
    /// Filter events with ID greater than this event ID (prefixed format: event_{32-hex})
    pub since_id: Option<EventId>,
    /// Positive type filter (repeat key). Empty = all types.
    #[serde(default)]
    #[param(style = Form, explode = true)]
    pub types: Vec<String>,
    /// Event types to exclude (repeat key); applied after `types`.
    #[serde(default)]
    #[param(style = Form, explode = true)]
    pub exclude: Vec<String>,
    /// Max events to return (backward pagination). When set, returns the last N events
    /// (or last N before `before_sequence`). Results are ordered oldest→newest.
    #[param(minimum = 1, maximum = 1000)]
    pub limit: Option<i32>,
    /// Cursor for backward pagination: only return events with sequence < this value.
    pub before_sequence: Option<i32>,

    // -------- Debugging extensions --------
    /// Forward cursor: only return events with sequence > this value.
    pub after_sequence: Option<i32>,
    /// Anchor event id: returns up to `window` events on each side (default 50, max 500).
    /// Mutually exclusive with `since_id`, `after_sequence`, and `before_sequence` — 400 if combined.
    pub around: Option<EventId>,
    /// Window size for `around` (events on each side). Defaults to 50, max 500.
    pub window: Option<i32>,
    /// Lower bound on `created_at` (RFC 3339, e.g. `2025-05-07T00:00:00Z`).
    pub from_ts: Option<chrono::DateTime<chrono::Utc>>,
    /// Upper bound on `created_at`.
    pub to_ts: Option<chrono::DateTime<chrono::Utc>>,
    /// Filter by `context.turn_id` (prefixed id, e.g. `turn_...`).
    pub turn_id: Option<String>,
    /// Filter by `context.exec_id` (prefixed id, e.g. `exec_...`).
    pub exec_id: Option<String>,
    /// Filter by `context.trace_id`.
    pub trace_id: Option<String>,
    /// Tag any-match against `events.tags` (repeat key for multiple values).
    #[serde(default)]
    #[param(style = Form, explode = true)]
    pub tags: Vec<String>,
    /// Filter by `data.tool_name` — useful for narrowing `tool.*` events.
    pub tool_name: Option<String>,
    /// Full-text search (Postgres tsvector; substring fallback for in-memory mode).
    pub q: Option<String>,
    /// When true, return newest first; default oldest first.
    #[serde(default)]
    pub order_desc: bool,
}

impl ListEventsQuery {
    fn validate(&self) -> Result<(), (StatusCode, Json<ErrorResponse>)> {
        validate_event_type_list(&self.types, "types")?;
        validate_event_type_list(&self.exclude, "exclude")?;
        Ok(())
    }
}

/// Whether a live event delivered to this SSE stream should actually be sent
/// to the client.
///
/// `InMemoryEventDelivery` partitions its broadcast channels by a hash of the
/// session id, not one channel per session, so a subscriber for session A can
/// be handed an event for session B when the two share a partition (see
/// `event_delivery::InMemoryEventDelivery`). This is the layer that enforces
/// session isolation despite that: a mismatched `session_id` is rejected
/// before the (independent) event-type filter is even considered.
fn event_passes_stream_filter(
    event: &Event,
    session_id: Uuid,
    filter_types: &[String],
    exclude_types: &[String],
) -> bool {
    if event.session_id.uuid() != session_id {
        return false;
    }
    if !filter_types.is_empty() && !filter_types.iter().any(|t| t == event.event_type.as_str()) {
        return false;
    }
    if exclude_types.iter().any(|t| t == event.event_type.as_str()) {
        return false;
    }
    true
}

// ============================================
// App State and Routes
// ============================================

/// App state for events routes
#[derive(Clone)]
pub struct AppState {
    pub db: Arc<StorageBackend>,
    pub session_service: Arc<SessionService>,
    pub event_service: Arc<EventService>,
    pub sse_tracker: Arc<SseConnectionTracker>,
    pub auth: AuthState,
}

impl AppState {
    /// Create app state with event listeners for observability
    pub fn with_listeners(
        db: Arc<StorageBackend>,
        listeners: Vec<Arc<dyn EventListener>>,
        auth: AuthState,
        sse_tracker: Arc<SseConnectionTracker>,
        event_delivery: crate::live_updates::event_delivery::EventDelivery,
    ) -> Self {
        Self {
            db: db.clone(),
            session_service: Arc::new(SessionService::new(db.clone())),
            event_service: Arc::new(EventService::with_listeners(db, event_delivery, listeners)),
            sse_tracker,
            auth,
        }
    }

    fn ctx(&self, org: &ResolvedOrg) -> Ctx {
        Ctx::minimal(
            Caller::from(org),
            self.db.clone(),
            None,
            self.auth.permission_resolver.clone(),
        )
        .with_session_service(self.session_service.clone())
        .with_event_service(self.event_service.clone())
    }
}

impl_auth_state!(AppState);
crate::api::dispatch::impl_dispatchable!(AppState);

/// Create event routes (nested under sessions)
pub fn routes(state: AppState) -> Router {
    Router::new()
        .route("/v1/platform/sessions/{session_id}/sse", get(stream_sse))
        .route(
            "/v1/platform/sessions/{session_id}/events",
            get(list_events),
        )
        .route(
            "/v1/platform/sessions/{session_id}/events/summary",
            get(events_summary),
        )
        .command::<crate::domains::events::GetSessionWork>()
        .with_state(state)
}

// ============================================
// HTTP Handlers
// ============================================

/// GET /v1/platform/sessions/{session_id}/sse - Stream events (SSE notifications)
///
/// Establishes a Server-Sent Events (SSE) connection for real-time event streaming.
///
/// ## Connection Lifecycle Events
///
/// - **connected**: Sent immediately when the stream is established.
///   Data: `{"status":"connected"}`
///
/// - **disconnecting**: Sent before the server closes the connection for graceful cycling.
///   Data: `{"reason":"connection_cycle","retry_ms":100}`
///   Clients should reconnect immediately using the `since_id` of the last received event.
///
/// ## Connection Cycling
///
/// Connections are automatically cycled every 5 minutes to prevent stale connections
/// through proxies and load balancers. Before closing, the server sends a `disconnecting`
/// event so clients can reconnect without missing events.
///
/// ## Retry Hints
///
/// Each SSE event includes a `retry:` field (in milliseconds) that hints how long
/// clients should wait before reconnecting if the connection is lost:
/// - During active streaming: 100ms (fast reconnect)
/// - During idle periods: increases with backoff up to 500ms
/// - After `disconnecting` event: 100ms (immediate reconnect)
///
/// ## Resuming Streams
///
/// Use the `since_id` query parameter to resume from a specific event. The server
/// resolves the event ID to its sequence number and returns all subsequent events
/// ordered by sequence, ensuring reliable ordering even under concurrent writes.
///
/// ## Event Type Filtering
///
/// Use `types` for positive filtering (only return these types) and `exclude` for
/// negative filtering (remove these types). When both are provided, `types` narrows
/// first, then `exclude` removes from that set. Both accept only known event types
/// (max 25 per parameter). Unknown types return 400.
#[utoipa::path(
    get,
    path = "/v1/platform/sessions/{session_id}/sse",
    params(
        ("session_id" = String, Path, description = "Session ID (prefixed, e.g., sess_...)"),
        EventsQuery
    ),
    responses(
        (
            status = 200,
            description = "Server-Sent Events stream. Each SSE message has the wire \
                shape `event: <type>\\nid: <event_id>\\ndata: <json>\\n\\n`, where \
                `<type>` is one of the event types in the `EventData` catalog \
                (`turn.started`, `tool.completed`, `reason.thinking.delta`, …), \
                `<event_id>` is the event cursor (`event_{32-hex}` format, \
                usable as `since_id` on reconnect), and `<json>` is the body \
                schema below — a serialized `Event` whose `data` field carries \
                the event-type-specific payload defined in `EventData`. Lifecycle \
                framing events (`connected`, `disconnecting`) use the same SSE \
                shape but carry a minimal JSON object in `data` rather than a \
                full `Event`.",
            body = Event,
            content_type = "text/event-stream",
        ),
        (status = 400, description = "Invalid session ID"),
        (status = 404, description = "Session not found"),
        (status = 500, description = "Internal server error")
    ),
    tag = "events"
)]
pub async fn stream_sse(
    org: ResolvedOrg,
    State(state): State<AppState>,
    Path(session_id): Path<String>,
    Query(query): Query<EventsQuery>,
) -> Result<Sse<impl Stream<Item = Result<SseEvent, Infallible>>>, (StatusCode, Json<ErrorResponse>)>
{
    query.validate()?;

    let session_id: SessionId = session_id.parse().map_err(|e| {
        ErrorResponse::new(format!("Invalid session ID: {}", e))
            .into_response(StatusCode::BAD_REQUEST)
    })?;

    // Verify session exists
    let _session = state
        .session_service
        .get(&Caller::from(&org), session_id.uuid(), None)
        .await
        .map_err(|e| {
            tracing::error!(error = %e.with_causes(), "Failed to get session");
            ErrorResponse::new("Internal server error".to_string())
                .into_response(StatusCode::INTERNAL_SERVER_ERROR)
        })?
        .ok_or_else(|| {
            ErrorResponse::new("Session not found".to_string()).into_response(StatusCode::NOT_FOUND)
        })?;

    let session_id = session_id.uuid();

    // Enforce SSE connection limits (EVE-8 / TM-DOS-003)
    let sse_guard = state
        .sse_tracker
        .try_acquire(org.org_id, session_id)
        .map_err(|rejection| {
            let message = rejection.report("session_events", org.org_id, &session_id);
            ErrorResponse::new(message).into_response(StatusCode::TOO_MANY_REQUESTS)
        })?;

    tracing::info!(session_id = %session_id, since_id = ?query.since_id, types = ?query.types, exclude = ?query.exclude, "Starting event stream");

    Ok(session_event_sse(SessionEventStream {
        event_service: state.event_service.clone(),
        session_id,
        since_id: query.since_id.map(|id| id.uuid()),
        after_sequence: query.after_sequence,
        filter_types: query.types,
        exclude_types: query.exclude,
        guard: sse_guard,
        render: Arc::new(canonical_sse),
    })
    .await)
}

/// Convert an event to SSE as `/v1` publishes it.
///
/// Only set SSE `id:` for durable events (those with a PG sequence), so that
/// reconnect cursors (`since_id`) always refer to an event that exists in PostgreSQL.
/// Ephemeral events (no sequence) get no `id:` field — the client's last-event-id
/// stays pointing to the most recent durable event.
fn canonical_sse(event: &Event, retry: Duration) -> Option<SseEvent> {
    // The list path and every SSE delivery (live or replayed) share the
    // metadata/replay projection. Deltas without metadata need no clone.
    let json = if event.metadata.is_some() || event.data.needs_public_projection() {
        serde_json::to_string(&event.clone().into_public())
    } else {
        serde_json::to_string(event)
    }
    .unwrap_or_else(|_| "{}".to_string());
    Some(sse_frame(event, json, retry))
}

/// One SSE frame for `event` carrying `json`, with `id:` on durable events.
pub(crate) fn sse_frame(event: &Event, json: String, retry: Duration) -> SseEvent {
    let mut sse = SseEvent::default()
        .event(&event.event_type)
        .data(json)
        .retry(retry);
    if event.sequence.is_some() {
        sse = sse.id(event.id.to_string());
    }
    sse
}

/// Renders one event for the wire, or `None` to leave it out. The cursor still
/// advances past a left-out event.
pub(crate) type SseRender = Arc<dyn Fn(&Event, Duration) -> Option<SseEvent> + Send + Sync>;

/// One session's live event stream: what to follow and how to render it.
pub(crate) struct SessionEventStream {
    pub event_service: Arc<EventService>,
    pub session_id: Uuid,
    /// Reconnect cursor: replay durable events after this one first.
    pub since_id: Option<Uuid>,
    /// Cursor for a client that holds no events yet.
    pub after_sequence: Option<i32>,
    pub filter_types: Vec<String>,
    pub exclude_types: Vec<String>,
    /// Connection slot, held until the client goes away.
    pub guard: super::sse::SseConnectionGuard,
    pub render: SseRender,
}

/// The session SSE stream every surface shares: `connected`, a one-time
/// replay from the cursor, live delivery (or PG polling when no subscription
/// is available), connection cycling with `disconnecting`, and a heartbeat.
/// How long a push stream waits, while a turn it has seen start is still open,
/// before it reads PG for durable events push did not deliver.
const PUSH_QUIET_CATCH_UP: Duration = Duration::from_secs(5);

/// The last durable event a push stream sent, so a catch-up read and a late
/// push never send one twice.
///
/// Decision: push can drop an event. In the EKS load test of 2026-10-26 a
/// few turns ended in the log while their open streams never got
/// `session.idled`, so the chat looked stuck until the connection cycled.
/// A stream that has seen a turn start and not end reads PG after
/// `PUSH_QUIET_CATCH_UP` without an event. Idle sessions never read, so
/// open but quiet tabs cost nothing.
#[derive(Clone, Copy, Debug, Default)]
struct PushCursor {
    delivered: Option<i32>,
    turn_open: bool,
}

impl PushCursor {
    /// Whether `event` is a durable event past the next one this stream
    /// expects, so push dropped or reordered something before it. Live
    /// delivery is plain NATS publish/subscribe, which drops messages for a
    /// subscriber that falls behind; the stream then reads the gap from PG
    /// before sending `event`. A sequence a conflicting insert used up leaves
    /// a real gap too, which costs one read.
    fn skips(&self, event: &Event) -> bool {
        matches!(
            (self.delivered, event.sequence),
            (Some(delivered), Some(sequence)) if sequence > delivered + 1
        )
    }

    /// Record a durable event; false when it was already sent. Ephemeral
    /// events (no sequence) always pass.
    fn advance(&mut self, event: &Event) -> bool {
        let Some(sequence) = event.sequence else {
            return true;
        };
        if self
            .delivered
            .is_some_and(|delivered| sequence <= delivered)
        {
            return false;
        }
        self.delivered = Some(sequence);
        self.turn_open = event.event_type != everruns_core::SESSION_IDLED;
        true
    }
}

/// Read the durable events after the cursor that push did not deliver, and
/// render the ones this stream has not sent.
async fn catch_up_from_pg(
    event_service: &EventService,
    session_id: Uuid,
    push: &mut PushCursor,
    filter_types: &[String],
    exclude_types: &[String],
    render: &SseRender,
    retry: Duration,
) -> Vec<Result<SseEvent, Infallible>> {
    // Page by page (bounded by rows and stored bytes); only rendered frames
    // are kept, never a whole raw history.
    let mut frames = Vec::new();
    let mut cursor = push.delivered;
    let mut count = 0;
    loop {
        let (missed, next, more) = match event_service
            .forward_page(session_id, cursor, None, &[], &[])
            .await
        {
            Ok(page) => page,
            Err(e) => {
                tracing::warn!(session_id = %session_id, error = %e.with_causes(), "SSE: catch-up read failed");
                break;
            }
        };
        count += missed.len();
        for event in &missed {
            if push.advance(event)
                && event_passes_stream_filter(event, session_id, filter_types, exclude_types)
                && let Some(frame) = render(event, retry)
            {
                frames.push(Ok(frame));
            }
        }
        if !more || next.is_none() {
            break;
        }
        cursor = next;
    }
    if count > 0 {
        tracing::info!(session_id = %session_id, count, "SSE: caught up durable events push did not deliver");
    }
    frames
}

pub(crate) async fn session_event_sse(
    params: SessionEventStream,
) -> Sse<impl Stream<Item = Result<SseEvent, Infallible>>> {
    let SessionEventStream {
        event_service,
        session_id,
        since_id: initial_since_id,
        after_sequence: initial_after_sequence,
        filter_types,
        exclude_types,
        guard: sse_guard,
        render,
    } = params;

    // A client that holds no events sends `after_sequence=0` instead of a
    // `since_id`; without it the stream would start live and silently drop
    // everything written before the subscription (EVE: first message of a fresh
    // chat landed nowhere in the transcript).

    // Use realtime config for session events (fast updates for interactive UX)
    let config = SseStreamConfig::realtime();
    let connection_start = Instant::now();
    let max_duration = config.jittered_max_connection_duration();

    // Subscribe to EventDelivery for real-time push (both ephemeral and durable events).
    // Falls back to PG polling if subscription fails.
    let subscription = event_service
        .event_delivery()
        .subscribe(session_id)
        .await
        .ok();

    // If we have a subscription, use push-based delivery; otherwise poll PG.
    let use_push = subscription.is_some();

    // Shared subscription wrapped in Arc<Mutex> for use inside the stream
    let subscription = Arc::new(tokio::sync::Mutex::new(subscription));

    // Stream state machine
    #[derive(Clone)]
    enum StreamPhase {
        /// Initial phase - send connected event, then replay missed durable events
        SendConnected,
        /// Replay missed durable events from PG (one-time, only on reconnection)
        ReplayFromPg,
        /// Normal operation - receive from EventDelivery subscription
        Streaming,
        /// Fallback: poll PG (when EventDelivery subscription unavailable)
        PollingFallback,
        /// Send disconnecting event then close
        SendDisconnecting,
        /// Stream has ended
        Closed,
    }

    #[derive(Clone)]
    struct StreamState {
        phase: StreamPhase,
        last_id: Option<Uuid>,
        /// Forward sequence cursor for the one-time PG replay. Only set when the
        /// client has no `since_id` (empty snapshot); cleared once replayed.
        last_sequence: Option<i32>,
        backoff_ms: u64,
        config: SseStreamConfig,
        filter_types: Vec<String>,
        exclude_types: Vec<String>,
        connection_start: Instant,
        max_duration: Duration,
        push: PushCursor,
    }

    let initial_state = StreamState {
        phase: StreamPhase::SendConnected,
        last_id: initial_since_id,
        last_sequence: initial_after_sequence,
        backoff_ms: config.min_backoff_ms,
        max_duration,
        config,
        filter_types,
        exclude_types,
        connection_start,
        push: PushCursor::default(),
    };

    // SSE stream: push-based via EventDelivery subscription with PG catch-up on reconnect.
    //
    // Flow:
    // 1. Send "connected" event
    // 2. If since_id provided: replay missed durable events from PG (one-time query)
    // 3. Subscribe to EventDelivery for real-time push (ephemeral + durable)
    // 4. Connection cycling after max_duration
    //
    // Fallback: if EventDelivery subscription fails, use legacy PG polling loop.
    let stream = stream::unfold(initial_state, move |state| {
        let event_service = event_service.clone();
        let subscription = subscription.clone();
        let render = render.clone();
        async move {
            match state.phase {
                StreamPhase::Closed => None,

                StreamPhase::SendDisconnecting => {
                    tracing::info!(
                        session_id = %session_id,
                        duration_secs = state.connection_start.elapsed().as_secs(),
                        "SSE: connection cycling, sending disconnecting event"
                    );
                    let disconnect_data = format!(
                        r#"{{"reason":"{}","retry_ms":{}}}"#,
                        DisconnectReason::ConnectionCycle.as_str(),
                        state.config.disconnect_retry_ms
                    );
                    let disconnecting_event = Ok(SseEvent::default()
                        .event("disconnecting")
                        .data(disconnect_data)
                        .retry(state.config.disconnect_retry()));

                    let new_state = StreamState {
                        phase: StreamPhase::Closed,
                        ..state
                    };
                    Some((stream::iter(vec![disconnecting_event]), new_state))
                }

                StreamPhase::SendConnected => {
                    tracing::debug!(session_id = %session_id, "SSE: sending connected event");
                    let connected_event = Ok(SseEvent::default()
                        .event("connected")
                        .data(r#"{"status":"connected"}"#)
                        .retry(state.config.retry_hint(state.backoff_ms)));

                    // If the client gave a cursor (reconnect `since_id`, or
                    // `after_sequence` from an empty snapshot), replay from PG
                    // first. Otherwise go straight to streaming.
                    let next_phase = if state.last_id.is_some() || state.last_sequence.is_some() {
                        StreamPhase::ReplayFromPg
                    } else if use_push {
                        StreamPhase::Streaming
                    } else {
                        StreamPhase::PollingFallback
                    };

                    let new_state = StreamState {
                        phase: next_phase,
                        ..state
                    };
                    Some((stream::iter(vec![connected_event]), new_state))
                }

                StreamPhase::ReplayFromPg => {
                    // One-time PG query to catch up on missed durable events.
                    // Ephemeral events (deltas) that were missed during disconnection
                    // are gone — the completed event has the full content.
                    tracing::debug!(session_id = %session_id, last_id = ?state.last_id, after_sequence = ?state.last_sequence, "SSE: replaying missed durable events from PG");
                    // One bounded page per step; the phase repeats while more
                    // follow, so a large session is never read whole.
                    match event_service.forward_page(session_id, state.last_sequence, state.last_id, &state.filter_types, &state.exclude_types).await {
                        Ok((events, next_sequence, more)) => {
                            let mut push = state.push;
                            for event in &events {
                                push.advance(event);
                            }
                            let new_last_id = events.last().map(|e| e.id.uuid()).or(state.last_id);
                            let retry_duration = state.config.retry_hint(state.config.min_backoff_ms);
                            let sse_events: Vec<Result<SseEvent, Infallible>> = events
                                .iter()
                                .filter_map(|event| render(event, retry_duration))
                                .map(Ok)
                                .collect();

                            if !sse_events.is_empty() {
                                tracing::debug!(
                                    session_id = %session_id,
                                    count = sse_events.len(),
                                    "SSE: replayed durable events from PG"
                                );
                            }

                            let next_phase = if more && next_sequence.is_some() {
                                StreamPhase::ReplayFromPg
                            } else if use_push {
                                StreamPhase::Streaming
                            } else {
                                StreamPhase::PollingFallback
                            };

                            let new_state = StreamState {
                                phase: next_phase,
                                // While paging, continue from the stored
                                // sequence (it also covers rows the public
                                // projection drops); afterwards keep the id
                                // cursor, and the sequence one only while no
                                // event id is known yet, so the polling
                                // fallback still filters instead of re-listing
                                // the whole session on every poll.
                                last_id: if more && next_sequence.is_some() { None } else { new_last_id },
                                last_sequence: if more && next_sequence.is_some() {
                                    next_sequence
                                } else if new_last_id.is_some() {
                                    None
                                } else {
                                    state.last_sequence
                                },
                                backoff_ms: state.config.min_backoff_ms,
                                push,
                                ..state
                            };
                            Some((stream::iter(sse_events), new_state))
                        }
                        Err(e) => {
                            tracing::error!(error = %e.with_causes(), "Failed to replay events from PG");
                            None
                        }
                    }
                }

                StreamPhase::Streaming => {
                    // Push-based: wait for events from EventDelivery subscription,
                    // reading PG only to catch up a quiet open turn (`PushCursor`).
                    // Connection cycling still applies.
                    if state.connection_start.elapsed() > state.max_duration {
                        return Some((stream::iter(vec![]), StreamState {
                            phase: StreamPhase::SendDisconnecting,
                            ..state
                        }));
                    }

                    enum Woke {
                        Pushed(Option<Box<Event>>),
                        Quiet,
                        Cycle,
                    }
                    let mut sub = subscription.lock().await;
                    let recv_future = async {
                        if let Some(ref mut s) = *sub {
                            s.recv().await
                        } else {
                            // Subscription gone — should not happen in Streaming phase
                            None
                        }
                    };
                    let quiet = async {
                        if state.push.turn_open {
                            tokio::time::sleep(PUSH_QUIET_CATCH_UP).await
                        } else {
                            std::future::pending().await
                        }
                    };

                    // Wait for event, a quiet open turn, or connection cycle timeout
                    let cycle_remaining = state.max_duration.saturating_sub(state.connection_start.elapsed());
                    let woke = tokio::select! {
                        event = recv_future => Woke::Pushed(event.map(Box::new)),
                        _ = quiet => Woke::Quiet,
                        _ = tokio::time::sleep(cycle_remaining) => Woke::Cycle,
                    };
                    drop(sub);
                    let retry_duration = state.config.retry_hint(state.config.min_backoff_ms);
                    let mut state = state;
                    match woke {
                        Woke::Pushed(Some(event)) => {
                            let ours = event.session_id.uuid() == session_id;
                            // Push skipped an event: send the gap from PG first.
                            let mut sse_events = if ours && state.push.skips(&event) {
                                catch_up_from_pg(&event_service, session_id, &mut state.push, &state.filter_types, &state.exclude_types, &render, retry_duration).await
                            } else {
                                Vec::new()
                            };
                            // Wrong session (partition collision), already sent by a
                            // catch-up read, or filtered out: skip.
                            let send = ours
                                && state.push.advance(&event)
                                && event_passes_stream_filter(&event, session_id, &state.filter_types, &state.exclude_types);
                            if send {
                                sse_events.extend(render(&event, retry_duration).map(Ok));
                            }
                            Some((stream::iter(sse_events), state))
                        }
                        Woke::Pushed(None) => {
                            // A recovered startup backend retires polling subscriptions.
                            // Tell clients to reconnect and replay their durable cursor.
                            tracing::debug!(session_id = %session_id, "SSE: EventDelivery subscription closed; cycling");
                            Some((stream::iter(vec![]), StreamState {
                                phase: StreamPhase::SendDisconnecting,
                                ..state
                            }))
                        }
                        Woke::Quiet => {
                            let sse_events = catch_up_from_pg(&event_service, session_id, &mut state.push, &state.filter_types, &state.exclude_types, &render, retry_duration).await;
                            Some((stream::iter(sse_events), state))
                        }
                        Woke::Cycle => Some((stream::iter(vec![]), StreamState {
                            phase: StreamPhase::SendDisconnecting,
                            ..state
                        })),
                    }
                }

                StreamPhase::PollingFallback => {
                    // Legacy PG polling loop (used when EventDelivery subscription unavailable).
                    // Same behavior as the pre-EventDelivery implementation.
                    if state.connection_start.elapsed() > state.max_duration {
                        return Some((stream::iter(vec![]), StreamState {
                            phase: StreamPhase::SendDisconnecting,
                            ..state
                        }));
                    }

                    match event_service.forward_page(session_id, state.last_sequence, state.last_id, &state.filter_types, &state.exclude_types).await.map(|(events, _, _)| events) {
                        Ok(events) if !events.is_empty() => {
                            let new_last_id = Some(events.last().unwrap().id.uuid());
                            let retry_duration = state.config.retry_hint(state.config.min_backoff_ms);
                            let sse_events: Vec<Result<SseEvent, Infallible>> = events
                                .iter()
                                .filter_map(|event| render(event, retry_duration))
                                .map(Ok)
                                .collect();

                            Some((stream::iter(sse_events), StreamState {
                                phase: StreamPhase::PollingFallback,
                                last_id: new_last_id,
                                last_sequence: None,
                                backoff_ms: state.config.min_backoff_ms,
                                ..state
                            }))
                        }
                        Ok(_) => {
                            tokio::time::sleep(Duration::from_millis(state.backoff_ms)).await;
                            Some((stream::iter(vec![]), StreamState {
                                backoff_ms: state.config.next_backoff(state.backoff_ms),
                                ..state
                            }))
                        }
                        Err(e) => {
                            tracing::error!(error = %e.with_causes(), "Failed to fetch events");
                            None
                        }
                    }
                }
            }
        }
    })
    .flatten();

    // Wrap stream to hold the SSE connection guard alive for the stream's lifetime.
    // When the client disconnects and the stream is dropped, the guard releases the slot.
    let guarded_stream = GuardedStream {
        inner: Box::pin(stream),
        _guard: sse_guard,
    };

    let keep_alive = KeepAlive::new()
        .interval(config.heartbeat_interval())
        .text("heartbeat");
    Sse::new(super::sse::end_on_shutdown(guarded_stream, &config)).keep_alive(keep_alive)
}

/// Stream wrapper that holds an SSE connection guard until the stream is dropped.
struct GuardedStream<S> {
    inner: std::pin::Pin<Box<S>>,
    _guard: super::sse::SseConnectionGuard,
}

impl<S: Stream> Stream for GuardedStream<S> {
    type Item = S::Item;

    fn poll_next(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Self::Item>> {
        self.inner.as_mut().poll_next(cx)
    }
}

// ============================================
// List Events (JSON response for polling)
// ============================================

/// GET /v1/platform/sessions/{session_id}/events - List events (JSON)
///
/// Returns events for a session as a JSON array. Supports filtering by event type
/// via `types` (positive: only these types) and `exclude` (negative: remove these types).
/// When both are provided, `types` narrows first, then `exclude` removes from that set.
/// Both accept only known event types (max 25 per parameter). Unknown types return 400.
///
/// ## Pagination
///
/// Supports backward pagination via `limit` and `before_sequence`:
/// - `limit=200` returns the last 200 events (oldest→newest)
/// - `limit=200&before_sequence=4500` returns 200 events before sequence 4500
/// - When `limit` is provided, the response includes an `X-Total-Count` header
///   with the count of non-delta events for the session
/// - Turn boundary snapping: when fetching older pages, the batch boundary
///   snaps to the nearest `turn.started` event to avoid splitting turns
/// - Without `limit`, events are returned forward from `since_id`
/// - Every response is bounded by rows and by about 4 MiB of event data
///   (at least one event). When matching events were left, the response
///   carries `X-Has-More: true`: continue after the last event, or before
///   the first when paging backward.
#[utoipa::path(
    get,
    path = "/v1/platform/sessions/{session_id}/events",
    params(
        ("session_id" = String, Path, description = "Session ID (prefixed, e.g., sess_...)"),
        ListEventsQuery
    ),
    responses(
        (status = 200, description = "Events list", body = ListResponse<Event>,
         headers(
             ("X-Total-Count" = i64, description = "Total non-delta event count for the session (only present when limit is used)"),
             ("X-Has-More" = bool, description = "Present (true) when the response stopped at its row or byte bound with matching events left")
         )),
        (status = 400, description = "Invalid session ID or invalid event type filter"),
        (status = 404, description = "Session not found"),
        (status = 500, description = "Internal server error")
    ),
    tag = "events"
)]
pub async fn list_events(
    org: ResolvedOrg,
    State(state): State<AppState>,
    Path(session_id): Path<String>,
    Query(query): Query<ListEventsQuery>,
) -> Result<Response, (StatusCode, Json<ErrorResponse>)> {
    query.validate()?;
    let result = ListEvents {
        session_id,
        since_id: query.since_id,
        types: query.types,
        exclude: query.exclude,
        limit: query.limit,
        before_sequence: query.before_sequence,
        after_sequence: query.after_sequence,
        around: query.around,
        window: query.window,
        from_ts: query.from_ts,
        to_ts: query.to_ts,
        turn_id: query.turn_id,
        exec_id: query.exec_id,
        trace_id: query.trace_id,
        tags: query.tags,
        tool_name: query.tool_name,
        q: query.q,
        order_desc: query.order_desc,
    }
    .run(&state.ctx(&org))
    .await?;

    // Build response with optional X-Total-Count header
    let mut headers = HeaderMap::new();
    if let Some(total_count) = result.total {
        headers.insert("X-Total-Count", total_count.to_string().parse().unwrap());
    }
    if result.has_more {
        headers.insert("X-Has-More", axum::http::HeaderValue::from_static("true"));
    }
    // Expose the paging headers to browser JS (CORS)
    headers.insert(
        "Access-Control-Expose-Headers",
        axum::http::HeaderValue::from_static("X-Total-Count, X-Has-More"),
    );

    let body = Json(ListResponse { data: result.data });
    Ok((headers, body).into_response())
}

// ============================================
// Events Summary (debug snapshot)
// ============================================

/// GET /v1/platform/sessions/{session_id}/events/summary - one-shot debug summary
#[utoipa::path(
    get,
    path = "/v1/platform/sessions/{session_id}/events/summary",
    params(
        ("session_id" = String, Path, description = "Session ID (prefixed, e.g., sess_...)"),
    ),
    responses(
        (status = 200, description = "Per-type counts and time span for the session", body = EventsSummaryResult),
        (status = 400, description = "Invalid session ID"),
        (status = 404, description = "Session not found"),
        (status = 500, description = "Internal server error")
    ),
    tag = "events"
)]
pub async fn events_summary(
    org: ResolvedOrg,
    State(state): State<AppState>,
    Path(session_id): Path<String>,
) -> Result<Json<EventsSummaryResult>, (StatusCode, Json<ErrorResponse>)> {
    let result = EventsSummaryCmd { session_id }
        .run(&state.ctx(&org))
        .await?;
    Ok(Json(result))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domains::events::types::MAX_EVENT_TYPE_FILTER_SIZE;
    use everruns_contracts::typed_id::{MessageId, TurnId};
    use everruns_core::VALID_EVENT_TYPES;
    use everruns_core::events::{EventData, OutputMessageDeltaData};

    #[tokio::test]
    async fn live_and_replayed_sse_filter_metadata_even_without_message_payloads() {
        use axum::response::IntoResponse;
        for sequence in [None, Some(1)] {
            let mut event = test_event(Uuid::now_v7(), "output.message.delta");
            event.sequence = sequence;
            event.metadata = Some(
                serde_json::json!({"initiator":{"type":"user","user_id":"u1"},"authority":"CANARY"}),
            );
            let frame = canonical_sse(&event, Duration::from_secs(1)).unwrap();
            let response = Sse::new(futures::stream::iter([Ok::<_, std::convert::Infallible>(
                frame,
            )]))
            .into_response();
            let body = axum::body::to_bytes(response.into_body(), usize::MAX)
                .await
                .unwrap();
            let text = String::from_utf8(body.to_vec()).unwrap();
            assert!(!text.contains("CANARY"));
            assert!(text.contains("u1"));
            assert_eq!(text.contains("id:"), sequence.is_some());
        }
    }

    fn test_event(session_id: Uuid, event_type: &str) -> Event {
        Event {
            id: EventId::new(),
            event_type: event_type.to_string(),
            ts: chrono::Utc::now(),
            session_id: SessionId::from_uuid(session_id),
            context: Default::default(),
            data: EventData::OutputMessageDelta(OutputMessageDeltaData {
                turn_id: TurnId::new(),
                message_id: MessageId::new(),
                delta: "hi".to_string(),
                accumulated: "hi".to_string(),
                phase: None,
            }),
            metadata: None,
            tags: None,
            sequence: None,
        }
    }

    fn durable(session_id: Uuid, event_type: &str, sequence: i32) -> Event {
        Event {
            sequence: Some(sequence),
            ..test_event(session_id, event_type)
        }
    }

    #[test]
    fn push_cursor_opens_on_a_turn_and_closes_on_idle() {
        let session = Uuid::new_v4();
        let mut cursor = PushCursor::default();
        assert!(!cursor.turn_open, "a fresh stream never reads PG");
        assert!(cursor.advance(&durable(session, "turn.started", 4)));
        assert!(cursor.turn_open);
        assert!(cursor.advance(&test_event(session, "output.message.delta")));
        assert!(cursor.advance(&durable(session, "session.idled", 9)));
        assert!(!cursor.turn_open);
        assert_eq!(cursor.delivered, Some(9));
    }

    #[test]
    fn push_cursor_notices_a_skipped_durable_event() {
        let session = Uuid::new_v4();
        let mut cursor = PushCursor::default();
        assert!(
            !cursor.skips(&durable(session, "turn.started", 7)),
            "a stream with no cursor cannot tell"
        );
        assert!(cursor.advance(&durable(session, "turn.started", 7)));
        assert!(!cursor.skips(&durable(session, "tool.started", 8)));
        assert!(!cursor.skips(&test_event(session, "output.message.delta")));
        assert!(cursor.skips(&durable(session, "tool.completed", 9)));
        assert!(!cursor.skips(&durable(session, "turn.started", 7)));
    }

    #[test]
    fn push_cursor_drops_an_event_a_catch_up_already_sent() {
        let session = Uuid::new_v4();
        let mut cursor = PushCursor::default();
        assert!(cursor.advance(&durable(session, "turn.started", 4)));
        // Catch-up read sent 5 and 6; push delivers 5 late.
        assert!(cursor.advance(&durable(session, "turn.completed", 5)));
        assert!(cursor.advance(&durable(session, "session.idled", 6)));
        assert!(!cursor.advance(&durable(session, "turn.completed", 5)));
        assert_eq!(cursor.delivered, Some(6));
        assert!(!cursor.turn_open);
    }

    // The layer that actually enforces session isolation for in-memory
    // delivery (see the doc comment on `event_passes_stream_filter`): a
    // partition collision must never leak another session's event out of the
    // SSE stream, regardless of the event-type filters in effect.
    #[test]
    fn event_passes_stream_filter_rejects_other_sessions_event() {
        let session_id = Uuid::new_v4();
        let other_session_event = test_event(Uuid::new_v4(), "output.message.delta");
        assert!(!event_passes_stream_filter(
            &other_session_event,
            session_id,
            &[],
            &[]
        ));
    }

    #[test]
    fn event_passes_stream_filter_accepts_matching_session_with_no_filters() {
        let session_id = Uuid::new_v4();
        let event = test_event(session_id, "output.message.delta");
        assert!(event_passes_stream_filter(&event, session_id, &[], &[]));
    }

    #[test]
    fn event_passes_stream_filter_honors_include_and_exclude_lists() {
        let session_id = Uuid::new_v4();
        let event = test_event(session_id, "output.message.delta");

        // Not in the include list -> rejected even though the session matches.
        assert!(!event_passes_stream_filter(
            &event,
            session_id,
            &["turn.completed".to_string()],
            &[]
        ));

        // In the exclude list -> rejected.
        assert!(!event_passes_stream_filter(
            &event,
            session_id,
            &[],
            &["output.message.delta".to_string()]
        ));

        // In the include list and not excluded -> accepted.
        assert!(event_passes_stream_filter(
            &event,
            session_id,
            &["output.message.delta".to_string()],
            &[]
        ));
    }

    /// EVE-1076: the connection guard is released when the *stream* is
    /// dropped, not merely when the guard is.
    ///
    /// `sse.rs` already pins `SseConnectionGuard::drop`. What it cannot pin is
    /// that the guard is actually held for the stream's lifetime and travels
    /// with it — which is the wiring a client disconnect relies on, and the
    /// thing that would leak a slot per abandoned tab if it were wrong.
    ///
    /// Asserted through the tracker's observable behaviour rather than its
    /// private counters: with a cap of one, a second acquire must fail while
    /// the stream is alive and succeed once it is gone.
    #[test]
    fn dropping_the_stream_releases_the_sse_connection() {
        use crate::api::sse::{SseConnectionLimits, SseConnectionTracker};

        let tracker = Arc::new(SseConnectionTracker::new(SseConnectionLimits {
            global_max: 10,
            per_org_max: 10,
            per_session_max: 1,
        }));
        let session = uuid::Uuid::new_v4();

        let guarded = GuardedStream {
            inner: Box::pin(futures::stream::empty::<()>()),
            _guard: tracker
                .try_acquire(1, session)
                .expect("the first connection is admitted"),
        };

        // The slot is taken for as long as the stream is alive.
        assert!(
            tracker.try_acquire(1, session).is_err(),
            "a second connection must be rejected while the stream holds the slot"
        );

        // A client that goes away drops the response body, and with it the stream.
        drop(guarded);

        tracker
            .try_acquire(1, session)
            .expect("the slot is free once the stream is dropped");
    }

    /// Test that EventId correctly parses prefixed event IDs.
    /// This was a bug where since_id was typed as Uuid instead of EventId,
    /// causing "UUID parsing failed" errors when clients sent prefixed IDs
    /// like `event_019c263feac17809a9d442e25317890b`.
    #[test]
    fn test_event_id_parses_prefixed_format() {
        let event_id: EventId = "event_019c263feac17809a9d442e25317890b"
            .parse()
            .expect("Should parse prefixed event ID");

        assert_eq!(
            event_id.to_string(),
            "event_019c263feac17809a9d442e25317890b"
        );

        // Verify we can extract the UUID
        let uuid = event_id.uuid();
        assert_eq!(uuid.to_string(), "019c263f-eac1-7809-a9d4-42e25317890b");
    }

    // Tests below use serde_html_form (the actual deserializer backing
    // axum_extra::extract::Query) to verify real URL query string parsing.

    /// Repeated keys (?exclude=a&exclude=b) must deserialize into Vec<String>.
    /// This was broken with axum's built-in Query (serde_urlencoded) and is
    /// the primary bug this fix addresses.
    #[test]
    fn test_query_string_exclude_repeated_keys() {
        let qs = "exclude=output.message.delta&exclude=reason.thinking.delta";
        let query: ListEventsQuery =
            serde_html_form::from_str(qs).expect("repeated keys should parse");

        assert_eq!(query.exclude.len(), 2);
        assert_eq!(query.exclude[0], "output.message.delta");
        assert_eq!(query.exclude[1], "reason.thinking.delta");
        assert!(query.since_id.is_none());
    }

    // ============================================
    // types (positive filter) query string tests
    // ============================================

    /// Repeated types keys (?types=a&types=b) parse into Vec<String>.
    #[test]
    fn test_query_string_types_repeated_keys() {
        let qs = "types=turn.started&types=turn.completed";
        let query: ListEventsQuery =
            serde_html_form::from_str(qs).expect("repeated types should parse");

        assert_eq!(query.types.len(), 2);
        assert_eq!(query.types[0], "turn.started");
        assert_eq!(query.types[1], "turn.completed");
        assert!(query.exclude.is_empty());
    }

    // ============================================
    // Validation tests
    // ============================================

    #[test]
    fn test_validate_unknown_type_rejected() {
        let query = ListEventsQuery {
            since_id: None,
            types: vec!["turn.started".to_string(), "bogus.type".to_string()],
            exclude: vec![],
            limit: None,
            before_sequence: None,
            ..Default::default()
        };
        let err = query.validate().unwrap_err();
        assert_eq!(err.0, StatusCode::BAD_REQUEST);
        let body = err.1.0;
        let detail = body.detail.as_deref().unwrap_or("");
        assert!(detail.contains("bogus.type"));
        assert!(detail.contains("types"));
    }

    #[test]
    fn test_validate_unknown_exclude_rejected() {
        let query = ListEventsQuery {
            since_id: None,
            types: vec![],
            exclude: vec!["not.a.real.type".to_string()],
            limit: None,
            before_sequence: None,
            ..Default::default()
        };
        let err = query.validate().unwrap_err();
        assert_eq!(err.0, StatusCode::BAD_REQUEST);
        let body = err.1.0;
        let detail = body.detail.as_deref().unwrap_or("");
        assert!(detail.contains("not.a.real.type"));
        assert!(detail.contains("exclude"));
    }

    #[test]
    fn test_validate_too_many_types_rejected() {
        let types: Vec<String> = (0..=MAX_EVENT_TYPE_FILTER_SIZE)
            .map(|i| format!("type.{i}"))
            .collect();
        let query = ListEventsQuery {
            since_id: None,
            types,
            exclude: vec![],
            limit: None,
            before_sequence: None,
            ..Default::default()
        };
        let err = query.validate().unwrap_err();
        assert_eq!(err.0, StatusCode::BAD_REQUEST);
        assert!(err.1.0.detail.as_deref().unwrap_or("").contains("too many"));
    }

    #[test]
    fn test_validate_too_many_exclude_rejected() {
        let exclude: Vec<String> = (0..=MAX_EVENT_TYPE_FILTER_SIZE)
            .map(|i| format!("type.{i}"))
            .collect();
        let query = ListEventsQuery {
            since_id: None,
            types: vec![],
            exclude,
            limit: None,
            before_sequence: None,
            ..Default::default()
        };
        let err = query.validate().unwrap_err();
        assert_eq!(err.0, StatusCode::BAD_REQUEST);
        assert!(err.1.0.detail.as_deref().unwrap_or("").contains("too many"));
    }

    #[test]
    fn test_validate_all_known_types_accepted() {
        let query = ListEventsQuery {
            since_id: None,
            types: VALID_EVENT_TYPES.iter().map(|s| s.to_string()).collect(),
            exclude: vec![],
            limit: None,
            before_sequence: None,
            ..Default::default()
        };
        assert!(query.validate().is_ok());
    }

    // ============================================
    // Pagination query string tests
    // ============================================

    #[test]
    fn test_query_string_with_limit_and_before_sequence() {
        let qs = "limit=200&before_sequence=4500";
        let query: ListEventsQuery =
            serde_html_form::from_str(qs).expect("limit+before_sequence should parse");
        assert_eq!(query.limit, Some(200));
        assert_eq!(query.before_sequence, Some(4500));
    }
}
