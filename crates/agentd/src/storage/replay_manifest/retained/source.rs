//! Bounded, read-only reconstruction of legacy/current retained-WAL roots.
//! This is an off-path preparation, not a scan installed in periodic GC.
use std::collections::BTreeMap;
use std::io::Read;

use futures::{StreamExt, TryStreamExt};
use object_store::ObjectStoreExt;
use serde::Deserialize;
use sha2::Digest;

use super::{BaseRoots, EntryRoots, Replay, ReplayBudget, capture_base};
use crate::restore::ShippedTip;
use crate::restore_points::SnapshotCopy;
use crate::state::{Assembly, ShardState};
use crate::store::Store;
use crate::types::Entry;

pub struct ReadBudget {
    pub replay: ReplayBudget,
    pub ranges: usize,
    pub rows: usize,
    pub wal_bytes: u64,
    pub snapshot_bytes: u64,
}

pub struct RangeSeal {
    pub first: u64,
    pub last: u64,
    pub sha256: [u8; 32],
    pub bytes: u64,
}

/// Observed source binding, not root selection or a publication/deletion fence.
/// The caller must retain/validate the exact base and sealed source ranges.
pub struct Observed {
    pub base: SnapshotCopy,
    pub base_sha256: [u8; 32],
    /// Only the explicit full applied qualification enumerates base refs.
    /// The lean projection must not be mistaken for whole-store coverage.
    pub base_roots: Option<BaseRoots>,
    pub last_index: u64,
    pub roots: Vec<EntryRoots>,
    pub ranges: Vec<RangeSeal>,
}

#[derive(Deserialize)]
struct Prefix {
    last_applied: Option<openraft::LogId<u64>>,
    #[serde(default)]
    incarnation: u64,
    #[serde(default)]
    active_protocol_version: u32,
    #[serde(default)]
    parts: BTreeMap<uuid::Uuid, Assembly>,
}

enum Projection {
    Prefix(Prefix),
    Applied(Box<ShardState>),
}

struct Limited<R> {
    input: R,
    left: u64,
    hash: sha2::Sha256,
}
impl<R: Read> Read for Limited<R> {
    fn read(&mut self, bytes: &mut [u8]) -> std::io::Result<usize> {
        let len = bytes
            .len()
            .min(usize::try_from(self.left.saturating_add(1)).unwrap_or(usize::MAX));
        let count = self.input.read(&mut bytes[..len])?;
        self.left = self
            .left
            .checked_sub(count as u64)
            .ok_or_else(|| std::io::Error::other("retained snapshot byte budget exceeded"))?;
        self.hash.update(&bytes[..count]);
        Ok(count)
    }
}

fn cancellable(
    input: futures::stream::BoxStream<'static, std::io::Result<bytes::Bytes>>,
    token: tokio_util::sync::CancellationToken,
) -> impl futures::Stream<Item = std::io::Result<bytes::Bytes>> {
    futures::stream::try_unfold((input, token), |(mut input, token)| async move {
        tokio::select! {
            biased;
            _ = token.cancelled() => Err(std::io::Error::new(std::io::ErrorKind::ConnectionAborted, "retained replay read cancelled")),
            item = input.try_next() => item.map(|item| item.map(|bytes| (bytes, (input, token)))),
        }
    })
}

/// Reads one verified projection of the selected base, then one WAL object at
/// a time. The base's sessions/payloads are ignored without constructing them.
/// All budgets are explicit; failure returns no partial root set. Missing
/// middle/tail, unknown command variants/malformed legacy records or unfinished parts refuse
/// preparation; they never turn into empty refs or a blanket retention pin.
// THREAT[TM-DOS-067]: streamed, bounded, fail-closed private preparation.
pub async fn observe(
    store: &Store,
    shard: u32,
    base: &SnapshotCopy,
    tip: ShippedTip,
    budget: ReadBudget,
) -> anyhow::Result<Observed> {
    observe_inner(store, shard, base, tip, budget, false).await
}

/// Explicit off-path legacy qualification. Decode the base once through the
/// verified bounded reader and run the real reducer, using its response tree
/// to distinguish executed multipart from skipped/preflight-rejected commands.
/// No full snapshot clone, decompressed JSON buffer or hot GC scan is added.
/// The owned decoded state still costs restore-sized memory: qualify under a
/// process resource cap; tiny fixtures do not establish production RSS or RTO.
pub async fn observe_applied(
    store: &Store,
    shard: u32,
    base: &SnapshotCopy,
    tip: ShippedTip,
    budget: ReadBudget,
) -> anyhow::Result<Observed> {
    observe_inner(store, shard, base, tip, budget, true).await
}

async fn observe_inner(
    store: &Store,
    shard: u32,
    base: &SnapshotCopy,
    tip: ShippedTip,
    mut budget: ReadBudget,
    applied: bool,
) -> anyhow::Result<Observed> {
    anyhow::ensure!(
        base.inc == tip.incarnation,
        "retained source incarnation or base differs"
    );
    let limit = budget.snapshot_bytes;
    let replay_budget = budget.replay;
    let (meta, prefix, base_sha256, base_roots, remaining) = store
        .with_archived_reader(base, move |input| {
            // Store may retry a failed transport read. Each attempt owns an
            // independent finite preparation; no partial budget/result escapes.
            let mut replay_budget = replay_budget;
            let mut input = std::io::BufReader::with_capacity(
                64 << 10,
                Limited {
                    input,
                    left: limit,
                    hash: sha2::Sha256::new(),
                },
            );
            let (meta, prefix, base_roots) = if applied {
                let (meta, mut state) =
                    crate::sm::project_archived_reader::<ShardState>(&mut input)?;
                crate::protocol::ensure_supported(state.active_protocol_version())?;
                let roots = capture_base(&mut state, &mut replay_budget, limit)?;
                // Match the normal verified restore decoder, including shared
                // definitions, workspace byte accounting and schedule rebuild.
                state.resolve_definitions();
                (meta, Projection::Applied(Box::new(state)), Some(roots))
            } else {
                let (meta, prefix) = crate::sm::project_archived_reader::<Prefix>(&mut input)?;
                (meta, Projection::Prefix(prefix), None)
            };
            Ok((
                meta,
                prefix,
                <[u8; 32]>::from(input.into_inner().hash.finalize()),
                base_roots,
                replay_budget,
            ))
        })
        .await
        .map_err(|_| anyhow::anyhow!("retained base projection or integrity failed"))?;
    budget.replay = remaining;
    let (last_applied, incarnation, active) = match &prefix {
        Projection::Prefix(prefix) => (
            prefix.last_applied,
            prefix.incarnation,
            prefix.active_protocol_version,
        ),
        Projection::Applied(state) => (
            state.last_applied,
            state.incarnation,
            state.active_protocol_version,
        ),
    };
    anyhow::ensure!(
        last_applied == meta.last_log_id
            && last_applied.is_some_and(|id| id.index == base.index)
            && incarnation == base.inc,
        "retained base metadata differs"
    );
    crate::protocol::ensure_supported(active)?;
    let mut replay = match prefix {
        Projection::Prefix(prefix) => Replay::new(base.index, prefix.parts, budget.replay)?,
        Projection::Applied(state) => Replay::applied(*state, budget.replay)?,
    };
    let dir = store.key(&format!("shards/{shard}/log/i{}", base.inc));
    let mut listing = store.inner.list(Some(&dir));
    let mut ranges = Vec::new();
    while let Some(object) = listing.try_next().await? {
        anyhow::ensure!(budget.ranges > 0, "retained listing budget exceeded");
        budget.ranges -= 1;
        let range = object
            .location
            .filename()
            .and_then(|name| name.strip_suffix(".json"))
            .and_then(|name| name.split_once('-'));
        let (first, last) = range.ok_or_else(|| anyhow::anyhow!("unknown retained range key"))?;
        let first: u64 = first
            .parse()
            .map_err(|_| anyhow::anyhow!("invalid retained range key"))?;
        let last: u64 = last
            .parse()
            .map_err(|_| anyhow::anyhow!("invalid retained range key"))?;
        anyhow::ensure!(
            first <= last && store.log_key(shard, base.inc, first, last) == object.location,
            "noncanonical retained range key"
        );
        if last <= base.index {
            continue;
        }
        ranges.push((first, last));
    }
    drop(listing);
    ranges.sort_unstable();
    // A successful-shipment witness is a minimum, not an upper cutoff. Cover
    // every selected later object too; otherwise a stale witness hides roots.
    let selected_end = ranges
        .iter()
        .map(|(_, last)| *last)
        .max()
        .unwrap_or(base.index);
    anyhow::ensure!(
        selected_end >= tip.last_index,
        "known retained WAL tail missing"
    );
    let mut seals = Vec::new();
    let mut last_read = base.index;
    for (first, last) in ranges {
        anyhow::ensure!(
            (last_read == base.index && first <= last_read.saturating_add(1)
                || first == last_read.saturating_add(1))
                && last > last_read,
            "retained source range gap or overlap"
        );
        let key = store.log_key(shard, base.inc, first, last);
        let object = store.inner.get(&key).await?;
        anyhow::ensure!(
            object.range.start == 0 && object.range.end == object.meta.size,
            "retained WAL response is not the complete object"
        );
        let expected = object
            .range
            .end
            .checked_sub(object.range.start)
            .ok_or_else(|| anyhow::anyhow!("retained WAL transport range differs"))?;
        anyhow::ensure!(
            object.meta.size <= budget.wal_bytes && expected <= budget.wal_bytes,
            "retained WAL byte budget exceeded"
        );
        let count = last
            .checked_sub(first)
            .and_then(|n| n.checked_add(1))
            .filter(|n| *n <= budget.rows as u64)
            .ok_or_else(|| anyhow::anyhow!("retained WAL row budget exceeded"))?;
        budget.rows -= count as usize;
        let cancelled = tokio_util::sync::CancellationToken::new();
        let _cancel_on_drop = cancelled.clone().drop_guard();
        let input = cancellable(
            object.into_stream().map_err(std::io::Error::other).boxed(),
            cancelled,
        );
        let input = tokio_util::io::StreamReader::new(Box::pin(input));
        let input = tokio_util::io::SyncIoBridge::new(input);
        let through = selected_end;
        let (next, sha256, bytes) = tokio::task::spawn_blocking(move || {
            let mut next = replay;
            let seed = Rows {
                replay: &mut next,
                first,
                last,
                after: last_read,
                through,
            };
            let (_, sha256, bytes) = crate::restore_points::log_reader::read(
                std::io::BufReader::with_capacity(64 << 10, input),
                seed,
                expected,
            )?;
            Ok::<_, anyhow::Error>((next, sha256, bytes))
        })
        .await??;
        replay = next;
        budget.wal_bytes -= bytes;
        last_read = last;
        seals.push(RangeSeal {
            first,
            last,
            sha256,
            bytes,
        });
    }
    Ok(Observed {
        base: base.clone(),
        base_sha256,
        base_roots,
        last_index: selected_end,
        roots: replay.finish(selected_end)?,
        ranges: seals,
    })
}

struct Rows<'a> {
    replay: &'a mut Replay,
    first: u64,
    last: u64,
    after: u64,
    through: u64,
}

#[cfg(test)]
mod tests;
impl<'de> serde::de::DeserializeSeed<'de> for Rows<'_> {
    type Value = ();
    fn deserialize<D: serde::Deserializer<'de>>(self, decoder: D) -> Result<(), D::Error> {
        decoder.deserialize_seq(self)
    }
}
impl<'de> serde::de::Visitor<'de> for Rows<'_> {
    type Value = ();
    fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("a contiguous retained WAL range")
    }
    fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut input: A) -> Result<(), A::Error> {
        use serde::de::Error;
        for index in self.first..=self.last {
            let entry: Entry = input
                .next_element()?
                .ok_or_else(|| A::Error::custom("short retained WAL range"))?;
            if entry.log_id.index != index {
                return Err(A::Error::custom("retained WAL entry index differs"));
            }
            if index > self.after && index <= self.through {
                self.replay
                    .push(&entry)
                    .map_err(|_| A::Error::custom("retained replay capture failed"))?;
            }
        }
        if input.next_element::<serde::de::IgnoredAny>()?.is_some() {
            return Err(A::Error::custom("long retained WAL range"));
        }
        Ok(())
    }
}
