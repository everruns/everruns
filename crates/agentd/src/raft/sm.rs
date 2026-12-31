//! Raft state machine storage: [`ShardState`] in memory, persisted as
//! snapshots.
//!
//! Decision: the state machine is not written on apply. It is rebuilt on
//! start from the latest snapshot plus the WAL after it, so the only fsync on
//! the hot path is the WAL's.
//!
//! Decision: a snapshot holds no history. Building one first flushes each
//! session's events not yet in the object store as a new segment (only
//! sessions that changed write anything), then records per-session metadata
//! and segment lists. Snapshots stay small whatever the history size, a
//! restarted or newly installed replica holds every session unloaded and
//! pages histories in on demand, and each snapshot is also copied to the
//! object store.

use everruns_contracts::error_causes::WithCauses as _;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{self, Seek};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use openraft::storage::{RaftStateMachine, Snapshot};
use openraft::{
    EntryPayload, OptionalSend, RaftSnapshotBuilder, SnapshotMeta, StorageIOError, StoredMembership,
};
use parking_lot::RwLock;
use tokio::sync::{broadcast, watch};

use crate::state::{Change, Command, Response, SessionState, ShardId, ShardState};
use crate::store::{SegRef, Store};
use crate::types::{Entry, LogId, NodeId, StorageError, TypeConfig};
use everruns_contracts::typed_id::SessionId;
use everruns_core::events::Event;
use futures::stream::{self, StreamExt};

/// The shard state shared between the Raft state machine and the node's
/// executor, scheduler and API.
pub struct Shared {
    pub state: RwLock<ShardState>,
    /// Every applied session change (never an event: `publish`), for the
    /// node's scheduler.
    pub changes: broadcast::Sender<Change>,
    /// Per-session changes, for API waiters and streams.
    ///
    /// Decision: a waiter hears only its own session. With one shard-wide
    /// channel every waiter woke (and cloned) on every event in the shard,
    /// so cost grew with sessions times events.
    watchers: parking_lot::Mutex<HashMap<SessionId, broadcast::Sender<Change>>>,
    /// Index of the last applied entry, for read-your-writes waits.
    pub applied: watch::Sender<u64>,
    /// Turns this shard finished in the last minute, as this replica applied
    /// them (`agentd_shard_slo_turn_p99_seconds`).
    pub turn_window: crate::prom::Window,
    /// Session history segments and snapshot copies.
    pub store: Store,
    pub shard: ShardId,
    /// When each session last changed, for unloading the coldest first.
    touched: parking_lot::Mutex<HashMap<SessionId, Instant>>,
    /// The entry index of each session's latest change (at least: the
    /// index being applied when it changed), for executors' watches.
    changed: parking_lot::Mutex<HashMap<SessionId, u64>>,
    /// Running estimate of an event's size in memory, in bytes.
    event_bytes: AtomicU64,
    /// Last completed (Raft index, vector-ordered change offset) observation.
    /// Serializes EMA updates and rejects late/duplicate worker results.
    calibration: parking_lot::Mutex<Option<(u64, u64)>>,
    /// How long the last snapshot took to build and write, in ms.
    pub snapshot_ms: AtomicU64,
    /// Shared with explicit stopped-node migration checkpoint writes.
    pub(crate) snapshot_writer: Arc<tokio::sync::Mutex<()>>,
    /// When this replica last built a snapshot (or started).
    last_snapshot: parking_lot::Mutex<Instant>,
    /// Whether this replica leads its shard, as the ship loop last saw it
    /// (`set_leading`): only the leader copies its snapshots to the object
    /// store.
    leading: std::sync::atomic::AtomicBool,
    /// Snapshot copies on their way to the object store.
    archiver: Arc<Archiver>,
    /// What names the current snapshot's archived copy, kept from when the
    /// state was last decoded or built so a new leader needs no read of
    /// the file to name its copy.
    snapshot_stamp: parking_lot::Mutex<Option<SnapshotStamp>>,
    #[cfg(unix)]
    pub(crate) custody_checkpoints: std::sync::OnceLock<crate::storage::custody::Checkpoints>,
    /// This replica's snapshot directory, once its state machine opened.
    snapshot_dir: std::sync::OnceLock<PathBuf>,
    /// Called with every applied change (the node's Engine hosting hears
    /// commits through it).
    pub on_change: std::sync::OnceLock<ChangeHook>,
}

/// A listener for every applied change.
pub type ChangeHook = Box<dyn Fn(&Change) + Send + Sync>;

/// Keep a memory pressure pass from monopolizing the Raft state lock.
const SHED_LOCK_BATCH: usize = 128;

// Calibration is optional local accounting, never a reason for Raft apply to
// wait behind readers or retain a queue of jumbo Event payloads.
static CALIBRATIONS: std::sync::LazyLock<Arc<tokio::sync::Semaphore>> =
    std::sync::LazyLock::new(|| Arc::new(tokio::sync::Semaphore::new(2)));

/// Workspace entries this process dropped from memory, and loaded back.
pub static FILES_UNLOADED: AtomicU64 = AtomicU64::new(0);
pub static FILES_LOADED: AtomicU64 = AtomicU64::new(0);

fn unload_session(s: &mut SessionState) -> usize {
    if !s.idle() {
        return 0;
    }
    // A stored workspace list goes with the events (`files.rs`). Counted
    // apart: the callers weigh events.
    let files = s.files.unload();
    if files > 0 {
        FILES_UNLOADED.fetch_add(files as u64, Ordering::Relaxed);
    }
    let last = s.last_sequence().unwrap_or(0);
    if s.events.is_empty() {
        crate::stream::event_buffer::reclaim(&mut s.events);
        return 0;
    }
    if s.flushed() < last {
        return 0;
    }
    let freed = s.events.len();
    s.events = Vec::new();
    s.offloaded = last;
    freed
}

fn trim_session(s: &mut SessionState) -> usize {
    let keep = if s.checkpoints.is_empty() {
        s.turn_from()
    } else {
        s.context_from()
    };
    let cut = s.flushed().min(keep - 1);
    if cut <= s.offloaded {
        return 0;
    }
    let freed = ((cut - s.offloaded) as usize).min(s.events.len());
    s.events.drain(..freed);
    crate::stream::event_buffer::reclaim(&mut s.events);
    s.offloaded = cut;
    freed
}

impl Shared {
    pub fn new(store: Store, shard: ShardId) -> Arc<Self> {
        Arc::new(Self {
            state: RwLock::new(ShardState::default()),
            changes: broadcast::channel(65_536).0,
            watchers: Default::default(),
            applied: watch::channel(0).0,
            turn_window: Default::default(),
            store,
            shard,
            touched: Default::default(),
            changed: Default::default(),
            event_bytes: AtomicU64::new(4096),
            calibration: Default::default(),
            snapshot_ms: AtomicU64::new(0),
            snapshot_writer: Default::default(),
            last_snapshot: parking_lot::Mutex::new(Instant::now()),
            leading: Default::default(),
            archiver: Default::default(),
            snapshot_stamp: Default::default(),
            #[cfg(unix)]
            custody_checkpoints: Default::default(),
            snapshot_dir: Default::default(),
            on_change: std::sync::OnceLock::new(),
        })
    }

    /// The session's events after sequence `after`, paging unloaded ones in
    /// from the object store. `None` when the session is not in this shard.
    pub async fn read_events(
        &self,
        session: SessionId,
        after: i32,
    ) -> Option<anyhow::Result<Vec<Event>>> {
        let (offloaded, segments, resident) = {
            let state = self.state.read();
            let s = state.sessions.get(&session)?;
            (
                s.offloaded,
                s.segments.clone(),
                s.resident_after(after).to_vec(),
            )
        };
        if after >= offloaded {
            return Some(Ok(resident));
        }
        Some(
            self.store
                .load(session, &segments, after + 1, offloaded)
                .await
                .map(|mut events| {
                    events.extend(resident);
                    events
                }),
        )
    }

    /// Put back the payloads `events` of `session` hold by reference
    /// (`payload.rs`), for readers that hand events out. A session that
    /// never held one is not scanned.
    pub async fn resolved(
        &self,
        session: SessionId,
        events: &mut Vec<Event>,
    ) -> anyhow::Result<()> {
        if let Some(owner) = self.blob_owner(session) {
            crate::payload::resolve(&self.store, owner.as_deref(), events).await?;
        }
        Ok(())
    }

    /// [`resolved`](Self::resolved) for shared events.
    pub async fn resolved_shared(
        &self,
        session: SessionId,
        events: &mut [Arc<Event>],
    ) -> anyhow::Result<()> {
        if let Some(owner) = self.blob_owner(session) {
            crate::payload::resolve_shared(&self.store, owner.as_deref(), events).await?;
        }
        Ok(())
    }

    /// `Some(owner)` when `session` holds payloads by reference: the org its
    /// blobs belong to (`Store::put_blob`).
    pub(crate) fn blob_owner(&self, session: SessionId) -> Option<Option<String>> {
        self.state
            .read()
            .sessions
            .get(&session)
            .filter(|s| s.blobs)
            .map(|s| s.tenant.clone())
    }

    /// What an executor needs of the session's log, among sequences
    /// `from..=to` (`to`: the end when `None`): the context events
    /// ([`is_context`](crate::store::is_context)) before `full_from`, and
    /// every event from `full_from` on, paging stored ones in as needed.
    ///
    /// Decision: a turn's model input is projected from messages only, and
    /// resuming a turn folds the events since its `turn.started`. So the
    /// rest of earlier turns (model calls, step and tool lifecycle, about
    /// four in five events) is never read by a turn, and an executor does
    /// not load it: a long session costs a turn its messages, not its log.
    pub async fn context(
        &self,
        session: SessionId,
        from: i32,
        to: Option<i32>,
        full_from: i32,
    ) -> Option<anyhow::Result<Vec<Event>>> {
        let from = from.max(1);
        let to = to.unwrap_or(i32::MAX);
        let keep = |e: &Event| {
            e.sequence.is_some_and(|s| {
                s >= from && s <= to && (s >= full_from || crate::store::is_context(&e.event_type))
            })
        };
        let (offloaded, segments, resident) = {
            let state = self.state.read();
            let s = state.sessions.get(&session)?;
            let resident: Vec<Event> = s
                .resident_after(from - 1)
                .iter()
                .take_while(|e| e.sequence.is_some_and(|s| s <= to))
                .filter(|e| keep(e))
                .cloned()
                .collect();
            (s.offloaded, s.segments.clone(), resident)
        };
        if offloaded < from {
            return Some(Ok(resident));
        }
        let stored_to = offloaded.min(to);
        let result = async {
            let mut events = self
                .store
                .load_context(session, &segments, from, stored_to.min(full_from - 1))
                .await?;
            let full = from.max(full_from);
            if full <= stored_to {
                events.extend(self.store.load(session, &segments, full, stored_to).await?);
            }
            events.extend(resident);
            Ok(events)
        }
        .await;
        Some(result)
    }

    /// The session's state with its events after `after` (paged in as
    /// needed). With `stub`, the events are left in the object store: only
    /// the unflushed tail travels, with the segment list (a move hands the
    /// session over this way, without copying its history).
    pub async fn image(
        &self,
        session: SessionId,
        after: i32,
        stub: bool,
    ) -> Option<anyhow::Result<SessionState>> {
        // An image carries the whole list: the shard it moves to may not
        // read a stored one (an older build, or another store).
        if let Err(error) = self.load_files(session).await {
            return Some(Err(error));
        }
        let mut image = {
            let state = self.state.read();
            let s = state.sessions.get(&session)?;
            if stub {
                return Some(Ok(move_image(s)));
            }
            self::stub(s)
        };
        match self.read_events(session, after).await? {
            Ok(events) => {
                image.offloaded = after;
                image.events = events;
                Some(Ok(image))
            }
            Err(error) => Some(Err(error)),
        }
    }

    /// Unload candidates in bounded batches. A pressure pass can name
    /// thousands of sessions; batching cuts lock churn while still allowing
    /// Raft apply and readers between batches.
    pub fn unload_many(&self, sessions: impl IntoIterator<Item = SessionId>) -> usize {
        let mut sessions = sessions.into_iter();
        let mut freed = 0;
        loop {
            let batch: Vec<_> = sessions.by_ref().take(SHED_LOCK_BATCH).collect();
            if batch.is_empty() {
                break;
            }
            let mut state = self.state.write();
            for id in batch {
                if let Some(session) = state.sessions.get_mut(&id) {
                    freed += unload_session(session);
                }
            }
        }
        freed
    }

    /// Leader only: store up to `limit` sessions' events that are not in
    /// the object store yet, and return the segments to record with
    /// `Stored`. A session qualifies once idle for `idle_for`, or once its
    /// unstored tail reaches [`FLUSH_BUSY_AT`] events; one with
    /// [`COMPACT_AT`] segments has a run of them rewritten as one (see
    /// [`compaction_range`](crate::state::SessionState::compaction_range)).
    /// Every segment of the pass goes into one pack (`packs.rs`), written by
    /// node `writer`, or a few when it passes [`crate::packs::PACK_CAP`].
    ///
    /// Decision: an idle session waits [`FLUSH_IDLE_AFTER`] before its tail
    /// is stored, not one pass of the loop. A conversation's next message
    /// usually comes within a minute, and storing after every turn cost two
    /// object writes a turn (the 75 000-session run's largest share of
    /// requests). The events are in the Raft log and the snapshots until
    /// then, so waiting loses nothing; the node passes zero when it needs
    /// the memory back (`Node::store_events`).
    pub async fn flush(
        self: &Arc<Self>,
        limit: usize,
        idle_for: std::time::Duration,
        writer: u64,
    ) -> Vec<Flushed> {
        let Ok(permit) = crate::storage::read_cpu::operation_permit().await else {
            return Vec::new();
        };
        let shared = self.clone();
        let runtime = tokio::runtime::Handle::current();
        match tokio::task::spawn_blocking(move || {
            let _permit = permit;
            runtime.block_on(shared.flush_inner(limit, idle_for, writer))
        })
        .await
        {
            Ok(flushed) => flushed,
            Err(error) => {
                tracing::warn!(error = %error.with_causes(), "storing event packs worker failed; live events retained");
                Vec::new()
            }
        }
    }

    async fn flush_inner(
        &self,
        limit: usize,
        idle_for: std::time::Duration,
        writer: u64,
    ) -> Vec<Flushed> {
        static MATERIALIZED: std::sync::LazyLock<Arc<tokio::sync::Semaphore>> =
            std::sync::LazyLock::new(|| Arc::new(tokio::sync::Semaphore::new(4)));
        // Per session: a compaction of stored segments `(from, to)`, or a
        // flush of the unstored tail.
        type Job = (SessionId, Option<(i32, i32)>, u64);
        let (jobs, inc): (Vec<Job>, u64) = {
            let touched = self.touched.lock();
            let state = self.state.read();
            let jobs = state
                .sessions
                .iter()
                .filter_map(|(id, s)| {
                    let last = s.last_sequence().unwrap_or(0);
                    let tail = last - s.flushed();
                    let compact = (s.segments.len() >= COMPACT_AT)
                        .then(|| s.compaction_range())
                        .flatten();
                    let quiet =
                        s.idle() && touched.get(id).is_none_or(|at| at.elapsed() >= idle_for);
                    (compact.is_some() || (tail > 0 && (quiet || tail >= FLUSH_BUSY_AT)))
                        .then_some((*id, compact, s.branch))
                })
                .take(limit)
                .collect();
            (jobs, state.incarnation)
        };
        if jobs.is_empty() {
            return Vec::new();
        }
        let mut reads = stream::iter(jobs)
            .map(|(id, range, branch)| async move {
                // Admission precedes I/O and resident cloning. Keep this token
                // attached to the materialized job until pack encoding ends.
                let permit = MATERIALIZED.clone().acquire_owned().await.ok()?;
                let (read, replaced) = match range {
                    Some((from, to)) => {
                        let segments = {
                            let state = self.state.read();
                            state.sessions.get(&id)?.segments.clone()
                        };
                        let replaced: Vec<SegRef> = segments
                            .iter()
                            .filter(|s| s.from >= from && s.to <= to)
                            .copied()
                            .collect();
                        let read =
                            self.store
                                .load(id, &segments, from, to)
                                .await
                                .map(|mut events| {
                                    events.retain(|e| {
                                        e.sequence.is_some_and(|seq| seq >= from && seq <= to)
                                    });
                                    events
                                });
                        (Some(read), replaced)
                    }
                    None => {
                        let flushed = self.state.read().sessions.get(&id)?.flushed();
                        (self.read_events(id, flushed).await, Vec::new())
                    }
                };
                match read? {
                    Ok(events) if !events.is_empty() => {
                        Some((id, events, replaced, branch, permit))
                    }
                    Ok(_) => None,
                    Err(error) => {
                        tracing::warn!(session = %id, error = %error.with_causes(), "reading events to store failed");
                        None
                    }
                }
            })
            .buffer_unordered(64);
        let new_pack =
            || crate::packs::PackBuilder::new(crate::packs::PackId::new(self.shard, inc, writer));
        let (mut pack, mut pending, mut out) = (new_pack(), Vec::new(), Vec::new());
        while let Some(read) = reads.next().await {
            let Some((session, events, replaced, branch, permit)) = read else {
                continue;
            };
            // Branch was captured with the job before reading. Never relabel
            // old events with a branch installed while the read was pending.
            match pack.add(&events, branch) {
                Ok(seg) => {
                    // Checkpoint the segment's spend while its events are
                    // in hand, so no reader decodes it for that later.
                    crate::spend_index::record(session, seg, &events);
                    let compact = !replaced.is_empty();
                    pending.push(Flushed {
                        session,
                        seg,
                        compact,
                        replaced,
                    });
                }
                Err(error) => {
                    tracing::warn!(%session, error = %error.with_causes(), "adding a segment to a pack failed");
                    continue;
                }
            }
            drop(events);
            drop(permit);
            if pack.len() >= crate::packs::PACK_CAP {
                let full = std::mem::replace(&mut pack, new_pack());
                self.write_pack(full, &mut pending, &mut out).await;
            }
        }
        self.write_pack(pack, &mut pending, &mut out).await;
        out
    }

    /// Write `pack`; its entries (`pending`) join `out` once it is stored.
    async fn write_pack(
        &self,
        pack: crate::packs::PackBuilder,
        pending: &mut Vec<Flushed>,
        out: &mut Vec<Flushed>,
    ) {
        let id = pack.id();
        match self.store.put_pack(pack).await {
            Ok(()) => out.append(pending),
            Err(error) => {
                tracing::warn!(%id, entries = pending.len(), error = %error.with_causes(), "pack write failed");
                pending.clear();
            }
        }
    }

    /// Publish one completed applied-event observation. Shipping/compaction
    /// never adds role-specific observations to this common estimate.
    fn weigh(&self, order: (u64, u64), bytes: usize) -> bool {
        let mut last = self.calibration.lock();
        if last.is_some_and(|previous| order <= previous) {
            return false;
        }
        let per = bytes as u64 * HEAP_PER_JSON_BYTE;
        let old = self.event_bytes.load(Ordering::Relaxed);
        self.event_bytes
            .store((old * 7 + per) / 8, Ordering::Relaxed);
        *last = Some(order);
        true
    }

    /// A stable event identity chooses the same observations across replicas,
    /// replay and apply-call batching. A prime divisor keeps the previous
    /// average sampling rate without depending on a process-local phase.
    fn samples(event: &Event) -> bool {
        event.id.uuid().as_u128().is_multiple_of(127)
    }

    /// Calibration remains optional and nonblocking for Raft. Busy CPU slots
    /// skip a chosen observation; late results cannot overwrite newer ones.
    /// This approximation does not promise identical estimates under contention.
    fn weigh_applied(
        self: &Arc<Self>,
        change: &Change,
        order: (u64, u64),
    ) -> Option<tokio::task::JoinHandle<()>> {
        self.weigh_applied_with(change, order, None)
    }

    fn weigh_applied_with(
        self: &Arc<Self>,
        change: &Change,
        order: (u64, u64),
        reservation: Option<tokio::sync::OwnedSemaphorePermit>,
    ) -> Option<tokio::task::JoinHandle<()>> {
        let Change::Event(_, event) = change else {
            return None;
        };
        if !Self::samples(event) {
            return None;
        }
        let permit = match reservation {
            Some(permit) => permit,
            None => CALIBRATIONS.clone().try_acquire_owned().ok()?,
        };
        let runtime = tokio::runtime::Handle::try_current().ok()?;
        let shared = self.clone();
        let event = event.clone(); // Only Arc, after admission; no payload queue.
        Some(runtime.spawn_blocking(move || {
            let _permit = permit;
            shared.weigh(order, crate::payload::encoded_len(event.as_ref()));
        }))
    }

    /// How long since this replica last built a snapshot (or started).
    pub fn last_snapshot_age(&self) -> std::time::Duration {
        self.last_snapshot.lock().elapsed()
    }

    /// Estimated bytes of resident events in memory, and their count.
    ///
    /// This is count times one sampled JSON-size EMA, not an exact sum of
    /// live payloads or retained Vec backing. StateMemory reports backing
    /// and slack separately; those diagnostics do not change this estimate.
    pub fn resident(&self) -> (u64, usize) {
        let events: usize = self
            .state
            .read()
            .sessions
            .values()
            .map(|s| s.events.len())
            .sum();
        (
            events as u64 * self.event_bytes.load(Ordering::Relaxed),
            events,
        )
    }

    /// Drop the stored part of a session's resident events that its next
    /// turn will not read from memory: everything before the messages after
    /// its newest checkpoint (before its current turn when it has none).
    /// Works on busy sessions too. Returns the events freed.
    ///
    /// Decision: unloading only idle sessions left a session that is never
    /// idle for long (a busy chat) holding its whole history: in a run of
    /// 40 sessions × 5,000 turns, resident events grew past 900k per node
    /// against a 256 MB budget.
    pub fn trim(&self, session: SessionId) -> usize {
        let mut state = self.state.write();
        state.sessions.get_mut(&session).map_or(0, trim_session)
    }

    /// Drop every resident event the object store already holds: an idle
    /// session's whole history (`unload`), a busy one's before what its
    /// next turn reads (`trim`). Returns the events freed. Readers page
    /// them back as they do after the budget unloads them.
    pub fn shed_stored(&self) -> usize {
        let sessions: Vec<_> = self.state.read().sessions.keys().copied().collect();
        let mut freed = 0;
        for batch in sessions.chunks(SHED_LOCK_BATCH) {
            let mut state = self.state.write();
            for id in batch {
                if let Some(session) = state.sessions.get_mut(id) {
                    freed += match unload_session(session) {
                        0 => trim_session(session),
                        count => count,
                    };
                }
            }
        }
        freed
    }

    /// Resident sessions, most resident events first.
    pub fn largest_resident(&self) -> Vec<(SessionId, usize)> {
        let state = self.state.read();
        let mut sessions: Vec<_> = state
            .sessions
            .iter()
            .filter(|(_, s)| !s.events.is_empty())
            .map(|(id, s)| (*id, s.events.len()))
            .collect();
        sessions.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
        sessions
    }

    /// Idle sessions holding events in memory, least recently changed first.
    pub fn unload_candidates(&self) -> Vec<SessionId> {
        let touched = self.touched.lock();
        let state = self.state.read();
        let mut idle: Vec<(Option<Instant>, SessionId)> = state
            .sessions
            .iter()
            .filter(|(_, s)| s.idle() && (!s.events.is_empty() || !s.files.entries.is_empty()))
            .map(|(id, _)| (touched.get(id).copied(), *id))
            .collect();
        idle.sort_by_key(|(at, _)| *at);
        idle.into_iter().map(|(_, id)| id).collect()
    }

    /// Sessions idle and resident for longer than `age`.
    pub fn idle_longer_than(&self, age: std::time::Duration) -> Vec<SessionId> {
        let touched = self.touched.lock();
        let state = self.state.read();
        state
            .sessions
            .iter()
            .filter(|&(id, s)| {
                s.idle()
                    && (!s.events.is_empty() || !s.files.entries.is_empty())
                    && touched.get(id).is_none_or(|at| at.elapsed() > age)
            })
            .map(|(id, _)| *id)
            .collect()
    }

    /// Changes to one session from now on.
    pub fn watch(&self, session: SessionId) -> broadcast::Receiver<Change> {
        self.watchers
            .lock()
            .entry(session)
            // Small: a listener that lags replays from the log. Each slot is
            // allocated up front, for every watched session.
            .or_insert_with(|| broadcast::channel(64).0)
            .subscribe()
    }

    /// Drop channels of sessions nobody watches any more.
    pub fn sweep_watchers(&self) {
        self.watchers.lock().retain(|_, tx| tx.receiver_count() > 0);
    }

    /// Remove local timestamps and change indexes for sessions that left
    /// this shard. Keep publications newer than the state snapshot taken
    /// above, so a concurrent apply cannot lose its read-your-writes index.
    pub fn sweep_local_indexes(&self) {
        let (live, applied): (HashSet<_>, _) = {
            let state = self.state.read();
            (
                state.sessions.keys().copied().collect(),
                state.last_applied.map_or(0, |id| id.index),
            )
        };
        self.changed
            .lock()
            .retain(|id, index| live.contains(id) || *index > applied);
        // A publication may land after the live-ID snapshot. Give it one
        // sweep interval to become visible before discarding its timestamp.
        self.touched
            .lock()
            .retain(|id, at| live.contains(id) || at.elapsed() < Duration::from_secs(60));
    }

    /// Announce an applied change.
    pub fn publish(&self, change: Change) {
        self.publish_at(change, *self.applied.borrow() + 1);
    }

    /// Announce a state-machine change at the Raft entry that produced it.
    pub(crate) fn publish_at(&self, change: Change, at: u64) {
        let session = change.session();
        self.touched.lock().insert(session, Instant::now());
        self.changed.lock().insert(session, at);
        let mut watchers = self.watchers.lock();
        if let Some(tx) = watchers.get(&session)
            && tx.send(change.clone()).is_err()
        {
            watchers.remove(&session); // nobody listens any more
        }
        drop(watchers);
        if let Some(hook) = self.on_change.get() {
            hook(&change);
        }
        // Decision: only session changes go on the shard-wide channel. A
        // broadcast channel keeps every value in its ring until the slot is
        // written over, read or not: with event changes on it, each node
        // held its last 65,536 events alive, past their unload and outside
        // the memory ledger (75k verifier C3). Its one reader, the
        // scheduler, wants sessions; readers of a session's events watch
        // that session (`watch`, a small ring dropped with its last reader).
        if matches!(change, Change::Session(_)) {
            let _ = self.changes.send(change);
        }
    }

    /// The index `session` last changed at (0: not since this node
    /// started).
    pub fn changed_at(&self, session: SessionId) -> u64 {
        self.changed.lock().get(&session).copied().unwrap_or(0)
    }

    /// Wait until this replica has applied `index`.
    pub async fn wait_applied(&self, index: u64) {
        let mut rx = self.applied.subscribe();
        let _ = rx.wait_for(|applied| *applied >= index).await;
    }
}

pub(crate) type Meta = SnapshotMeta<NodeId, openraft::BasicNode>;

mod archive;
#[cfg(test)]
mod archive_transport_tests;
mod snapshot_format;
use archive::{Archiver, SnapshotStamp};
pub use snapshot_format::decode_archived;
#[cfg(test)]
pub(crate) use snapshot_format::split_snapshot;
pub(crate) use snapshot_format::{
    archived_parts, decode_archived_reader, open_snapshot_file, project_archived_reader,
    project_sealed_archived_reader, read_snapshot_file, stage_archived_reader,
    stage_archived_reader_to, write_snapshot_file, write_snapshot_stream,
};
#[cfg(unix)]
pub(crate) use snapshot_format::{encode_snapshot_file, write_snapshot_using};

/// The Raft-facing state machine.
#[derive(Clone)]
pub struct StateMachine {
    shared: Arc<Shared>,
    dir: PathBuf,
    snapshot_seq: Arc<std::sync::atomic::AtomicU64>,
    // OpenRaft spawns a cloned builder alongside the install worker. Both
    // write current.snap.tmp and publish current.snap and its stamp. Order
    // them from capture through publication so an older build cannot
    // replace a newer install, even if their temporary files were distinct.
    snapshot_writer: Arc<tokio::sync::Mutex<()>>,
}

/// Heap bytes a parsed event takes per byte of its JSON.
///
/// Decision: the memory budget is in real bytes, so the resident estimate
/// scales the events' JSON size by what parsing them costs. Measured on the
/// llmsim mix: 2.6 to 3.4 (strings, maps and `Value` trees carry headers and
/// slack the JSON does not); 2.78 over 18,753 events of a shard soak's store
/// (Mac mini, 2026-11-25).
///
/// Decision: the resident estimate is events times this, once. It also
/// multiplied by 1.5, so it counted events at 1.6 times their measured heap
/// and the memory ledger's remainder (C3) read low by the difference. The
/// estimate only splits the budget: the allowance is the budget less the
/// rest of the process (`event_allowance`), so counting events lower makes
/// a node unload sooner, never later.
const HEAP_PER_JSON_BYTE: u64 = 3;

/// Bytes of events a node may keep resident: its memory budget less what
/// the rest of the process holds (`rss` minus the `resident` estimate).
///
/// Decision: the budget caps the whole process, not only the events. The
/// estimate covers parsed events, while a node also holds every session's
/// metadata and receipts, the Raft log, snapshot copies and the allocator's
/// slack. Counting events alone, the 2026-11-15 EKS run sat at four times its
/// 3 GB budget and the kernel killed nodes at their 12 GiB limit. A floor of
/// an eighth keeps the node serving when the rest alone passes the budget:
/// a node that unloads everything still answers from the object store.
pub(crate) fn event_allowance(budget: u64, rss: u64, resident: u64) -> u64 {
    budget
        .saturating_sub(rss.saturating_sub(resident))
        .max(budget / 8)
}

/// One segment a store pass wrote, to record with `Stored`.
#[derive(Debug, Clone)]
pub struct Flushed {
    pub session: SessionId,
    pub seg: SegRef,
    /// A compaction: `replaced` are the segments it stands for.
    pub compact: bool,
    pub replaced: Vec<SegRef>,
}

/// Compact a session's trailing segments once it has this many.
const COMPACT_AT: usize = 16;

/// Store a running turn's events once this many are not stored yet.
const FLUSH_BUSY_AT: i32 = 64;

/// Store an idle session's events once it has been quiet this long.
pub const FLUSH_IDLE_AFTER: std::time::Duration = std::time::Duration::from_secs(60);

/// What a move carries of a session: its metadata and the events the
/// object store doesn't hold yet (history stays in the store).
pub fn move_image(s: &SessionState) -> SessionState {
    let mut image = stub(s);
    image.events = s.resident_after(s.flushed()).to_vec();
    image
}

/// A session's metadata without its resident events.
fn stub(s: &SessionState) -> SessionState {
    SessionState {
        record: s.record.clone(),
        agent: s.agent.clone(),
        definition: s.definition.clone(),
        definition_ref: None,
        next_definition: s.next_definition.clone(),
        created_ms: s.created_ms,
        offloaded: s.flushed(),
        segments: s.segments.clone(),
        events: Vec::new(),
        authority: s.authority.clone(),
        placement: s.placement,
        tenant: s.tenant.clone(),
        generation: s.generation,
        moving_to: s.moving_to,
        revert_pending: s.revert_pending,
        importing: s.importing,
        turn_start: s.turn_start,
        checkpoints: s.checkpoints.clone(),
        files: s.files.clone(),
        platform: s.platform.clone(),
        sqldb: s.sqldb.clone(),
        branch: s.branch,
        labels: s.labels.clone(),
        blobs: s.blobs,
        mutation_revision: s.mutation_revision,
        mutable_projection: s.mutable_projection,
        mutable_baseline_revision: s.mutable_baseline_revision,
        mutable_catalog_size: s.mutable_catalog_size,
        state_revision: s.state_revision,
    }
}

fn sm_err(error: impl std::error::Error + 'static) -> StorageError {
    StorageIOError::write_state_machine(openraft::AnyError::new(&error)).into()
}

impl StateMachine {
    /// Open the state machine, restoring the latest stored snapshot.
    pub fn open(dir: impl Into<PathBuf>, shared: Arc<Shared>) -> io::Result<Self> {
        let dir = dir.into();
        fs::create_dir_all(&dir)?;
        let _ = shared.snapshot_dir.set(dir.clone());
        let machine = Self {
            snapshot_writer: shared.snapshot_writer.clone(),
            shared,
            dir,
            snapshot_seq: Default::default(),
        };
        if let Some((meta, mut state)) = snapshot_format::decode_snapshot_file(&machine.dir)? {
            crate::protocol::ensure_supported(state.active_protocol_version())?;
            *machine.shared.snapshot_stamp.lock() =
                Some(SnapshotStamp::of(&meta.snapshot_id, &state));
            state.resolve_definitions();
            let applied = state.last_applied.map(|id| id.index).unwrap_or(0);
            *machine.shared.state.write() = state;
            machine.shared.applied.send_replace(applied);
        }
        Ok(machine)
    }

    /// Write `state` directly to the current snapshot file.
    fn write_current_from(&self, meta: &Meta, state: &ShardState) -> io::Result<()> {
        #[cfg(unix)]
        if let Some(custody) = self.shared.custody_checkpoints.get() {
            return custody
                .write(self.shared.shard, &self.dir, meta, state)
                .map_err(io::Error::other);
        }
        snapshot_format::write_snapshot_from(&self.dir, meta, state)
    }

    /// The shard state as a snapshot holds it: metadata and segment lists,
    /// plus each session's events that are not stored yet, inline.
    ///
    /// Decision: a snapshot writes nothing to the object store. Only the
    /// leader writes segments (as `Stored` commands), so every replica's
    /// snapshot of the same index is the same, and the shard keeps one copy
    /// of the history instead of one per replica.
    fn snapshot_state(&self) -> ShardState {
        let state = self.shared.state.read();
        ShardState {
            last_applied: state.last_applied,
            membership: state.membership.clone(),
            active_protocol_version: state.active_protocol_version,
            incarnation: state.incarnation,
            clock_ms: state.clock_ms,
            sessions: state
                .sessions
                .iter()
                .map(|(id, s)| {
                    let mut image = stub(s);
                    image.events = s.resident_after(s.flushed()).to_vec();
                    (*id, image)
                })
                .collect(),
            schedule_inventory: state.schedule_inventory.clone(),
            registry_revision: state.registry_revision,
            forwarded: state.forwarded.clone(),
            directory: state.directory.clone(),
            shards: state.shards.clone(),
            draining: state.draining.clone(),
            retired: state.retired.clone(),
            importing: state.importing.clone(),
            slots: state.slots.clone(),
            sealed: state.sealed.clone(),
            parts: state.parts.clone(),
            definitions: Default::default(),
            allowances: state.allowances.clone(),
            orgs: state.orgs.clone(),
            feed: state.feed.clone(),
            deleted: state.deleted.clone(),
            directory_deleted: state.directory_deleted.clone(),
            deleted_history: state.deleted_history.clone(),
            // Reclamation work owns removed payloads only in this process.
            deleted_discard: Vec::new(),
            turns_finished: Vec::new(),
        }
    }

    fn write_snapshot(&self) -> io::Result<(Meta, SnapshotStamp)> {
        let copy = Instant::now();
        let mut state = self.snapshot_state();
        crate::prof::add("snapshot_copy", copy, 1);
        let prepare = Instant::now();
        state.share_definitions();
        let (last_applied, membership) = (state.last_applied, state.membership.clone());
        let seq = self
            .snapshot_seq
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let snapshot_id = match last_applied {
            Some(id) => format!("{}-{}-{seq}", id.leader_id, id.index),
            None => format!("empty-{seq}"),
        };
        let meta = SnapshotMeta {
            last_log_id: last_applied,
            last_membership: membership,
            snapshot_id,
        };
        let stamp = SnapshotStamp::of(&meta.snapshot_id, &state);
        crate::prof::add("snapshot_prepare", prepare, 1);
        // Decision: the copy goes straight to the file, and the copy is
        // dropped before anything reads the file back. Serializing into
        // memory held the live state, its copy and the encoded copy at
        // once: 13.2 GB at 25 000 sessions per shard (run 44396952768),
        // and past a 14 GiB node with Phase 2's longer unstored tails
        // (run 45077134741), on all three nodes together.
        let writing = Instant::now();
        self.write_current_from(&meta, &state)?;
        drop(state);
        crate::prof::add("snapshot_write", writing, 1);
        Ok((meta, stamp))
    }
}

impl RaftSnapshotBuilder<TypeConfig> for StateMachine {
    async fn build_snapshot(&mut self) -> Result<Snapshot<TypeConfig>, StorageError> {
        let started = Instant::now();
        // Copying a dense shard holds the read lock while apply waits for
        // the writer. Keep that work off the two Raft runtime threads so
        // replication and heartbeats can still run during the copy.
        let machine = self.clone();
        // A cancelled task can leave its blocking writer running. Move
        // ownership into the write and keep it through stamp publication.
        let writer = self.snapshot_writer.clone().lock_owned().await;
        let ((meta, stamp), _writer) = tokio::task::spawn_blocking(move || {
            machine.write_snapshot().map(|snapshot| (snapshot, writer))
        })
        .await
        .map_err(sm_err)?
        .map_err(sm_err)?;
        // Only the leader copies its snapshot to the object store, streamed
        // from the file it just wrote.
        if self.shared.leading.load(Ordering::Relaxed) {
            let dir = self.dir.clone();
            let archived = tokio::task::spawn_blocking(move || open_snapshot_file(&dir))
                .await
                .map_err(sm_err)?
                .map_err(sm_err)?;
            if let Some((_, file)) = archived {
                self.shared
                    .archive(&meta, file, stamp.packs.clone(), stamp.inc, stamp.clock_ms);
            }
        }
        *self.shared.snapshot_stamp.lock() = Some(stamp);
        self.shared
            .snapshot_ms
            .store(started.elapsed().as_millis() as u64, Ordering::Relaxed);
        *self.shared.last_snapshot.lock() = Instant::now();
        // openraft keeps only the metadata of a snapshot it built; a peer
        // gets the state through `get_current_snapshot`, which reads the
        // file. Handing the state back here would be one more copy held.
        let file = tokio::task::spawn_blocking({
            let dir = self.dir.clone();
            move || tempfile::tempfile_in(dir)
        })
        .await
        .map_err(sm_err)?
        .map_err(sm_err)?;
        Ok(Snapshot {
            meta,
            snapshot: Box::new(tokio::fs::File::from_std(file)),
        })
    }
}

impl RaftStateMachine<TypeConfig> for StateMachine {
    type SnapshotBuilder = Self;

    async fn applied_state(
        &mut self,
    ) -> Result<(Option<LogId>, StoredMembership<NodeId, openraft::BasicNode>), StorageError> {
        let state = self.shared.state.read();
        Ok((state.last_applied, state.membership.clone()))
    }

    async fn apply<I>(&mut self, entries: I) -> Result<Vec<Response>, StorageError>
    where
        I: IntoIterator<Item = Entry> + OptionalSend,
        I::IntoIter: OptionalSend,
    {
        let mut responses = Vec::new();
        let mut changes = Vec::new();
        let mut indexed_changes = Vec::new();
        let mut last = None;
        let entries: Vec<Entry> = entries.into_iter().collect();
        let targets = self.shared.workspace_targets(&entries);
        let discarded;
        let t = std::time::Instant::now();
        {
            let lock = std::time::Instant::now();
            let mut state = self.shared.lock_for_apply(&targets).await?;
            crate::prof::add("apply_lock", lock, 1);
            for entry in entries {
                let index = entry.log_id.index;
                state.last_applied = Some(entry.log_id);
                last = Some(index);
                match entry.payload {
                    EntryPayload::Blank => responses.push(Response::Ok),
                    EntryPayload::Normal(command) => {
                        responses.push(state.apply(command, &mut changes));
                    }
                    EntryPayload::Membership(membership) => {
                        state.membership = StoredMembership::new(Some(entry.log_id), membership);
                        responses.push(Response::Ok);
                    }
                }
                indexed_changes.extend(
                    changes
                        .drain(..)
                        .enumerate()
                        .map(|(offset, change)| ((index, offset as u64), change)),
                );
            }
            for ms in std::mem::take(&mut state.turns_finished) {
                self.shared.turn_window.observe(Duration::from_millis(ms));
            }
            discarded = std::mem::take(&mut state.deleted_discard);
        }
        if !discarded.is_empty() {
            tokio::task::spawn_blocking(move || drop(discarded))
                .await
                .map_err(sm_err)?;
        }
        crate::prof::add("apply", t, 1);
        let t = std::time::Instant::now();
        for (order, change) in indexed_changes {
            drop(self.shared.weigh_applied(&change, order));
            self.shared.publish_at(change, order.0);
        }
        crate::prof::add("publish", t, 1);
        if let Some(last) = last {
            self.shared.applied.send_replace(last);
        }
        Ok(responses)
    }

    async fn get_snapshot_builder(&mut self) -> Self::SnapshotBuilder {
        self.clone()
    }

    async fn begin_receiving_snapshot(&mut self) -> Result<Box<tokio::fs::File>, StorageError> {
        let dir = self.dir.clone();
        let file = tokio::task::spawn_blocking(move || tempfile::tempfile_in(dir))
            .await
            .map_err(sm_err)?
            .map_err(sm_err)?;
        Ok(Box::new(tokio::fs::File::from_std(file)))
    }

    async fn install_snapshot(
        &mut self,
        meta: &SnapshotMeta<NodeId, openraft::BasicNode>,
        snapshot: Box<tokio::fs::File>,
    ) -> Result<(), StorageError> {
        let started = Instant::now();
        // Decision: shed what the object store holds before parsing the
        // new state next to the old one. A node that rejoins after a kill
        // holds the state it restored and replayed when its leader's
        // snapshot arrives; on EKS (run 43747035567) that was 6 GB at 14 000
        // sessions, and parsing the 25 000-session state beside it ran the
        // node out of its 12 GiB five times in a row. Shedding is what the
        // memory budget does under pressure, so readers page events back as
        // usual. The old state is dropped after the swap, outside the lock.
        let mut file = snapshot.into_std().await;
        let writer = self.snapshot_writer.clone().lock_owned().await;
        let freed = self.shared.shed_stored();
        let (dir, meta) = (self.dir.clone(), meta.clone());
        let state = tokio::task::spawn_blocking(move || -> io::Result<_> {
            file.rewind()?;
            let mut state: ShardState = serde_json::from_reader(io::BufReader::new(&file))?;
            crate::protocol::ensure_supported(state.active_protocol_version())?;
            let stamp = SnapshotStamp::of(&meta.snapshot_id, &state);
            state.resolve_definitions();
            let bytes = snapshot_format::write_snapshot_stream(&dir, &meta, &mut file)?;
            Ok((state, bytes, stamp, writer))
        })
        .await
        .map_err(sm_err)?
        .map_err(sm_err)?;
        let (state, bytes, stamp, _writer) = state;
        let applied = state.last_applied.map(|id| id.index).unwrap_or(0);
        let sessions: Vec<_> = state.sessions.keys().copied().collect();
        tracing::info!(
            bytes,
            sessions = sessions.len(),
            applied,
            freed,
            "installing a snapshot"
        );
        // A failed write must not make an unpersisted snapshot visible to
        // readers, watchers or the applied-index waiters.
        let old = std::mem::replace(&mut *self.shared.state.write(), state);
        *self.shared.snapshot_stamp.lock() = Some(stamp);
        let current_ids: HashSet<_> = sessions.iter().copied().collect();
        let removed: Vec<_> = old
            .sessions
            .keys()
            .copied()
            .filter(|session| !current_ids.contains(session))
            .collect();
        drop(old);
        self.shared.changed.lock().clear();
        self.shared.touched.lock().clear();
        self.shared.applied.send_replace(applied);
        for session in sessions.into_iter().chain(removed) {
            self.shared.publish_at(Change::Session(session), applied);
        }
        crate::prof::add("snapshot_install", started, 1);
        Ok(())
    }

    async fn get_current_snapshot(&mut self) -> Result<Option<Snapshot<TypeConfig>>, StorageError> {
        let started = Instant::now();
        let dir = self.dir.clone();
        let stored =
            tokio::task::spawn_blocking(move || snapshot_format::read_snapshot_stream(&dir))
                .await
                .map_err(sm_err)?
                .map_err(sm_err)?;
        crate::prof::add("snapshot_stream", started, 1);
        Ok(stored.map(|(meta, data)| Snapshot {
            meta,
            snapshot: Box::new(tokio::fs::File::from_std(data)),
        }))
    }
}

/// The snapshot interval of `node`: `every` for node 1, a tenth more for
/// each later node, so replicas of one shard build their snapshots apart.
pub(crate) fn staggered(every: u64, node: crate::types::NodeId) -> u64 {
    every + every / 10 * node.saturating_sub(1).min(9)
}

/// Whether a node takes a snapshot now to purge its Raft log: `held` bytes
/// of entries after the last snapshot passed a sixteenth of the memory
/// `budget` (staggered by node), and it is ten times as long as the last
/// snapshot took since it was taken (at least five seconds).
///
/// Decision: a sixteenth, not a quarter. The log costs about two and a half
/// times its entries' bytes in resident memory (decoded copies, replication
/// buffers), and the entry-count trigger alone left 300 to 500 seconds
/// between snapshots under load. In the 75 000-agent gate (EKS run
/// 45179434646) five nodes ran out of memory holding 1.0 to 1.6 GB of log
/// against a quarter-budget trigger of 2.25 GB that never fired; a snapshot
/// there dropped the node's memory by 3.5 GB for 1.4 GB of log.
pub(crate) fn log_wants_snapshot(
    held: u64,
    budget: u64,
    node: crate::types::NodeId,
    since_last: std::time::Duration,
    last_took: std::time::Duration,
) -> bool {
    let wait = (last_took * 10).max(std::time::Duration::from_secs(5));
    held > staggered(budget / 16, node) && since_last > wait
}

#[cfg(test)]
mod sm_snapshot_tests;

mod files;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod flush_cpu_tests;
