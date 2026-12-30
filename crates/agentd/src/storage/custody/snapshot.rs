//! Typed root capture in the actual native checkpoint encoder, not a second
//! full snapshot traversal/read. Legacy segment context and admitted assembly
//! parents are explicit. Normal checkpoint encoding/cadence stays unchanged.
use std::collections::BTreeSet;
use std::path::Path;

use super::catalog::Gate;
use crate::state::ShardState;
use crate::storage::replay_manifest::{self, Limits, Prepared, retained::LegacySegment};

pub(crate) struct Captured {
    pub(super) packs: Prepared,
    pub(super) legacy: BTreeSet<LegacySegment>,
    pub(super) metadata: BTreeSet<String>,
    pub(super) parents: std::collections::BTreeMap<uuid::Uuid, [u8; 32]>,
    pub(super) binding: ([u8; 16], i64, [u8; 12]),
    pub(super) meta: crate::sm::Meta,
    pub(super) clock_ms: i64,
    pub(super) file: std::fs::File,
}

/// An immutable state view plus bounded metadata witnesses. It borrows no
/// Gate: encoding a large checkpoint must not hold the store-wide admission
/// lock. Publication must revalidate this binding and durable referents under
/// a fresh Gate; preparation/encoding alone never creates a collector root.
pub(super) struct Context<'a> {
    state: &'a ShardState,
    legacy: BTreeSet<LegacySegment>,
    metadata: BTreeSet<String>,
    occurrences: u64,
    opaque: Vec<[u8; 32]>,
    pages: u32,
    binding: ([u8; 16], i64, [u8; 12]),
}

pub(super) fn prepare<'a>(
    gate: &Gate,
    shard: u32,
    state: &'a ShardState,
    max_references: usize,
    pages: u32,
    max_assembly_bytes: usize,
) -> anyhow::Result<Context<'a>> {
    gate.verify_scope(shard, state.incarnation)?;
    crate::protocol::ensure_supported(state.active_protocol_version())?;
    let through = state.last_applied.map_or(0, |log| log.index);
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
    let mut metadata = BTreeSet::new();
    if let Some(seal) = &state.feed.custody {
        let name = super::metadata::key(&seal.manifest_sha256, false)?;
        anyhow::ensure!(
            gate.indirect_visible(&name)?,
            "snapshot feed seal has no completed native proof"
        );
        metadata.insert(name);
    }
    let mut opaque = Vec::with_capacity(state.parts.len());
    let mut remaining = max_assembly_bytes;
    for (id, assembly) in &state.parts {
        remaining = remaining
            .checked_sub(assembly.data.len())
            .ok_or_else(|| anyhow::anyhow!("snapshot assembly byte budget exceeded"))?;
        opaque.push(gate.assembly_witness(*id, assembly, through)?);
    }
    Ok(Context {
        state,
        legacy,
        metadata,
        occurrences,
        opaque,
        pages,
        binding: gate.frame_identity()?,
    })
}

impl Context<'_> {
    pub(super) fn write(
        self,
        directory: &Path,
        meta: &crate::sm::Meta,
    ) -> anyhow::Result<Captured> {
        let Self {
            state,
            legacy,
            metadata,
            occurrences,
            opaque,
            pages,
            binding,
        } = self;
        anyhow::ensure!(
            meta.last_log_id == state.last_applied && meta.last_membership == state.membership,
            "snapshot boundary differs"
        );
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
            metadata,
            parents: state.parts.keys().copied().zip(opaque).collect(),
            binding,
            meta: meta.clone(),
            clock_ms: state.clock_ms,
            file: std::fs::File::open(directory.join("current.snap"))?,
        })
    }
}

#[cfg(test)]
mod tests;
