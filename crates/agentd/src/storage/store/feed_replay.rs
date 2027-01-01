//! Bounded archive replay over unordered object-store listings.
//!
//! One seed range establishes a finite upper position. A second metadata pass
//! merges every overlapping candidate below it, retaining only a bounded earliest
//! prefix. Sparse indexes and retry archives cannot move a later row ahead.

use super::*;
use crate::dp::FeedRecord;
use futures::{StreamExt, TryStreamExt};
use serde::de::{SeqAccess, Visitor};
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::io::Read;
use std::rc::Rc;

// Decision (2026-12-30): a page is as large as one feed ingest batch. At 256
// records and 1 MiB, a reader that fell behind re-read each archive once per
// 256-record slice and needed about 160 requests per 40k records; a 12-hour
// backlog took about an hour to replay (prod 2026-12-18). Pages stay bounded
// by bytes, so memory per read is unchanged in kind.
pub const PAGE_RECORDS: usize = crate::dp::FEED_INGEST_MAX_RECORDS;
pub const PAGE_BYTES: usize = crate::dp::FEED_INGEST_MAX_BYTES;
const RECORD_BYTES: usize = crate::dp::FEED_INGEST_MAX_BYTES;
const RANGE_BYTES: u64 = 1 << 20;
const ARCHIVE_RECORDS: usize = crate::dp::FEED_INGEST_MAX_RECORDS;
// Archive readers in flight at once. Each holds at most one RANGE_BYTES chunk
// and one RECORD_BYTES record, so 32 bound reads to a few dozen MiB.
static READERS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(FEED_READ_PARALLEL);
/// Archives one page reads concurrently (`feed_page`).
const FEED_READ_PARALLEL: usize = 32;
type Position = (u64, u32);
/// The first window of shard log indexes listed before `after` (`feed_archives`).
const FEED_WINDOW: u64 = 256;
mod health;
use health::{Emission, Output, RowSeed};
pub use health::{FeedItem, HealthArchiveRef, HealthPopulationPart};

#[derive(Debug, Clone)]
struct Archive {
    meta: object_store::ObjectMeta,
    first: Position,
    last: Position,
}

fn archive(meta: object_store::ObjectMeta) -> anyhow::Result<Archive> {
    let name = meta.location.filename().unwrap_or_default();
    let numbers: Vec<_> = name
        .strip_suffix(".native1.json")
        .or_else(|| name.strip_suffix(".json"))
        .unwrap_or_default()
        .split('-')
        .collect();
    anyhow::ensure!(
        numbers.len() == 4,
        "invalid feed archive name: {}",
        meta.location
    );
    let first = (numbers[0].parse()?, numbers[1].parse()?);
    let last = (numbers[2].parse()?, numbers[3].parse()?);
    anyhow::ensure!(first <= last, "feed archive has reversed bounds");
    Ok(Archive { meta, first, last })
}

#[derive(Default)]
struct Prefix {
    rows: BTreeMap<Position, (FeedItem, usize)>,
    bytes: usize,
}

impl Prefix {
    fn retain(&mut self, row: FeedItem, count: usize) -> anyhow::Result<()> {
        let key = row.position();
        if let Some((old, _)) = self.rows.get(&key) {
            anyhow::ensure!(old == &row, "overlapping feed archives disagree at {key:?}");
            return Ok(());
        }
        let size = row.retained_bytes();
        anyhow::ensure!(
            size <= RECORD_BYTES,
            "archived feed record exceeds {RECORD_BYTES}-byte limit: index={}, ordinal={}, kind={}, encoded_bytes={size}; archive preserved",
            row.header().index,
            row.header().ordinal,
            row.header().record.kind()
        );
        self.bytes += size;
        self.rows.insert(key, (row, size));
        // A large first record travels alone; never skip it to fit later rows.
        while self.rows.len() > count || (self.rows.len() > 1 && self.bytes > PAGE_BYTES) {
            let Some((_, (_, size))) = self.rows.pop_last() else {
                anyhow::bail!("feed prefix lost its retained records");
            };
            self.bytes -= size;
        }
        Ok(())
    }
    fn last(&self) -> Option<Position> {
        self.rows.last_key_value().map(|(key, _)| *key)
    }
}

impl Store {
    /// A nonempty earliest prefix after `after`, bounded by record count and
    /// encoded bytes. A short page is not EOF; callers continue from its last row.
    pub async fn feed_page(
        &self,
        source: &str,
        incarnation: u64,
        after: Option<Position>,
        limit: usize,
    ) -> anyhow::Result<Vec<FeedItem>> {
        anyhow::ensure!(
            limit > 0 && limit <= PAGE_RECORDS,
            "invalid feed page limit"
        );
        let listed = self.feed_archives(source, incarnation, after).await?;
        let mut seed: Option<&Archive> = None;
        for candidate in &listed {
            if after.is_some_and(|after| candidate.last <= after) {
                continue;
            }
            if seed.is_none_or(|old| {
                (&candidate.first, &candidate.last, &candidate.meta.location)
                    < (&old.first, &old.last, &old.meta.location)
            }) {
                seed = Some(candidate);
            }
        }
        let Some(seed) = seed.cloned() else {
            return Ok(Vec::new());
        };
        let mut prefix = self
            .read_feed_archive(seed, Prefix::default(), after, limit, None, None)
            .await?;
        let cutoff = prefix
            .last()
            .ok_or_else(|| anyhow::anyhow!("feed archive bounds name no eligible record"))?;
        // Decision: the overlapping archives are read concurrently and merged.
        // A node archives every feed delivery as its own small object, so a
        // page touches up to `PAGE_RECORDS` of them; read one by one they took
        // longer than a poll (prod 2026-12-18: 112 s for one page).
        let reads = listed
            .into_iter()
            .filter(|candidate| {
                !(after.is_some_and(|after| candidate.last <= after) || candidate.first > cutoff)
            })
            .map(|candidate| {
                self.read_feed_archive(
                    candidate,
                    Prefix::default(),
                    after,
                    limit,
                    Some(cutoff),
                    None,
                )
            });
        let mut parts = futures::stream::iter(reads).buffer_unordered(FEED_READ_PARALLEL);
        while let Some(part) = parts.try_next().await? {
            for (_, (item, _)) in part.rows {
                prefix.retain(item, limit)?;
            }
        }
        Ok(prefix
            .rows
            .into_values()
            .map(|(record, _)| record)
            .collect())
    }

    /// Resolve one producer-spooled Health archive directly. Its exact key and
    /// single-position bounds avoid listing the source's growing history.
    pub async fn health_archive_reference(
        &self,
        source: &str,
        incarnation: u64,
        position: Position,
    ) -> anyhow::Result<HealthArchiveRef> {
        anyhow::ensure!(
            !source.is_empty()
                && source.len() <= 128
                && source
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')),
            "invalid feed source"
        );
        let (index, ordinal) = position;
        let key = self.key(&format!(
            "feed/{source}/{incarnation}/{index:020}-{ordinal:010}-{index:020}-{ordinal:010}.json"
        ));
        let metadata = self.inner.head(&key).await?;
        let archive = archive(metadata)?;
        anyhow::ensure!(
            archive.first == position && archive.last == position,
            "health archive position changed"
        );
        let mut prefix = self
            .read_feed_archive(archive.clone(), Prefix::default(), None, 1, None, None)
            .await?;
        let item = prefix
            .rows
            .remove(&position)
            .ok_or_else(|| anyhow::anyhow!("health archive does not contain its exact position"))?
            .0;
        tokio::task::spawn_blocking(move || match item {
            FeedItem::Health(reference) => Ok(reference),
            FeedItem::Record(mut header) => {
                let crate::dp::Record::Health { orgs, .. } = &mut header.record else {
                    anyhow::bail!("archive does not contain a Health record");
                };
                let org_count = orgs.len() as u64;
                let mut digest = crate::dp::HealthPopulationDigest::new();
                for org in orgs.iter() {
                    digest.push(org);
                }
                *orgs = Vec::new();
                Ok(HealthArchiveRef {
                    header,
                    org_count,
                    orgs_sha256: digest.finish(),
                    archive,
                    record_number: 0,
                })
            }
        })
        .await?
    }

    /// The archives of one incarnation that can hold a record after `after`.
    ///
    /// Decision: an incarnation's archive grows for as long as the shard
    /// lives (hundreds of thousands of objects on a busy production
    /// shard), so a reader that is caught up must not list all of it on
    /// every poll. Archive names start with their first position,
    /// zero-padded, so a listing from an offset skips everything that
    /// starts earlier. Each archive is one delivered batch, a contiguous
    /// run of the feed, and delivery continues from where the last batch
    /// ended; so once the window holds an archive starting at or before
    /// `after`, every later record is in that archive or one starting after
    /// it. The window starts small and widens until it holds one, or covers
    /// the whole incarnation. No position: the whole incarnation.
    async fn feed_archives(
        &self,
        source: &str,
        incarnation: u64,
        after: Option<Position>,
    ) -> anyhow::Result<Vec<Archive>> {
        let dir = self.key(&format!("feed/{source}/{incarnation}"));
        let Some((index, _)) = after else {
            return self
                .collect_archives(self.inner.list(Some(&dir)), after)
                .await;
        };
        let mut span: u64 = FEED_WINDOW;
        loop {
            let lower = index.saturating_sub(span);
            let listed = if lower == 0 {
                self.collect_archives(self.inner.list(Some(&dir)), after)
                    .await?
            } else {
                let offset = self.key(&format!("feed/{source}/{incarnation}/{lower:020}"));
                self.collect_archives(self.inner.list_with_offset(Some(&dir), &offset), after)
                    .await?
            };
            if lower == 0
                || listed
                    .iter()
                    .any(|a| after.is_some_and(|after| a.first <= after))
            {
                return Ok(listed);
            }
            span = span.saturating_mul(16);
        }
    }

    /// Collect a listing's archives, stopping early on a sorted store.
    ///
    /// Decision (prod 2026-12-18, second half): a reader that fell behind
    /// listed everything after its cursor on every poll, hours of archives,
    /// and timed out again. Archive names sort by their first position, so on
    /// a store that lists in key order (S3, memory) the listing stops once it
    /// has seen more than `PAGE_RECORDS` distinct first positions after
    /// `after`: each names a real record, so a page (at most `PAGE_RECORDS`
    /// rows) ends before every archive not listed. A store without that order
    /// (a local directory) is read to the end.
    async fn collect_archives(
        &self,
        listing: futures::stream::BoxStream<
            'static,
            object_store::Result<object_store::ObjectMeta>,
        >,
        after: Option<Position>,
    ) -> anyhow::Result<Vec<Archive>> {
        let mut listing = listing;
        let mut listed = Vec::new();
        let mut later = std::collections::BTreeSet::new();
        while let Some(meta) = listing.try_next().await? {
            let archive = archive(meta)?;
            let first = archive.first;
            listed.push(archive);
            if self.sorted_listing && after.is_none_or(|after| first > after) {
                later.insert(first);
                if later.len() > PAGE_RECORDS {
                    break;
                }
            }
        }
        Ok(listed)
    }

    /// The next incarnation after `after` (the first with none).
    ///
    /// Decision: listed by directory (`list_with_delimiter`), never by
    /// object. A source has a handful of incarnations, one per restore, but
    /// each holds its whole archive; a caught-up stream reader asks this on
    /// every poll, and listing every object of every incarnation then took
    /// longer than the poll itself on production (2026-12-18).
    pub async fn next_feed_incarnation(
        &self,
        source: &str,
        after: Option<u64>,
    ) -> anyhow::Result<Option<u64>> {
        let root = self.key(&format!("feed/{source}"));
        let listed = self.inner.list_with_delimiter(Some(&root)).await?;
        Ok(listed
            .common_prefixes
            .iter()
            .filter_map(|p| p.filename()?.parse::<u64>().ok())
            .filter(|incarnation| after.is_none_or(|after| *incarnation > after))
            .min())
    }

    async fn read_feed_archive(
        &self,
        archive: Archive,
        prefix: Prefix,
        after: Option<Position>,
        limit: usize,
        cutoff: Option<Position>,
        output: Option<(
            HealthArchiveRef,
            tokio::sync::mpsc::Sender<anyhow::Result<HealthPopulationPart>>,
        )>,
    ) -> anyhow::Result<Prefix> {
        let permit = READERS.acquire().await?;
        let cancelled = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let _cancel = CancelRead(cancelled.clone());
        let store = self.clone();
        let runtime = tokio::runtime::Handle::current();
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let remaining = Rc::new(Cell::new(RECORD_BYTES));
            let context = Rc::new(RefCell::new(RowContext::default()));
            let reader = ArchiveReader {
                store,
                archive: archive.clone(),
                runtime,
                offset: 0,
                chunk: bytes::Bytes::new(),
                used: 0,
                remaining: remaining.clone(),
                context: context.clone(),
                cancelled,
            };
            let mut decoder = serde_json::Deserializer::from_reader(reader);
            let output = output
                .map(|(reference, sender)| Rc::new(RefCell::new(Emission::new(reference, sender))));
            let visitor = Rows {
                archive: &archive,
                prefix,
                after,
                cutoff,
                limit,
                remaining,
                context,
                output: output.clone(),
            };
            let prefix = serde::de::Deserializer::deserialize_seq(&mut decoder, visitor)?;
            decoder.end()?;
            if let Some(output) = output {
                output.borrow_mut().finish()?;
            }
            Ok(prefix)
        })
        .await?
    }
}

/// Reads fixed-size version-bound ranges on a blocking worker. Even a legacy
/// 128-MiB archive never becomes a whole Bytes or Vec<FeedRecord> allocation.
struct ArchiveReader {
    store: Store,
    archive: Archive,
    runtime: tokio::runtime::Handle,
    offset: u64,
    chunk: bytes::Bytes,
    used: usize,
    remaining: Rc<Cell<usize>>,
    context: Rc<RefCell<RowContext>>,
    cancelled: Arc<std::sync::atomic::AtomicBool>,
}
struct CancelRead(Arc<std::sync::atomic::AtomicBool>);
impl Drop for CancelRead {
    fn drop(&mut self) {
        self.0.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}
impl Read for ArchiveReader {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        if self.cancelled.load(std::sync::atomic::Ordering::Relaxed) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::ConnectionAborted,
                "feed archive read cancelled",
            ));
        }
        if buffer.is_empty() {
            return Ok(0);
        }
        if self.used == self.chunk.len() {
            if self.offset == self.archive.meta.size {
                return Ok(0);
            }
            let end = self
                .offset
                .saturating_add(RANGE_BYTES)
                .min(self.archive.meta.size);
            let options = object_store::GetOptions {
                range: Some(object_store::GetRange::Bounded(self.offset..end)),
                if_match: self.archive.meta.e_tag.clone(),
                version: self.archive.meta.version.clone(),
                ..Default::default()
            };
            self.chunk = self
                .runtime
                .block_on(async {
                    self.store
                        .inner
                        .get_opts(&self.archive.meta.location, options)
                        .await?
                        .bytes()
                        .await
                })
                .map_err(std::io::Error::other)?;
            if self.chunk.len() as u64 != end - self.offset {
                return Err(std::io::Error::other("feed archive range changed length"));
            }
            self.offset = end;
            self.used = 0;
        }
        if self.remaining.get() == 0 {
            let context = self.context.borrow();
            return Err(std::io::Error::other(format!(
                "archived feed record exceeds {RECORD_BYTES}-byte limit: archive={}, index={:?}, ordinal={:?}, kind={}; archive preserved",
                self.archive.meta.location,
                context.index,
                context.ordinal,
                context.kind.as_deref().unwrap_or("unknown")
            )));
        }
        let count = buffer
            .len()
            .min(self.chunk.len() - self.used)
            .min(self.remaining.get());
        buffer[..count].copy_from_slice(&self.chunk[self.used..self.used + count]);
        self.used += count;
        self.remaining.set(self.remaining.get() - count);
        Ok(count)
    }
}

struct Rows<'a> {
    archive: &'a Archive,
    prefix: Prefix,
    after: Option<Position>,
    cutoff: Option<Position>,
    limit: usize,
    remaining: Rc<Cell<usize>>,
    context: Rc<RefCell<RowContext>>,
    output: Option<Output>,
}
impl<'de> Visitor<'de> for Rows<'_> {
    type Value = Prefix;
    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("an ordered feed archive array")
    }
    fn visit_seq<A: SeqAccess<'de>>(mut self, mut seq: A) -> Result<Prefix, A::Error> {
        let mut first = None;
        let mut last = None;
        let mut count = 0;
        loop {
            self.remaining.set(RECORD_BYTES);
            *self.context.borrow_mut() = RowContext::default();
            let selected = self
                .output
                .as_ref()
                .filter(|output| output.borrow().selects(count))
                .cloned();
            let Some(decoded) = seq.next_element_seed(RowSeed {
                context: self.context.clone(),
                remaining: self.remaining.clone(),
                output: selected.clone(),
            })?
            else {
                break;
            };
            let mut row = decoded.record;
            count += 1;
            if count > ARCHIVE_RECORDS {
                return Err(serde::de::Error::custom(
                    "feed archive contains too many records",
                ));
            }
            let key = (row.index, row.ordinal);
            if key < self.archive.first
                || key > self.archive.last
                || last.is_some_and(|last| key <= last)
            {
                return Err(serde::de::Error::custom(
                    "feed archive records violate their ordered bounds",
                ));
            }
            first.get_or_insert(key);
            last = Some(key);
            if self.after.is_none_or(|after| key > after)
                && self.cutoff.is_none_or(|cutoff| key <= cutoff)
            {
                let item = if let Some(population) = decoded.population {
                    if let Some(selected) = selected {
                        selected
                            .borrow_mut()
                            .validate(&row, &population)
                            .map_err(serde::de::Error::custom)?;
                    }
                    if let Some(orgs) = population.inline {
                        let crate::dp::Record::Health { orgs: held, .. } = &mut row.record else {
                            return Err(serde::de::Error::custom(
                                "population on a non-Health record",
                            ));
                        };
                        *held = orgs;
                        FeedItem::Record(row)
                    } else {
                        FeedItem::Health(HealthArchiveRef {
                            header: row,
                            org_count: population.count,
                            orgs_sha256: population.digest,
                            archive: self.archive.clone(),
                            record_number: count - 1,
                        })
                    }
                } else {
                    FeedItem::Record(row)
                };
                if self.output.is_none() {
                    self.prefix
                        .retain(item, self.limit)
                        .map_err(serde::de::Error::custom)?;
                }
            }
        }
        if first != Some(self.archive.first) || last != Some(self.archive.last) {
            return Err(serde::de::Error::custom(
                "feed archive endpoints do not match its name",
            ));
        }
        Ok(self.prefix)
    }
}

// Capture only safe record identity fields before a large body is decoded so a
// refused legacy record has an actionable identity, never a dumped payload.
#[derive(Default)]
struct RowContext {
    index: Option<u64>,
    ordinal: Option<u64>,
    kind: Option<String>,
}

#[cfg(test)]
pub(crate) mod tests;
