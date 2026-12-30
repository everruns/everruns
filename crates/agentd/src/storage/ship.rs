//! Log shipping: the shard's loss window on quorum loss.
//!
//! Data plane v2 design, "Disaster recovery": a shard that loses quorum (two
//! zones, correlated disks) is rebuilt from its last archived snapshot plus
//! the log its leader shipped to the object store since, and the log a
//! surviving replica still holds (`restore.rs`).
//!
//! Decisions:
//! - The leader ships committed (applied) entries, an object at most every
//!   [`SHIP_EVERY`] (sooner once [`MAX_ENTRIES`] wait), holding a contiguous
//!   index range of the shard's current incarnation (`restore_points.rs`).
//!   A range holds the same entries whoever ships it, so a new leader that
//!   ships an overlapping range again changes nothing, and restore takes
//!   each index once.
//! - Ten seconds, not one: every object is a billed request, and at one a
//!   second per shard the shipped log alone was a large share of a load
//!   run's 20 million object writes (2026-11-22). The window it bounds only
//!   matters when a shard loses two of its three zones, and then a
//!   surviving replica's own log narrows it again (`restore --survivor`).
//! - A new leader resumes after the highest shipped index in the store; its
//!   own log has everything after it unless a snapshot purged it, in which
//!   case it ships from its first entry and restore starts from an archived
//!   snapshot at or past the gap.
//! - If shipping falls more than [`BEHIND_LIMIT`] behind, the shard stops
//!   admitting new work ([`Shipper::behind`]) until it catches up, so the
//!   loss window is a bound and not a hope.
//! - Some writes must survive losing every replica before they are
//!   answered ([`ships_first`]): the start of a tool call that is not safe
//!   to repeat, a session's create, and every step of a move. A rebuild then
//!   knows every call that started (it reports a lost outcome as unknown
//!   instead of running the call again), never loses a session someone was
//!   told exists, and never finds a session in two shards. Such a write is
//!   shipped to the object store before it is answered (`Node::ship_first`);
//!   writers waiting together share one object, and the object carries every
//!   entry committed before it, so the plain writes around it ship early too.
//! - Shipping is one at a time per node: the loop and the writes that
//!   ship first share one lock, so progress is never read half-updated.

use std::time::{Duration, Instant};

use openraft::RaftLogReader;
use parking_lot::Mutex;

use crate::state::{Command, ShardId};
use crate::store::Store;
use crate::types::Entry;
use crate::wal::Wal;

/// The longest a committed entry waits before the leader ships it.
pub const SHIP_EVERY: Duration = Duration::from_secs(10);

/// How often the leader checks whether shipping is due.
pub const SHIP_TICK: Duration = Duration::from_secs(1);

/// Unshipped work older than this stops admission.
pub const BEHIND_LIMIT: Duration = Duration::from_secs(30);

/// Entries per shipped object, at most; a backlog ships in several, and
/// this many waiting ship before [`SHIP_EVERY`] is up.
pub const MAX_ENTRIES: usize = 4096;

/// Ships one shard's committed log from its leader.
pub struct Shipper {
    store: Store,
    shard: ShardId,
    wal: Wal,
    state: Mutex<Progress>,
    busy: tokio::sync::Mutex<()>,
    /// The least time between two ship-first objects ([`flush`]).
    ///
    /// [`flush`]: Self::flush
    flush_every: Duration,
    /// When the last ship-first object was written.
    last_flush: Mutex<Option<Instant>>,
}

/// Default least time between two ship-first objects of a shard
/// (`AGENTD_SHIP_FIRST_EVERY_MS` overrides it).
///
/// Decision (owner, 2026-11-25): a store write per ship-first write would
/// follow the tool rate into millions of billed requests a day. Writers
/// that arrive within one interval share the next object, so a shard
/// writes at most about ten a second for them, whatever the rate; each
/// such write waits at most one interval longer.
pub const FLUSH_EVERY: Duration = Duration::from_millis(100);

fn flush_every() -> Duration {
    std::env::var("AGENTD_SHIP_FIRST_EVERY_MS")
        .ok()
        .and_then(|ms| ms.parse().ok())
        .map_or(FLUSH_EVERY, Duration::from_millis)
}

#[derive(Default)]
struct Progress {
    /// The incarnation `shipped` counts in.
    inc: u64,
    /// Highest shipped index; `None` until read from the store (after a
    /// leadership change, the store is the truth).
    shipped: Option<u64>,
    /// When the oldest entry not shipped yet was first seen.
    pending_since: Option<Instant>,
}

impl Shipper {
    pub fn new(store: Store, shard: ShardId, wal: Wal) -> Self {
        Self {
            store,
            shard,
            wal,
            state: Mutex::default(),
            busy: tokio::sync::Mutex::new(()),
            flush_every: flush_every(),
            last_flush: Mutex::new(None),
        }
    }

    /// This node stopped leading: the next leader term resumes from the
    /// store.
    pub fn reset(&self) {
        *self.state.lock() = Progress::default();
    }

    /// Highest index known shipped by this node.
    pub fn shipped(&self) -> Option<u64> {
        self.state.lock().shipped
    }

    /// Whether unshipped entries have waited longer than [`BEHIND_LIMIT`].
    pub fn behind(&self) -> bool {
        self.state
            .lock()
            .pending_since
            .is_some_and(|since| since.elapsed() > BEHIND_LIMIT)
    }

    /// Since when the oldest unshipped entry has waited, if any does.
    pub fn waiting_since(&self) -> Option<Instant> {
        self.state.lock().pending_since
    }

    /// Note that entries up to `applied` exist; call on every tick.
    pub fn observe(&self, applied: u64) {
        let mut state = self.state.lock();
        if state.shipped.is_none_or(|shipped| applied > shipped) {
            state.pending_since.get_or_insert_with(Instant::now);
        }
    }

    /// Whether the loop should ship now: the oldest waiting entry is
    /// [`SHIP_EVERY`] old, [`MAX_ENTRIES`] wait, or this leader term has not
    /// read its progress from the store yet.
    pub fn due(&self, applied: u64, inc: u64) -> bool {
        let state = self.state.lock();
        let Some(shipped) = state.shipped.filter(|_| state.inc == inc) else {
            return true;
        };
        applied > shipped
            && (applied - shipped >= MAX_ENTRIES as u64
                || state
                    .pending_since
                    .is_some_and(|since| since.elapsed() >= SHIP_EVERY))
    }

    /// Ship every entry through `applied` of incarnation `inc` that is not
    /// shipped yet. Returns the highest shipped index.
    pub async fn ship(&self, applied: u64, inc: u64) -> anyhow::Result<u64> {
        let _one = self.busy.lock().await;
        self.ship_locked(applied, inc).await
    }

    /// [`Self::ship`] with `busy` held.
    async fn ship_locked(&self, applied: u64, inc: u64) -> anyhow::Result<u64> {
        let resume = {
            let mut state = self.state.lock();
            if state.inc != inc {
                *state = Progress {
                    inc,
                    ..Progress::default()
                };
            }
            state.shipped
        };
        let mut shipped = match resume {
            Some(shipped) => Some(shipped),
            None => {
                #[cfg(unix)]
                if let Some(custody) = self.wal.custody() {
                    custody.primary_tip(&self.store, self.shard, inc).await?
                } else {
                    self.resume_legacy(inc).await?
                }
                #[cfg(not(unix))]
                self.resume_legacy(inc).await?
            }
        };
        while shipped.is_none_or(|last| last < applied) {
            let next = shipped.map_or(0, |last| last + 1);
            let limit = MAX_ENTRIES;
            #[cfg(unix)]
            let limit = if self.wal.custody().is_some() {
                // Native mode uses framed 64KiB group-commit entries. Bound
                // transport bytes and parent bookkeeping before reading WAL;
                // splitting a shipment never re-dispatches a domain command.
                128
            } else {
                limit
            };
            let through = applied.min(next.saturating_add(limit as u64 - 1));
            let mut wal = self.wal.clone();
            let entries: Vec<Entry> = wal
                .try_get_log_entries(next..=through)
                .await
                .map_err(|error| anyhow::anyhow!("read log: {error}"))?
                .into_iter()
                .take(limit)
                .collect();
            let (Some(first), Some(last)) = (entries.first(), entries.last()) else {
                anyhow::ensure!(
                    self.covers_base(inc, applied).await?,
                    "log entries through {applied} are unavailable and no archived snapshot covers them"
                );
                shipped = Some(applied);
                break;
            };
            let (first, last) = (first.log_id.index, last.log_id.index);
            if first != next {
                anyhow::ensure!(
                    self.covers_base(inc, first.saturating_sub(1)).await?,
                    "log prefix before {first} has no archived snapshot; retry after archiving a covering snapshot"
                );
                tracing::warn!(
                    shard = self.shard,
                    from = next,
                    first,
                    "log before {first} was purged into a snapshot before it shipped"
                );
            }
            #[cfg(unix)]
            if let Some(custody) = self.wal.custody() {
                custody
                    .publish(&self.store, self.shard, inc, entries)
                    .await?;
            } else {
                self.store
                    .put_log(self.shard, inc, first, last, serde_json::to_vec(&entries)?)
                    .await?;
            }
            #[cfg(not(unix))]
            self.store
                .put_log(self.shard, inc, first, last, serde_json::to_vec(&entries)?)
                .await?;
            shipped = Some(last);
        }
        let mut state = self.state.lock();
        state.shipped = shipped;
        if shipped.is_some_and(|last| last >= applied) {
            state.pending_since = None;
        }
        Ok(shipped.unwrap_or(0))
    }

    async fn covers_base(&self, inc: u64, index: u64) -> anyhow::Result<bool> {
        #[cfg(unix)]
        if let Some(custody) = self.wal.custody() {
            return custody
                .covers_base(&self.store, self.shard, inc, index)
                .await;
        }
        Ok(self
            .store
            .snapshot_copies(self.shard)
            .await?
            .iter()
            .any(|copy| copy.inc == inc && copy.index >= index))
    }

    async fn resume_legacy(&self, inc: u64) -> anyhow::Result<Option<u64>> {
        let ranges = self.store.shipped(self.shard, inc).await?;
        // Older writers omitted the bootstrap membership at index0.
        // Backfill its actual WAL entry while a live replica has it;
        // never infer membership from a later protocol command.
        if inc == 0 && !ranges.is_empty() && ranges.iter().all(|(first, _)| *first > 0) {
            let mut wal = self.wal.clone();
            let bootstrap = wal
                .try_get_log_entries(0..=0)
                .await
                .map_err(|error| anyhow::anyhow!("read bootstrap log: {error}"))?;
            if bootstrap
                .first()
                .is_some_and(|entry| entry.log_id.index == 0)
            {
                self.store
                    .put_log(self.shard, inc, 0, 0, serde_json::to_vec(&bootstrap)?)
                    .await?;
            } else {
                anyhow::ensure!(
                    self.store
                        .snapshot_copies(self.shard)
                        .await?
                        .iter()
                        .any(|copy| copy.inc == inc),
                    "bootstrap membership is absent from archived log and live WAL; recover an archived snapshot or surviving replica before shipping"
                );
            }
        }
        Ok(ranges.iter().map(|(_, last)| *last).max())
    }

    /// Ship through `index` now, unless it already is. `latest` reads the
    /// node's applied index once this writer's turn comes.
    ///
    /// Decision: writers that ship first queue on one lock, at most one
    /// object every [`FLUSH_EVERY`], so each ships
    /// everything applied when its turn comes, not only its own entry. The
    /// writers queued behind it then find their entries shipped and return
    /// without a write: one object per turn of the lock however many
    /// writers wait, which keeps the cost flat under load.
    pub async fn flush(
        &self,
        index: u64,
        inc: u64,
        latest: impl Fn() -> u64,
    ) -> anyhow::Result<()> {
        if self.covers(index, inc) {
            return Ok(());
        }
        let _one = self.busy.lock().await;
        if self.covers(index, inc) {
            return Ok(());
        }
        // Wait out the rest of the interval since the last object, holding
        // the lock: writers arriving meanwhile queue behind it and find
        // their entries in the object it writes.
        let since = *self.last_flush.lock();
        if let Some(wait) = since.and_then(|at| self.flush_every.checked_sub(at.elapsed())) {
            tokio::time::sleep(wait).await;
        }
        let shipped = self.ship_locked(latest().max(index), inc).await.map(|_| ());
        *self.last_flush.lock() = Some(Instant::now());
        shipped
    }

    fn covers(&self, index: u64, inc: u64) -> bool {
        let state = self.state.lock();
        state.inc == inc && state.shipped.is_some_and(|shipped| shipped >= index)
    }
}

/// Whether `command` is answered only once it is shipped (see the module
/// decisions).
pub fn ships_first(command: &Command) -> bool {
    use everruns::hosting::spi::session_commands::SessionCommand;
    use everruns_contracts::runtime::events::EventData;
    use everruns_contracts::tool_types::SideEffectClass;
    match command {
        Command::Batch { commands } | Command::Chain { commands } => {
            commands.iter().any(ships_first)
        }
        Command::AppendBatch { entries, .. } => entries.iter().any(|entry| matches!(
            &entry.request.data, EventData::ToolStarted(started) if matches!(started.side_effect_class,
                None | Some(SideEffectClass::AtMostOnce))
        )),
        Command::Append { request, .. } => match &request.data {
            // An unknown tool is treated as the default class: not safe to
            // repeat.
            EventData::ToolStarted(started) => matches!(
                started.side_effect_class,
                None | Some(SideEffectClass::AtMostOnce)
            ),
            _ => false,
        },
        Command::Host { command, .. } => matches!(command, SessionCommand::Create { .. }),
        Command::Place { .. }
        | Command::Freeze { .. }
        | Command::Import { .. }
        | Command::Activate { .. }
        | Command::Forward { .. }
        | Command::Drop { .. }
        | Command::Thaw { .. }
        | Command::Revert { .. }
        | Command::RevertPrepare { .. }
        | Command::FeedCustodyReady { .. }
        | Command::DeleteSession { .. }
        | Command::DeleteDirectory { .. } => true,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::wal::tests::{append_durable, entry};

    /// Ship-first objects are at least `FLUSH_EVERY` apart: a writer right
    /// after one waits out the interval, and its object carries whatever
    /// was applied meanwhile.
    #[tokio::test]
    async fn ship_first_objects_are_an_interval_apart() {
        let dir = tempfile::tempdir().expect("tempdir");
        let wal = Wal::open(dir.path()).expect("wal");
        append_durable(&wal, (0..=20).map(|index| entry(1, index)).collect()).await;
        let store = Store::open("memory:///").expect("store");
        let shipper = Shipper::new(store.clone(), 0, wal);
        shipper.flush(5, 1, || 5).await.expect("first");
        let started = Instant::now();
        shipper.flush(6, 1, || 20).await.expect("second");
        assert!(
            started.elapsed() >= FLUSH_EVERY - Duration::from_millis(5),
            "{:?}",
            started.elapsed()
        );
        // Already covered: no wait, no object.
        let started = Instant::now();
        shipper.flush(18, 1, || 20).await.expect("covered");
        assert!(started.elapsed() < FLUSH_EVERY / 2);
        assert_eq!(
            store.shipped(0, 1).await.expect("list"),
            vec![(0, 5), (6, 20)]
        );
    }

    /// Writers that ship first and queue together cost one object, not one
    /// each: the first through the lock ships what every one of them needs.
    #[tokio::test]
    async fn queued_writers_share_one_object() {
        let dir = tempfile::tempdir().expect("tempdir");
        let wal = Wal::open(dir.path()).expect("wal");
        append_durable(&wal, (0..=20).map(|index| entry(1, index)).collect()).await;
        let store = Store::open("memory:///").expect("store");
        let shipper = Arc::new(Shipper::new(store.clone(), 0, wal));
        let held = shipper.busy.lock().await;
        let writers: Vec<_> = (1..=20)
            .map(|index| {
                let shipper = shipper.clone();
                tokio::spawn(async move { shipper.flush(index, 1, || 20).await })
            })
            .collect();
        tokio::task::yield_now().await;
        drop(held);
        for writer in writers {
            writer.await.expect("join").expect("flush");
        }
        assert_eq!(store.shipped(0, 1).await.expect("list"), vec![(0, 20)]);
        assert_eq!(shipper.shipped(), Some(20));
    }
}
