//! The pre-fragmentation producer boundary. A private preparation is not a pin
//! or admission: revalidate durable referents under Gate before actual enqueue.
use std::collections::BTreeSet;
use std::io::{self, Write};

use super::catalog::{Gate, Intent};
use crate::state::Command;
use crate::storage::replay_manifest::{self, Limits, Prepared, retained::LegacySegment};
use crate::store::Store;

pub(super) struct PreparedCommand {
    json: String,
    packs: Prepared,
    legacy: BTreeSet<LegacySegment>,
    claims: Vec<super::metadata::Claim>,
}

pub(super) struct Limited {
    pub(super) bytes: Vec<u8>,
    pub(super) limit: usize,
}
impl Write for Limited {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > self.limit.saturating_sub(self.bytes.len()) {
            return Err(io::Error::other("custody command byte budget exceeded"));
        }
        let required = self.bytes.len() + bytes.len();
        if required > self.bytes.capacity() {
            let capacity = self
                .bytes
                .capacity()
                .saturating_mul(2)
                .max(required)
                .min(self.limit);
            self.bytes
                .try_reserve_exact(capacity - self.bytes.len())
                .map_err(io::Error::other)?;
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl PreparedCommand {
    pub(in crate::storage::custody) fn queued_kib(&self) -> anyhow::Result<u32> {
        // Bounded admission accounting, not a process RSS measurement. Besides
        // the actual encoded bytes, reserve for the capped page descriptors
        // and contextual legacy-key set retained until registration finishes.
        let reserved = self
            .json
            .capacity()
            .checked_add(64 << 10)
            .and_then(|bytes| bytes.checked_add(self.legacy.len().checked_mul(128)?))
            .and_then(|bytes| bytes.checked_add(self.claims.len().checked_mul(256)?))
            .ok_or_else(|| anyhow::anyhow!("native preparation budget overflow"))?;
        Ok(u32::try_from(reserved.div_ceil(1024))?)
    }
    /// The one JSON allocation is the command Batcher already needs to split.
    /// Capture pages spool independently; no second serialization or full JSON
    /// copy. This must run on the producer's blocking serialization worker.
    pub(super) fn encode(
        command: &Command,
        pages: u32,
        references: usize,
        bytes: usize,
        commands: usize,
    ) -> anyhow::Result<Self> {
        let mut context = Context {
            named: BTreeSet::new(),
            occurrences: 0,
            references,
            commands,
            claims: Vec::new(),
        };
        context.walk(command, 0)?;
        let mut output = Limited {
            bytes: Vec::new(),
            limit: bytes,
        };
        let packs = replay_manifest::capture::encode_with_legacy(
            command,
            &mut output,
            Limits { pages },
            context.occurrences,
        )?;
        let json = String::from_utf8(output.bytes)?;
        Ok(Self {
            json,
            packs,
            legacy: context.named,
            claims: context.claims,
        })
    }

    pub(super) fn framed(
        self,
        store: &Store,
        gate: &mut Gate,
        at_ms: i64,
        max_objects: usize,
        part_bytes: usize,
        max_frames: usize,
    ) -> anyhow::Result<FrameStream> {
        let (intent, json) = self.register(store, gate, at_ms, max_objects)?;
        let total = gate.seal_frames(&intent, &json, part_bytes, at_ms, max_frames)?;
        Ok(FrameStream {
            json,
            intent,
            total,
            at_ms,
            part_bytes,
            offset: 0,
            seq: 0,
        })
    }

    /// Registration is source-bound and atomic. Returning the original wire
    /// bytes does not authorize dispatch; the intent is still only Prepared.
    pub(super) fn register(
        self,
        store: &Store,
        gate: &mut Gate,
        now_ms: i64,
        max_objects: usize,
    ) -> anyhow::Result<(Intent, String)> {
        let (source, length) = self.packs.source_binding();
        anyhow::ensure!(
            length == self.json.len() as u64,
            "custody command length differs"
        );
        let mut metadata = BTreeSet::new();
        for claim in &self.claims {
            metadata.insert(gate.feed_claim(store, claim)?);
        }
        let intent = gate.prepare_with(source, now_ms, max_objects, |visit| {
            self.packs
                .visit(|pack| visit(super::relative(store, &store.pack_key(pack))?))?;
            for name in metadata {
                visit(name)?;
            }
            for segment in self.legacy {
                for key in segment.keys(store) {
                    visit(super::relative(store, &key)?)?;
                }
            }
            Ok(())
        })?;
        Ok((intent, self.json))
    }
}

/// Exactly one original JSON buffer; emitted pieces are individually bounded
/// by the existing batcher's part limit and its bounded pending channel.
pub(crate) struct FrameStream {
    json: String,
    pub(super) intent: Intent,
    total: u32,
    at_ms: i64,
    part_bytes: usize,
    offset: usize,
    seq: u32,
}
impl Iterator for FrameStream {
    type Item = Command;
    fn next(&mut self) -> Option<Self::Item> {
        if self.offset == self.json.len() {
            return None;
        }
        let mut end = self.json.len().min(self.offset + self.part_bytes);
        while !self.json.is_char_boundary(end) {
            end -= 1;
        }
        // seal_frames validated part_bytes >= 4, so every UTF-8 character fits.
        let command = Command::Part {
            id: self.intent.id,
            seq: self.seq,
            total: self.total,
            at_ms: self.at_ms,
            data: self.json[self.offset..end].to_owned(),
        };
        self.offset = end;
        self.seq += 1;
        Some(command)
    }
}

struct Context {
    named: BTreeSet<LegacySegment>,
    occurrences: u64,
    references: usize,
    commands: usize,
    claims: Vec<super::metadata::Claim>,
}
impl Context {
    fn walk(&mut self, command: &Command, depth: usize) -> anyhow::Result<()> {
        anyhow::ensure!(
            depth < 128 && self.commands > 0,
            "custody command traversal budget exceeded"
        );
        self.commands -= 1;
        match command {
            Command::Part { .. } => anyhow::bail!("capture command before fragmentation"),
            Command::Batch { commands } | Command::Chain { commands } => {
                for command in commands {
                    self.walk(command, depth + 1)?;
                }
            }
            Command::FeedCustodyReady {
                incarnation,
                start,
                through,
                manifest_sha256,
                ..
            } => {
                anyhow::ensure!(
                    self.claims.len() < self.references,
                    "native feed claim budget exceeded"
                );
                self.claims.push(super::metadata::Claim {
                    digest: manifest_sha256.clone(),
                    incarnation: *incarnation,
                    start: *start,
                    through: *through,
                });
            }
            Command::BumpProtocol { version, .. } => crate::protocol::ensure_supported(*version)?,
            Command::Stored { session, seg } | Command::DeleteHistoryPart { session, seg, .. } => {
                self.segment(*session, seg)?
            }
            Command::Import { session, image }
            | Command::ImportFork { session, image }
            | Command::Revert { session, image, .. }
            | Command::ScheduleRestore { session, image, .. } => {
                for seg in &image.segments {
                    self.segment(*session, seg)?;
                }
            }
            _ => {}
        }
        Ok(())
    }
    fn segment(
        &mut self,
        session: everruns_contracts::typed_id::SessionId,
        seg: &crate::store::SegRef,
    ) -> anyhow::Result<()> {
        if seg.pack.is_none() {
            self.occurrences = self
                .occurrences
                .checked_add(1)
                .ok_or_else(|| anyhow::anyhow!("legacy occurrence count overflow"))?;
            let key = LegacySegment {
                session,
                from: seg.from,
                to: seg.to,
                branch: seg.branch,
            };
            if !self.named.contains(&key) {
                anyhow::ensure!(
                    self.references > 0,
                    "custody legacy reference budget exceeded"
                );
                self.references -= 1;
                self.named.insert(key);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
