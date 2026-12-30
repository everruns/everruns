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
    // Source encoding uses the existing private unselected namespace and
    // keeps its actual kernel lease through compression/publication workers.
    _scratch: Option<super::Scratch>,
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
        self.check_meta(meta)?;
        let packs =
            crate::sm::write_snapshot_using(directory, meta, |output| self.encode(output, None))?;
        let file = std::fs::File::open(directory.join("current.snap"))?;
        Ok(self.captured(meta, packs, file, None))
    }

    /// Consume the small Gate only to create an exact bound scratch lease;
    /// never hold it across full-state serialization. Actual caller's owned
    /// worker retains its catalogue/actor or recovery capability throughout.
    pub(super) fn write_scratch(
        self,
        gate: super::catalog::Gate,
        meta: &crate::sm::Meta,
        max_body_bytes: u64,
    ) -> anyhow::Result<Captured> {
        self.check_meta(meta)?;
        anyhow::ensure!(
            gate.frame_identity()? == self.binding && max_body_bytes > 0,
            "snapshot scratch context/bound differs"
        );
        let scratch = super::Scratch::new(&gate)?;
        drop(gate);
        let file = scratch.file().try_clone()?;
        let (file, packs) = crate::sm::encode_snapshot_file(file, meta, |output| {
            self.encode(output, Some(max_body_bytes))
        })?;
        Ok(self.captured(meta, packs, file, Some(scratch)))
    }

    fn check_meta(&self, meta: &crate::sm::Meta) -> anyhow::Result<()> {
        anyhow::ensure!(
            meta.last_log_id == self.state.last_applied
                && meta.last_membership == self.state.membership,
            "snapshot boundary differs"
        );
        Ok(())
    }
    fn encode(
        &self,
        output: &mut dyn std::io::Write,
        limit: Option<u64>,
    ) -> std::io::Result<Prepared> {
        let encode = |output: &mut dyn std::io::Write| {
            replay_manifest::capture::encode_witnessed(
                self.state,
                output,
                Limits { pages: self.pages },
                self.occurrences,
                &self.opaque,
            )
            .map_err(std::io::Error::other)
        };
        if let Some(remaining) = limit {
            encode(&mut Bounded { output, remaining })
        } else {
            encode(output)
        }
    }
    fn captured(
        self,
        meta: &crate::sm::Meta,
        packs: Prepared,
        file: std::fs::File,
        scratch: Option<super::Scratch>,
    ) -> Captured {
        let Self {
            state,
            legacy,
            metadata,
            occurrences: _,
            opaque,
            pages: _,
            binding,
        } = self;
        Captured {
            packs,
            legacy,
            metadata,
            parents: state.parts.keys().copied().zip(opaque).collect(),
            binding,
            meta: meta.clone(),
            clock_ms: state.clock_ms,
            file,
            _scratch: scratch,
        }
    }
}

struct Bounded<'a> {
    output: &'a mut dyn std::io::Write,
    remaining: u64,
}
impl std::io::Write for Bounded<'_> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if bytes.len() as u64 > self.remaining {
            return Err(std::io::Error::other(
                "native snapshot body exceeds recovery byte budget",
            ));
        }
        let written = self.output.write(bytes)?;
        self.remaining -= written as u64;
        Ok(written)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.output.flush()
    }
}

#[cfg(test)]
mod tests;
