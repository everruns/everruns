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

use std::collections::{BTreeMap, HashMap, HashSet};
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
    /// Applied events seen on this replica, for a bounded size sample.
    events_seen: AtomicU64,
    /// How long the last snapshot took to build and write, in ms.
    pub snapshot_ms: AtomicU64,
    /// When this replica last built a snapshot (or started).
    last_snapshot: parking_lot::Mutex<Instant>,
    /// Whether this replica leads its shard, as the ship loop last saw it
    /// (`set_leading`): only the leader copies its snapshots to the object
    /// store.
    leading: std::sync::atomic::AtomicBool,
    /// Snapshot copies on their way to the object store.
    archiver: Arc<Archiver>,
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
    if s.events.is_empty() || s.flushed() < last {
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
            events_seen: AtomicU64::new(0),
            snapshot_ms: AtomicU64::new(0),
            last_snapshot: parking_lot::Mutex::new(Instant::now()),
            leading: Default::default(),
            archiver: Default::default(),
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
    pub async fn resolved(&self, session: SessionId, events: &mut [Event]) -> anyhow::Result<()> {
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

    /// Leader only: store the workspace lists of up to `limit` sessions
    /// idle for `idle_for` whose list is not stored at its version, and
    /// return the `FilesStored` commands that record them.
    pub async fn store_file_lists(
        &self,
        limit: usize,
        idle_for: std::time::Duration,
    ) -> Vec<Command> {
        type Job = (
            SessionId,
            Option<String>,
            u64,
            BTreeMap<String, crate::files::Entry>,
        );
        let jobs: Vec<Job> = {
            let touched = self.touched.lock();
            let state = self.state.read();
            state
                .sessions
                .iter()
                .filter(|(id, s)| {
                    s.idle()
                        && s.files.wants_storing()
                        && touched.get(*id).is_none_or(|at| at.elapsed() >= idle_for)
                })
                .take(limit)
                .map(|(id, s)| {
                    (
                        *id,
                        s.tenant.clone(),
                        s.files.version,
                        s.files.entries.clone(),
                    )
                })
                .collect()
        };
        stream::iter(jobs)
            .map(|(session, owner, version, entries)| async move {
                match self
                    .store
                    .put_file_list(owner.as_deref(), session, version, &entries)
                    .await
                {
                    Ok(list) => Some(Command::FilesStored { session, list }),
                    Err(error) => {
                        tracing::debug!(%session, %error, "storing a workspace list failed");
                        None
                    }
                }
            })
            .buffer_unordered(8)
            .filter_map(|c| async move { c })
            .collect()
            .await
    }

    /// Load `session`'s workspace list back into memory if it is unloaded
    /// (`files.rs`). Readers call this before they read the entries.
    pub async fn load_files(&self, session: SessionId) -> anyhow::Result<()> {
        let list = {
            let state = self.state.read();
            match state.sessions.get(&session) {
                Some(s) if s.files.unloaded() => s.files.stored.clone(),
                _ => None,
            }
        };
        let Some(list) = list else {
            return Ok(());
        };
        let entries = self.store.get_file_list(&list).await?;
        let mut state = self.state.write();
        if let Some(s) = state.sessions.get_mut(&session) {
            let count = entries.len();
            if s.files.load(&list, entries) {
                FILES_LOADED.fetch_add(count as u64, Ordering::Relaxed);
            }
        }
        Ok(())
    }

    /// Sessions whose workspace `entries` commit to, pieces of an
    /// assembled command (`Command::Part`) included.
    fn workspace_targets(&self, entries: &[Entry]) -> Vec<SessionId> {
        fn sessions(command: &Command, out: &mut Vec<SessionId>) {
            match command {
                Command::Files { session, .. } => out.push(*session),
                Command::Batch { commands } | Command::Chain { commands } => {
                    commands.iter().for_each(|c| sessions(c, out))
                }
                _ => {}
            }
        }
        let mut out = Vec::new();
        // Assemblies as they will stand when each piece applies.
        let mut pending: HashMap<uuid::Uuid, String> = HashMap::new();
        for entry in entries {
            let EntryPayload::Normal(command) = &entry.payload else {
                continue;
            };
            match command {
                Command::Part {
                    id,
                    seq,
                    total,
                    data,
                    ..
                } => {
                    let mut text = if *seq == 0 {
                        String::new()
                    } else {
                        pending.remove(id).unwrap_or_else(|| {
                            self.state
                                .read()
                                .parts
                                .get(id)
                                .map(|a| a.data.clone())
                                .unwrap_or_default()
                        })
                    };
                    text.push_str(data);
                    if seq + 1 < *total {
                        pending.insert(*id, text);
                    } else if let Ok(whole) = serde_json::from_str::<Command>(&text) {
                        sessions(&whole, &mut out);
                    }
                }
                other => sessions(other, &mut out),
            }
        }
        let mut seen = HashSet::new();
        out.retain(|id| seen.insert(*id));
        out
    }

    /// Load the unloaded workspace lists of `sessions`, so apply never
    /// meets one. Retries the store until it answers: a replica that cannot
    /// apply a commit must not skip it. A list the store does not hold, or
    /// holds other bytes for, is a storage fault.
    #[allow(clippy::result_large_err)] // openraft's own error type
    async fn load_for_apply(&self, sessions: &[SessionId]) -> Result<(), StorageError> {
        for &session in sessions {
            let mut delay = std::time::Duration::from_millis(100);
            loop {
                match self.load_files(session).await {
                    Ok(()) => break,
                    Err(error)
                        if crate::store::is_not_found(&error)
                            || error.downcast_ref::<crate::store::ListFault>().is_some() =>
                    {
                        tracing::error!(%session, %error, "a workspace list is not loadable");
                        return Err(sm_err(io::Error::other(error.to_string())));
                    }
                    Err(error) => {
                        tracing::warn!(%session, %error, "loading a workspace list to apply a commit");
                        tokio::time::sleep(delay).await;
                        delay = (delay * 2).min(std::time::Duration::from_secs(5));
                    }
                }
            }
        }
        Ok(())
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
        &self,
        limit: usize,
        idle_for: std::time::Duration,
        writer: u64,
    ) -> Vec<Flushed> {
        // Per session: a compaction of stored segments `(from, to)`, or a
        // flush of the unstored tail.
        type Job = (SessionId, Option<(i32, i32)>);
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
                        .then_some((*id, compact))
                })
                .take(limit)
                .collect();
            (jobs, state.incarnation)
        };
        if jobs.is_empty() {
            return Vec::new();
        }
        let mut reads = stream::iter(jobs)
            .map(|(id, range)| async move {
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
                    Ok(events) if !events.is_empty() => Some((id, events, replaced)),
                    Ok(_) => None,
                    Err(error) => {
                        tracing::warn!(session = %id, %error, "reading events to store failed");
                        None
                    }
                }
            })
            .buffer_unordered(64);
        let new_pack =
            || crate::packs::PackBuilder::new(crate::packs::PackId::new(self.shard, inc, writer));
        let (mut pack, mut pending, mut out) = (new_pack(), Vec::new(), Vec::new());
        while let Some(read) = reads.next().await {
            let Some((session, events, replaced)) = read else {
                continue;
            };
            let branch = self
                .state
                .read()
                .sessions
                .get(&session)
                .map_or(0, |s| s.branch);
            match pack.add(&events, branch) {
                Ok(seg) => {
                    self.weigh(seg.events.1 as usize, events.len());
                    let compact = !replaced.is_empty();
                    pending.push(Flushed {
                        session,
                        seg,
                        compact,
                        replaced,
                    });
                }
                Err(error) => {
                    tracing::warn!(%session, %error, "adding a segment to a pack failed");
                    continue;
                }
            }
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
                tracing::warn!(%id, entries = pending.len(), %error, "pack write failed");
                pending.clear();
            }
        }
    }

    /// Weigh the in-memory size estimate by `bytes` of JSON just written
    /// for `events` events.
    fn weigh(&self, bytes: usize, events: usize) {
        let per = bytes as u64 * HEAP_PER_JSON_BYTE / events.max(1) as u64;
        let old = self.event_bytes.load(Ordering::Relaxed);
        self.event_bytes
            .store((old * 7 + per) / 8, Ordering::Relaxed);
    }

    /// Followers never build packs, so sample committed events outside the
    /// state lock to keep their resident estimate calibrated too. A prime
    /// interval avoids repeatedly sampling one position in a turn's events.
    fn weigh_applied(&self, change: &Change) {
        const SAMPLE_EVERY: u64 = 127;
        if let Change::Event(_, event) = change
            && self
                .events_seen
                .fetch_add(1, Ordering::Relaxed)
                .is_multiple_of(SAMPLE_EVERY)
            && let Ok(bytes) = serde_json::to_vec(event.as_ref())
        {
            self.weigh(bytes.len(), 1);
        }
    }

    /// How long since this replica last built a snapshot (or started).
    pub fn last_snapshot_age(&self) -> std::time::Duration {
        self.last_snapshot.lock().elapsed()
    }

    /// Estimated bytes of resident events in memory, and their count.
    ///
    /// Decision: an event in memory takes about half again its encoded
    /// size (parsed values, maps, string headers). Counting encoded bytes
    /// put the journal at 115 MB on a node whose heap profile held 170 MB
    /// of it (2026-11-23), so the budget let it grow past what it allows.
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

mod snapshot_format;
pub use snapshot_format::decode_archived;
use snapshot_format::snapshot_header;
pub(crate) use snapshot_format::{
    archived_parts, read_snapshot_file, split_snapshot, write_snapshot_file,
};

/// One snapshot copy waiting for the object store.
#[derive(Clone)]
struct Copy {
    generation: u64,
    id: String,
    inc: u64,
    index: u64,
    clock_ms: i64,
    parts: [bytes::Bytes; 2],
}

/// Snapshot copies to the object store: one in flight, the newest waiting.
struct Archiver {
    busy: std::sync::atomic::AtomicBool,
    next: parking_lot::Mutex<Option<Copy>>,
    generation: watch::Sender<u64>,
}

impl Default for Archiver {
    fn default() -> Self {
        Self {
            busy: Default::default(),
            next: Default::default(),
            generation: watch::channel(0).0,
        }
    }
}

/// The fields of a shard state an archived copy is named by.
#[derive(serde::Deserialize)]
struct Stamp {
    #[serde(default)]
    incarnation: u64,
    #[serde(default)]
    clock_ms: i64,
}

impl Shared {
    /// The ship loop's view of whether this replica leads. A replica that
    /// starts leading copies its current snapshot: the log it ships starts
    /// after that snapshot when the snapshot purged entries it had not
    /// shipped (`ship.rs`), and restore needs a copy at or past that gap.
    pub fn set_leading(self: &Arc<Self>, leading: bool) {
        if !leading {
            self.leading.store(false, Ordering::Release);
            let mut next = self.archiver.next.lock();
            next.take();
            self.archiver
                .generation
                .send_modify(|generation| *generation += 1);
            return;
        }
        if self.leading.swap(true, Ordering::Relaxed) {
            return;
        }
        let Some(dir) = self.snapshot_dir.get().cloned() else {
            return;
        };
        let shared = self.clone();
        tokio::spawn(async move {
            let read = tokio::task::spawn_blocking(move || {
                let Some((meta, data)) = read_snapshot_file(&dir)? else {
                    return Ok(None);
                };
                let stamp: Stamp = serde_json::from_slice(&data)?;
                io::Result::Ok(Some((meta, data, stamp)))
            })
            .await;
            match read {
                Ok(Ok(Some((meta, data, stamp)))) => {
                    shared.archive(&meta, data.into(), stamp.incarnation, stamp.clock_ms)
                }
                Ok(Ok(None)) => {}
                Ok(Err(error)) => {
                    tracing::warn!(%error, "reading the snapshot to copy failed")
                }
                Err(error) => tracing::warn!(%error, "reading the snapshot to copy failed"),
            }
        });
    }

    /// Copy a snapshot to the object store; best effort, and only while
    /// this replica leads. It shares `data` with the caller instead of
    /// copying it.
    ///
    /// Decision: the leader's copies only, one upload at a time, and the
    /// newest snapshot waiting replaces an older one. Every replica's
    /// snapshot of a shard is the same state and restore takes the newest
    /// copy whoever wrote it, so three copies bought nothing and tripled
    /// the upload. In EKS run 43827766384 all nine nodes uploaded a whole
    /// shard state every few minutes through a NAT whose burst ran out, and
    /// once S3 slowed every spawned upload held its snapshot in memory
    /// until it finished or failed. Now a node holds at most two.
    ///
    /// Decision: a failed upload is tried again (backing off to 10 s, the shipping cadence) until
    /// it lands or a newer snapshot replaces it. While the object store is
    /// down the shard still snapshots and purges its log, and the shipper
    /// can then only ship from past the purge (`ship.rs`); restore bridges
    /// that gap with an archived snapshot at or past it. A copy given up
    /// on left the shipped log with a hole no snapshot covered, and the
    /// shard could not be rebuilt (10-minute store outage on the Mac mini,
    /// 2026-11-24: "shipped log ... has a hole: 565 to 1025").
    pub(crate) fn archive(&self, meta: &Meta, data: bytes::Bytes, inc: u64, clock_ms: i64) {
        if !self.leading.load(Ordering::Relaxed) {
            return;
        }
        let Ok(header) = snapshot_header(meta, &data) else {
            return;
        };
        let mut next = self.archiver.next.lock();
        if !self.leading.load(Ordering::Acquire) {
            return;
        }
        *next = Some(Copy {
            generation: *self.archiver.generation.borrow(),
            id: meta.snapshot_id.clone(),
            inc,
            index: meta.last_log_id.map_or(0, |id| id.index),
            clock_ms,
            parts: [bytes::Bytes::from(header), data],
        });
        drop(next);
        if self.archiver.busy.swap(true, Ordering::AcqRel) {
            return;
        }
        let (archiver, store, shard) = (self.archiver.clone(), self.store.clone(), self.shard);
        let mut generation = archiver.generation.subscribe();
        tokio::spawn(async move {
            let mut backoff = std::time::Duration::from_secs(1);
            loop {
                generation.borrow_and_update();
                let next = archiver.next.lock().take();
                let Some(copy) = next else {
                    archiver.busy.store(false, Ordering::Release);
                    // A copy queued after the take and before the store
                    // went unseen: go on unless another upload took it.
                    if archiver.next.lock().is_none() || archiver.busy.swap(true, Ordering::AcqRel)
                    {
                        break;
                    }
                    continue;
                };
                if copy.generation != *generation.borrow() {
                    continue;
                }
                let result = tokio::select! {
                    result = store.put_snapshot(
                        shard,
                        &copy.id,
                        copy.inc,
                        copy.index,
                        copy.clock_ms,
                        copy.parts.clone(),
                    ) => result,
                    _ = generation.changed() => continue,
                };
                if copy.generation != *generation.borrow() {
                    continue;
                }
                if let Err(error) = result {
                    tracing::warn!(%error, index = copy.index, "snapshot copy to the object store failed; trying again");
                    {
                        let mut next = archiver.next.lock();
                        if next.is_none() {
                            *next = Some(copy);
                        }
                    }
                    tokio::select! {
                        _ = tokio::time::sleep(backoff) => {},
                        _ = generation.changed() => {},
                    }
                    backoff = (backoff * 2).min(std::time::Duration::from_secs(10));
                } else {
                    backoff = std::time::Duration::from_secs(1);
                }
            }
        });
    }
}

/// The Raft-facing state machine.
#[derive(Clone)]
pub struct StateMachine {
    shared: Arc<Shared>,
    dir: PathBuf,
    snapshot_seq: Arc<std::sync::atomic::AtomicU64>,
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
        importing: s.importing,
        turn_start: s.turn_start,
        checkpoints: s.checkpoints.clone(),
        files: s.files.clone(),
        platform: s.platform.clone(),
        sqldb: s.sqldb.clone(),
        branch: s.branch,
        labels: s.labels.clone(),
        blobs: s.blobs,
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
            shared,
            dir,
            snapshot_seq: Default::default(),
        };
        if let Some((_, data)) = machine.read_current()? {
            let mut state: ShardState = serde_json::from_slice(&data).map_err(io::Error::other)?;
            crate::protocol::ensure_supported(state.active_protocol_version())?;
            state.resolve_definitions();
            let applied = state.last_applied.map(|id| id.index).unwrap_or(0);
            *machine.shared.state.write() = state;
            machine.shared.applied.send_replace(applied);
        }
        Ok(machine)
    }

    /// The current snapshot's metadata and state. The state is the file's
    /// own buffer with the header cut off, not a copy.
    fn read_current(&self) -> io::Result<Option<(Meta, Vec<u8>)>> {
        read_snapshot_file(&self.dir)
    }

    /// Write `state` directly to the current snapshot file.
    fn write_current_from(&self, meta: &Meta, state: &ShardState) -> io::Result<()> {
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
            turns_finished: Vec::new(),
        }
    }
}

impl RaftSnapshotBuilder<TypeConfig> for StateMachine {
    async fn build_snapshot(&mut self) -> Result<Snapshot<TypeConfig>, StorageError> {
        let started = Instant::now();
        let mut state = self.snapshot_state();
        state.share_definitions();
        let (last_applied, membership) = (state.last_applied, state.membership.clone());
        let (inc, clock_ms) = (state.incarnation, state.clock_ms);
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
        // Decision: the copy goes straight to the file, and the copy is
        // dropped before anything reads the file back. Serializing into
        // memory held the live state, its copy and the encoded copy at
        // once: 13.2 GB at 25 000 sessions per shard (run 44396952768),
        // and past a 14 GiB node with Phase 2's longer unstored tails
        // (run 45077134741), on all three nodes together.
        let (dir, written) = (self.clone(), meta.clone());
        tokio::task::spawn_blocking(move || {
            let result = dir.write_current_from(&written, &state);
            drop(state);
            result
        })
        .await
        .map_err(sm_err)?
        .map_err(sm_err)?;
        // Only the leader copies its snapshot to the object store; it reads
        // the file back once the copy is gone.
        if self.shared.leading.load(Ordering::Relaxed) {
            let dir = self.dir.clone();
            let archived = tokio::task::spawn_blocking(move || read_snapshot_file(&dir))
                .await
                .map_err(sm_err)?
                .map_err(sm_err)?;
            if let Some((_, data)) = archived {
                self.shared
                    .archive(&meta, bytes::Bytes::from(data), inc, clock_ms);
            }
        }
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
        let t = std::time::Instant::now();
        {
            let lock = std::time::Instant::now();
            let mut state = loop {
                if !targets.is_empty() {
                    self.shared.load_for_apply(&targets).await?;
                }
                let state = self.shared.state.write();
                // Unloading is a local choice that may run between the load
                // and the lock: load again rather than apply to an empty map.
                if targets
                    .iter()
                    .all(|id| state.sessions.get(id).is_none_or(|s| !s.files.unloaded()))
                {
                    break state;
                }
            };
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
                indexed_changes.extend(changes.drain(..).map(|change| (index, change)));
            }
            for ms in std::mem::take(&mut state.turns_finished) {
                self.shared.turn_window.observe(Duration::from_millis(ms));
            }
        }
        crate::prof::add("apply", t, 1);
        let t = std::time::Instant::now();
        for (index, change) in indexed_changes {
            self.shared.weigh_applied(&change);
            self.shared.publish_at(change, index);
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
        // Decision: shed what the object store holds before parsing the
        // new state next to the old one. A node that rejoins after a kill
        // holds the state it restored and replayed when its leader's
        // snapshot arrives; on EKS (run 43747035567) that was 6 GB at 14 000
        // sessions, and parsing the 25 000-session state beside it ran the
        // node out of its 12 GiB five times in a row. Shedding is what the
        // memory budget does under pressure, so readers page events back as
        // usual. The old state is dropped after the swap, outside the lock.
        let freed = self.shared.shed_stored();
        let mut file = snapshot.into_std().await;
        let (dir, meta) = (self.dir.clone(), meta.clone());
        let (state, bytes) = tokio::task::spawn_blocking(move || -> io::Result<_> {
            file.rewind()?;
            let mut state: ShardState = serde_json::from_reader(io::BufReader::new(&file))?;
            crate::protocol::ensure_supported(state.active_protocol_version())?;
            state.resolve_definitions();
            let bytes = snapshot_format::write_snapshot_stream(&dir, &meta, &mut file)?;
            Ok((state, bytes))
        })
        .await
        .map_err(sm_err)?
        .map_err(sm_err)?;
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
        Ok(())
    }

    async fn get_current_snapshot(&mut self) -> Result<Option<Snapshot<TypeConfig>>, StorageError> {
        let dir = self.dir.clone();
        let stored =
            tokio::task::spawn_blocking(move || snapshot_format::read_snapshot_stream(&dir))
                .await
                .map_err(sm_err)?
                .map_err(sm_err)?;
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
#[path = "sm_snapshot_tests.rs"]
mod sm_snapshot_tests;

#[cfg(test)]
mod tests {
    use super::{event_allowance, log_wants_snapshot};
    use std::time::Duration;

    #[test]
    fn a_log_past_a_sixteenth_of_the_budget_takes_a_snapshot() {
        let budget = 9 * GB;
        let s = Duration::from_secs;
        // The gate's dying nodes held 1.0 to 1.6 GB of log.
        assert!(log_wants_snapshot(GB, budget, 1, s(60), s(3)));
        // Below a sixteenth (576 MiB on 9 GiB) the entry count decides.
        assert!(!log_wants_snapshot(500 << 20, budget, 1, s(60), s(3)));
        // Later replicas wait a tenth more each, so a shard's nodes do not
        // all build at once.
        assert!(log_wants_snapshot(600 << 20, budget, 1, s(60), s(3)));
        assert!(!log_wants_snapshot(600 << 20, budget, 2, s(60), s(3)));
        // Not sooner than ten times the last snapshot took, at least 5 s.
        assert!(!log_wants_snapshot(GB, budget, 1, s(20), s(3)));
        assert!(!log_wants_snapshot(GB, budget, 1, s(4), Duration::ZERO));
        assert!(log_wants_snapshot(GB, budget, 1, s(6), Duration::ZERO));
    }

    const GB: u64 = 1 << 30;

    #[test]
    fn local_indexes_sweep_departed_sessions_but_keep_recent_publications() {
        use crate::state::{Change, SessionState};
        use crate::store::Store;
        use everruns_contracts::typed_id::SessionId;

        let shared = super::Shared::new(Store::open("memory://").unwrap(), 0);
        let live = SessionId::new();
        let departed = SessionId::new();
        let published_after_snapshot = SessionId::new();
        {
            let mut state = shared.state.write();
            state.sessions.insert(live, SessionState::default());
            state.last_applied = Some(openraft::LogId::new(
                openraft::CommittedLeaderId::new(1, 1),
                10,
            ));
        }
        shared.publish_at(Change::Session(live), 10);
        shared.publish_at(Change::Session(departed), 5);
        shared.publish_at(Change::Session(published_after_snapshot), 11);
        for id in [live, departed] {
            shared
                .touched
                .lock()
                .insert(id, std::time::Instant::now() - Duration::from_secs(120));
        }

        shared.sweep_local_indexes();
        let touched = shared.touched.lock();
        let changed = shared.changed.lock();
        assert!(touched.contains_key(&live));
        assert!(changed.contains_key(&live));
        assert!(!touched.contains_key(&departed));
        assert!(!changed.contains_key(&departed));
        assert!(touched.contains_key(&published_after_snapshot));
        assert!(changed.contains_key(&published_after_snapshot));
    }

    /// An applied event is not kept alive by the shard-wide change channel:
    /// once its session lets it go, its memory is free (C3). Session
    /// changes still reach the scheduler.
    #[test]
    fn the_shard_wide_channel_holds_no_events() {
        use crate::state::Change;
        use crate::store::Store;
        use everruns_contracts::typed_id::SessionId;
        use everruns_core::events::{Event, EventContext, SessionActivatedData};
        let shared = super::Shared::new(Store::open("memory://").unwrap(), 0);
        let mut scheduler = shared.changes.subscribe();
        let session = SessionId::new();
        let event = std::sync::Arc::new(Event::new(
            session,
            EventContext::default(),
            SessionActivatedData {
                turn_id: everruns_contracts::typed_id::TurnId::new(),
                input_message_id: everruns_contracts::typed_id::MessageId::new(),
            },
        ));
        shared.publish(Change::Event(session, event.clone()));
        assert_eq!(
            std::sync::Arc::strong_count(&event),
            1,
            "nothing else holds the event"
        );
        shared.publish(Change::Session(session));
        assert!(matches!(scheduler.try_recv(), Ok(Change::Session(s)) if s == session));
        assert!(scheduler.try_recv().is_err());
    }

    #[test]
    fn a_follower_estimates_resident_events_from_applied_samples() {
        use crate::state::{Change, SessionState};
        use crate::store::Store;
        use everruns_contracts::typed_id::SessionId;
        use everruns_core::events::{Event, EventContext, SessionActivatedData};
        use std::sync::Arc;

        let shared = super::Shared::new(Store::open("memory://").unwrap(), 0);
        let session = SessionId::new();
        let event = Arc::new(Event::new(
            session,
            EventContext::default(),
            SessionActivatedData {
                turn_id: everruns_contracts::typed_id::TurnId::new(),
                input_message_id: everruns_contracts::typed_id::MessageId::new(),
            },
        ));
        shared.state.write().sessions.insert(
            session,
            SessionState {
                events: vec![event.as_ref().clone()],
                ..Default::default()
            },
        );
        assert_eq!(shared.resident(), (4096, 1));
        shared.weigh_applied(&Change::Session(session));
        assert_eq!(shared.resident(), (4096, 1));

        let sampled = (4096 * 7
            + serde_json::to_vec(event.as_ref()).unwrap().len() as u64 * super::HEAP_PER_JSON_BYTE)
            / 8;
        let change = Change::Event(session, event);
        shared.weigh_applied(&change);
        assert_eq!(shared.resident(), (sampled, 1));
        for _ in 0..126 {
            shared.weigh_applied(&change);
        }
        assert_eq!(shared.resident(), (sampled, 1));
        shared.weigh_applied(&change);
        assert_ne!(shared.resident(), (sampled, 1));
    }

    /// Before a snapshot install: everything the store holds goes, an
    /// unstored tail stays (no other copy exists), and a busy session keeps
    /// what its next turn reads.
    #[test]
    fn shedding_drops_only_stored_events() {
        use crate::state::{SessionState, ShardState};
        use crate::store::{SegRef, Store};
        use everruns_contracts::typed_id::SessionId;
        use everruns_core::events::{EventContext, SessionActivatedData};

        fn session(id: SessionId, events: i32, stored: i32) -> SessionState {
            let events: Vec<_> = (1..=events)
                .map(|seq| {
                    let mut event = everruns_core::events::Event::new(
                        id,
                        EventContext::default(),
                        SessionActivatedData {
                            turn_id: everruns_contracts::typed_id::TurnId::new(),
                            input_message_id: everruns_contracts::typed_id::MessageId::new(),
                        },
                    );
                    event.sequence = Some(seq);
                    event
                })
                .collect();
            let mut s = SessionState {
                events,
                ..Default::default()
            };
            if stored > 0 {
                s.segments.push(SegRef::legacy(1, stored, 0));
            }
            s
        }
        let shared = super::Shared::new(Store::open("memory://").unwrap(), 0);
        let (stored, tail) = (SessionId::new(), SessionId::new());
        {
            let mut state: parking_lot::RwLockWriteGuard<'_, ShardState> = shared.state.write();
            state.sessions.insert(stored, session(stored, 5, 5));
            state.sessions.insert(tail, session(tail, 5, 3));
        }
        // A pressure pass unloads the stored session once, even when a
        // candidate was selected twice. The snapshot pass then trims the
        // stored prefix of the session with an unstored tail.
        assert_eq!(shared.unload_many([stored, stored, tail]), 5);
        assert_eq!(shared.shed_stored(), 3);
        let state = shared.state.read();
        assert!(state.sessions[&stored].events.is_empty());
        assert_eq!(state.sessions[&stored].last_sequence(), Some(5));
        let kept: Vec<_> = state.sessions[&tail]
            .events
            .iter()
            .map(|e| e.sequence)
            .collect();
        assert_eq!(kept, [Some(4), Some(5)], "the unstored tail stays");
    }

    #[test]
    fn the_budget_counts_what_the_process_holds_besides_events() {
        // Unknown size (not Linux): events get the whole budget.
        assert_eq!(event_allowance(8 * GB, 0, 0), 8 * GB);
        // 3 GB of other state leaves 5 GB for events, however many are in.
        assert_eq!(event_allowance(8 * GB, 4 * GB, GB), 5 * GB);
        assert_eq!(event_allowance(8 * GB, 7 * GB, 4 * GB), 5 * GB);
        // The rest alone past the budget: an eighth, never nothing.
        assert_eq!(event_allowance(8 * GB, 12 * GB, GB), GB);
    }
}
