//! Actual local snapshot authority for historical archives that omitted bootstrap0.
use super::*;
use crate::types::LogId;
use openraft::RaftLogReader;
use openraft::storage::RaftLogStorage;

pub(super) async fn entry_id(
    wal: &mut crate::wal::Wal,
    purged: Option<LogId>,
    index: u64,
) -> anyhow::Result<Option<LogId>> {
    if purged.is_some_and(|id| id.index == index) {
        return Ok(purged);
    }
    let entries = wal
        .try_get_log_entries(index..=index)
        .await
        .map_err(|error| anyhow::anyhow!("read the survivor's log: {error}"))?;
    Ok(entries.first().map(|entry| entry.log_id))
}

pub(super) async fn prove_snapshot_join(
    wal: &mut crate::wal::Wal,
    purged: Option<LogId>,
    expected: LogId,
) -> anyhow::Result<()> {
    match entry_id(wal, purged, expected.index).await? {
        Some(id) if id == expected => Ok(()),
        Some(id) => anyhow::bail!(
            "the survivor's entry {} is {id}, the shipped log's {expected}: it is not this shard's log",
            expected.index
        ),
        None => anyhow::bail!(
            "the survivor no longer holds shipped entry {}; snapshot ancestry cannot be verified",
            expected.index
        ),
    }
}

/// Select a real snapshot covering the archived tip, without first replaying
/// earlier ratchets against a fabricated bootstrap membership. The same exact
/// overlap proof used by extend must succeed before its state is accepted.
pub(super) async fn local_snapshot_base(
    store: &Store,
    shard: ShardId,
    dir: &std::path::Path,
) -> anyhow::Result<Option<Restored>> {
    let Some((meta, data)) = crate::sm::read_snapshot_file(&dir.join("snapshots"))? else {
        return Ok(None);
    };
    if !store.snapshot_copies(shard).await?.is_empty() {
        return Ok(None);
    }
    let ranges = store.shipped(shard, 0).await?;
    if ranges.iter().any(|(first, _)| *first == 0) {
        return Ok(None);
    }
    let Some((first, end)) = ranges.into_iter().max_by_key(|(_, end)| *end) else {
        return Ok(None);
    };
    if meta.last_log_id.is_none_or(|id| id.index < end) {
        return Ok(None);
    }
    // get_log validates the actual immutable object's checksum and length.
    let entries: Vec<Entry> = serde_json::from_slice(&store.get_log(shard, 0, first, end).await?)?;
    let tip = entries
        .iter()
        .find(|entry| entry.log_id.index == end)
        .ok_or_else(|| anyhow::anyhow!("archived range does not contain its declared tip {end}"))?
        .log_id;
    let mut wal = crate::wal::Wal::open(dir.join("wal"))?;
    let log = wal
        .get_log_state()
        .await
        .map_err(|error| anyhow::anyhow!("read the survivor's log: {error}"))?;
    prove_snapshot_join(&mut wal, log.last_purged_log_id, tip).await?;
    let mut state: ShardState = serde_json::from_slice(&data)?;
    state.resolve_definitions();
    anyhow::ensure!(
        state.last_applied == meta.last_log_id,
        "the survivor's snapshot metadata and state disagree on the last log ID"
    );
    anyhow::ensure!(
        state.incarnation == 0,
        "the survivor is incarnation {}, the object store's newest 0",
        state.incarnation
    );
    if meta.last_log_id.is_some_and(|id| id.index == end) {
        anyhow::ensure!(
            meta.last_log_id == Some(tip),
            "the survivor's snapshot tip is not this shard's archived tip"
        );
    }
    Ok(Some(Restored {
        last: state.last_applied.map_or(0, |id| id.index),
        state,
        from: None,
        replayed: 0,
        from_survivor: 0,
    }))
}
