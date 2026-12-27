//! `repack`: join small objects written before batching into larger ones
//! (`agentd repack --store s3://... [--dry-run]`).
//!
//! Decisions (2026-12-22):
//! - Two kinds, which were nearly all of the production store's objects: a
//!   prompt part each (`prompt_packs.rs`) and a feed batch each
//!   (`feed_hold.rs`). New writes are batched already; this is for the old
//!   ones.
//! - Nothing that names an object changes. Prompt parts are found by digest
//!   in the sorted packs, and a feed archive is read by the positions in its
//!   name, so events and cursors stay as they are.
//! - The originals stay unless `--delete-originals` is given, and then each
//!   goes only after the object that replaces it was read back from the
//!   store and holds exactly the same bytes. Readers accept both together,
//!   so a run may stop anywhere and be run again, beside a live shard.
//! - `--dry-run` lists and reads nothing else: its counts are the requests
//!   a run makes, which is what an S3 store charges for.

use std::collections::{BTreeMap, HashSet};

use bytes::Bytes;
use everruns_contracts::typed_id::SessionId;
use futures::{StreamExt, TryStreamExt};
use object_store::ObjectStoreExt;
use object_store::path::Path;
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;

use crate::prompt_packs::{Builder, Digest, MAX_PARTS, Sorted, digest_of, index, parse_digest};
use crate::store::Store;

/// Bytes of parts one prompt pack holds.
const PACK_BYTES: u64 = 8 << 20;
/// Bytes of records one feed archive holds.
const ARCHIVE_BYTES: u64 = 1 << 20;
/// A feed archive at least this large stays as it is.
const ARCHIVE_SMALL: u64 = ARCHIVE_BYTES / 4;
/// Records one feed archive may hold (its reader's limit).
const ARCHIVE_RECORDS: usize = crate::dp::FEED_INGEST_MAX_RECORDS;
/// Objects read at once.
const READS: usize = 32;
/// Sessions repacked at once.
const SESSIONS: usize = 4;

#[derive(Debug, Clone, Copy, Default)]
pub struct Options {
    pub dry_run: bool,
    pub delete_originals: bool,
}

/// What a run did to one kind of object, or would do.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Report {
    /// Small objects found that a larger one replaces.
    pub objects: u64,
    pub bytes: u64,
    /// Larger objects written.
    pub written: u64,
    /// Small objects left alone: not read, or not what their name says.
    pub kept: u64,
    /// Originals deleted.
    pub deleted: u64,
}

impl std::ops::AddAssign for Report {
    fn add_assign(&mut self, other: Self) {
        self.objects += other.objects;
        self.bytes += other.bytes;
        self.written += other.written;
        self.kept += other.kept;
        self.deleted += other.deleted;
    }
}

/// Join every session's prompt parts stored one by one.
pub async fn prompts(store: &Store, options: Options) -> anyhow::Result<Report> {
    let sessions = store
        .inner
        .list_with_delimiter(Some(&store.key("sessions")))
        .await?
        .common_prefixes;
    let sessions: Vec<SessionId> = sessions
        .iter()
        .filter_map(|dir| dir.filename()?.parse().ok())
        .collect();
    let total = sessions.len();
    let mut done = futures::stream::iter(sessions)
        .map(|session| async move {
            session_prompts(store, session, options)
                .await
                .map_err(|error| error.context(format!("session {session}")))
        })
        .buffer_unordered(SESSIONS);
    let mut report = Report::default();
    let mut count = 0usize;
    while let Some(one) = done.try_next().await? {
        report += one;
        count += 1;
        if count.is_multiple_of(100) {
            tracing::info!(count, total, objects = report.objects, "prompts repacked");
        }
    }
    Ok(report)
}

/// Join `session`'s prompt parts stored one by one.
pub async fn session_prompts(
    store: &Store,
    session: SessionId,
    options: Options,
) -> anyhow::Result<Report> {
    let dir = store.key(&format!("sessions/{session}/prompt"));
    let mut parts: Vec<(Digest, u64)> = store
        .inner
        .list(Some(&dir))
        .try_filter_map(|meta| async move {
            let digest = meta.location.filename().and_then(parse_digest);
            Ok(digest.map(|digest| (digest, meta.size)))
        })
        .try_collect()
        .await?;
    parts.sort_unstable();
    let mut report = Report {
        objects: parts.len() as u64,
        bytes: parts.iter().map(|(_, size)| size).sum(),
        ..Default::default()
    };
    if parts.is_empty() {
        return Ok(report);
    }

    // What an earlier run packed.
    let mut packed: HashSet<Digest> = HashSet::new();
    let mut packs = store.sorted_prompts(session).await?;
    for pack in &packs {
        packed.extend(store.sorted_index(pack).await?.iter().map(|e| e.digest));
    }
    let todo = parts.iter().filter(|(d, _)| !packed.contains(d));
    let mut groups: Vec<(u64, Vec<Digest>)> = Vec::new();
    for (digest, size) in todo {
        match groups.last_mut() {
            Some((bytes, held)) if *bytes + size <= PACK_BYTES && held.len() < MAX_PARTS => {
                *bytes += size;
                held.push(*digest);
            }
            _ => groups.push((*size, vec![*digest])),
        }
    }
    if options.dry_run {
        report.written = groups.len() as u64;
        return Ok(report);
    }

    for (_, digests) in groups {
        let mut pack = Builder::default();
        let mut reads = futures::stream::iter(digests)
            .map(|digest| async move {
                let bytes = store.get(store.prompt_part_key(session, &digest)).await;
                (digest, bytes)
            })
            .buffered(READS);
        while let Some((digest, bytes)) = reads.next().await {
            let bytes = bytes?;
            if digest_of(&bytes) == digest {
                pack.add(digest, &bytes)?;
            } else {
                report.kept += 1;
                tracing::warn!(%session, digest = %hex::encode(digest), "prompt part does not match its name; left alone");
            }
        }
        if let Some(pack) = store.put_sorted_prompts(session, pack).await? {
            report.written += 1;
            packs.push(pack);
        }
    }

    // Read back even without deleting: a run that says it packed a session
    // has seen every part come out of its pack.
    let originals: HashSet<Digest> = parts.iter().map(|(digest, _)| *digest).collect();
    for pack in &packs {
        let stored = verified(store, pack).await?;
        if options.delete_originals {
            let gone: Vec<Digest> = stored
                .into_iter()
                .filter(|digest| originals.contains(digest))
                .collect();
            store.delete_prompt_parts(session, &gone).await?;
            report.deleted += gone.len() as u64;
        }
    }
    Ok(report)
}

/// The digests of the parts `pack` holds, each checked against its bytes in
/// the store.
async fn verified(store: &Store, pack: &Sorted) -> anyhow::Result<Vec<Digest>> {
    let bytes = store.get(pack.key.clone()).await?;
    index(&bytes)?
        .into_iter()
        .map(|entry| {
            let at = entry.offset as usize;
            let part = at
                .checked_add(entry.len as usize)
                .and_then(|end| bytes.get(at..end));
            anyhow::ensure!(
                part.is_some_and(|part| digest_of(part) == entry.digest),
                "{} does not hold the parts it lists",
                pack.key
            );
            Ok(entry.digest)
        })
        .collect()
}

type Position = (u64, u32);

/// One feed archive, by its name.
#[derive(Debug, Clone)]
struct Archive {
    first: Position,
    last: Position,
    size: u64,
}

impl Archive {
    fn of(meta: &object_store::ObjectMeta) -> Option<Self> {
        let name = meta.location.filename()?.strip_suffix(".json")?;
        let mut numbers = name.split('-');
        let archive = Self {
            first: (numbers.next()?.parse().ok()?, numbers.next()?.parse().ok()?),
            last: (numbers.next()?.parse().ok()?, numbers.next()?.parse().ok()?),
            size: meta.size,
        };
        numbers.next().is_none().then_some(archive)
    }

    fn key(&self, dir: &Path) -> Path {
        archive_key(dir, self.first, self.last)
    }
}

fn archive_key(dir: &Path, first: Position, last: Position) -> Path {
    dir.clone().join(format!(
        "{:020}-{:010}-{:020}-{:010}.json",
        first.0, first.1, last.0, last.1
    ))
}

/// A record's position; the rest of it is copied as it is.
#[derive(Deserialize)]
struct At {
    index: u64,
    ordinal: u32,
}

/// Join every shard's small feed archives.
pub async fn feed(store: &Store, options: Options) -> anyhow::Result<Report> {
    let mut report = Report::default();
    let sources = store
        .inner
        .list_with_delimiter(Some(&store.key("feed")))
        .await?
        .common_prefixes;
    for source in sources {
        let incarnations = store.inner.list_with_delimiter(Some(&source)).await?;
        for dir in incarnations.common_prefixes {
            let one = feed_archives(store, &dir, options)
                .await
                .map_err(|error| error.context(format!("feed archive {dir}")))?;
            tracing::info!(%dir, objects = one.objects, written = one.written, "feed archive repacked");
            report += one;
        }
    }
    Ok(report)
}

async fn feed_archives(store: &Store, dir: &Path, options: Options) -> anyhow::Result<Report> {
    let mut archives: Vec<Archive> = store
        .inner
        .list(Some(dir))
        .try_filter_map(|meta| async move { Ok(Archive::of(&meta)) })
        .try_collect()
        .await?;
    archives.sort_unstable_by_key(|a| (a.first, std::cmp::Reverse(a.last)));
    let mut report = Report::default();

    // An archive within another's range is already joined: by an earlier run,
    // or because a batch was sent again with more behind it.
    let mut whole: Vec<(Archive, Vec<Archive>)> = Vec::new();
    for archive in archives {
        match whole.last_mut() {
            Some((outer, inner)) if archive.last <= outer.last => inner.push(archive),
            _ => whole.push((archive, Vec::new())),
        }
    }
    for (outer, inner) in whole.iter().filter(|(_, inner)| !inner.is_empty()) {
        report.objects += inner.len() as u64;
        report.bytes += inner.iter().map(|a| a.size).sum::<u64>();
        if !options.dry_run {
            covered(store, dir, outer, inner, options, &mut report).await?;
        }
    }

    // Neighbouring small archives, each group one object. A large archive
    // ends a group, so a joined one never reaches across it.
    let mut group: Vec<Archive> = Vec::new();
    let mut bytes = 0;
    for (archive, _) in whole {
        let small = archive.size < ARCHIVE_SMALL;
        if !small || bytes + archive.size > ARCHIVE_BYTES || group.len() >= ARCHIVE_RECORDS {
            join(store, dir, std::mem::take(&mut group), options, &mut report).await?;
            bytes = 0;
        }
        if small {
            bytes += archive.size;
            group.push(archive);
        }
    }
    join(store, dir, group, options, &mut report).await?;
    Ok(report)
}

/// An archive's records as stored, by position.
fn rows<'a>(
    archive: &Archive,
    bytes: &'a [u8],
) -> anyhow::Result<BTreeMap<Position, &'a RawValue>> {
    let records: Vec<&RawValue> = serde_json::from_slice(bytes)?;
    records
        .into_iter()
        .map(|record| {
            let at: At = serde_json::from_str(record.get())?;
            let at = (at.index, at.ordinal);
            anyhow::ensure!(
                (archive.first..=archive.last).contains(&at),
                "archive {:?} holds a record outside its name: {at:?}",
                archive.first
            );
            Ok((at, record))
        })
        .collect()
}

/// Check that `outer` holds every record of the `inner` archives within its
/// range, and delete those it replaces when asked to.
async fn covered(
    store: &Store,
    dir: &Path,
    outer: &Archive,
    inner: &[Archive],
    options: Options,
    report: &mut Report,
) -> anyhow::Result<()> {
    let whole = store.get(outer.key(dir)).await?;
    let whole = rows(outer, &whole)?;
    let mut reads = futures::stream::iter(inner)
        .map(|archive| async move { (archive, store.get(archive.key(dir)).await) })
        .buffered(READS);
    let mut gone = Vec::new();
    while let Some((archive, bytes)) = reads.next().await {
        let bytes = bytes?;
        let held = rows(archive, &bytes)?
            .iter()
            .all(|(at, record)| whole.get(at).is_some_and(|w| w.get() == record.get()));
        if held {
            gone.push(archive.key(dir));
        } else {
            report.kept += 1;
            tracing::warn!(archive = %archive.key(dir), "feed archive is not all in the one around it; left alone");
        }
    }
    if options.delete_originals {
        delete(store, gone, report).await?;
    }
    Ok(())
}

/// Write `group`, in order, as one archive, or as several when they hold
/// more records than one may.
async fn join(
    store: &Store,
    dir: &Path,
    group: Vec<Archive>,
    options: Options,
    report: &mut Report,
) -> anyhow::Result<()> {
    if group.len() < 2 {
        return Ok(());
    }
    if options.dry_run {
        report.objects += group.len() as u64;
        report.bytes += group.iter().map(|a| a.size).sum::<u64>();
        report.written += 1;
        return Ok(());
    }
    let read: Vec<Bytes> = futures::stream::iter(&group)
        .map(|archive| store.get(archive.key(dir)))
        .buffered(READS)
        .try_collect()
        .await?;
    let mut joined: BTreeMap<Position, &RawValue> = BTreeMap::new();
    let mut taken: Vec<&Archive> = Vec::new();
    for (archive, bytes) in group.iter().zip(&read) {
        let more = rows(archive, bytes)?;
        if joined.len() + more.len() > ARCHIVE_RECORDS {
            write_joined(store, dir, &taken, &joined, options, report).await?;
            joined.clear();
            taken.clear();
        }
        for (at, record) in more {
            // Two leaders may both have archived a record.
            if let Some(other) = joined.insert(at, record) {
                anyhow::ensure!(
                    other.get() == record.get(),
                    "feed archives disagree at {at:?}"
                );
            }
        }
        taken.push(archive);
    }
    write_joined(store, dir, &taken, &joined, options, report).await
}

async fn write_joined(
    store: &Store,
    dir: &Path,
    group: &[&Archive],
    rows: &BTreeMap<Position, &RawValue>,
    options: Options,
    report: &mut Report,
) -> anyhow::Result<()> {
    let (Some((first, _)), Some((last, _))) = (rows.first_key_value(), rows.last_key_value())
    else {
        return Ok(());
    };
    if group.len() < 2 {
        return Ok(());
    }
    let key = archive_key(dir, *first, *last);
    let joined = serde_json::to_vec(&rows.values().collect::<Vec<_>>())?;
    store.put(key.clone(), joined.clone()).await?;
    let stored = store.get(key.clone()).await?;
    anyhow::ensure!(stored == joined, "{key} does not hold what was written");
    report.objects += group.len() as u64;
    report.bytes += group.iter().map(|a| a.size).sum::<u64>();
    report.written += 1;
    if options.delete_originals {
        let gone = group.iter().map(|a| a.key(dir)).collect();
        delete(store, gone, report).await?;
    }
    Ok(())
}

async fn delete(store: &Store, keys: Vec<Path>, report: &mut Report) -> anyhow::Result<()> {
    report.deleted += keys.len() as u64;
    futures::stream::iter(keys)
        .map(|key| async move {
            match store.inner.delete(&key).await {
                Ok(()) | Err(object_store::Error::NotFound { .. }) => Ok(()),
                Err(error) => Err(error),
            }
        })
        .buffer_unordered(READS)
        .try_collect::<Vec<()>>()
        .await?;
    Ok(())
}

#[cfg(test)]
#[path = "repack_tests.rs"]
mod tests;
