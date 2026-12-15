use super::queries as q;
use crate::domains::common::*;
use crate::storage::ListEventsParams;
use chrono::{DateTime, Utc};
use everruns_contracts::typed_id::EventId;
use everruns_core::{Event, VALID_EVENT_TYPES};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

const MAX_EVENT_TYPE_FILTER_SIZE: usize = 40;
const MAX_EVENT_LIMIT: i32 = 1000;
const MAX_TAGS_FILTER_SIZE: usize = 20;
const MAX_AROUND_WINDOW: i32 = 500;
const MAX_Q_BYTES: usize = 4096;
const MAX_Q_TOKENS: usize = 64;

#[derive(Debug, Serialize)]
pub struct ListEventsResult {
    pub data: Vec<Event>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total: Option<i64>,
    /// The read stopped at its row or byte bound with matching events
    /// left: continue after the last event (before the first, reading
    /// backward). Every read is bounded by bytes as well as rows, so one
    /// request cannot hold a long session's payloads in memory.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub has_more: bool,
}

/// Rows the read without a `limit` returns at most, as before its byte
/// bound; the bytes usually stop it first.
const FORWARD_LIMIT: i32 = 10_000;

/// Strip opaque provider replay state from every event leaving this read path
/// (EVE-933). The stored event keeps it — turn replay reconstructs messages from
/// the event log — so the projection belongs here, at the API edge.
fn into_public(events: Vec<Event>) -> Vec<Event> {
    events.into_iter().map(Event::into_public).collect()
}

fn validate_event_type_list(types: &[String], param_name: &str) -> Result<(), CommandError> {
    if types.len() > MAX_EVENT_TYPE_FILTER_SIZE {
        return Err(CommandError::bad_request(format!(
            "{param_name}: too many values ({}, max {MAX_EVENT_TYPE_FILTER_SIZE})",
            types.len()
        )));
    }
    for event_type in types {
        if !VALID_EVENT_TYPES.contains(&event_type.as_str()) {
            return Err(CommandError::bad_request(format!(
                "{param_name}: unknown event type '{event_type}'"
            )));
        }
    }
    Ok(())
}

fn validate_q_filter(q: Option<&str>) -> Result<(), CommandError> {
    let Some(q) = q else {
        return Ok(());
    };
    if q.len() > MAX_Q_BYTES {
        return Err(CommandError::bad_request(format!(
            "q: too long ({} bytes, max {MAX_Q_BYTES})",
            q.len()
        )));
    }
    let token_count = q.split_whitespace().count();
    if token_count > MAX_Q_TOKENS {
        return Err(CommandError::bad_request(format!(
            "q: too many tokens ({token_count}, max {MAX_Q_TOKENS})"
        )));
    }
    Ok(())
}

#[derive(Debug, Deserialize, ToSchema, serde::Serialize)]
pub struct ListEvents {
    /// Session's prefixed public identifier.
    pub session_id: String,
    /// Return only events after this event id (exclusive cursor).
    pub since_id: Option<EventId>,
    #[serde(default)]
    /// Only these event types, e.g. `tool.failed`.
    pub types: Vec<String>,
    #[serde(default)]
    /// Omit these event types.
    pub exclude: Vec<String>,
    /// Maximum number of items returned in this page.
    pub limit: Option<i32>,
    /// Backward cursor: only events with sequence < before_sequence.
    pub before_sequence: Option<i32>,

    // -------- Debugging extensions --------
    /// Forward cursor: only return events with sequence > after_sequence.
    /// Mutually exclusive with `before_sequence` and `around`.
    pub after_sequence: Option<i32>,
    /// Anchor event id: returns up to `window` events on each side
    /// (default 50, max 500). Mutually exclusive with `since_id`,
    /// `after_sequence`, and `before_sequence` — combining returns 400.
    pub around: Option<EventId>,
    /// Window size for `around` (events on each side).
    pub window: Option<i32>,
    /// `created_at >= from_ts` (RFC 3339).
    pub from_ts: Option<DateTime<Utc>>,
    /// `created_at <= to_ts` (RFC 3339).
    pub to_ts: Option<DateTime<Utc>>,
    /// Filter by `context.turn_id`.
    pub turn_id: Option<String>,
    /// Filter by `context.exec_id`.
    pub exec_id: Option<String>,
    /// Filter by `context.trace_id`.
    pub trace_id: Option<String>,
    /// Tag any-match against `events.tags`.
    #[serde(default)]
    pub tags: Vec<String>,
    /// Match `data.tool_name` (useful for `tool.*` events).
    pub tool_name: Option<String>,
    /// Full-text search via Postgres tsvector (substring fallback in-memory).
    pub q: Option<String>,
    /// When true, return newest first; default oldest first.
    #[serde(default)]
    pub order_desc: bool,
}

impl ListEvents {
    /// True when any debugging filter is set — routes to `list_events_advanced`.
    fn uses_advanced(&self) -> bool {
        self.after_sequence.is_some()
            // The legacy limited query selects the tail and ignores forward cursors.
            || (self.since_id.is_some() && self.limit.is_some())
            || self.around.is_some()
            || self.window.is_some()
            || self.from_ts.is_some()
            || self.to_ts.is_some()
            || self.turn_id.is_some()
            || self.exec_id.is_some()
            || self.trace_id.is_some()
            || !self.tags.is_empty()
            || self.tool_name.is_some()
            || self.q.is_some()
            || self.order_desc
    }
}

impl ListEvents {
    /// The advanced read's parameters.
    fn params(&self, session_id: everruns_contracts::typed_id::SessionId) -> ListEventsParams {
        ListEventsParams {
            session_id,
            after_sequence: self.after_sequence,
            since_id: self.since_id,
            before_sequence: self.before_sequence,
            around_id: self.around,
            window: self.window,
            filter_types: self.types.clone(),
            exclude_types: self.exclude.clone(),
            from_ts: self.from_ts,
            to_ts: self.to_ts,
            turn_id: self.turn_id.clone(),
            exec_id: self.exec_id.clone(),
            trace_id: self.trace_id.clone(),
            tags: self.tags.clone(),
            tool_name: self.tool_name.clone(),
            q: self.q.clone(),
            order_desc: self.order_desc,
            limit: self.limit,
        }
    }
}

#[command(
    name = "list_events",
    category = "events",
    description = "List events for a session.",
    method = "GET",
    cli = CliRoute::new(&["sessions", "events"], "list").with_args(&[CliArg::new("session_id").at(1)]).with_examples(&[CliExample::new("Find what failed in a session's tool calls", "everruns sessions events list session_01h9 --types tool.failed"), CliExample::new("Search a session's events for a phrase, newest first", "everruns sessions events list session_01h9 --q timeout --order-desc true")]),
    path = "/v1/platform/sessions/{session_id}/events",
    positional = "session_id"
)]
impl Command for ListEvents {
    type Output = ListEventsResult;

    async fn execute(self, ctx: &Ctx) -> Result<ListEventsResult, CommandError> {
        validate_event_type_list(&self.types, "types")?;
        validate_event_type_list(&self.exclude, "exclude")?;
        validate_q_filter(self.q.as_deref())?;

        if self.tags.len() > MAX_TAGS_FILTER_SIZE {
            return Err(CommandError::bad_request(format!(
                "tags: too many values ({}, max {MAX_TAGS_FILTER_SIZE})",
                self.tags.len()
            )));
        }
        if let Some(limit) = self.limit
            && !(1..=MAX_EVENT_LIMIT).contains(&limit)
        {
            return Err(CommandError::bad_request(format!(
                "limit must be between 1 and {MAX_EVENT_LIMIT}, got {limit}"
            )));
        }
        if let Some(window) = self.window
            && !(1..=MAX_AROUND_WINDOW).contains(&window)
        {
            return Err(CommandError::bad_request(format!(
                "window must be between 1 and {MAX_AROUND_WINDOW}, got {window}"
            )));
        }
        if self.window.is_some() && self.around.is_none() {
            return Err(CommandError::bad_request(
                "window requires `around` to be set",
            ));
        }
        if self.before_sequence.is_some() && self.limit.is_none() && !self.uses_advanced() {
            return Err(CommandError::bad_request(
                "before_sequence requires limit to be set",
            ));
        }
        if (self.after_sequence.is_some() || self.since_id.is_some())
            && self.before_sequence.is_some()
        {
            return Err(CommandError::bad_request(
                "forward and backward cursors are mutually exclusive",
            ));
        }
        if self.around.is_some()
            && (self.before_sequence.is_some()
                || self.after_sequence.is_some()
                || self.since_id.is_some())
        {
            return Err(CommandError::bad_request(
                "around is mutually exclusive with other cursors",
            ));
        }
        if let Some(from) = self.from_ts
            && let Some(to) = self.to_ts
            && from > to
        {
            return Err(CommandError::bad_request("from_ts must be <= to_ts"));
        }

        let session_id = q::parse_session_id(&self.session_id)?;
        q::session_service(ctx)?
            .get(&ctx.caller, session_id.uuid(), None)
            .await?
            .ok_or_else(|| CommandError::not_found("Session"))?;

        let is_paginated = self.limit.is_some();

        // A v2 session's events are in its shard: read them through the
        // port, as every other control plane reader does. The event service
        // reads the platform's table only, which has none of them, so this
        // command (the CLI, MCP and Platform Chat) answered an empty session.
        // A shard keeps no count, so `total` is left out there.
        let port = crate::domains::sessions::events::SessionEvents::of(&ctx.db, session_id).await?;
        if matches!(
            port,
            crate::domains::sessions::events::SessionEvents::DataPlane(_)
        ) {
            let page = if self.uses_advanced() {
                port.advanced_page(&self.params(session_id)).await?
            } else {
                port.list_page(
                    None,
                    self.since_id,
                    &self.types,
                    &self.exclude,
                    self.before_sequence,
                    self.limit,
                )
                .await?
            };
            let events = page
                .rows
                .into_iter()
                .map(crate::services::EventService::row_to_event)
                .filter(|event| !event.is_unsupported())
                .collect();
            return Ok(ListEventsResult {
                data: into_public(events),
                total: None,
                has_more: page.more,
            });
        }

        // Every platform read is a byte-bounded page (2026-12-04): a row
        // cap alone let one request load thousands of 300 KB rows.
        // Route to the advanced path when any debug filter is set; otherwise
        // keep the legacy shape (preserves turn-boundary snapping for UI paging).
        if self.uses_advanced() {
            let params = self.params(session_id);
            let (events, _, has_more) = q::event_service(ctx)?.list_advanced_page(&params).await?;
            let total = if is_paginated {
                Some(
                    q::event_service(ctx)?
                        .count_events(session_id.uuid(), &self.exclude)
                        .await?,
                )
            } else {
                None
            };
            return Ok(ListEventsResult {
                data: into_public(events),
                total,
                has_more,
            });
        }

        // Without a limit: forward from the cursor. With one: the newest
        // `limit` before `before_sequence`, oldest first.
        let params = ListEventsParams {
            session_id,
            since_id: if is_paginated { None } else { self.since_id },
            before_sequence: if is_paginated {
                self.before_sequence
            } else {
                None
            },
            filter_types: self.types.clone(),
            exclude_types: self.exclude.clone(),
            order_desc: is_paginated,
            limit: Some(self.limit.unwrap_or(FORWARD_LIMIT)),
            ..ListEventsParams::default()
        };
        let (mut events, _, has_more) = q::event_service(ctx)?.list_advanced_page(&params).await?;
        if is_paginated {
            events.reverse();
        }

        if is_paginated && !events.is_empty() && self.before_sequence.is_some() {
            let first_seq = events[0].sequence.unwrap_or(0);
            if events[0].event_type != "turn.started"
                && let Ok(Some(turn_seq)) = q::event_service(ctx)?
                    .find_turn_boundary(session_id.uuid(), first_seq)
                    .await
                && turn_seq < first_seq
                && let Some(prefix_limit) = first_seq.checked_sub(turn_seq)
                && let Ok((prefix, _, false)) = q::event_service(ctx)?
                    .list_advanced_page(&ListEventsParams {
                        session_id,
                        after_sequence: Some(turn_seq - 1),
                        before_sequence: Some(first_seq),
                        filter_types: self.types.clone(),
                        exclude_types: self.exclude.clone(),
                        // One over, so a whole prefix does not read as cut.
                        limit: Some(prefix_limit.saturating_add(1)),
                        ..ListEventsParams::default()
                    })
                    .await
            {
                // A prefix past the bounds is left out, not cut: the page
                // keeps no gap.
                let mut snapped = prefix;
                snapped.extend(events);
                events = snapped;
            }
        }

        let total = if is_paginated {
            Some(
                q::event_service(ctx)?
                    .count_events(session_id.uuid(), &self.exclude)
                    .await?,
            )
        } else {
            None
        };

        Ok(ListEventsResult {
            data: into_public(events),
            total,
            has_more,
        })
    }
}

/// One row of `EventsSummaryResult.by_type` — the per-event-type count
/// produced by the events summary query.
#[derive(Debug, Serialize, ToSchema)]
pub struct EventTypeCountOut {
    /// Event-type discriminator (e.g. `turn.started`, `tool.completed`).
    pub event_type: String,
    /// Count of items matching the query.
    pub count: i64,
}

/// Aggregate result of the events summary query — total count, per-type
/// breakdown, and a few convenience rollups (turn count, failure count).
#[derive(Debug, Serialize, ToSchema)]
pub struct EventsSummaryResult {
    /// Total event count across all types.
    pub total: i64,
    /// Per-type count, sorted by event_type asc.
    pub by_type: Vec<EventTypeCountOut>,
    /// Earliest event timestamp, if any.
    pub first_ts: Option<DateTime<Utc>>,
    /// Latest event timestamp, if any.
    pub last_ts: Option<DateTime<Utc>>,
    /// Convenience: count of `turn.started` events.
    pub turn_count: i64,
    /// Convenience: count of failure-shaped event types
    /// (`turn.failed`, `tool.failed`, `*.error`, `subagent.failed`).
    pub error_count: i64,
}

/// Debug snapshot for a session: per-type counts and time span.
#[derive(Debug, Deserialize, ToSchema, serde::Serialize)]
pub struct EventsSummaryCmd {
    /// Session's prefixed public identifier.
    pub session_id: String,
}

#[command(
    name = "events_summary",
    category = "events",
    description = "One-shot debug summary for a session: counts by type, first/last timestamps, turn count, error count.",
    method = "GET",
    cli = CliRoute::new(&["sessions", "events", "summary"], "events").with_args(&[CliArg::new("session_id").at(1)]).with_examples(&[CliExample::new("Get a quick picture of a session (event counts, turns, errors) before reading events", "everruns sessions events summary events session_01h9")]),
    path = "/v1/platform/sessions/{session_id}/events/summary",
    positional = "session_id"
)]
impl Command for EventsSummaryCmd {
    type Output = EventsSummaryResult;

    async fn execute(self, ctx: &Ctx) -> Result<EventsSummaryResult, CommandError> {
        let session_id = q::parse_session_id(&self.session_id)?;
        q::session_service(ctx)?
            .get(&ctx.caller, session_id.uuid(), None)
            .await?
            .ok_or_else(|| CommandError::not_found("Session"))?;

        let summary = q::event_service(ctx)?.summary(session_id.uuid()).await?;

        let mut turn_count = 0i64;
        let mut error_count = 0i64;
        let by_type: Vec<EventTypeCountOut> = summary
            .by_type
            .into_iter()
            .map(|c| {
                if c.event_type == "turn.started" {
                    turn_count = c.count;
                }
                if matches!(
                    c.event_type.as_str(),
                    "turn.failed" | "tool.failed" | "subagent.failed"
                ) || c.event_type.ends_with(".error")
                {
                    error_count += c.count;
                }
                EventTypeCountOut {
                    event_type: c.event_type,
                    count: c.count,
                }
            })
            .collect();

        Ok(EventsSummaryResult {
            total: summary.total,
            by_type,
            first_ts: summary.first_ts,
            last_ts: summary.last_ts,
            turn_count,
            error_count,
        })
    }
}

#[derive(Debug, Deserialize, ToSchema, serde::Serialize)]
pub struct StreamSse {
    /// Session's prefixed public identifier.
    pub session_id: String,
}

#[command(
    name = "stream_sse",
    category = "events",
    description = "Stream events via SSE. Not supported in bash mode.",
    method = "GET",
    cli = CliRoute::new(&["sessions", "sse"], "stream").with_args(&[CliArg::new("session_id").at(1)]).with_examples(&[CliExample::new("Watch a session's events live as they happen", "everruns sessions sse stream session_01h9")]),
    path = "/v1/platform/sessions/{session_id}/sse",
    positional = "session_id"
)]
impl Command for StreamSse {
    type Output = serde_json::Value;

    async fn execute(self, _ctx: &Ctx) -> Result<serde_json::Value, CommandError> {
        Err(CommandError::bad_request(
            "SSE streaming is not available in bash mode. Use list_events instead.",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn q_filter_rejects_long_input() {
        let q = "a".repeat(MAX_Q_BYTES + 1);
        let err = validate_q_filter(Some(&q)).expect_err("long q should fail");
        assert!(err.to_string().contains("q: too long"));
    }

    #[test]
    fn q_filter_rejects_too_many_tokens() {
        let q = (0..=MAX_Q_TOKENS)
            .map(|_| "token")
            .collect::<Vec<_>>()
            .join(" ");
        let err = validate_q_filter(Some(&q)).expect_err("too many tokens should fail");
        assert!(err.to_string().contains("q: too many tokens"));
    }

    #[test]
    fn q_filter_accepts_bounded_input() {
        let q = "tool failed retry";
        validate_q_filter(Some(q)).expect("bounded q should pass");
    }
}
