//! A session's events, wherever the session runs: the one reader control
//! plane features use (data plane v2 parity, Phase A).
//!
//! Decisions:
//! - A v1 session's events are the control plane's `events` table. A v2
//!   session's events live in its shard; the control plane reads them over
//!   the link (`SessionPlane`). A feature calls [`list`] or [`advanced`]
//!   with the arguments it gave `StorageBackend::list_events` or
//!   `list_events_advanced` and gets the same rows for either plane, so no
//!   feature branches on the plane and a new reader sees v2 sessions by
//!   default. `scripts/lib/check-session-events-port.sh` keeps direct table
//!   reads to the modules that are v1-only by nature.
//! - The plane is decided per call from the session's org (identity cache)
//!   and the data plane's own record of the session; both are cached, so a
//!   v1 session pays two cache hits.
//! - The rows match the table's queries, quirks included: `list_events`
//!   with a `limit` keeps the newest `limit` before `before_sequence` and
//!   ignores the forward cursors; without one it reads forward from the
//!   cursor, at most 10 000 rows, and ignores `before_sequence`.
//! - Every read is also bounded by bytes ([`MAX_BYTES`], at least one row;
//!   user 2026-12-04, after one read of a long session ran a server pod
//!   out of memory): only the kept rows and one shard page are held, and
//!   the `_page` forms say when rows were left.
//! - The shard answers in pages of at most 1000 committed events and
//!   4 MiB in their public form, without deltas, filtered by sequence
//!   range and type, and says when rows in range remain.
//!   Every other filter (excluded types, context ids, tool name, time,
//!   search) is applied here over the pages. An event id cursor is found by
//!   reading the log from its start, so it costs a scan on a long session;
//!   features that page should prefer sequences.
//! - A v2 row has no metadata or tags: a tag filter matches nothing.
//! - [`wait_for`] polls this reader, so the features that wait for a turn
//!   to end (send and wait, health checks) wait the same way on both
//!   planes.

use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use everruns_contracts::dataplane::{SessionEventPage, SessionEventRow};
use everruns_contracts::typed_id::{EventId, SessionId};

use crate::domains::data_plane::session_plane::{MAX_LOG, SessionPlane};
use crate::storage::{EventRow, ListEventsParams, StorageBackend};

/// Bytes of rows one read keeps at most (one larger row is still
/// returned alone): the bound the shard's pages and the platform table's
/// pages use too (`SESSION_EVENTS_MAX_BYTES`, `EVENT_PAGE_MAX_BYTES`).
const MAX_BYTES: usize = everruns_contracts::dataplane::SESSION_EVENTS_MAX_BYTES;
/// Rows `list_events` returns at most without a `limit` (the table's
/// forward safety limit).
const FORWARD_LIMIT: usize = 10_000;

/// Where one session's events are.
pub enum SessionEvents {
    Platform(Arc<StorageBackend>, SessionId),
    DataPlane(Box<SessionPlane>),
}

impl SessionEvents {
    /// `session`'s events, on the plane that runs it.
    pub async fn of(db: &Arc<StorageBackend>, session: SessionId) -> Result<Self> {
        if let Some(org_id) = db.session_org_id(session).await?
            && let Some(plane) = SessionPlane::of(db, org_id, session).await?
        {
            return Ok(Self::DataPlane(Box::new(plane)));
        }
        Ok(Self::Platform(db.clone(), session))
    }

    /// Last main-model generation, excluding separately billed continuity work.
    /// Platform reads use the indexed lookup; shard reads inspect at most 128
    /// recent generations and return None when no main sample is in that bound.
    /// Its prompt is put back from the session's request store.
    pub async fn latest_context_generation(&self) -> Result<Option<EventRow>> {
        let mut row = match self {
            Self::Platform(db, session) => {
                db.database().latest_context_generation(*session).await?
            }
            Self::DataPlane(plane) => latest_context_generation_from(plane.as_ref()).await?,
        };
        if let Some(row) = row.as_mut() {
            self.hydrate_generation(&mut row.data).await?;
        }
        Ok(row)
    }

    /// Put a stored `llm.generation` payload's prompt back from the
    /// session's request store (knowledge/execution/llm-request-store.md).
    /// A payload with its prompt inline, or any other payload, is left as it
    /// is; so is one whose parts cannot all be found (logged). Returns
    /// whether the prompt was put back.
    pub async fn hydrate_generation(&self, data: &mut serde_json::Value) -> Result<bool> {
        let Some(request) = everruns_core::events::LlmRequestRef::of_event_value(data) else {
            return Ok(false);
        };
        let parts = self.request_parts(&request).await?;
        let done = everruns_core::events::hydrate_generation_value(data, &parts);
        if !done {
            tracing::warn!(
                wanted = request.digests().len(),
                found = parts.len(),
                "model call prompt parts missing from the request store"
            );
        }
        Ok(done)
    }

    /// [`Self::hydrate_generation`] for a typed `llm.generation` payload.
    pub async fn hydrate_generation_data(
        &self,
        data: &mut everruns_core::events::LlmGenerationData,
    ) -> Result<bool> {
        let Some(request) = data.request.clone() else {
            return Ok(false);
        };
        if !data.messages.is_empty() {
            return Ok(true);
        }
        let parts = self.request_parts(&request).await?;
        Ok(data.attach_request(&parts))
    }

    /// The stored parts `request` names, as JSON by digest.
    async fn request_parts(
        &self,
        request: &everruns_core::events::LlmRequestRef,
    ) -> Result<std::collections::HashMap<String, serde_json::Value>> {
        let digests: Vec<String> = request.digests().into_iter().map(String::from).collect();
        Ok(match self {
            Self::Platform(db, session) => everruns_core::events::parse_parts(
                db.database()
                    .llm_request_parts(session.uuid(), &digests)
                    .await?,
            ),
            Self::DataPlane(plane) => plane.request_parts(&request.locators()).await?,
        })
    }

    /// Whether the session runs on a data plane.
    pub fn on_data_plane(&self) -> bool {
        matches!(self, Self::DataPlane(_))
    }

    /// The session's events, as `StorageBackend::list_events` takes and
    /// returns them.
    #[allow(clippy::too_many_arguments)]
    pub async fn list(
        &self,
        since_sequence: Option<i32>,
        since_id: Option<EventId>,
        filter_types: &[String],
        exclude_types: &[String],
        before_sequence: Option<i32>,
        limit: Option<i32>,
    ) -> Result<Vec<EventRow>> {
        Ok(self
            .list_page(
                since_sequence,
                since_id,
                filter_types,
                exclude_types,
                before_sequence,
                limit,
            )
            .await?
            .rows)
    }

    /// [`Self::list`], and whether it stopped at a bound with rows left
    /// (a v2 read only; the platform table's read reports none).
    #[allow(clippy::too_many_arguments)]
    pub async fn list_page(
        &self,
        since_sequence: Option<i32>,
        since_id: Option<EventId>,
        filter_types: &[String],
        exclude_types: &[String],
        before_sequence: Option<i32>,
        limit: Option<i32>,
    ) -> Result<Selected> {
        match self {
            Self::Platform(db, session) => Ok(Selected {
                rows: db
                    .list_events(
                        *session,
                        since_sequence,
                        since_id,
                        filter_types,
                        exclude_types,
                        before_sequence,
                        limit,
                    )
                    .await?,
                more: false,
            }),
            Self::DataPlane(plane) => {
                let session = plane.session;
                let params = match limit {
                    Some(limit) => ListEventsParams {
                        session_id: session,
                        before_sequence,
                        filter_types: filter_types.to_vec(),
                        exclude_types: exclude_types.to_vec(),
                        order_desc: true,
                        limit: Some(limit),
                        ..Default::default()
                    },
                    None => ListEventsParams {
                        session_id: session,
                        // The table resolves an id cursor and then ignores
                        // the sequence one.
                        since_id,
                        after_sequence: since_id.is_none().then_some(since_sequence).flatten(),
                        filter_types: filter_types.to_vec(),
                        exclude_types: exclude_types.to_vec(),
                        ..Default::default()
                    },
                };
                let cap = match limit {
                    Some(limit) => usize::try_from(limit).unwrap_or(0),
                    None => FORWARD_LIMIT,
                };
                let mut page = select_page(&**plane, &params, cap).await?;
                // `list_events` answers oldest first either way.
                page.rows.sort_by_key(|r| r.sequence);
                Ok(page)
            }
        }
    }

    /// The session's events, as `StorageBackend::list_events_advanced`
    /// takes and returns them.
    pub async fn advanced(&self, params: &ListEventsParams) -> Result<Vec<EventRow>> {
        Ok(self.advanced_page(params).await?.rows)
    }

    /// [`Self::advanced`], and whether it stopped at a bound with rows
    /// left (a v2 read only; the platform table's read reports none).
    pub async fn advanced_page(&self, params: &ListEventsParams) -> Result<Selected> {
        match self {
            Self::Platform(db, _) => Ok(Selected {
                rows: db.list_events_advanced(params).await?,
                more: false,
            }),
            Self::DataPlane(plane) => {
                let cap = match params.around_id {
                    Some(_) => usize::MAX,
                    None => usize::try_from(params.limit.unwrap_or(1_000).clamp(1, 10_000))
                        .unwrap_or(1_000),
                };
                select_page(&**plane, params, cap).await
            }
        }
    }
}

/// `session`'s events on whichever plane runs it: `StorageBackend::list_events`
/// for any session.
#[allow(clippy::too_many_arguments)]
pub async fn list(
    db: &Arc<StorageBackend>,
    session: SessionId,
    since_sequence: Option<i32>,
    since_id: Option<EventId>,
    filter_types: &[String],
    exclude_types: &[String],
    before_sequence: Option<i32>,
    limit: Option<i32>,
) -> Result<Vec<EventRow>> {
    SessionEvents::of(db, session)
        .await?
        .list(
            since_sequence,
            since_id,
            filter_types,
            exclude_types,
            before_sequence,
            limit,
        )
        .await
}

async fn latest_context_generation_from(pages: &impl Pages) -> Result<Option<EventRow>> {
    let params = ListEventsParams {
        session_id: pages.session(),
        filter_types: vec!["llm.generation".into()],
        order_desc: true,
        ..Default::default()
    };
    Ok(select(pages, &params, 128).await?.into_iter().find(|row| {
        let purpose = row
            .data
            .pointer("/metadata/request_options/metadata/purpose")
            .and_then(serde_json::Value::as_str)
            .or_else(|| {
                row.data
                    .pointer("/data/metadata/request_options/metadata/purpose")
                    .and_then(serde_json::Value::as_str)
            });
        !matches!(purpose, Some("continuity_summary" | "context_compaction"))
    }))
}

/// `StorageBackend::list_events_advanced` for any session.
pub async fn advanced(
    db: &Arc<StorageBackend>,
    params: &ListEventsParams,
) -> Result<Vec<EventRow>> {
    SessionEvents::of(db, params.session_id)
        .await?
        .advanced(params)
        .await
}

/// The first of `terminal` event types after `after`, polling every
/// `every` until `timeout`; `None` when the time runs out.
pub async fn wait_for(
    db: &Arc<StorageBackend>,
    session: SessionId,
    after: i32,
    terminal: &[String],
    every: Duration,
    timeout: Duration,
) -> Result<Option<EventRow>> {
    let events = SessionEvents::of(db, session).await?;
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        let found = events
            .list(Some(after), None, terminal, &[], None, None)
            .await?;
        if let Some(first) = found.into_iter().next() {
            return Ok(Some(first));
        }
        if tokio::time::Instant::now() + every > deadline {
            return Ok(None);
        }
        tokio::time::sleep(every).await;
    }
}

/// A session's committed events, a page at a time: the shard's `events`
/// read (a fake in tests).
trait Pages {
    fn session(&self) -> SessionId;
    /// Events in `from..=to` of `types` (all when empty), the oldest that
    /// fit a page, or the newest `last` that do; `more` when rows in range
    /// remain past the page.
    async fn page(
        &self,
        from: i32,
        to: i32,
        types: &[&str],
        last: Option<usize>,
    ) -> Result<SessionEventPage>;
}

impl Pages for SessionPlane {
    fn session(&self) -> SessionId {
        self.session
    }

    async fn page(
        &self,
        from: i32,
        to: i32,
        types: &[&str],
        last: Option<usize>,
    ) -> Result<SessionEventPage> {
        self.events_page(from, to, types, last).await
    }
}

/// Rows a read selected, and whether it stopped at a bound with matching
/// rows left (its row cap or [`MAX_BYTES`]).
pub struct Selected {
    pub rows: Vec<EventRow>,
    pub more: bool,
}

/// The JSON size of a row's payload and context: what a read counts
/// against [`MAX_BYTES`].
fn json_bytes(r: &EventRow) -> usize {
    crate::domains::data_plane::session_plane::json_len(&r.data)
        + crate::domains::data_plane::session_plane::json_len(&r.context)
}

/// [`select_page`]'s rows.
async fn select(
    pages: &impl Pages,
    params: &ListEventsParams,
    cap: usize,
) -> Result<Vec<EventRow>> {
    Ok(select_page(pages, params, cap).await?.rows)
}

/// The rows `params` selects, at most `cap` and about [`MAX_BYTES`] of
/// them (at least one): the oldest, or the newest (newest first) under
/// `order_desc`. Only the kept rows and one shard page are held.
async fn select_page(
    pages: &impl Pages,
    params: &ListEventsParams,
    cap: usize,
) -> Result<Selected> {
    let none = || Selected {
        rows: Vec::new(),
        more: false,
    };
    if cap == 0 {
        return Ok(none());
    }
    let session = pages.session();
    let mut from = params
        .after_sequence
        .map_or(1, |s| s.saturating_add(1))
        .max(1);
    let mut to = params
        .before_sequence
        .map_or(i32::MAX, |b| b.saturating_sub(1));
    let mut cap = cap;
    let mut newest = params.order_desc;
    if let Some(id) = params.since_id {
        // `sequence > (the cursor's)`: no rows when the cursor is unknown.
        let Some(at) = anchor(pages, id).await? else {
            return Ok(none());
        };
        from = from.max(at.saturating_add(1));
    }
    if let Some(id) = params.around_id {
        let Some(at) = anchor(pages, id).await? else {
            return Ok(none());
        };
        let window = params.window.unwrap_or(50).clamp(1, 500);
        from = at.saturating_sub(window).max(1);
        to = at.saturating_add(window);
        cap = usize::try_from(window).unwrap_or(50) * 2 + 1;
        newest = false;
    }
    if from > to {
        return Ok(none());
    }
    let types: Vec<&str> = params.filter_types.iter().map(String::as_str).collect();
    if newest && !filters_here(params) {
        let page = pages.page(from, to, &types, Some(cap)).await?;
        let mut more = page.more;
        let mut rows: Vec<EventRow> = page.events.into_iter().map(|r| row(session, r)).collect();
        rows.sort_by_key(|r| std::cmp::Reverse(r.sequence));
        // A gateway from before byte-bounded pages sends up to `cap` rows
        // whatever their size: keep the newest that fit.
        let mut bytes = 0;
        let fit = rows
            .iter()
            .take_while(|r| {
                let size = json_bytes(r);
                let fits = bytes == 0 || bytes + size <= MAX_BYTES;
                bytes += size;
                fits
            })
            .count();
        if fit < rows.len() {
            rows.truncate(fit);
            more = true;
        }
        return Ok(Selected { rows, more });
    }
    if newest {
        return newest_matching(pages, params, from, to, &types, cap).await;
    }
    let mut rows = Vec::new();
    let mut bytes = 0;
    let mut read = 0;
    let mut next = from;
    loop {
        let page = pages.page(next, to, &types, None).await?;
        read += page.events.len();
        if let Some(last) = page.events.last() {
            next = last.sequence.saturating_add(1);
        }
        let page_more = page.more;
        for r in page.events {
            let r = row(session, r);
            if !matches(params, &r) {
                continue;
            }
            let size = json_bytes(&r);
            if !rows.is_empty() && (rows.len() >= cap || bytes + size > MAX_BYTES) {
                return Ok(Selected { rows, more: true });
            }
            rows.push(r);
            bytes += size;
        }
        if !page_more || read >= MAX_LOG || next > to {
            return Ok(Selected {
                rows,
                more: page_more,
            });
        }
    }
}

/// Rows one step of a backward walk asks the shard for.
const BACKWARD_PAGE: usize = 500;

/// The newest rows of `from..=to` that `params` selects, newest first, at
/// most `cap` and about [`MAX_BYTES`] of them: read back from `to` a page at
/// a time, stopping once they are found.
///
/// Decision (2026-12-15): newest-first reads with filters the shard lacks
/// used to read the log forward from its start and keep the tail, so a
/// session's history list cost its whole log; on a 35k-event session that
/// ran past the read deadline and answered 500.
async fn newest_matching(
    pages: &impl Pages,
    params: &ListEventsParams,
    from: i32,
    to: i32,
    types: &[&str],
    cap: usize,
) -> Result<Selected> {
    let session = pages.session();
    let mut rows = Vec::new();
    let mut bytes = 0;
    let mut read = 0;
    let mut hi = to;
    while hi >= from {
        let page = pages.page(from, hi, types, Some(BACKWARD_PAGE)).await?;
        let Some(oldest) = page.events.first().map(|r| r.sequence) else {
            break;
        };
        read += page.events.len();
        for r in page.events.into_iter().rev() {
            let r = row(session, r);
            if !matches(params, &r) {
                continue;
            }
            let size = json_bytes(&r);
            if rows.len() >= cap || (!rows.is_empty() && bytes + size > MAX_BYTES) {
                return Ok(Selected { rows, more: true });
            }
            bytes += size;
            rows.push(r);
        }
        if oldest <= from {
            break;
        }
        if read >= MAX_LOG {
            return Ok(Selected { rows, more: true });
        }
        hi = oldest.saturating_sub(1);
    }
    Ok(Selected { rows, more: false })
}

/// The sequence of event `id`, read back from the log's head: a cursor is
/// almost always recent.
async fn anchor(pages: &impl Pages, id: EventId) -> Result<Option<i32>> {
    let wanted = id.to_string();
    let mut hi = i32::MAX;
    let mut read = 0;
    while hi >= 1 {
        let page = pages.page(1, hi, &[], Some(BACKWARD_PAGE)).await?;
        if let Some(found) = page.events.iter().find(|r| r.id == wanted) {
            return Ok(Some(found.sequence));
        }
        read += page.events.len();
        match page.events.first() {
            Some(oldest) if oldest.sequence > 1 && read < MAX_LOG => {
                hi = oldest.sequence.saturating_sub(1);
            }
            _ => return Ok(None),
        }
    }
    Ok(None)
}

/// Whether `params` has filters the shard's read lacks.
fn filters_here(params: &ListEventsParams) -> bool {
    !params.exclude_types.is_empty()
        || params.from_ts.is_some()
        || params.to_ts.is_some()
        || params.turn_id.is_some()
        || params.exec_id.is_some()
        || params.trace_id.is_some()
        || !params.tags.is_empty()
        || params.tool_name.is_some()
        || params.q.is_some()
}

/// The table's filters other than sequence range and type.
fn matches(params: &ListEventsParams, r: &EventRow) -> bool {
    let context = |key: &str, want: &Option<String>| {
        want.as_ref()
            .is_none_or(|want| r.context[key].as_str() == Some(want.as_str()))
    };
    !params.exclude_types.contains(&r.event_type)
        && params.from_ts.is_none_or(|from| r.created_at >= from)
        && params.to_ts.is_none_or(|to| r.created_at <= to)
        && context("turn_id", &params.turn_id)
        && context("exec_id", &params.exec_id)
        && context("trace_id", &params.trace_id)
        // A v2 row carries no tags.
        && params.tags.is_empty()
        && params
            .tool_name
            .as_ref()
            .is_none_or(|name| r.data["tool_name"].as_str() == Some(name.as_str()))
        && params.q.as_ref().is_none_or(|q| {
            r.data
                .to_string()
                .to_lowercase()
                .contains(&q.to_lowercase())
        })
}

/// A shard's event row in the table's shape.
fn row(session: SessionId, r: SessionEventRow) -> EventRow {
    EventRow {
        id: r.id.parse().unwrap_or_default(),
        session_id: session,
        sequence: r.sequence,
        event_type: r.event_type,
        ts: r.ts,
        context: r.context,
        data: r.data,
        metadata: None,
        tags: None,
        created_at: r.ts,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use serde_json::json;

    use super::*;

    const PAGE: usize = everruns_contracts::dataplane::SESSION_EVENTS_MAX_ROWS;

    /// A session's log, served a page at a time as the shard does.
    struct Log {
        session: SessionId,
        rows: Vec<SessionEventRow>,
    }

    impl Pages for Log {
        fn session(&self) -> SessionId {
            self.session
        }

        async fn page(
            &self,
            from: i32,
            to: i32,
            types: &[&str],
            last: Option<usize>,
        ) -> Result<SessionEventPage> {
            let chosen: Vec<SessionEventRow> = self
                .rows
                .iter()
                .filter(|r| (from..=to).contains(&r.sequence))
                .filter(|r| types.is_empty() || types.contains(&r.event_type.as_str()))
                .cloned()
                .collect();
            let skip = last.map_or(0, |l| chosen.len().saturating_sub(l));
            let total = chosen.len() - skip;
            // As a gateway from before byte-bounded pages: rows only.
            let events: Vec<SessionEventRow> = chosen.into_iter().skip(skip).take(PAGE).collect();
            let more = last.is_none() && events.len() < total;
            Ok(SessionEventPage { events, more })
        }
    }

    fn log(n: i32, kind: impl Fn(i32) -> &'static str) -> Log {
        Log {
            session: SessionId::new(),
            rows: (1..=n)
                .map(|sequence| SessionEventRow {
                    id: EventId::new().to_string(),
                    sequence,
                    event_type: kind(sequence).into(),
                    ts: chrono::Utc::now(),
                    context: json!({ "turn_id": format!("turn_{}", (sequence - 1) / 10) }),
                    data: json!({ "n": sequence, "tool_name": "bash" }),
                })
                .collect(),
        }
    }

    fn sequences(rows: &[EventRow]) -> Vec<i32> {
        rows.iter().map(|r| r.sequence).collect()
    }

    #[tokio::test]
    async fn a_shards_rows_read_as_the_tables() {
        let log = log(3, |_| "turn.completed");
        let params = ListEventsParams {
            session_id: log.session,
            ..Default::default()
        };
        let rows = select(&log, &params, 10).await.unwrap();
        assert_eq!(sequences(&rows), vec![1, 2, 3]);
        assert_eq!(rows[2].id.to_string(), log.rows[2].id);
        assert_eq!(rows[2].session_id, log.session);
        assert_eq!(rows[2].context["turn_id"], "turn_0");
        assert_eq!(rows[2].data["n"], 3);
    }

    #[tokio::test]
    async fn newest_first_keeps_the_newest_matches_across_pages() {
        let log = log(2_500, |s| {
            if s % 2 == 0 {
                "tool.started"
            } else {
                "turn.completed"
            }
        });
        let params = ListEventsParams {
            session_id: log.session,
            exclude_types: vec!["tool.started".into()],
            before_sequence: Some(2_400),
            order_desc: true,
            ..Default::default()
        };
        let rows = select(&log, &params, 3).await.unwrap();
        assert_eq!(sequences(&rows), vec![2_399, 2_397, 2_395]);
        // Without filters of its own the shard picks the newest itself.
        let plain = ListEventsParams {
            exclude_types: vec![],
            ..params
        };
        assert_eq!(
            sequences(&select(&log, &plain, 2).await.unwrap()),
            vec![2_399, 2_398]
        );
    }

    /// A log that counts the rows each read hands back.
    struct Counted {
        log: Log,
        served: std::sync::atomic::AtomicUsize,
    }

    impl Pages for Counted {
        fn session(&self) -> SessionId {
            self.log.session
        }

        async fn page(
            &self,
            from: i32,
            to: i32,
            types: &[&str],
            last: Option<usize>,
        ) -> Result<SessionEventPage> {
            let page = self.log.page(from, to, types, last).await?;
            self.served
                .fetch_add(page.events.len(), std::sync::atomic::Ordering::Relaxed);
            Ok(page)
        }
    }

    #[tokio::test]
    async fn a_filtered_newest_read_of_a_long_log_reads_back_from_the_head() {
        let counted = Counted {
            log: log(40_000, |s| {
                if s % 2 == 0 {
                    "tool.started"
                } else {
                    "turn.completed"
                }
            }),
            served: Default::default(),
        };
        let params = ListEventsParams {
            session_id: counted.log.session,
            exclude_types: vec!["tool.started".into()],
            order_desc: true,
            ..Default::default()
        };
        let page = select_page(&counted, &params, 3).await.unwrap();
        assert_eq!(sequences(&page.rows), vec![39_999, 39_997, 39_995]);
        assert!(page.more);
        // One step back from the head, not the whole log.
        assert_eq!(
            counted.served.load(std::sync::atomic::Ordering::Relaxed),
            BACKWARD_PAGE
        );

        // A match near the start is still found, and the walk ends there.
        let first = ListEventsParams {
            before_sequence: Some(3),
            ..params
        };
        let page = select_page(&counted, &first, 10).await.unwrap();
        assert_eq!(sequences(&page.rows), vec![1]);
        assert!(!page.more);
    }

    #[tokio::test]
    async fn an_event_cursor_is_found_from_the_head() {
        let counted = Counted {
            log: log(40_000, |_| "turn.completed"),
            served: Default::default(),
        };
        let recent: EventId = counted.log.rows[39_900].id.parse().unwrap();
        assert_eq!(anchor(&counted, recent).await.unwrap(), Some(39_901));
        assert_eq!(
            counted.served.load(std::sync::atomic::Ordering::Relaxed),
            BACKWARD_PAGE
        );
        let first: EventId = counted.log.rows[0].id.parse().unwrap();
        assert_eq!(anchor(&counted, first).await.unwrap(), Some(1));
        assert_eq!(anchor(&counted, EventId::new()).await.unwrap(), None);
    }

    #[tokio::test]
    async fn oldest_first_stops_at_the_cap_and_filters_by_context() {
        let log = log(2_500, |_| "tool.completed");
        let params = ListEventsParams {
            session_id: log.session,
            after_sequence: Some(5),
            turn_id: Some("turn_120".into()),
            ..Default::default()
        };
        assert_eq!(
            sequences(&select(&log, &params, 4).await.unwrap()),
            vec![1_201, 1_202, 1_203, 1_204]
        );
        let none = ListEventsParams {
            tool_name: Some("python".into()),
            ..params
        };
        assert!(select(&log, &none, 4).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn an_id_cursor_starts_after_that_event_and_an_unknown_one_reads_nothing() {
        let log = log(1_500, |_| "x");
        let params = ListEventsParams {
            session_id: log.session,
            since_id: Some(log.rows[1_199].id.parse().unwrap()),
            ..Default::default()
        };
        assert_eq!(
            sequences(&select(&log, &params, 2).await.unwrap()),
            vec![1_201, 1_202]
        );
        let unknown = ListEventsParams {
            since_id: Some(EventId::new()),
            ..params
        };
        assert!(select(&log, &unknown, 2).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_window_surrounds_its_anchor() {
        let log = log(30, |_| "x");
        let params = ListEventsParams {
            session_id: log.session,
            around_id: Some(log.rows[9].id.parse().unwrap()),
            window: Some(2),
            order_desc: true,
            ..Default::default()
        };
        assert_eq!(
            sequences(&select(&log, &params, usize::MAX).await.unwrap()),
            vec![8, 9, 10, 11, 12]
        );
    }

    #[tokio::test]
    async fn tags_match_nothing_and_search_reads_the_payload() {
        let log = log(5, |_| "x");
        let tagged = ListEventsParams {
            session_id: log.session,
            tags: vec!["t".into()],
            ..Default::default()
        };
        assert!(select(&log, &tagged, 10).await.unwrap().is_empty());
        let search = ListEventsParams {
            session_id: log.session,
            q: Some("\"N\":4".into()),
            ..Default::default()
        };
        assert_eq!(
            sequences(&select(&log, &search, 10).await.unwrap()),
            vec![4]
        );
    }

    /// A log of `n` rows of about `kb` KB each, as one model call writes.
    fn heavy(n: i32, kb: usize) -> Log {
        let mut log = log(n, |s| if s % 2 == 0 { "llm.generation" } else { "x" });
        for r in &mut log.rows {
            r.data = json!({ "n": r.sequence, "blob": "x".repeat(kb * 1024) });
        }
        log
    }

    fn held(rows: &[EventRow]) -> usize {
        rows.iter().map(json_bytes).sum()
    }

    // 2026-12-04: one events read without a limit on a long v2 session
    // held thousands of large rows and ran a server pod out of memory.
    #[tokio::test]
    async fn a_read_of_large_rows_holds_about_max_bytes_and_says_more() {
        let log = heavy(60, 300);
        let forward = ListEventsParams {
            session_id: log.session,
            ..Default::default()
        };
        let page = select_page(&log, &forward, 10_000).await.unwrap();
        assert!(page.more);
        assert_eq!(page.rows[0].sequence, 1);
        assert!(held(&page.rows) <= MAX_BYTES, "{}", held(&page.rows));
        assert!(page.rows.len() >= 10, "{}", page.rows.len());
        // The next page continues where this one stopped.
        let after = page.rows.last().unwrap().sequence;
        let next = ListEventsParams {
            after_sequence: Some(after),
            ..forward.clone()
        };
        let second = select_page(&log, &next, 10_000).await.unwrap();
        assert_eq!(second.rows[0].sequence, after + 1);

        // Newest first, with a filter the shard lacks and without one.
        for exclude in [vec!["y".to_owned()], vec![]] {
            let newest = ListEventsParams {
                order_desc: true,
                exclude_types: exclude,
                ..forward.clone()
            };
            let page = select_page(&log, &newest, 10_000).await.unwrap();
            assert!(page.more);
            assert_eq!(page.rows[0].sequence, 60);
            assert!(held(&page.rows) <= MAX_BYTES, "{}", held(&page.rows));
        }

        // A short read is whole.
        let short = ListEventsParams {
            after_sequence: Some(57),
            ..forward
        };
        let page = select_page(&log, &short, 10_000).await.unwrap();
        assert_eq!(sequences(&page.rows), vec![58, 59, 60]);
        assert!(!page.more);
    }

    #[tokio::test]
    async fn a_row_larger_than_the_bound_comes_back_alone() {
        let log = heavy(3, 5 * 1024);
        let params = ListEventsParams {
            session_id: log.session,
            ..Default::default()
        };
        let page = select_page(&log, &params, 10).await.unwrap();
        assert_eq!(sequences(&page.rows), vec![1]);
        assert!(page.more);
    }

    #[tokio::test]
    async fn context_measurement_skips_flat_and_legacy_compaction_calls_in_a_shards_log() {
        let mut log = log(6, |_| "llm.generation");
        log.rows[0].data = json!({"metadata":{"model":"old-main"}});
        log.rows[1].data = json!({"metadata":{"model":"last-main"}});
        let summary =
            json!({"metadata":{"request_options":{"metadata":{"purpose":"continuity_summary"}}}});
        log.rows[2].data = summary.clone();
        log.rows[3].data = json!({"type":"llm.generation","data":summary});
        let native =
            json!({"metadata":{"request_options":{"metadata":{"purpose":"context_compaction"}}}});
        log.rows[4].data = native.clone();
        log.rows[5].data = json!({"type":"llm.generation","data":native});
        let row = latest_context_generation_from(&log).await.unwrap().unwrap();
        assert_eq!(row.sequence, 2);
        assert_eq!(row.data["metadata"]["model"], "last-main");
    }

    #[tokio::test]
    async fn context_measurement_is_unavailable_outside_the_recent_generation_bound() {
        let mut log = log(130, |_| "llm.generation");
        for row in &mut log.rows[1..] {
            row.data = json!({"metadata":{"request_options":{"metadata":{"purpose":"continuity_summary"}}}});
        }
        assert!(
            latest_context_generation_from(&log)
                .await
                .unwrap()
                .is_none()
        );
    }
}
