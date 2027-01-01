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

/// A fixed operational class and numeric WAL position. Source/parser values
/// never become diagnostics, and consumers need no duplicated string filter.
#[derive(Debug)]
pub struct SourceFailure {
    index: u64,
    class: &'static str,
}
impl SourceFailure {
    pub fn index(&self) -> u64 {
        self.index
    }
    pub fn class(&self) -> &'static str {
        self.class
    }
}
impl std::fmt::Display for SourceFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "retained applied source failed ({}) at_index={}",
            self.class, self.index
        )
    }
}
impl std::error::Error for SourceFailure {}

pub struct ReadBudget {
    pub replay: ReplayBudget,
    pub ranges: usize,
    pub rows: usize,
    pub wal_bytes: u64,
    pub snapshot_bytes: u64,
    pub workspace_bytes: u64,
    pub workspace_objects: usize,
    pub workspace_object_bytes: u64,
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
    pub workspace_objects_read: usize,
    pub workspace_bytes_read: u64,
    pub base_protocol: u32,
    pub last_protocol: Option<u32>,
    pub manifest_pages_consumed: u32,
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
    let page_budget = budget.replay.pages;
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
    let mut workspace = crate::restore::WorkspaceBudget {
        objects: budget.workspace_objects,
        bytes: budget.workspace_bytes,
        max_object_bytes: budget.workspace_object_bytes,
    };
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
        let runtime = tokio::runtime::Handle::current();
        let local = store.clone();
        let (next, remaining_workspace, sha256, bytes) = tokio::task::spawn_blocking(move || {
            let mut next = replay;
            let mut workspace = workspace;
            let mut failure = None;
            let seed = Rows {
                failure: &mut failure,
                replay: &mut next,
                first,
                last,
                after: last_read,
                through,
                workspace: &mut workspace,
                store: &local,
                runtime: &runtime,
            };
            let (_, sha256, bytes) = crate::restore_points::log_reader::read(
                std::io::BufReader::with_capacity(64 << 10, input),
                seed,
                expected,
            )
            .map_err(|error| match failure {
                Some(failure) => anyhow::Error::new(failure),
                None => error,
            })?;
            Ok::<_, anyhow::Error>((next, workspace, sha256, bytes))
        })
        .await??;
        replay = next;
        workspace = remaining_workspace;
        budget.wal_bytes -= bytes;
        last_read = last;
        seals.push(RangeSeal {
            first,
            last,
            sha256,
            bytes,
        });
    }
    let manifest_pages_consumed = page_budget - replay.budget.pages;
    let last_protocol = replay
        .applied
        .as_ref()
        .map(|state| state.active_protocol_version());
    Ok(Observed {
        base: base.clone(),
        base_sha256,
        base_roots,
        last_index: selected_end,
        roots: replay.finish(selected_end)?,
        ranges: seals,
        workspace_objects_read: budget.workspace_objects - workspace.objects,
        workspace_bytes_read: budget.workspace_bytes - workspace.bytes,
        base_protocol: active,
        last_protocol,
        manifest_pages_consumed,
    })
}

struct Rows<'a> {
    failure: &'a mut Option<SourceFailure>,
    replay: &'a mut Replay,
    first: u64,
    last: u64,
    after: u64,
    through: u64,
    workspace: &'a mut crate::restore::WorkspaceBudget,
    store: &'a Store,
    runtime: &'a tokio::runtime::Handle,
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
                self.runtime
                    .block_on(
                        self.replay
                            .load_workspace(self.store, &entry, self.workspace),
                    )
                    .map_err(|error| {
                        *self.failure = Some(SourceFailure {
                            index,
                            class: diagnostic_class(&error),
                        });
                        A::Error::custom("retained workspace prerequisite failed")
                    })?;
                self.replay.push(&entry).map_err(|error| {
                    *self.failure = Some(SourceFailure {
                        index,
                        class: diagnostic_class(&error),
                    });
                    A::Error::custom("retained applied source capture failed")
                })?;
            }
        }
        if input.next_element::<serde::de::IgnoredAny>()?.is_some() {
            return Err(A::Error::custom("long retained WAL range"));
        }
        Ok(())
    }
}

/// Static operational classes only; never forward raw source values or paths.
fn diagnostic_class(error: &anyhow::Error) -> &'static str {
    let text = error.to_string();
    if text.contains("(workspace_missing)") {
        "workspace_missing"
    } else if text.contains("(workspace_integrity)") {
        "workspace_integrity"
    } else if text.contains("(workspace_bound)") {
        "workspace_bound"
    } else if text.contains("(workspace_transport)") {
        "workspace_transport"
    } else if text.contains("(workspace_state_mismatch)") {
        "workspace_state_mismatch"
    } else if text == "applied assembly projection differs" {
        "assembly_projection"
    } else if text == "applied batch shape differs" {
        "batch_shape"
    } else if text.contains("manifest page") {
        "manifest_pages"
    } else if text.contains("legacy segment context") {
        "legacy_context"
    } else if text.contains("opaque") || text.contains("multipart") {
        "opaque"
    } else if text.contains("budget") || text.contains("bound") {
        "budget"
    } else if text.contains("unfinished") {
        "unfinished"
    } else if text.contains("workspace") {
        "workspace"
    } else if text.contains("assembly") {
        "assembly"
    } else if text.contains("protocol") {
        "protocol"
    } else if text.contains("gap") || text.contains("overlap") {
        "continuity"
    } else {
        "verification"
    }
}
