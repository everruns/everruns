//! Byte-bounded pages of a session's events, for readers that walk a long
//! history (the control plane's `events` and `log` reads).
//!
//! Decision (2026-12-01 prod OOM): a reader that replays a long history
//! pages through it instead of [`Shared::read_events`], which holds the whole
//! tail at once. A 300 MB session replayed from 0 put ~2x its size on the
//! shard (a recovering channel delivery); a page holds one segment's events
//! at most, plus one page.

use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use everruns_contracts::typed_id::SessionId;
use everruns_core::events::Event;
use serde::Deserialize;

use crate::api::{After, Lookup, lookup, parse};
use crate::node::Node;
use crate::sm::Shared;

impl Shared {
    /// One page of the session's events in `after+1..=to`, payloads put
    /// back: whole events in order until about `max_bytes` of them (their
    /// JSON size) are gathered, at least one. `more` when events in range
    /// remain. `None` when the session is not in this shard.
    pub async fn read_events_page(
        self: &Arc<Self>,
        session: SessionId,
        after: i32,
        to: i32,
        max_bytes: usize,
    ) -> Option<anyhow::Result<EventPage>> {
        self.read_events_page_of(session, after, to, max_bytes, None)
            .await
    }

    /// [`Self::read_events_page`] holding only events whose type is in
    /// `types` (all when `None`). Others are passed over before their
    /// payloads are put back, so they cost neither blob reads nor page
    /// bytes.
    ///
    /// Decision (2026-12-19): the messages list wants two event types out
    /// of a whole session; on prod's 4,600-event canary session each turn's
    /// `llm.generation` carries ~280 KB of prompt references, so resolving
    /// and shipping them made the list take ~5 s.
    pub async fn read_events_page_of(
        self: &Arc<Self>,
        session: SessionId,
        after: i32,
        to: i32,
        max_bytes: usize,
        types: Option<Arc<[String]>>,
    ) -> Option<anyhow::Result<EventPage>> {
        let permit = match crate::storage::read_cpu::operation_permit().await {
            Ok(permit) => permit,
            Err(error) => return Some(Err(error)),
        };
        let shared = self.clone();
        let runtime = tokio::runtime::Handle::current();
        match tokio::task::spawn_blocking(move || {
            let _permit = permit;
            runtime.block_on(shared.read_events_page_inner(
                session,
                after,
                to,
                max_bytes,
                types.as_deref(),
            ))
        })
        .await
        {
            Ok(page) => page,
            Err(error) => Some(Err(error.into())),
        }
    }

    async fn read_events_page_inner(
        &self,
        session: SessionId,
        after: i32,
        to: i32,
        max_bytes: usize,
        types: Option<&[String]>,
    ) -> Option<anyhow::Result<EventPage>> {
        let blobs = self.blob_owner(session);
        let mut page = EventPage::default();
        let mut bytes = 0usize;
        let mut cursor = after.max(0);
        loop {
            if cursor >= to {
                return Some(Ok(page));
            }
            // Re-read each round: an offload can move resident events into
            // the store between rounds.
            let (offloaded, segments, resident) = {
                let state = self.state.read();
                let s = state.sessions.get(&session)?;
                // Clone at most one resident event, with no JSON sizing under
                // the state guard. Event payloads cannot be borrowed past it.
                let resident = if cursor >= s.offloaded {
                    s.resident_after(cursor)
                        .first()
                        .filter(|e| e.sequence.is_some_and(|q| q <= to))
                        .cloned()
                        .into_iter()
                        .collect()
                } else {
                    Vec::new()
                };
                let segments: Vec<_> = s
                    .segments
                    .iter()
                    .filter(|seg| seg.to > cursor)
                    .min_by_key(|seg| seg.to)
                    .copied()
                    .into_iter()
                    .collect();
                (s.offloaded, segments, resident)
            };
            let (chunk, end) = if cursor >= offloaded {
                (resident, to)
            } else {
                // One segment at a time: the first one past the cursor.
                let end = segments
                    .iter()
                    .filter(|s| s.to > cursor)
                    .map(|s| s.to)
                    .min()
                    .unwrap_or(offloaded)
                    .min(offloaded)
                    .min(to);
                match self.store.load(session, &segments, cursor + 1, end).await {
                    Ok(events) => (events, end),
                    Err(error) => return Some(Err(error)),
                }
            };
            let resident_round = cursor >= offloaded;
            if resident_round && chunk.is_empty() {
                return Some(Ok(page));
            }
            for event in chunk {
                if types.is_some_and(|types| !types.contains(&event.event_type)) {
                    cursor = event.sequence.unwrap_or(cursor);
                    continue;
                }
                let mut one = vec![event];
                if let Some(owner) = &blobs
                    && let Err(error) =
                        crate::payload::resolve_in_worker(&self.store, owner.as_deref(), &mut one)
                            .await
                {
                    return Some(Err(error));
                }
                let Some(event) = one.pop() else {
                    return Some(Err(anyhow::anyhow!("resolved event disappeared")));
                };
                let size = json_size(&event);
                if !page.events.is_empty() && bytes.saturating_add(size) > max_bytes {
                    page.more = true;
                    return Some(Ok(page));
                }
                bytes = bytes.saturating_add(size);
                cursor = event.sequence.unwrap_or(cursor);
                page.events.push(event);
                if bytes >= max_bytes {
                    page.more = self.has_after(session, cursor, to);
                    return Some(Ok(page));
                }
            }
            if !resident_round {
                cursor = end;
            }
        }
    }

    /// Whether the session holds a committed event in `after+1..=to`.
    fn has_after(&self, session: SessionId, after: i32, to: i32) -> bool {
        self.state
            .read()
            .sessions
            .get(&session)
            .is_some_and(|s| after < to && after < s.offloaded + s.events.len() as i32)
    }
}

/// One page of a session's events ([`Shared::read_events_page`]).
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct EventPage {
    pub events: Vec<Event>,
    /// Events in the requested range remain after this page.
    pub more: bool,
}

/// The bytes a page reader counts for an event: its JSON size.
pub(crate) fn json_size(event: &Event) -> usize {
    crate::payload::encoded_len(event)
}

/// Bytes a shard event page holds at most (one larger event still makes a
/// page of its own); the control plane's event pages use the same bound.
pub const EVENT_PAGE_BYTES: usize = 4 << 20;

pub(crate) async fn events(
    State(node): State<Arc<Node>>,
    Path(session): Path<String>,
    Query(after): Query<After>,
) -> Result<Json<Lookup<Vec<Event>>>, (StatusCode, String)> {
    let id = parse(&session)?;
    match node.shared.read_events(id, after.after.max(0)).await {
        Some(Ok(mut events)) => {
            node.shared
                .resolved(id, &mut events)
                .await
                .map_err(|error| (StatusCode::SERVICE_UNAVAILABLE, error.to_string()))?;
            Ok(Json(Lookup::Here(events)))
        }
        Some(Err(error)) => Err((StatusCode::SERVICE_UNAVAILABLE, error.to_string())),
        None => Ok(Json(lookup(&node, id, |_| Vec::new()))),
    }
}

#[derive(Deserialize)]
pub struct PageQuery {
    #[serde(default)]
    pub after: i32,
    #[serde(default = "page_to")]
    pub to: i32,
    #[serde(default = "page_bytes")]
    pub max_bytes: usize,
    /// Comma-separated event types to hold; all when absent.
    #[serde(default)]
    pub types: Option<String>,
}

fn page_to() -> i32 {
    i32::MAX
}

fn page_bytes() -> usize {
    EVENT_PAGE_BYTES
}

/// `types=a,b` as a type set; `None` (every type) when absent or empty.
fn page_types(raw: Option<&str>) -> Option<Arc<[String]>> {
    let types: Vec<String> = raw?
        .split(',')
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_owned)
        .collect();
    (!types.is_empty()).then(|| types.into())
}

/// One byte-bounded page of the session's events in `after+1..=to`,
/// payloads put back (`Shared::read_events_page`).
pub(crate) async fn page(
    State(node): State<Arc<Node>>,
    Path(session): Path<String>,
    Query(q): Query<PageQuery>,
) -> Result<Json<Lookup<EventPage>>, (StatusCode, String)> {
    let id = parse(&session)?;
    let max_bytes = q.max_bytes.clamp(1, EVENT_PAGE_BYTES);
    match node
        .shared
        .read_events_page_of(id, q.after, q.to, max_bytes, page_types(q.types.as_deref()))
        .await
    {
        Some(Ok(page)) => Ok(Json(Lookup::Here(page))),
        Some(Err(error)) => Err((StatusCode::SERVICE_UNAVAILABLE, error.to_string())),
        None => Ok(Json(lookup(&node, id, |_| EventPage::default()))),
    }
}

#[cfg(test)]
mod tests {
    /// A long history pages through, a few events at a time: stored
    /// segments load one at a time, the resident tail follows, every event
    /// comes once and in order, and `more` ends at the range's end.
    #[tokio::test]
    async fn event_pages_cover_stored_and_resident_history_in_bounded_steps() {
        use crate::state::SessionState;
        use crate::store::Store;
        use everruns_contracts::typed_id::SessionId;
        use everruns_core::events::{Event, EventContext, SessionActivatedData};

        let session = SessionId::new();
        let events: Vec<Event> = (1..=30)
            .map(|seq| {
                let mut e = Event::new(
                    session,
                    EventContext::default(),
                    SessionActivatedData {
                        turn_id: everruns_contracts::typed_id::TurnId::new(),
                        input_message_id: everruns_contracts::typed_id::MessageId::new(),
                    },
                );
                e.sequence = Some(seq);
                e
            })
            .collect();
        let one = super::json_size(&events[0]);
        let store = Store::open("memory://").unwrap();
        let a = store.put_segment(session, &events[..10], 0).await.unwrap();
        let b = store
            .put_segment(session, &events[10..20], 0)
            .await
            .unwrap();
        let shared = crate::sm::Shared::new(store, 0);
        shared.state.write().sessions.insert(
            session,
            SessionState {
                offloaded: 20,
                segments: vec![a, b],
                events: events[20..].to_vec(),
                ..Default::default()
            },
        );

        // About four events a page.
        let cap = one * 4 + one / 2;
        let mut seen = Vec::new();
        let mut cursor = 0;
        let mut pages = 0;
        loop {
            let page = shared
                .read_events_page(session, cursor, i32::MAX, cap)
                .await
                .unwrap()
                .unwrap();
            pages += 1;
            assert!(!page.events.is_empty() && page.events.len() <= 5);
            seen.extend(page.events.iter().map(|e| e.sequence.unwrap()));
            cursor = *seen.last().unwrap();
            if !page.more {
                break;
            }
        }
        assert_eq!(seen, (1..=30).collect::<Vec<_>>());
        assert!(pages >= 6, "{pages} pages");

        // A range end inside the stored part ends the pages there.
        let page = shared
            .read_events_page(session, 5, 8, 1 << 20)
            .await
            .unwrap()
            .unwrap();
        let got: Vec<_> = page.events.iter().map(|e| e.sequence.unwrap()).collect();
        assert_eq!(got, vec![6, 7, 8]);
        assert!(!page.more);
        // A tiny cap still returns one event.
        let page = shared
            .read_events_page(session, 25, i32::MAX, 1)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(page.events.len(), 1);
        assert!(page.more);
        // An unknown session is not here.
        assert!(
            shared
                .read_events_page(SessionId::new(), 0, 9, 1)
                .await
                .is_none()
        );

        // A type filter passes over other events, stored and resident, at
        // no page cost: none match, so one call walks the whole range.
        let of = |types: &[&str]| -> Option<std::sync::Arc<[String]>> {
            Some(types.iter().map(|t| t.to_string()).collect())
        };
        let page = shared
            .read_events_page_of(session, 0, i32::MAX, cap, of(&["input.message"]))
            .await
            .unwrap()
            .unwrap();
        assert!(page.events.is_empty());
        assert!(!page.more);
        // Matching events still page within the byte cap.
        let page = shared
            .read_events_page_of(session, 3, i32::MAX, cap, of(&["session.activated"]))
            .await
            .unwrap()
            .unwrap();
        let got: Vec<_> = page.events.iter().map(|e| e.sequence.unwrap()).collect();
        assert_eq!(got, vec![4, 5, 6, 7]);
        assert!(page.more);
    }

    #[test]
    fn page_types_reads_a_comma_list() {
        assert!(super::page_types(None).is_none());
        assert!(super::page_types(Some(" , ")).is_none());
        let types = super::page_types(Some("input.message, output.message.completed")).unwrap();
        assert_eq!(
            &*types,
            &[
                "input.message".to_string(),
                "output.message.completed".to_string()
            ]
        );
    }
}

#[cfg(test)]
mod cpu_tests {
    use super::*;
    use crate::{state::SessionState, store::Store};
    use everruns_core::events::{EventContext, InputMessageData};
    #[tokio::test(flavor = "current_thread")]
    async fn jumbo_stored_page_decode_and_payload_resolution_leave_heartbeat_running() {
        for blobs in [false, true] {
            let session = SessionId::new();
            let store = Store::open("memory://").unwrap();
            let text = if blobs {
                let bytes = vec![b'x'; 32 << 20];
                let hash = store.put_blob(None, bytes).await.unwrap();
                crate::payload::reference(&hash, 32 << 20)
            } else {
                "x".repeat(32 << 20)
            };
            let mut original = Event::new(
                session,
                EventContext::empty(),
                InputMessageData::new(everruns_core::RuntimeMessage::user(text)),
            );
            original.sequence = Some(1);
            let segment = store.put_segment(session, &[original], 0).await.unwrap();
            let shared = Shared::new(store, 0);
            shared.state.write().sessions.insert(
                session,
                SessionState {
                    blobs,
                    offloaded: 1,
                    segments: vec![segment],
                    ..Default::default()
                },
            );
            let (stop, mut stopped) = tokio::sync::oneshot::channel();
            let ticks = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let observed = ticks.clone();
            let heartbeat = tokio::spawn(async move {
                loop {
                    tokio::select! {
                        _ = &mut stopped => break,
                        _ = tokio::time::sleep(std::time::Duration::from_millis(1)) => {
                            observed.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        }
                    }
                }
            });
            let page = shared
                .read_events_page(session, 0, 1, 4 << 20)
                .await
                .unwrap()
                .unwrap();
            stop.send(()).unwrap();
            heartbeat.await.unwrap();
            assert_eq!(page.events.len(), 1);
            assert!(!page.more);
            assert!(
                ticks.load(std::sync::atomic::Ordering::Relaxed) > 0,
                "current-thread heartbeat must execute during actual jumbo decode/JSON sizing"
            );
        }
    }
}
