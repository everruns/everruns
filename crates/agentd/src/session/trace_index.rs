//! A session's trace rows (turns, steps, children) without reading its
//! whole history on every ask. The Cost tab reads them next to the cost
//! inputs (`spend_index.rs`).
//!
//! Decisions (2026-12-23, prod: the Cost tab of a 40k-event session failed
//! after 10 s once its cost inputs were fast, because its trace read still
//! walked the whole log):
//! - A trace is a running fold (a step needs the turn before it), so it
//!   cannot be summed from per-segment parts like spend. Instead the fold's
//!   state at the end of the stored log is saved (a checkpoint), keyed by
//!   every stored slice up to there. A read starts from the newest
//!   checkpoint whose slices still match and folds only what follows.
//! - One checkpoint is saved per read that folded something, not one per
//!   segment: each holds every row so far, so one per segment would grow
//!   with the square of the history.
//! - The fold runs in its own task, one per session at a time, so a caller
//!   that gives up (the control plane stops at 10 s) still leaves the
//!   checkpoint for the next read.
//! - Payloads are put back before folding, as the event pages do, so
//!   previews of offloaded strings read the same as before.

use everruns_contracts::error_causes::WithCauses as _;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, LazyLock, Mutex};

use everruns_contracts::dataplane::SessionTraceRows;
use everruns_contracts::typed_id::SessionId;
use everruns_core::events::Event;

use crate::gateway_reads::{TraceFold, TraceFoldSnapshot};
use crate::sm::Shared;
use crate::store::SegRef;

/// Event types the trace fold reads (`TraceFold::push`).
fn traced(event_type: &str) -> bool {
    everruns_core::session_trace::TRACE_EVENT_TYPES.contains(&event_type)
}

/// Newest checkpoint per session, in memory. The cap bounds a node that
/// serves many long sessions; the store keeps them past it.
const MEMORY_SESSIONS: usize = 2_000;

type Checkpoint = (String, Arc<TraceFoldSnapshot>);

static LATEST: LazyLock<Mutex<HashMap<SessionId, Checkpoint>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// One fold per session at a time.
static FOLDING: LazyLock<Mutex<HashMap<SessionId, Arc<tokio::sync::Mutex<()>>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Stored events folded per session (guard tests).
#[cfg(test)]
static FOLDED: LazyLock<Mutex<HashMap<SessionId, u64>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

#[cfg(test)]
fn folded(session: SessionId) -> u64 {
    FOLDED.lock().unwrap().get(&session).copied().unwrap_or(0)
}

/// The checkpoint keys of `slices`: entry `i` names the fold state after
/// slices `0..=i`, so a key matches only while every slice before it does.
fn checkpoint_keys(session: SessionId, slices: &[(SegRef, i32, i32)]) -> Vec<String> {
    let mut hasher = std::hash::DefaultHasher::new();
    slices
        .iter()
        .map(|(seg, from, to)| {
            (
                seg.pack.map(|p| p.to_string()),
                seg.events,
                seg.branch,
                seg.from,
                seg.to,
            )
                .hash(&mut hasher);
            (from, to).hash(&mut hasher);
            format!(
                "sessions/{session}/trace/v1/{to}-{:016x}.json",
                hasher.finish()
            )
        })
        .collect()
}

fn latest(session: SessionId) -> Option<Checkpoint> {
    LATEST
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&session)
        .cloned()
}

fn remember(session: SessionId, checkpoint: Checkpoint) {
    let mut latest = LATEST.lock().unwrap_or_else(|e| e.into_inner());
    if latest.len() >= MEMORY_SESSIONS && !latest.contains_key(&session) {
        latest.clear();
    }
    latest.insert(session, checkpoint);
}

impl Shared {
    /// The session's trace rows. `None` when the session is not in this
    /// shard.
    pub async fn trace_rows(
        self: &Arc<Self>,
        session: SessionId,
    ) -> Option<anyhow::Result<SessionTraceRows>> {
        if !self.state.read().sessions.contains_key(&session) {
            return None;
        }
        let shared = self.clone();
        let task = tokio::spawn(async move { shared.fold_trace(session).await });
        Some(match task.await {
            Ok(rows) => rows,
            Err(error) => Err(error.into()),
        })
    }

    async fn fold_trace(self: Arc<Self>, session: SessionId) -> anyhow::Result<SessionTraceRows> {
        let gate = FOLDING
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry(session)
            .or_default()
            .clone();
        let _one = gate.lock().await;
        let (slices, mut resident) = {
            let state = self.state.read();
            let Some(s) = state.sessions.get(&session) else {
                return Ok(SessionTraceRows::default());
            };
            let resident: Vec<Event> = s
                .resident_after(s.offloaded)
                .iter()
                .filter(|e| traced(&e.event_type))
                .cloned()
                .collect();
            (crate::spend_index::stored_slices(s), resident)
        };
        let keys = checkpoint_keys(session, &slices);

        // The newest checkpoint that still matches: memory, else the store.
        let mut start = 0;
        let mut fold = TraceFold::default();
        let held = latest(session);
        for (i, key) in keys.iter().enumerate().rev() {
            if let Some((held_key, snapshot)) = &held
                && held_key == key
            {
                fold = TraceFold::resume((**snapshot).clone());
                start = i + 1;
                break;
            }
            if let Ok(bytes) = self.store.get_object(key).await
                && let Ok(snapshot) = serde_json::from_slice::<TraceFoldSnapshot>(&bytes)
            {
                remember(session, (key.clone(), Arc::new(snapshot.clone())));
                fold = TraceFold::resume(snapshot);
                start = i + 1;
                break;
            }
        }

        for &(seg, from, to) in &slices[start..] {
            let mut events: Vec<Event> = self
                .store
                .segment_events_in(session, seg, from, to)
                .await?
                .into_iter()
                .filter(|e| traced(&e.event_type))
                .collect();
            #[cfg(test)]
            {
                *FOLDED.lock().unwrap().entry(session).or_default() += (to - from + 1) as u64;
            }
            self.resolved(session, &mut events).await?;
            events.iter().for_each(|e| fold.push(e));
        }
        if start < slices.len()
            && let Some(key) = keys.last()
        {
            let snapshot = fold.snapshot();
            match serde_json::to_vec(&snapshot) {
                Ok(bytes) => {
                    if let Err(error) = self.store.put_object(key, bytes).await {
                        tracing::debug!(%session, error = %error.with_causes(), "trace checkpoint not stored");
                    }
                }
                Err(error) => {
                    tracing::debug!(%session, error = %error.with_causes(), "trace checkpoint not encoded")
                }
            }
            remember(session, (key.clone(), Arc::new(snapshot)));
        }

        self.resolved(session, &mut resident).await?;
        resident.iter().for_each(|e| fold.push(e));
        Ok(fold.finish())
    }
}

/// `GET /shard/sessions/{session}/trace`: the session's trace rows.
pub(crate) async fn trace(
    axum::extract::State(node): axum::extract::State<Arc<crate::node::Node>>,
    axum::extract::Path(session): axum::extract::Path<String>,
) -> Result<axum::Json<crate::api::Lookup<SessionTraceRows>>, (axum::http::StatusCode, String)> {
    let id = crate::api::parse(&session)?;
    match node.shared.trace_rows(id).await {
        Some(Ok(rows)) => Ok(axum::Json(crate::api::Lookup::Here(rows))),
        Some(Err(error)) => Err((
            axum::http::StatusCode::SERVICE_UNAVAILABLE,
            error.to_string(),
        )),
        None => Ok(axum::Json(crate::api::lookup(&node, id, |_| {
            SessionTraceRows::default()
        }))),
    }
}

#[cfg(test)]
mod tests;
