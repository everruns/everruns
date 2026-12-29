//! Typed root capture in the actual native checkpoint encoder, not a second
//! full snapshot traversal/read. Legacy segment context and admitted assembly
//! parents are explicit. Normal checkpoint encoding/cadence stays unchanged.
use std::collections::BTreeSet;
use std::path::Path;

use super::catalog::Gate;
use crate::state::ShardState;
use crate::storage::replay_manifest::{self, Limits, Prepared, retained::LegacySegment};

pub(super) struct Captured {
    pub(super) packs: Prepared,
    pub(super) legacy: BTreeSet<LegacySegment>,
    pub(super) parents: BTreeSet<uuid::Uuid>,
}

pub(super) fn write(
    gate: &Gate,
    shard: u32,
    directory: &Path,
    meta: &crate::sm::Meta,
    state: &ShardState,
    max_references: usize,
    pages: u32,
) -> anyhow::Result<Captured> {
    gate.verify_scope(shard, state.incarnation)?;
    anyhow::ensure!(
        meta.last_log_id == state.last_applied,
        "snapshot boundary differs"
    );
    crate::protocol::ensure_supported(state.active_protocol_version())?;
    let through = meta.last_log_id.map_or(0, |log| log.index);
    let mut legacy = BTreeSet::new();
    let mut occurrences = 0_u64;
    for (session, segments) in state
        .sessions
        .iter()
        .map(|(id, s)| (id, &s.segments))
        .chain(
            state
                .deleted_history
                .iter()
                .map(|(id, s)| (id, &s.segments)),
        )
    {
        for seg in segments {
            if seg.pack.is_none() {
                occurrences = occurrences
                    .checked_add(1)
                    .ok_or_else(|| anyhow::anyhow!("legacy context count overflow"))?;
                legacy.insert(LegacySegment {
                    session: *session,
                    from: seg.from,
                    to: seg.to,
                    branch: seg.branch,
                });
                anyhow::ensure!(
                    legacy.len() <= max_references,
                    "snapshot legacy reference budget exceeded"
                );
            }
        }
    }
    anyhow::ensure!(
        state.parts.len() <= max_references,
        "snapshot parent budget exceeded"
    );
    let mut opaque = Vec::with_capacity(state.parts.len());
    for (id, assembly) in &state.parts {
        opaque.push(gate.assembly_witness(*id, assembly, through)?);
    }
    let packs = crate::sm::write_snapshot_using(directory, meta, |output| {
        replay_manifest::capture::encode_witnessed(
            state,
            output,
            Limits { pages },
            occurrences,
            &opaque,
        )
        .map_err(std::io::Error::other)
    })?;
    Ok(Captured {
        packs,
        legacy,
        parents: state.parts.keys().copied().collect(),
    })
}

#[cfg(test)]
mod tests;
