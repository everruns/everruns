//! A session's spend inputs (its model calls, failed turns, image results
//! and children) and cost inputs (the Cost tab: model calls and turn
//! origins) without reading its whole history on every ask.
//!
//! Decisions (2026-12-22, prod: every `get_session_info` of a 20k-40k-event
//! session returned no spend, because the control plane's 10 s deadline
//! passed while the `spend` read walked the whole log from sequence 1 and
//! put every payload back):
//! - Stored segments never change, so each one's spend part is folded once
//!   and kept (a checkpoint): when the shard writes the segment, from the
//!   events it already holds ([`record`]), or on first read otherwise. A
//!   part is kept in memory and, once a read uses it, as a small object
//!   next to the session's other stored data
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

use everruns_contracts::error_causes::WithCauses as _;
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};

use everruns_contracts::runtime::session_cost::{CostFold, SessionCostInputs};
use everruns_contracts::runtime::session_spend::{SpendInputs, spend_inputs};
use everruns_contracts::typed_id::SessionId;
use everruns_core::events::Event;
use serde::{Deserialize, Serialize};

use crate::sm::Shared;
use crate::store::{SegRef, Store};

/// The event types a spend fold reads; others are passed over undecoded
/// into the fold.
pub const SPEND_TYPES: [&str; 3] = ["llm.generation", "turn.failed", "tool.completed"];

/// The event types the cost fold reads (`CostFold::push`).
pub const COST_TYPES: [&str; 3] = ["llm.generation", "input.message", "turn.started"];

fn checkpointed(event_type: &str) -> bool {
    SPEND_TYPES.contains(&event_type) || COST_TYPES.contains(&event_type)
}

/// Folded parts kept in memory, by key. Each is small; the cap bounds a
/// node that serves many long sessions.
const MEMORY_PARTS: usize = 20_000;

/// One stored segment's (or one slice of it) checkpoint: its spend inputs
/// and its cost fold.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Part {
    inputs: SpendInputs,
    #[serde(default)]
    cost: CostFold,
    /// Saved in the store already (a part checkpointed on write is not,
    /// until a read uses it).
    #[serde(skip)]
    stored: std::sync::atomic::AtomicBool,
}

impl Clone for Part {
    fn clone(&self) -> Self {
        Self {
            inputs: self.inputs.clone(),
            cost: self.cost.clone(),
            stored: std::sync::atomic::AtomicBool::new(
                self.stored.load(std::sync::atomic::Ordering::Relaxed),
            ),
        }
    }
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
    format!("sessions/{session}/spend/v2/{source}.{from}-{to}.json")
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

/// The checkpoint of `events` (any types; others add nothing).
fn checkpoint(events: &[Event]) -> Part {
    let mut cost = CostFold::default();
    events.iter().for_each(|e| cost.push(e));
    Part {
        inputs: fold(events),
        cost,
        ..Default::default()
    }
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
    let held = PARTS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&key)
        .cloned();
    if let Some(part) = held {
        save(&store, session, &key, &part).await;
        return Ok(part);
    }
    if let Ok(bytes) = store.get_object(&key).await
        && let Ok(part) = serde_json::from_slice::<Part>(&bytes)
    {
        part.stored
            .store(true, std::sync::atomic::Ordering::Relaxed);
        let part = Arc::new(part);
        remember(key, part.clone());
        return Ok(part);
    }
    let events = store.segment_events_in(session, seg, from, to).await?;
    #[cfg(test)]
    {
        *FOLDED.lock().unwrap().entry(session).or_default() += events.len() as u64;
    }
    let part = Arc::new(checkpoint(&events));
    save(&store, session, &key, &part).await;
    remember(key, part.clone());
    Ok(part)
}

/// Checkpoint a segment being written: fold its events (already in
/// memory) into its part and keep it in memory. It is saved to the store
/// the first time a read uses it, not here: a store pass writes one pack
/// object for every session it flushes, and a part object per session
/// would multiply its writes.
pub(crate) fn record(session: SessionId, seg: SegRef, events: &[Event]) {
    let key = part_key(session, &seg, seg.from, seg.to);
    remember(key, Arc::new(checkpoint(events)));
}

/// Save `part` under `key` unless it is saved; best effort, a part that is
/// not saved is folded again after a restart.
async fn save(store: &Store, session: SessionId, key: &str, part: &Part) {
    use std::sync::atomic::Ordering;
    if part.stored.swap(true, Ordering::Relaxed) {
        return;
    }
    let saved = match serde_json::to_vec(part) {
        Ok(bytes) => store.put_object(key, bytes).await,
        Err(error) => Err(error.into()),
    };
    if let Err(error) = saved {
        part.stored.store(false, Ordering::Relaxed);
        tracing::debug!(%session, error = %error.with_causes(), "spend part not stored");
    }
}

/// The stored part of a session's log as `(segment, from, to)` slices, in
/// order, walked as the event pages walk it: from the cursor, the stored
/// segment ending soonest past it.
pub(crate) fn stored_slices(s: &crate::state::SessionState) -> Vec<(SegRef, i32, i32)> {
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
    slices
}

impl Shared {
    /// The session's stored segments' checkpoints, in log order, and its
    /// resident events that a checkpoint reads. `None` when the session is
    /// not in this shard.
    async fn checkpoints(
        self: &Arc<Self>,
        session: SessionId,
    ) -> Option<anyhow::Result<(Vec<Arc<Part>>, Vec<Event>)>> {
        let (slices, resident) = {
            let state = self.state.read();
            let s = state.sessions.get(&session)?;
            let slices = stored_slices(s);
            let resident: Vec<Event> = s
                .resident_after(s.offloaded)
                .iter()
                .filter(|e| checkpointed(&e.event_type))
                .cloned()
                .collect();
            (slices, resident)
        };
        let tasks: Vec<_> = slices
            .into_iter()
            .map(|(seg, from, to)| tokio::spawn(part(self.store.clone(), session, seg, from, to)))
            .collect();
        let mut parts = Vec::with_capacity(tasks.len());
        for task in tasks {
            match task.await {
                Ok(Ok(part)) => parts.push(part),
                Ok(Err(error)) => return Some(Err(error)),
                Err(error) => return Some(Err(error.into())),
            }
        }
        Some(Ok((parts, resident)))
    }

    /// The session's spend inputs: stored segments' checkpoints plus a
    /// fold of the resident tail.
    pub async fn spend_inputs(
        self: &Arc<Self>,
        session: SessionId,
    ) -> Option<anyhow::Result<SpendInputs>> {
        Some(self.checkpoints(session).await?.map(|(parts, resident)| {
            let mut total = SpendInputs::default();
            for part in &parts {
                add(&mut total, &part.inputs);
            }
            add(&mut total, &fold(&resident));
            total
        }))
    }

    /// The session's cost inputs, the same way.
    pub async fn cost_inputs(
        self: &Arc<Self>,
        session: SessionId,
    ) -> Option<anyhow::Result<SessionCostInputs>> {
        Some(self.checkpoints(session).await?.map(|(parts, resident)| {
            let mut total = CostFold::default();
            for part in &parts {
                total.merge(&part.cost);
            }
            resident.iter().for_each(|e| total.push(e));
            total.finish()
        }))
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

/// `GET /shard/sessions/{session}/cost`: the session's cost inputs.
pub(crate) async fn cost(
    axum::extract::State(node): axum::extract::State<Arc<crate::node::Node>>,
    axum::extract::Path(session): axum::extract::Path<String>,
) -> Result<axum::Json<crate::api::Lookup<SessionCostInputs>>, (axum::http::StatusCode, String)> {
    let id = crate::api::parse(&session)?;
    match node.shared.cost_inputs(id).await {
        Some(Ok(inputs)) => Ok(axum::Json(crate::api::Lookup::Here(inputs))),
        Some(Err(error)) => Err((
            axum::http::StatusCode::SERVICE_UNAVAILABLE,
            error.to_string(),
        )),
        None => Ok(axum::Json(crate::api::lookup(&node, id, |_| {
            SessionCostInputs::default()
        }))),
    }
}

#[cfg(test)]
mod tests;
