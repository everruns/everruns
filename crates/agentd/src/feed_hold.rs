//! Delivered feed records waiting to be archived together.
//!
//! Decisions (2026-12-22, the owner asked for fewer small objects; on
//! production the archive held 818,000 objects, 5 KB in the middle):
//! - Delivery and the archive have their own pace. A batch still goes to
//!   the control plane on the loop's next tick (200 ms); once stored there,
//!   it waits here and is archived with what follows, one object per
//!   [`ControlPlane::feed_archive`](crate::node_control::ControlPlane) or
//!   [`HELD_BYTES`].
//! - Nothing here is the only copy. The records stay in replicated state
//!   until their archive is written and `FeedAcked` commits, so a leader
//!   that dies loses only its place: the next one sends them again and the
//!   control plane keeps the first.
//! - A batch with event pointers is archived at once, after what was held
//!   before it. Its custody seal must start at the front of the feed, and a
//!   restore or move of its session waits for its pointers to be
//!   acknowledged. Two in a hundred production batches have one.
//! - A draining shard holds nothing either: it is retired once its feed is
//!   acknowledged.
//! - What is held is still readable: an install's stream takes the records
//!   its archive does not have yet from the leader ([`HeldFeed`],
//!   `install_stream_tail.rs`), so its readers don't wait for the archive.

use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::dp::{FEED_INGEST_MAX_RECORDS, FeedRecord, Record};
use crate::node::Node;
use crate::state::Command;

type Position = (u64, u32);

/// Encoded bytes that are archived without waiting longer.
const HELD_BYTES: usize = 1 << 20;
/// Records that are archived without waiting longer. With one more batch the
/// archive still fits what its reader accepts.
const HELD_RECORDS: usize = FEED_INGEST_MAX_RECORDS - 2 * crate::node_control::FEED_BATCH;

/// How long delivered records may wait: `AGENTD_FEED_ARCHIVE_SECS`, default
/// a minute; `0` archives every batch as it is delivered.
pub(crate) fn window() -> Duration {
    const DEFAULT: Duration = Duration::from_secs(60);
    match std::env::var("AGENTD_FEED_ARCHIVE_SECS") {
        Err(_) => DEFAULT,
        Ok(text) => text.trim().parse().map_or_else(
            |_| {
                tracing::warn!(%text, "AGENTD_FEED_ARCHIVE_SECS is not a number of seconds; keeping the default");
                DEFAULT
            },
            Duration::from_secs,
        ),
    }
}

/// Whether `records` must be archived as soon as they are delivered.
pub(crate) fn urgent(records: &[FeedRecord]) -> bool {
    records
        .iter()
        .any(|r| matches!(r.record, Record::Events { .. }))
}

/// What the leader holds, as a stream reader sees it: `records` follow
/// `archived` without a gap, and everything through `archived` is in the
/// archive. An older copy is still true, only shorter.
#[derive(Clone, Default)]
pub(crate) struct HeldFeed {
    /// 0 until this node first leads.
    pub incarnation: u64,
    pub archived: Position,
    pub records: Arc<Vec<FeedRecord>>,
}

#[derive(Default)]
pub(crate) struct Held {
    incarnation: u64,
    /// The feed's acknowledged position when the first record was held.
    acked: Position,
    records: Arc<Vec<FeedRecord>>,
    bytes: usize,
    since: Option<Instant>,
}

impl Held {
    pub fn len(&self) -> usize {
        self.records.len()
    }

    /// The last held position: delivery continues after it.
    pub fn through(&self) -> Option<Position> {
        self.records.last().map(|r| (r.index, r.ordinal))
    }

    /// Forget records another leader acknowledged, or of another
    /// incarnation; they are sent again when still in state.
    pub fn check(&mut self, incarnation: u64, acked: Position) {
        if self.incarnation != incarnation || self.acked != acked {
            *self = Self::default();
        }
    }

    pub fn push(
        &mut self,
        incarnation: u64,
        acked: Position,
        records: Vec<FeedRecord>,
        bytes: usize,
    ) {
        if self.records.is_empty() {
            self.incarnation = incarnation;
            self.acked = acked;
            self.bytes = 0;
            self.since = Some(Instant::now());
        }
        self.bytes += bytes;
        Arc::make_mut(&mut self.records).extend(records);
    }

    /// This, for readers; `incarnation` and `acked` are the shard's now.
    fn view(&self, incarnation: u64, acked: Position) -> HeldFeed {
        let (incarnation, archived) = if self.records.is_empty() {
            (incarnation, acked)
        } else {
            (self.incarnation, self.acked)
        };
        HeldFeed {
            incarnation,
            archived,
            records: self.records.clone(),
        }
    }

    /// Whether to archive now. `feed_cap` is what the feed may hold in
    /// memory: held records count towards it, and must not fill it.
    pub fn due(&self, window: Duration, feed_cap: u64) -> bool {
        let memory = self.records.len() as u64 * crate::control::FEED_RECORD_BYTES;
        !self.records.is_empty()
            && (self.since.is_none_or(|since| since.elapsed() >= window)
                || self.bytes >= HELD_BYTES
                || self.records.len() >= HELD_RECORDS
                || memory >= feed_cap / 4)
    }
}

impl Node {
    /// Archive what is held as one object and acknowledge it.
    pub(crate) async fn archive_held(&self, held: &mut Held) -> anyhow::Result<()> {
        let Some(through) = held.through() else {
            return Ok(());
        };
        self.cfg
            .store
            .put_feed(&self.source(), held.incarnation, &held.records)
            .await?;
        // First, so that a reader never counts fewer waiting than there are.
        self.control
            .feed_held
            .store(0, std::sync::atomic::Ordering::Release);
        self.propose(Command::FeedAcked { through }).await?;
        *held = Held::default();
        Ok(())
    }

    /// Hold a delivered batch, and show it to the stream's readers.
    pub(crate) fn hold(
        &self,
        held: &mut Held,
        incarnation: u64,
        acked: Position,
        records: Vec<FeedRecord>,
        bytes: usize,
    ) {
        let mut readable = self.control.feed_readable.lock();
        // Let go of the shared copy first, so that adding copies nothing.
        readable.records = Arc::default();
        held.push(incarnation, acked, records, bytes);
        *readable = held.view(incarnation, acked);
    }

    /// Show the stream's readers what is held now.
    pub(crate) fn show_held(&self, held: &Held) {
        let (incarnation, acked) = {
            let state = self.shared.state.read();
            (state.incarnation.max(1), state.feed.acked)
        };
        *self.control.feed_readable.lock() = held.view(incarnation, acked);
    }

    /// Archive what this leader delivered and still holds of `incarnation`,
    /// before a replay reads the archive.
    pub(crate) async fn archive_delivered(&self, incarnation: u64) -> anyhow::Result<()> {
        if incarnation != self.incarnation() {
            return Ok(());
        }
        let mut held = self.control.feed_hold.lock().await;
        held.check(incarnation, self.shared.state.read().feed.acked);
        self.archive_held(&mut held).await
    }

    /// Feed records the control plane has not stored yet, as far as this
    /// node knows: the leader leaves out those that only wait for their
    /// archive.
    pub(crate) fn feed_undelivered(&self, waiting: usize) -> usize {
        waiting.saturating_sub(
            self.control
                .feed_held
                .load(std::sync::atomic::Ordering::Acquire),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn records(range: std::ops::Range<u64>) -> Vec<FeedRecord> {
        range
            .map(|index| FeedRecord {
                index,
                ordinal: 0,
                org_id: "org".into(),
                at_unix_ms: 0,
                labels: Default::default(),
                record: Record::ConfigApplied { version: index },
            })
            .collect()
    }

    const HOUR: Duration = Duration::from_secs(3600);
    const CAP: u64 = 64 << 20;

    #[test]
    fn held_records_are_due_by_time_size_count_or_memory() {
        let mut held = Held::default();
        assert!(!held.due(Duration::ZERO, CAP), "nothing to archive");
        held.push(1, (0, 0), records(1..4), 300);
        assert_eq!(held.through(), Some((3, 0)));
        assert!(!held.due(HOUR, CAP));
        assert!(held.due(Duration::ZERO, CAP));
        assert!(held.due(HOUR, 4 * 3 * crate::control::FEED_RECORD_BYTES));
        held.push(1, (0, 0), records(4..5), HELD_BYTES);
        assert!(held.due(HOUR, CAP));

        let mut many = Held::default();
        many.push(1, (0, 0), records(0..HELD_RECORDS as u64), 1);
        assert!(many.due(HOUR, CAP));
        const { assert!(HELD_RECORDS + crate::node_control::FEED_BATCH < FEED_INGEST_MAX_RECORDS) }
    }

    #[test]
    fn readers_see_what_is_held_after_what_is_archived() {
        let mut held = Held::default();
        let view = held.view(1, (7, 0));
        assert_eq!((view.incarnation, view.archived), (1, (7, 0)));
        assert!(view.records.is_empty());
        held.push(1, (7, 0), records(8..10), 10);
        // A later acknowledgement never hides records it doesn't cover.
        let view = held.view(1, (9, 0));
        assert_eq!(view.archived, (7, 0));
        assert_eq!(view.records.len(), 2);
        // A reader's copy stays as it was.
        held.push(1, (7, 0), records(10..11), 10);
        assert_eq!((view.records.len(), held.len()), (2, 3));
    }

    #[test]
    fn another_leaders_acknowledgement_or_a_restore_drops_what_is_held() {
        let start = || {
            let mut held = Held::default();
            held.push(1, (7, 0), records(8..10), 10);
            held
        };
        let mut held = start();
        held.check(1, (7, 0));
        assert_eq!(held.len(), 2);
        held.check(1, (8, 0));
        assert_eq!(held.len(), 0);
        let mut held = start();
        held.check(2, (7, 0));
        assert_eq!(held.len(), 0);
    }
}
