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
use crate::live_updates::session_sse::{SessionEventStream, canonical_sse, session_event_sse};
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
            tracing::error!(error = %e, "Failed to get session");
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
