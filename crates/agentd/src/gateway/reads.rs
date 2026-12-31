//! A session's reads for the control plane (data plane v2, step 11.6):
//! the views the control plane builds for a v1 session from its own
//! tables, served for a v2 session from the session's events here. The
//! Trace view is the first.
//!
//! Decisions:
//! - The trace rows come from the control plane's own fold
//!   (`everruns_core::session_trace`), run over the session's committed
//!   events on each read. A shard keeps no trace index, so an idle session
//!   costs nothing, and the rows are small next to the events. The control
//!   plane builds every Trace response from them, as it does for v1.
//! - Event payloads go out in their public form, as the session stream and
//!   the feed serve them, and only for the range the control plane asks.
//!   `log` pages through the whole log for an export, 1000 events a page.
//! - `storage` is the session's values and secret names, never a secret's
//!   value (`session_storage.rs`).
//! - THREAT[TM-TENANT]: each read is of one of the path org's sessions
//!   (`gateway_dp::owned_session`).

use everruns_contracts::error_causes::WithCauses as _;
use std::collections::VecDeque;
use std::sync::Arc;

use axum::http::StatusCode;
use everruns_contracts::dataplane::{SessionEventPage, SessionEventRow, SessionTraceRows};
use everruns_contracts::typed_id::SessionId;
use everruns_core::events::Event;
use everruns_core::session_trace::{TraceSnapshot, TraceWorkingSet, trace_event};
use serde_json::Value;

use crate::gateway::Gateway;

type ApiError = (StatusCode, String);

/// Events one `events` or `log` read returns at most.
const MAX_EVENTS: usize = everruns_contracts::dataplane::SESSION_EVENTS_MAX_ROWS;
/// Bytes of rows one `events` read returns at most.
const MAX_BYTES: usize = everruns_contracts::dataplane::SESSION_EVENTS_MAX_BYTES;

/// A declared session read on `session`, its query as sent.
pub async fn read(
    gateway: &Arc<Gateway>,
    session: SessionId,
    read: &str,
    query: Option<&str>,
) -> Result<Value, ApiError> {
    let json = |value: Result<Value, serde_json::Error>| {
        value.map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))
    };
    match read {
        "schedules" => {
            gateway
                .session_command(
                    session,
                    "schedules",
                    &serde_json::json!({"include_deleted": true}),
                )
                .await
        }
        // Whole-log folds read the log a byte-bounded page at a time and
        // keep only their narrow rows (2026-12-04: loading a long session's
        // whole log with its payloads can run a shard node out of memory).
        "cost" => match crate::gateway_v1::read_cost(gateway, session).await {
            // Checkpoints on the shard (`spend_index.rs`); a shard without
            // the route (mid-rollout) is walked, its other events skipped.
            Ok(inputs) => json(serde_json::to_value(inputs)),
            Err(error) => {
                tracing::debug!(%session, error = %error.1.with_causes(), "cost checkpoints unavailable, walking the log");
                let mut fold = everruns_contracts::runtime::session_cost::CostFold::default();
                crate::gateway_v1::each_event_page_of(
                    gateway,
                    session,
                    0,
                    i32::MAX,
                    &crate::spend_index::COST_TYPES,
                    |page| {
                        page.iter().for_each(|event| fold.push(event));
                        true
                    },
                )
                .await?;
                json(serde_json::to_value(fold.finish()))
            }
        },
        "trace" => match crate::gateway_v1::read_trace(gateway, session).await {
            // The shard goes on from its latest trace checkpoint
            // (`trace_index.rs`); a shard without the route (mid-rollout)
            // is walked.
            Ok(rows) => json(serde_json::to_value(rows)),
            Err(error) => {
                tracing::debug!(%session, error = %error.1.with_causes(), "trace checkpoints unavailable, walking the log");
                let mut fold = TraceFold::default();
                fold_log(gateway, session, |event| fold.push(event)).await?;
                json(serde_json::to_value(fold.finish()))
            }
        },
        // Spend inputs: model calls, failed turns, image results and the
        // children the session started; the control plane prices them.
        "spend" => {
            // The shard keeps each stored segment's part, so this reads the
            // resident tail only (`spend_index.rs`). A shard without the
            // route (mid-rollout) is walked, its other events skipped.
            match crate::gateway_v1::read_spend(gateway, session).await {
                Ok(inputs) => json(serde_json::to_value(inputs)),
                Err(error) => {
                    tracing::debug!(%session, error = %error.1.with_causes(), "spend index unavailable, walking the log");
                    let mut inputs =
                        everruns_contracts::runtime::session_spend::SpendInputs::default();
                    let mut trace = TraceFold::default();
                    crate::gateway_v1::each_event_page_of(
                        gateway,
                        session,
                        0,
                        i32::MAX,
                        &crate::spend_index::SPEND_TYPES,
                        |page| {
                            let part =
                                everruns_contracts::runtime::session_spend::spend_inputs(&page);
                            inputs.calls.extend(part.calls);
                            inputs.turns.extend(part.turns);
                            inputs.image_results.extend(part.image_results);
                            for event in &page {
                                trace.push_child(event);
                            }
                            true
                        },
                    )
                    .await?;
                    inputs.children = trace.children.into_iter().map(|(_, child)| child).collect();
                    json(serde_json::to_value(inputs))
                }
            }
        }
        "events" | "canonical-inputs" => {
            // THREAT[TM-SLACK-005]: only this link-authenticated, org-owned
            // read may preserve the exact input bound by CP provenance. Never
            // broaden the ordinary events/log projection or public history.
            let canonical = read == "canonical-inputs";
            let mut range = Range::parse(query)?;
            if canonical {
                range.types = vec![everruns_core::INPUT_MESSAGE.into()];
                if range.preview_chars.is_some() {
                    return Err((
                        StatusCode::BAD_REQUEST,
                        "canonical inputs cannot be previewed".into(),
                    ));
                }
            }
            if let Some(chars) = range.preview_chars {
                return json(serde_json::to_value(
                    crate::stream::event_previews::read(
                        gateway, session, range.from, range.to, chars,
                    )
                    .await?,
                ));
            }
            // Newest-first (2026-12-15): a read that wants the newest
            // `last` rows, or a few messages, walks back from the head a
            // window at a time and stops once it has them. Walking forward
            // from sequence 1 read a 35k-event session's whole log for every
            // Slack post, past the control plane's 10 s deadline.
            if range.last.is_some() || !range.messages.is_empty() {
                let events = newest_first(gateway, session, &range, canonical).await?;
                return if range.paged {
                    json(serde_json::to_value(SessionEventPage {
                        events,
                        more: false,
                    }))
                } else {
                    json(serde_json::to_value(events))
                };
            }
            // Paged (2026-12-01 prod OOM): only the matching rows and one
            // shard page are held, however long the history; the rows are
            // bounded by bytes as well as count (2026-12-04, one read of a
            // long session ran a server pod out of memory).
            let after = range.from.saturating_sub(1).max(0);
            let keep = range.last.map(|last| last.min(MAX_EVENTS));
            let mut rows: VecDeque<(SessionEventRow, usize)> = VecDeque::new();
            let mut bytes = 0usize;
            let mut more = false;
            crate::gateway_v1::each_event_page(gateway, session, after, range.to, |page| {
                for event in range.matching(&page) {
                    let Some(r) = event_row(event, canonical) else {
                        continue;
                    };
                    let size = crate::event_pages::json_size(event);
                    if keep.is_none()
                        && !rows.is_empty()
                        && (rows.len() >= MAX_EVENTS || bytes + size > MAX_BYTES)
                    {
                        more = true;
                        return false;
                    }
                    rows.push_back((r, size));
                    bytes += size;
                    if let Some(keep) = keep {
                        // Newest kept: drop the oldest past either bound.
                        while rows.len() > keep || (bytes > MAX_BYTES && rows.len() > 1) {
                            if let Some((_, dropped)) = rows.pop_front() {
                                bytes -= dropped;
                            }
                        }
                    }
                }
                true
            })
            .await?;
            let events: Vec<SessionEventRow> = rows.into_iter().map(|(r, _)| r).collect();
            if range.paged {
                json(serde_json::to_value(SessionEventPage { events, more }))
            } else {
                json(serde_json::to_value(events))
            }
        }
        "log" => {
            let after = log_after(query)?;
            let paged = flag(query, "paged");
            // Bounded by bytes as well as count; `more` says where a page
            // stopped (a gateway from before said so by a full page only).
            let mut events = Vec::new();
            let mut bytes = 0usize;
            let mut more = false;
            crate::gateway_v1::each_event_page(gateway, session, after, i32::MAX, |page| {
                for event in log_page(page) {
                    let size = crate::event_pages::json_size(&event);
                    if !events.is_empty()
                        && (events.len() >= MAX_EVENTS || bytes + size > MAX_BYTES)
                    {
                        more = true;
                        return false;
                    }
                    bytes += size;
                    events.push(event);
                }
                true
            })
            .await?;
            if paged {
                json(Ok(serde_json::json!({ "events": events, "more": more })))
            } else {
                json(serde_json::to_value(events))
            }
        }
        // Parts of the session's model-call prompts (`prompt_parts.rs`),
        // read from the object store by the shard that holds the session.
        "prompt-parts" | "retained-state" => {
            let gw = gateway.clone();
            let route = read.to_owned();
            let query = query.unwrap_or_default().to_owned();
            gateway
                .with_shard(session, |shard| {
                    let gw = gw.clone();
                    let query = query.clone();
                    let route = route.clone();
                    async move {
                        gw.call::<crate::api::Lookup<Value>>(
                            shard,
                            &format!("/shard/sessions/{session}/{route}?{query}"),
                            None,
                        )
                        .await
                    }
                })
                .await
        }
        // `sandbox` is the session's sandbox and work, for `sandboxes diagnose`.
        "storage" | "secrets" | "sandbox" => {
            let gw = gateway.clone();
            let read = read.to_owned();
            gateway
                .with_shard(session, |shard| {
                    let gw = gw.clone();
                    let read = read.clone();
                    async move {
                        gw.call::<crate::api::Lookup<Value>>(
                            shard,
                            &format!("/shard/sessions/{session}/{read}"),
                            None,
                        )
                        .await
                    }
                })
                .await
        }
        _ => Err((StatusCode::NOT_FOUND, format!("no session read {read}"))),
    }
}

/// Whether `query` sets `key=1`.
fn flag(query: Option<&str>, key: &str) -> bool {
    url::form_urlencoded::parse(query.unwrap_or_default().as_bytes())
        .any(|(k, v)| k == key && v == "1")
}

/// `?after=`: the sequence a `log` page starts after.
fn log_after(query: Option<&str>) -> Result<i32, ApiError> {
    url::form_urlencoded::parse(query.unwrap_or_default().as_bytes())
        .find(|(key, _)| key == "after")
        .map_or(Ok(0), |(_, value)| {
            value
                .parse::<i32>()
                .map(|after| after.max(0))
                .map_err(|_| (StatusCode::BAD_REQUEST, "invalid after".to_owned()))
        })
}

/// One page of a session's whole log (an export): its events, without
/// deltas, in their public form; a short page is the last.
fn log_page(events: Vec<Event>) -> Vec<Event> {
    events
        .into_iter()
        .filter(|e| !e.event_type.ends_with(".delta"))
        .take(MAX_EVENTS)
        .map(Event::into_public)
        .collect()
}

/// Every event of `session`'s committed log, in order, a byte-bounded page
/// at a time; only one page is held.
async fn fold_log(
    gateway: &Arc<Gateway>,
    session: SessionId,
    mut visit: impl FnMut(&Event),
) -> Result<(), ApiError> {
    crate::gateway_v1::each_event_page(gateway, session, 0, i32::MAX, |page| {
        page.iter().for_each(&mut visit);
        true
    })
    .await
}

/// A [`TraceFold`] as it stands after part of a log (`trace_index.rs`).
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub(crate) struct TraceFoldSnapshot {
    set: TraceSnapshot,
    children: Vec<(String, String)>,
}

/// The trace rows of a session, an event at a time in sequence order.
#[derive(Default)]
pub struct TraceFold {
    set: TraceWorkingSet,
    children: Vec<(String, String)>,
}

impl TraceFold {
    pub fn push(&mut self, event: &Event) {
        if let Some(slice) = trace_event(event) {
            self.set.apply(&slice);
        }
        self.push_child(event);
    }

    fn push_child(&mut self, event: &Event) {
        if event.event_type == "tool.completed"
            && let Some(child) = child_session(event)
        {
            self.children.push(child);
        }
    }

    /// What the fold holds, to go on from later ([`resume`](Self::resume)).
    pub(crate) fn snapshot(&self) -> TraceFoldSnapshot {
        TraceFoldSnapshot {
            set: self.set.snapshot(),
            children: self.children.clone(),
        }
    }

    pub(crate) fn resume(snapshot: TraceFoldSnapshot) -> Self {
        Self {
            set: TraceWorkingSet::resume(snapshot.set),
            children: snapshot.children,
        }
    }

    pub fn finish(self) -> SessionTraceRows {
        let (turn_count, mut turns, mut steps) = self.set.into_changes();
        turns.sort_by_key(|t| t.turn_no);
        steps.sort_by_key(|s| (s.turn_no, s.step_no));
        SessionTraceRows {
            turn_count,
            turns,
            steps,
            children: self.children,
        }
    }
}

/// The trace rows of a session whose committed events, in sequence order,
/// are `events`.
pub fn trace_rows(events: &[Event]) -> SessionTraceRows {
    let mut fold = TraceFold::default();
    for event in events {
        fold.push(event);
    }
    fold.finish()
}

/// `(tool call id, child session id)` of a finished call that started a
/// subagent: its result names the child (`delegation_result.rs`). The
/// control plane links a v1 call through its spawn handles instead.
pub(crate) fn child_session(event: &Event) -> Option<(String, String)> {
    let data = serde_json::to_value(&event.data).ok()?;
    let call = data["tool_call"]["id"]
        .as_str()
        .or_else(|| data["tool_call_id"].as_str())?
        .to_owned();
    let child = find_child(&data["result"], 0)
        .or_else(|| find_child(&data["tool_result"], 0))?
        .parse::<SessionId>()
        .ok()?;
    Some((call, child.to_string()))
}

/// The first `child_session_id` in `value`, looking into JSON text too.
fn find_child(value: &Value, depth: usize) -> Option<String> {
    if depth > 6 {
        return None;
    }
    match value {
        Value::Object(map) => map
            .get("child_session_id")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .or_else(|| map.values().find_map(|v| find_child(v, depth + 1))),
        Value::Array(items) => items.iter().find_map(|v| find_child(v, depth + 1)),
        Value::String(text) if text.contains("child_session_id") => {
            serde_json::from_str::<Value>(text)
                .ok()
                .and_then(|v| find_child(&v, depth + 1))
        }
        _ => None,
    }
}

/// `?from=&to=&types=&messages=&last=`: an inclusive sequence range, of
/// some event types (comma separated; all when absent), carrying one of
/// some messages (by message id; any when absent), the newest `last` of
/// them.
#[derive(Debug, PartialEq)]
struct Range {
    preview_chars: Option<usize>,
    from: i32,
    to: i32,
    types: Vec<String>,
    messages: Vec<String>,
    last: Option<usize>,
    /// `paged=1`: answer a [`SessionEventPage`] (rows and `more`).
    paged: bool,
}

impl Range {
    fn parse(query: Option<&str>) -> Result<Self, ApiError> {
        let mut range = Self {
            preview_chars: None,
            from: 1,
            to: i32::MAX,
            types: Vec::new(),
            messages: Vec::new(),
            last: None,
            paged: false,
        };
        for (key, value) in url::form_urlencoded::parse(query.unwrap_or_default().as_bytes()) {
            let bound = || {
                value
                    .parse::<i32>()
                    .map_err(|_| (StatusCode::BAD_REQUEST, format!("invalid {key}")))
            };
            match key.as_ref() {
                "preview_chars" => {
                    range.preview_chars = Some(usize::try_from(bound()?).unwrap_or(0))
                }
                "from" => range.from = bound()?,
                "to" => range.to = bound()?,
                "types" => range.types = value.split(',').map(str::to_owned).collect(),
                "messages" => range.messages = value.split(',').map(str::to_owned).collect(),
                "last" => range.last = Some(usize::try_from(bound()?).unwrap_or(0)),
                "paged" => range.paged = value == "1",
                _ => {}
            }
        }
        Ok(range)
    }

    fn carries_message(&self, event: &Event) -> bool {
        message_id(event).is_some_and(|id| self.messages.contains(&id))
    }

    fn matching<'a>(&'a self, events: &'a [Event]) -> impl Iterator<Item = &'a Event> + 'a {
        events
            .iter()
            .filter(|e| {
                e.sequence
                    .is_some_and(|s| (self.from..=self.to).contains(&s))
            })
            .filter(|e| !e.event_type.ends_with(".delta"))
            .filter(|e| self.types.is_empty() || self.types.contains(&e.event_type))
            .filter(|e| self.messages.is_empty() || self.carries_message(e))
    }

    /// The events in range, without deltas, in their public form.
    #[cfg(test)]
    fn select(&self, events: &[Event]) -> Vec<SessionEventRow> {
        let chosen: Vec<&Event> = self.matching(events).collect();
        let skip = self
            .last
            .map_or(0, |last| chosen.len().saturating_sub(last));
        chosen
            .into_iter()
            .skip(skip)
            .take(MAX_EVENTS)
            .filter_map(row)
            .collect()
    }
}

/// Sequences one newest-first window reads before checking whether it has
/// what it was asked for.
pub(crate) const NEWEST_FIRST_WINDOW: i32 = 2_000;

/// The first newest-first window. Decision (2026-12-18): a read wanting the
/// newest few rows started with a full 2,000-event window, so on a session
/// whose recent events sit in one large stored segment it paged that
/// segment several times (every 4 MiB page reloads it) before answering;
/// Housekeeping's `events?limit=3` took over two minutes after a cell
/// restart. Windows now start here and grow fourfold up to the full size,
/// so a newest read touches only the tail it needs.
pub(crate) const NEWEST_FIRST_START: i32 = 32;

/// The session's last committed sequence (`SessionView::last_sequence`).
pub(crate) async fn last_sequence(
    gateway: &Arc<Gateway>,
    session: SessionId,
) -> Result<i32, ApiError> {
    use crate::api::{Lookup, SessionView};
    let gw = gateway.clone();
    let view = gateway
        .with_shard(session, |shard| {
            let gw = gw.clone();
            async move {
                gw.call::<Lookup<SessionView>>(shard, &format!("/shard/sessions/{session}"), None)
                    .await
            }
        })
        .await?;
    Ok(view.last_sequence)
}

/// The rows of `range` that a `last` or `messages` read wants, oldest
/// first, read back from the head a window at a time.
async fn newest_first(
    gateway: &Arc<Gateway>,
    session: SessionId,
    range: &Range,
    canonical: bool,
) -> Result<Vec<SessionEventRow>, ApiError> {
    let head = last_sequence(gateway, session).await?;
    newest_first_from(
        range,
        canonical,
        head,
        NEWEST_FIRST_WINDOW,
        |lo, hi| async move {
            let mut events = Vec::new();
            crate::gateway_v1::each_event_page(
                gateway,
                session,
                lo.saturating_sub(1),
                hi,
                |page| {
                    events.extend(range.matching(&page).cloned());
                    true
                },
            )
            .await?;
            Ok(events)
        },
    )
    .await
}

/// [`newest_first`] over any reader of `lo..=hi`: it stops once it holds
/// `last` rows, or a row for every asked message, so the cost follows how
/// far back the answer is, not the length of the log.
async fn newest_first_from<F, Fut>(
    range: &Range,
    canonical: bool,
    head: i32,
    window: i32,
    mut read: F,
) -> Result<Vec<SessionEventRow>, ApiError>
where
    F: FnMut(i32, i32) -> Fut,
    Fut: std::future::Future<Output = Result<Vec<Event>, ApiError>>,
{
    let keep = range.last.map_or(MAX_EVENTS, |last| last.min(MAX_EVENTS));
    let wants_all_messages = range.last.is_none() && !range.messages.is_empty();
    let mut hi = range.to.min(head);
    let mut size = NEWEST_FIRST_START.min(window);
    // Newest first while collecting; reversed at the end.
    let mut rows: Vec<SessionEventRow> = Vec::new();
    let mut bytes = 0usize;
    let mut found = std::collections::HashSet::new();
    'windows: while hi >= range.from && keep > 0 {
        let lo = hi.saturating_sub(size - 1).max(range.from);
        let events = read(lo, hi).await?;
        for event in events.iter().rev() {
            if !range.matching(std::slice::from_ref(event)).any(|_| true) {
                continue;
            }
            let Some(r) = event_row(event, canonical) else {
                continue;
            };
            let size = crate::event_pages::json_size(event);
            if rows.len() >= keep || (!rows.is_empty() && bytes + size > MAX_BYTES) {
                break 'windows;
            }
            if wants_all_messages && let Some(id) = message_id(event) {
                found.insert(id);
            }
            rows.push(r);
            bytes += size;
        }
        if rows.len() >= keep
            || (wants_all_messages && range.messages.iter().all(|m| found.contains(m)))
            || lo <= range.from
        {
            break;
        }
        hi = lo - 1;
        size = size.saturating_mul(4).min(window);
    }
    rows.reverse();
    Ok(rows)
}

/// The id of the message an input or completed output event carries.
fn message_id(event: &Event) -> Option<String> {
    match &event.data {
        everruns_core::events::EventData::InputMessage(data) => Some(data.message.id.to_string()),
        everruns_core::events::EventData::OutputMessageCompleted(data) => {
            Some(data.message.id.to_string())
        }
        _ => None,
    }
}

/// An event as a public row.
#[cfg(test)]
fn row(e: &Event) -> Option<SessionEventRow> {
    event_row(e, false)
}

fn event_row(e: &Event, canonical: bool) -> Option<SessionEventRow> {
    if canonical && !matches!(e.data, everruns_core::events::EventData::InputMessage(_)) {
        return None;
    }
    let mut public = serde_json::to_value(e.clone().into_public()).ok()?;
    if canonical {
        // The seal binds ALL admitted content, metadata and external actor.
        // Restoring only the encrypted stamp after projection would not match.
        public["data"] = serde_json::to_value(&e.data).ok()?;
    }
    Some(SessionEventRow {
        id: e.id.to_string(),
        sequence: e.sequence?,
        event_type: e.event_type.clone(),
        ts: e.ts,
        context: public["context"].clone(),
        data: public["data"].clone(),
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use everruns_contracts::typed_id::{MessageId, TurnId};
    use everruns_core::events::EventContext;
    use serde_json::json;

    use super::*;

    fn turn(session: SessionId, turn: TurnId, kind: &str, sequence: i32) -> Event {
        let data = json!({ "turn_id": turn, "iterations": 1, "duration_ms": 5,
                           "input_message_id": MessageId::new() });
        let data = match kind {
            "turn.completed" => everruns_core::events::EventData::TurnCompleted(
                serde_json::from_value(data).unwrap(),
            ),
            _ => {
                everruns_core::events::EventData::TurnStarted(serde_json::from_value(data).unwrap())
            }
        };
        let mut event = Event::new(session, EventContext::turn(turn, MessageId::new()), data);
        event.sequence = Some(sequence);
        event
    }

    #[test]
    fn canonical_input_preserves_the_sealed_body_without_broadening_public_rows() {
        use everruns_contracts::runtime::message::RuntimeMessage;
        use everruns_core::events::InputMessageData;
        let mut message = RuntimeMessage::user("reply in the earlier thread");
        message.metadata = Some(std::collections::HashMap::from([
            (
                "everruns_trusted_provenance".into(),
                json!("opaque-cp-seal"),
            ),
            ("_channel_id".into(), json!("private-channel")),
            ("participant_id".into(), json!("private-participant")),
            ("slack_ts".into(), json!("1.2")),
        ]));
        let mut input = Event::new(
            SessionId::new(),
            EventContext::empty(),
            InputMessageData::new(message),
        );
        input.sequence = Some(7);
        let original = serde_json::to_value(&input.data).unwrap();
        let canonical = event_row(&input, true).unwrap();
        assert_eq!(canonical.data, original);
        assert_eq!(canonical.sequence, 7);
        assert_eq!(canonical.id, input.id.to_string());
        let public = row(&input).unwrap();
        assert!(
            public.data["message"]["metadata"]
                .get("everruns_trusted_provenance")
                .is_none()
        );
        assert!(
            public.data["message"]["metadata"]
                .get("_channel_id")
                .is_none()
        );
        assert!(
            event_row(
                &turn(input.session_id, TurnId::new(), "turn.completed", 8),
                true
            )
            .is_none()
        );
    }

    fn input(session: SessionId, sequence: i32) -> Event {
        use everruns_contracts::runtime::message::RuntimeMessage;
        let mut event = Event::new(
            session,
            EventContext::empty(),
            everruns_core::events::InputMessageData::new(RuntimeMessage::user("hi")),
        );
        event.sequence = Some(sequence);
        event
    }

    /// A long log, read newest-first by windows of 10, recording the
    /// windows asked for.
    async fn walk(log: &[Event], query: &str) -> (Vec<SessionEventRow>, Vec<(i32, i32)>) {
        let range = Range::parse(Some(query)).unwrap();
        let mut reads = Vec::new();
        let head = log.last().and_then(|e| e.sequence).unwrap();
        let rows = newest_first_from(&range, true, head, 10, |lo, hi| {
            reads.push((lo, hi));
            let window: Vec<Event> = log
                .iter()
                .filter(|e| e.sequence.is_some_and(|s| (lo..=hi).contains(&s)))
                .cloned()
                .collect();
            async move { Ok(window) }
        })
        .await
        .unwrap();
        (rows, reads)
    }

    #[tokio::test]
    async fn a_newest_read_of_a_long_log_reads_only_the_newest_window() {
        // 2026-12-15: every Slack post of a 35k-event session read the whole
        // log forward and missed its 10 s deadline. Every 5th event is an input.
        let session = SessionId::new();
        let id = TurnId::new();
        let log: Vec<Event> = (1..=10_000)
            .map(|seq| {
                if seq % 5 == 0 {
                    input(session, seq)
                } else {
                    turn(session, id, "turn.started", seq)
                }
            })
            .collect();

        let (rows, reads) = walk(&log, "types=input.message&last=1").await;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].sequence, 10_000);
        assert_eq!(reads, vec![(9_991, 10_000)]);

        // A few rows past one window: two windows, oldest first.
        let (rows, reads) = walk(&log, "types=input.message&last=3&to=9998").await;
        assert_eq!(
            rows.iter().map(|r| r.sequence).collect::<Vec<_>>(),
            vec![9_985, 9_990, 9_995]
        );
        assert_eq!(reads, vec![(9_989, 9_998), (9_979, 9_988)]);

        // A message: stops at the window that holds it.
        let wanted = log[9_949].clone();
        let id = message_id(&wanted).unwrap();
        let (rows, reads) = walk(&log, &format!("messages={id}")).await;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].sequence, 9_950);
        assert_eq!(reads.len(), 6);

        // `from` bounds the walk, and a missing message reads back to it.
        let (rows, reads) = walk(&log, "messages=message_missing&from=9981").await;
        assert!(rows.is_empty());
        assert_eq!(reads.last(), Some(&(9_981, 9_990)));
    }

    #[tokio::test]
    async fn a_newest_read_starts_small_and_grows_its_window() {
        // 2026-12-18: `limit=3` on Housekeeping read a 2,000-event window
        // first. Now it reads 32, then 128, 512, 2,000 at most.
        let session = SessionId::new();
        let id = TurnId::new();
        let log: Vec<Event> = (1..=10_000)
            .map(|seq| {
                if seq == 9_000 {
                    input(session, seq)
                } else {
                    turn(session, id, "turn.started", seq)
                }
            })
            .collect();
        let range = Range::parse(Some("last=3")).unwrap();
        let mut reads = Vec::new();
        let rows = newest_first_from(&range, false, 10_000, NEWEST_FIRST_WINDOW, |lo, hi| {
            reads.push((lo, hi));
            let window: Vec<Event> = log
                .iter()
                .filter(|e| e.sequence.is_some_and(|s| (lo..=hi).contains(&s)))
                .cloned()
                .collect();
            async move { Ok(window) }
        })
        .await
        .unwrap();
        assert_eq!(rows.len(), 3);
        assert_eq!(reads, vec![(9_969, 10_000)]);

        let range = Range::parse(Some("types=input.message&last=1")).unwrap();
        let mut reads = Vec::new();
        let rows = newest_first_from(&range, true, 10_000, NEWEST_FIRST_WINDOW, |lo, hi| {
            reads.push((lo, hi));
            let window: Vec<Event> = log
                .iter()
                .filter(|e| e.sequence.is_some_and(|s| (lo..=hi).contains(&s)))
                .cloned()
                .collect();
            async move { Ok(window) }
        })
        .await
        .unwrap();
        assert_eq!(rows[0].sequence, 9_000);
        assert_eq!(
            reads,
            vec![
                (9_969, 10_000),
                (9_841, 9_968),
                (9_329, 9_840),
                (7_329, 9_328)
            ]
        );
    }

    #[test]
    fn a_turn_becomes_a_trace_row() {
        let session = SessionId::new();
        let id = TurnId::new();
        let events = [
            turn(session, id, "turn.started", 1),
            turn(session, id, "turn.completed", 2),
        ];
        let rows = trace_rows(&events);
        assert_eq!(rows.turn_count, 1);
        assert_eq!(rows.turns.len(), 1);
        assert_eq!(rows.turns[0].turn_id, id.uuid());
        assert_eq!(rows.turns[0].status, "completed");
        assert_eq!(rows.turns[0].end_sequence, Some(2));
    }

    #[test]
    fn a_range_selects_by_sequence() {
        let session = SessionId::new();
        let id = TurnId::new();
        let events = [
            turn(session, id, "turn.started", 1),
            turn(session, id, "turn.completed", 2),
        ];
        let range = Range::parse(Some("from=2&to=9")).unwrap();
        let rows = range.select(&events);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].sequence, 2);
        assert_eq!(rows[0].event_type, "turn.completed");
        assert!(Range::parse(Some("from=x")).is_err());
        let newest = Range::parse(Some("types=turn.started,turn.completed&last=1")).unwrap();
        assert_eq!(newest.select(&events)[0].sequence, 2);
        let started = Range::parse(Some("types=turn.started")).unwrap();
        assert_eq!(started.select(&events)[0].sequence, 1);
        let messages = Range::parse(Some("messages=message_x")).unwrap();
        assert!(messages.select(&events).is_empty());
    }

    #[test]
    fn a_log_page_is_bounded_and_public() {
        let session = SessionId::new();
        let id = TurnId::new();
        let events: Vec<Event> = (1..=1_200)
            .map(|seq| turn(session, id, "turn.started", seq))
            .collect();
        let page = log_page(events);
        assert_eq!(page.len(), MAX_EVENTS);
        assert_eq!(page[0].sequence, Some(1));
        assert_eq!(log_after(Some("after=7")).unwrap(), 7);
        assert_eq!(log_after(None).unwrap(), 0);
        assert!(log_after(Some("after=x")).is_err());
    }

    #[test]
    fn a_spawn_result_names_its_child() {
        let child = SessionId::new();
        let text = json!({ "child_session_id": child.to_string(), "status": "done" }).to_string();
        assert_eq!(
            find_child(&json!({ "content": [{ "text": text }] }), 0),
            Some(child.to_string())
        );
        assert_eq!(find_child(&json!({ "nothing": 1 }), 0), None);
    }
}
