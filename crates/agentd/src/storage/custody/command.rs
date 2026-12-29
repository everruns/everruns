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
}

struct Limited {
    bytes: Vec<u8>,
    limit: usize,
}
impl Write for Limited {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > self.limit.saturating_sub(self.bytes.len()) {
            return Err(io::Error::other("custody command byte budget exceeded"));
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl PreparedCommand {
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
        let intent = gate.prepare_with(source, now_ms, max_objects, |visit| {
            self.packs
                .visit(|pack| visit(store.pack_key(pack).to_string()))?;
            for segment in self.legacy {
                for key in segment.keys(store) {
                    visit(key.to_string())?;
                }
            }
            Ok(())
        })?;
        Ok((intent, self.json))
    }
}

struct Context {
    named: BTreeSet<LegacySegment>,
    occurrences: u64,
    references: usize,
    commands: usize,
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
