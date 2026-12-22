//! A session's spend inputs (its model calls, failed turns, image results
//! and children) without reading its whole history on every ask.
//!
//! Decisions (2026-12-22, prod: every `get_session_info` of a 20k-40k-event
//! session returned no spend, because the control plane's 10 s deadline
//! passed while the `spend` read walked the whole log from sequence 1 and
//! put every payload back):
//! - Stored segments never change, so each one's spend part is folded once
//!   and kept (a checkpoint): when the shard writes the segment, from the
//!   events it already holds ([`record`]), or on first read for segments
//!   written before checkpoints existed. Parts live in memory and as small
//!   objects next to the session's other stored data
//!   (`sessions/{id}/spend/v1/...`), so a restart or another node reads ~a
//!   hundred bytes per segment instead of decoding it again. A compaction
//!   writes its merged segment through the same path, so it is
//!   checkpointed too. Only the resident tail, bounded by offloading, is
//!   folded on each read.
//! - Folding a segment runs in its own task, so a caller that gives up (the
//!   control plane stops waiting at 10 s) still leaves the part stored for
//!   the next read. Only a session whose history predates checkpoints can
//!   come back empty once, on its first read after this change.
//! - No payload is put back: the inputs are token counts, costs, model names
//!   and ids, none near the 256 KB offload threshold (`payload.rs`).
//! - Not replicated state: the parts are derived from immutable segments,
//!   so adding them needed no new command or protocol version.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};

use everruns_contracts::runtime::session_spend::{SpendInputs, spend_inputs};
use everruns_contracts::typed_id::SessionId;
use everruns_core::events::Event;
use serde::{Deserialize, Serialize};

use crate::sm::Shared;
use crate::store::{SegRef, Store};

/// The event types a spend fold reads; others are passed over undecoded
/// into the fold.
pub const SPEND_TYPES: [&str; 3] = ["llm.generation", "turn.failed", "tool.completed"];

/// Folded parts kept in memory, by key. Each is small; the cap bounds a
/// node that serves many long sessions.
const MEMORY_PARTS: usize = 20_000;

/// One stored segment's (or one slice of it) spend inputs.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Part {
    inputs: SpendInputs,
}

static PARTS: LazyLock<Mutex<HashMap<String, Arc<Part>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Stored events folded per session (the guard tests read it; per session
/// so tests running side by side do not see each other's reads).
#[cfg(test)]
static FOLDED: LazyLock<Mutex<HashMap<SessionId, u64>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

#[cfg(test)]
fn folded(session: SessionId) -> u64 {
    FOLDED.lock().unwrap().get(&session).copied().unwrap_or(0)
}

/// Where a part lives: the segment's identity and the slice folded.
fn part_key(session: SessionId, seg: &SegRef, from: i32, to: i32) -> String {
    let source = match seg.pack {
        Some(pack) => format!("p{pack}-{}-{}", seg.events.0, seg.events.1),
        None => format!("l{}-{}-{}", seg.branch, seg.from, seg.to),
    };
    format!("sessions/{session}/spend/v1/{source}.{from}-{to}.json")
}

fn remember(key: String, part: Arc<Part>) {
    let mut parts = PARTS.lock().unwrap_or_else(|e| e.into_inner());
    if parts.len() >= MEMORY_PARTS {
        // Rare and cheap to rebuild from the store: start over.
        parts.clear();
    }
    parts.insert(key, part);
}

fn add(total: &mut SpendInputs, part: &SpendInputs) {
    total.calls.extend(part.calls.iter().cloned());
    total.turns.extend(part.turns.iter().cloned());
    total
        .image_results
        .extend(part.image_results.iter().cloned());
    total.children.extend(part.children.iter().cloned());
}

/// The spend inputs of `events` (any types; others add nothing).
fn fold(events: &[Event]) -> SpendInputs {
    let mut inputs = spend_inputs(events);
    inputs.children = events
        .iter()
        .filter(|e| e.event_type == "tool.completed")
        .filter_map(crate::gateway_reads::child_session)
        .map(|(_, child)| child)
        .collect();
    inputs
}

/// The part for events `from..=to` of `seg`: memory, else the stored part,
/// else folded from the segment and stored.
async fn part(
    store: Store,
    session: SessionId,
    seg: SegRef,
    from: i32,
    to: i32,
) -> anyhow::Result<Arc<Part>> {
    let key = part_key(session, &seg, from, to);
    if let Some(part) = PARTS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&key)
        .cloned()
    {
        return Ok(part);
    }
    if let Ok(bytes) = store.get_object(&key).await
        && let Ok(part) = serde_json::from_slice::<Part>(&bytes)
    {
        let part = Arc::new(part);
        remember(key, part.clone());
        return Ok(part);
    }
    let events = store.segment_events_in(session, seg, from, to).await?;
    #[cfg(test)]
    {
        *FOLDED.lock().unwrap().entry(session).or_default() += events.len() as u64;
    }
    let part = Arc::new(Part {
        inputs: fold(&events),
    });
    // Best effort: a part that is not stored is folded again next time.
    match serde_json::to_vec(&*part) {
        Ok(bytes) => {
            if let Err(error) = store.put_object(&key, bytes).await {
                tracing::debug!(%session, %error, "spend part not stored");
            }
        }
        Err(error) => tracing::debug!(%session, %error, "spend part not encoded"),
    }
    remember(key, part.clone());
    Ok(part)
}

/// Checkpoint a segment being written: fold its events (already in
/// memory) into its part, keep it and store it in the background. A part
/// stored for a pack whose write then fails is never read (its key names
/// that pack), so it is harmless.
pub(crate) fn record(store: &Store, session: SessionId, seg: SegRef, events: &[Event]) {
    let key = part_key(session, &seg, seg.from, seg.to);
    let part = Arc::new(Part {
        inputs: fold(events),
    });
    remember(key.clone(), part.clone());
    let store = store.clone();
    tokio::spawn(async move {
        let stored = match serde_json::to_vec(&*part) {
            Ok(bytes) => store.put_object(&key, bytes).await,
            Err(error) => Err(error.into()),
        };
        if let Err(error) = stored {
            tracing::debug!(%session, %error, "spend checkpoint not stored");
        }
    });
}

impl Shared {
    /// The session's spend inputs: stored segments' parts plus a fold of
    /// the resident tail. `None` when the session is not in this shard.
    pub async fn spend_inputs(
        self: &Arc<Self>,
        session: SessionId,
    ) -> Option<anyhow::Result<SpendInputs>> {
        // The slices to read, walked as the event pages walk them: from
        // the cursor, the stored segment ending soonest past it.
        let (slices, resident) = {
            let state = self.state.read();
            let s = state.sessions.get(&session)?;
            let mut slices = Vec::new();
            let mut cursor = 0;
            while cursor < s.offloaded {
                let Some(seg) = s
                    .segments
                    .iter()
                    .filter(|seg| seg.to > cursor)
                    .min_by_key(|seg| seg.to)
                    .copied()
                else {
                    break;
                };
                let to = seg.to.min(s.offloaded);
                slices.push((seg, cursor + 1, to));
                cursor = to;
            }
            let resident: Vec<Event> = s
                .resident_after(s.offloaded)
                .iter()
                .filter(|e| SPEND_TYPES.contains(&e.event_type.as_str()))
                .cloned()
                .collect();
            (slices, resident)
        };
        let tasks: Vec<_> = slices
            .into_iter()
            .map(|(seg, from, to)| tokio::spawn(part(self.store.clone(), session, seg, from, to)))
            .collect();
        let mut total = SpendInputs::default();
        for task in tasks {
            match task.await {
                Ok(Ok(part)) => add(&mut total, &part.inputs),
                Ok(Err(error)) => return Some(Err(error)),
                Err(error) => return Some(Err(error.into())),
            }
        }
        add(&mut total, &fold(&resident));
        Some(Ok(total))
    }
}

/// `GET /shard/sessions/{session}/spend`: the session's spend inputs.
pub(crate) async fn spend(
    axum::extract::State(node): axum::extract::State<Arc<crate::node::Node>>,
    axum::extract::Path(session): axum::extract::Path<String>,
) -> Result<axum::Json<crate::api::Lookup<SpendInputs>>, (axum::http::StatusCode, String)> {
    let id = crate::api::parse(&session)?;
    match node.shared.spend_inputs(id).await {
        Some(Ok(inputs)) => Ok(axum::Json(crate::api::Lookup::Here(inputs))),
        Some(Err(error)) => Err((
            axum::http::StatusCode::SERVICE_UNAVAILABLE,
            error.to_string(),
        )),
        None => Ok(axum::Json(crate::api::lookup(&node, id, |_| {
            SpendInputs::default()
        }))),
    }
}

#[cfg(test)]
#[path = "spend_index_tests.rs"]
mod tests;
