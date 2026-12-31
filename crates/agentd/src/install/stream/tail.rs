//! The end of the stream: records a shard's leader delivered and has yet to
//! archive (`feed_hold.rs`).
//!
//! Decisions (2026-12-23):
//! - The archive writes one object a minute, and a reader must not wait for
//!   it. A read asks each shard's leader for the records after the cursor
//!   that it still holds, then reads the archive up to them.
//! - The leader is asked first. What it no longer holds is in the archive
//!   by then, so a record moving from one to the other is never missed, and
//!   the cursor keeps it from being read twice.
//! - A reader at the end of the archive reads no object store at all: the
//!   leader has everything after its cursor. Before, every poll listed the
//!   archive, twice a second for each shard and reader, and S3 charges for
//!   a listing as for a write.
//! - A shard that doesn't answer (it has no leader for a moment) leaves the
//!   archive alone to read from: the stream is late, never wrong.

use super::*;
use crate::store::feed_replay::{PAGE_BYTES, PAGE_RECORDS};

type Position = (u64, u32);

/// How long a read waits for a shard's leader.
const WAIT: Duration = Duration::from_secs(2);

/// What a shard's leader holds after a cursor.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(crate) struct Tail {
    incarnation: u64,
    /// Everything through here is in the archive.
    archived: Position,
    records: Vec<FeedRecord>,
}

/// `POST /shard/feed/tail`: the reader's cursor in this shard.
#[derive(Serialize, Deserialize)]
pub(crate) struct TailQuery {
    after: Option<(u64, u64, u32)>,
}

/// The first page of `held` after `cursor`, in the leader's incarnation; a
/// cursor in an older one starts at its beginning.
fn page(held: &crate::stream::feed_hold::HeldFeed, cursor: Option<(u64, u64, u32)>) -> Tail {
    let after = cursor
        .filter(|(incarnation, ..)| *incarnation == held.incarnation)
        .map(|(_, index, ordinal)| (index, ordinal));
    let start = held
        .records
        .partition_point(|r| after.is_some_and(|after| (r.index, r.ordinal) <= after));
    let mut bytes = 0usize;
    let records = held.records[start..]
        .iter()
        .take(PAGE_RECORDS)
        .take_while(|record| {
            let fits = bytes < PAGE_BYTES;
            bytes += crate::payload::encoded_len(record);
            fits
        })
        .cloned()
        .collect();
    Tail {
        incarnation: held.incarnation,
        archived: held.archived,
        records,
    }
}

pub(crate) async fn shard_feed_tail(
    State(node): State<Arc<crate::node::Node>>,
    Json(query): Json<TailQuery>,
) -> Result<Json<Tail>, ApiError> {
    crate::gateway_dp::leader_only(&node)?;
    let held = node.control.feed_readable.lock().clone();
    if held.incarnation == 0 {
        return Err(unavailable("this leader has not read its feed yet"));
    }
    Ok(Json(page(&held, query.after)))
}

/// Each source's tail, for one read of the stream.
#[derive(Default)]
pub(super) struct Tails(BTreeMap<String, Tail>);

/// Ask each source's leader for what it holds after `cursor`.
pub(super) async fn fetch(gateway: &Arc<Gateway>, sources: &[String], cursor: &Cursor) -> Tails {
    let asked = sources.iter().map(|source| async move {
        let shard = source.strip_prefix("shard-")?.parse().ok()?;
        let query = serde_json::to_value(TailQuery {
            after: cursor.0.get(source).copied(),
        })
        .ok()?;
        let answer = tokio::time::timeout(
            WAIT,
            gateway.call::<Tail>(shard, "/shard/feed/tail", Some(&query)),
        )
        .await;
        match answer {
            Ok(Ok(tail)) => Some((source.clone(), tail)),
            Ok(Err((status, error))) => {
                tracing::debug!(error = %source.with_causes(), %status, error = %error.with_causes(), "stream read from the archive alone");
                None
            }
            Err(_) => {
                tracing::debug!(error = %source.with_causes(), "stream read from the archive alone: no leader answered");
                None
            }
        }
    });
    Tails(
        futures::future::join_all(asked)
            .await
            .into_iter()
            .flatten()
            .collect(),
    )
}

impl Tails {
    /// Whether nothing after `position` is in the archive alone.
    pub fn has_all_after(&self, source: &str, position: Option<(u64, u64, u32)>) -> bool {
        let (Some(tail), Some((incarnation, index, ordinal))) = (self.0.get(source), position)
        else {
            return false;
        };
        incarnation == tail.incarnation && (index, ordinal) >= tail.archived
    }

    /// The first held record after `position`. Asked once the archive has
    /// nothing after it.
    pub fn head(&self, source: &str, position: Option<(u64, u64, u32)>) -> Option<Head> {
        let tail = self.0.get(source)?;
        if position.is_some_and(|(incarnation, ..)| incarnation > tail.incarnation) {
            return None;
        }
        let after = position
            .filter(|(incarnation, ..)| *incarnation == tail.incarnation)
            .map(|(_, index, ordinal)| (index, ordinal));
        tail.after(after).next().map(|record| Head {
            source: source.to_owned(),
            incarnation: tail.incarnation,
            position: (record.index, record.ordinal),
            time: record.at_unix_ms,
            held: true,
        })
    }

    /// `source`'s held records after `after`, in the leader's incarnation.
    pub fn after(&self, source: &str, after: Option<Position>) -> Vec<FeedItem> {
        self.0.get(source).map_or_else(Vec::new, |tail| {
            tail.after(after).cloned().map(FeedItem::Record).collect()
        })
    }
}

impl Tail {
    fn after(&self, after: Option<Position>) -> impl Iterator<Item = &FeedRecord> {
        let start = self
            .records
            .partition_point(|r| after.is_some_and(|after| (r.index, r.ordinal) <= after));
        self.records[start..].iter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dp::Record;
    use crate::stream::feed_hold::HeldFeed;

    fn records(range: std::ops::RangeInclusive<u64>) -> Vec<FeedRecord> {
        range
            .map(|index| FeedRecord {
                index,
                ordinal: 0,
                org_id: "g".into(),
                at_unix_ms: index as i64,
                labels: Default::default(),
                record: Record::ConfigApplied { version: index },
            })
            .collect()
    }

    fn held(incarnation: u64, archived: u64, range: std::ops::RangeInclusive<u64>) -> HeldFeed {
        HeldFeed {
            incarnation,
            archived: (archived, 0),
            records: Arc::new(records(range)),
        }
    }

    const SOURCE: &str = "shard-0";

    /// Read to the end from `cursor`, with what the leader held each time.
    async fn follow(store: &Store, held: &HeldFeed, mut cursor: Cursor) -> (Vec<u64>, Cursor) {
        let mut out = Vec::new();
        loop {
            let tail = page(held, cursor.0.get(SOURCE).copied());
            let tails = Tails([(SOURCE.to_owned(), tail)].into());
            let (page, next) = read_mode(
                store,
                &[SOURCE.to_owned()],
                &cursor,
                &Filter::default(),
                5000,
                false,
                &tails,
            )
            .await
            .unwrap();
            if page.is_empty() {
                return (out, next);
            }
            out.extend(page.iter().map(|r| r.record.index));
            cursor = next;
        }
    }

    #[tokio::test]
    async fn the_stream_is_the_archive_and_then_what_is_held() {
        let store = Store::open("memory://").unwrap();
        store.put_feed(SOURCE, 1, &records(1..=3)).await.unwrap();
        let (read, cursor) = follow(&store, &held(1, 3, 4..=6), Cursor::default()).await;
        assert_eq!(read, (1..=6).collect::<Vec<_>>());
        // Archived since: the cursor inside the new object goes on after it.
        store.put_feed(SOURCE, 1, &records(4..=8)).await.unwrap();
        let (read, _) = follow(&store, &held(1, 8, 9..=9), cursor).await;
        assert_eq!(read, vec![7, 8, 9]);
    }

    #[tokio::test]
    async fn records_archived_while_a_read_runs_come_once() {
        let store = Store::open("memory://").unwrap();
        store.put_feed(SOURCE, 1, &records(1..=3)).await.unwrap();
        // The leader answered before it archived 4 to 6 and what followed.
        let asked = held(1, 3, 4..=6);
        store.put_feed(SOURCE, 1, &records(4..=9)).await.unwrap();
        let (read, cursor) = follow(&store, &asked, Cursor::default()).await;
        assert_eq!(read, (1..=6).collect::<Vec<_>>());
        // Asked again, it no longer holds them.
        let now = HeldFeed {
            records: Arc::default(),
            ..held(1, 9, 9..=9)
        };
        let (read, _) = follow(&store, &now, cursor).await;
        assert_eq!(read, vec![7, 8, 9]);
    }

    #[tokio::test]
    async fn a_reader_at_the_end_reads_no_archive() {
        // Not in the store: reading it would find nothing and say so.
        let store = Store::open("memory://").unwrap();
        let cursor = Cursor([(SOURCE.to_owned(), (1, 5, 0))].into());
        store
            .put_object(
                &trim_mark(SOURCE, 1),
                serde_json::to_vec(&json!({ "through_index": 100 })).unwrap(),
            )
            .await
            .unwrap();
        let (read, _) = follow(&store, &held(1, 5, 6..=7), cursor.clone()).await;
        assert_eq!(read, vec![6, 7]);
        // Behind the archive, the trim mark counts.
        let tails = Tails([(SOURCE.to_owned(), page(&held(1, 6, 7..=7), None))].into());
        let error = read_mode(
            &store,
            &[SOURCE.to_owned()],
            &cursor,
            &Filter::default(),
            10,
            false,
            &tails,
        )
        .await
        .unwrap_err();
        assert_eq!(error.0, StatusCode::GONE);
    }

    #[tokio::test]
    async fn a_restored_shard_is_read_from_its_start_after_the_old_one() {
        let store = Store::open("memory://").unwrap();
        store.put_feed(SOURCE, 1, &records(1..=4)).await.unwrap();
        let cursor = Cursor([(SOURCE.to_owned(), (1, 2, 0))].into());
        // The new incarnation holds positions the old one used too.
        let (read, cursor) = follow(&store, &held(2, 1, 2..=3), cursor).await;
        assert_eq!(read, vec![3, 4, 2, 3]);
        assert_eq!(cursor.0[SOURCE], (2, 3, 0));
        // A leader that has not heard of the restore adds nothing.
        let (read, _) = follow(&store, &held(1, 4, 5..=6), cursor).await;
        assert!(read.is_empty());
    }

    #[tokio::test]
    async fn a_long_tail_comes_in_pages() {
        let store = Store::open("memory://").unwrap();
        let last = PAGE_RECORDS as u64 + 344;
        let held = held(1, 0, 1..=last);
        assert_eq!(page(&held, None).records.len(), PAGE_RECORDS);
        let (read, _) = follow(&store, &held, Cursor::default()).await;
        assert_eq!(read, (1..=last).collect::<Vec<_>>());
    }
}
