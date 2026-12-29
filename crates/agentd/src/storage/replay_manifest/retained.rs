//! Logical retained-WAL pack roots. Read-only preparation, not a collector
//! certificate: admission, source selection and publication fencing remain the
//! caller's obligations. No ordinary writer or GC activates this API.
//!
//! Physical boundary ranges may remain after their entries are subsumed by the
//! oldest retained base. Only entries beyond that base own replay roots here.
//! Legacy fragments are reconstructed before typed capture, including prefixes
//! carried by the base. An unfinished or invalid assembly never means no refs.

use std::collections::{BTreeMap, BTreeSet};

use crate::packs::PackId;
use crate::state::{Assembly, Command};
use crate::types::Entry;

mod source;
pub use source::{Observed, RangeSeal, ReadBudget, observe};

/// Explicit whole-operation budgets, not a threshold for declaring refs empty.
#[derive(Clone, Copy)]
pub struct ReplayBudget {
    pub entries: usize,
    pub references: usize,
    pub commands: usize,
    pub encoded_bytes: u64,
    pub assembly_bytes: usize,
    pub pages: u32,
}

/// One logical entry's typed refs. Bind the original WAL bytes separately:
/// canonical reserialization is not a seal of legacy source JSON. This value
/// does not certify admission, shipment, selection or an independent tail.
pub struct EntryRoots {
    pub log_id: openraft::LogId<u64>,
    pub packs: BTreeSet<PackId>,
}

/// A bounded private preparation. Failure poisons it: no partial result can
/// later be mistaken for complete coverage. Large valid closures can exceed
/// 256 refs; exhaustion of the explicit budget is an error, never a global pin.
pub struct Replay {
    base: u64,
    last: u64,
    parts: BTreeMap<uuid::Uuid, Assembly>,
    roots: Vec<EntryRoots>,
    budget: ReplayBudget,
    max_assemblies: usize,
    failed: bool,
}

impl Replay {
    pub fn new(
        base: u64,
        parts: BTreeMap<uuid::Uuid, Assembly>,
        budget: ReplayBudget,
    ) -> anyhow::Result<Self> {
        let bytes = parts
            .values()
            .try_fold(0usize, |bytes, part| bytes.checked_add(part.data.len()));
        anyhow::ensure!(
            bytes.is_some_and(|bytes| bytes <= budget.assembly_bytes)
                && parts.len() <= budget.entries
                && budget.pages <= super::MAX_PAGES,
            "retained replay budget exceeded"
        );
        anyhow::ensure!(
            parts
                .values()
                .all(|part| part.total > part.next && part.next > 0),
            "invalid retained assembly"
        );
        Ok(Self {
            base,
            last: base,
            parts,
            roots: Vec::new(),
            budget,
            max_assemblies: budget.entries,
            failed: false,
        })
    }

    /// Feed canonical ordered entries from sealed or legacy WAL. Decoding and
    /// binding the containing range to selected immutable storage is separate.
    /// Source hashes are observations, not independent shipment witnesses.
    pub fn push(&mut self, entry: &Entry) -> anyhow::Result<()> {
        anyhow::ensure!(!self.failed, "retained replay previously failed");
        let result = self.push_inner(entry);
        self.failed |= result.is_err();
        result
    }

    fn push_inner(&mut self, entry: &Entry) -> anyhow::Result<()> {
        let index = entry.log_id.index;
        if index <= self.base {
            return Ok(());
        }
        anyhow::ensure!(
            self.last.checked_add(1) == Some(index),
            "retained replay gap or overlap"
        );
        anyhow::ensure!(
            self.budget.entries > 0,
            "retained replay entry budget exceeded"
        );
        self.budget.entries -= 1;
        let mut packs = BTreeSet::new();
        if let openraft::EntryPayload::Normal(command) = &entry.payload {
            self.command(command, &mut packs, 0)?;
        }
        self.roots.push(EntryRoots {
            log_id: entry.log_id,
            packs,
        });
        self.last = index;
        Ok(())
    }

    fn command(
        &mut self,
        command: &Command,
        packs: &mut BTreeSet<PackId>,
        depth: u32,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            depth < 128 && self.budget.commands > 0,
            "retained replay command budget exceeded"
        );
        self.budget.commands -= 1;
        if let Command::BumpProtocol { version, .. } = command {
            crate::protocol::ensure_supported(*version)?;
        }
        match command {
            Command::Batch { commands } | Command::Chain { commands } => {
                // Conservative over-capture of rejected nested writes is
                // scoped to this retained entry, not an indefinite global pin.
                for command in commands {
                    self.command(command, packs, depth + 1)?;
                }
            }
            Command::Part {
                id,
                seq,
                total,
                at_ms,
                data,
            } => {
                // Do not age out opaque prefixes by wall clock. A later failed
                // retry is not proof that earlier fragments were never applied.
                anyhow::ensure!(*total > 0 && *seq < *total, "invalid retained fragment");
                if *seq == 0 {
                    anyhow::ensure!(
                        !self.parts.contains_key(id),
                        "ambiguous retained fragment restart"
                    );
                    self.parts.insert(
                        *id,
                        Assembly {
                            at_ms: *at_ms,
                            total: *total,
                            ..Default::default()
                        },
                    );
                }
                let used = self
                    .parts
                    .values()
                    .try_fold(0usize, |sum, part| sum.checked_add(part.data.len()));
                anyhow::ensure!(
                    used.and_then(|used| used.checked_add(data.len()))
                        .is_some_and(|used| used <= self.budget.assembly_bytes),
                    "retained assembly byte budget exceeded"
                );
                anyhow::ensure!(
                    self.parts.len() <= self.max_assemblies,
                    "retained assembly count budget exceeded"
                );
                let part = self
                    .parts
                    .get_mut(id)
                    .ok_or_else(|| anyhow::anyhow!("retained fragment prefix missing"))?;
                anyhow::ensure!(
                    part.next == *seq && part.total == *total,
                    "retained fragment order differs"
                );
                part.data.push_str(data);
                part.next += 1;
                if part.next == part.total {
                    let part = self
                        .parts
                        .remove(id)
                        .ok_or_else(|| anyhow::anyhow!("retained assembly absent"))?;
                    let command: Command = serde_json::from_str(&part.data)
                        .map_err(|_| anyhow::anyhow!("invalid retained command"))?;
                    self.command(&command, packs, depth + 1)?;
                }
            }
            _ => {
                let prepared = super::encode_command(
                    command,
                    BudgetWriter(&mut self.budget.encoded_bytes),
                    super::Limits {
                        pages: self.budget.pages,
                    },
                )?;
                let pages = prepared.manifest.pages;
                prepared.visit(|pack| {
                    if !packs.contains(&pack) {
                        anyhow::ensure!(
                            self.budget.references > 0,
                            "retained replay reference budget exceeded"
                        );
                        self.budget.references -= 1;
                        packs.insert(pack);
                    }
                    Ok(())
                })?;
                self.budget.pages -= pages;
            }
        }
        Ok(())
    }

    /// Complete the exact selected range end, after verifying its source bytes.
    /// An independent successful-shipment MINIMUM must additionally be checked
    /// by the source adapter. Neither an observed end nor a listing is itself
    /// that witness. No result on incomplete WAL or opaque assemblies.
    pub fn finish(self, expected_last: u64) -> anyhow::Result<Vec<EntryRoots>> {
        anyhow::ensure!(!self.failed, "retained replay previously failed");
        anyhow::ensure!(self.last == expected_last, "retained replay tail differs");
        anyhow::ensure!(
            self.parts.is_empty(),
            "unfinished retained dependency witness"
        );
        Ok(self.roots)
    }
}

struct BudgetWriter<'a>(&'a mut u64);
impl std::io::Write for BudgetWriter<'_> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        *self.0 = self
            .0
            .checked_sub(bytes.len() as u64)
            .ok_or_else(|| std::io::Error::other("retained replay encoding budget exceeded"))?;
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests;
