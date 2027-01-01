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
use crate::state::{Assembly, Command, Response, ShardState};
use crate::types::Entry;

mod source;
pub use source::{Observed, RangeSeal, ReadBudget, SourceFailure, observe, observe_applied};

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
/// Legacy segments are two immutable objects. Their session context must come
/// from a typed command/image, never a string search through arbitrary JSON.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LegacySegment {
    pub session: everruns_contracts::typed_id::SessionId,
    pub from: i32,
    pub to: i32,
    pub branch: u64,
}

impl Ord for LegacySegment {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        (self.session.uuid(), self.from, self.to, self.branch).cmp(&(
            other.session.uuid(),
            other.from,
            other.to,
            other.branch,
        ))
    }
}
impl PartialOrd for LegacySegment {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl LegacySegment {
    pub fn keys(self, store: &crate::store::Store) -> [object_store::path::Path; 2] {
        let seg = crate::store::SegRef::legacy(self.from, self.to, self.branch);
        [
            store.segment_key(self.session, seg),
            store.messages_key(self.session, seg),
        ]
    }
}

pub struct EntryRoots {
    pub log_id: openraft::LogId<u64>,
    pub packs: BTreeSet<PackId>,
    pub legacy_segments: BTreeSet<LegacySegment>,
}

/// Collectible object families in a verified base. This does not authorize
/// deleting workspace lists, blobs, payloads, feeds or other object families.
pub struct BaseRoots {
    pub packs: BTreeSet<PackId>,
    pub legacy_segments: BTreeSet<LegacySegment>,
}

/// Explicit one-time applied qualification, not the ordinary snapshot writer.
/// Re-encode to a bounded sink/spool, never a second full-state buffer. Pending
/// raw assemblies are handled by actual WAL replay and must all resolve before
/// observe_applied returns any result; they are not certified empty here.
fn capture_base(
    state: &mut ShardState,
    budget: &mut ReplayBudget,
    bytes: u64,
) -> anyhow::Result<BaseRoots> {
    let base = state
        .last_applied
        .ok_or_else(|| anyhow::anyhow!("applied base has no index"))?
        .index;
    let mut tracker = Replay::new(base, BTreeMap::new(), *budget)?;
    let mut legacy_segments = BTreeSet::new();
    let mut occurrences = 0_u64;
    for (session, image) in &state.sessions {
        occurrences = occurrences
            .checked_add(tracker.legacy(*session, image.segments.iter(), &mut legacy_segments)?)
            .ok_or_else(|| anyhow::anyhow!("legacy occurrence count overflow"))?;
    }
    for (session, history) in &state.deleted_history {
        occurrences = occurrences
            .checked_add(tracker.legacy(*session, history.segments.iter(), &mut legacy_segments)?)
            .ok_or_else(|| anyhow::anyhow!("legacy occurrence count overflow"))?;
    }
    let parts = std::mem::take(&mut state.parts);
    let mut left = bytes;
    let prepared = super::capture::encode_with_legacy(
        state,
        BudgetWriter(&mut left),
        super::Limits {
            pages: tracker.budget.pages.min(super::MAX_PAGES),
        },
        occurrences,
    );
    state.parts = parts;
    let prepared = prepared?;
    let pages = prepared.manifest.pages;
    let mut packs = BTreeSet::new();
    prepared.visit(|pack| {
        if !packs.contains(&pack) {
            anyhow::ensure!(
                tracker.budget.references > 0,
                "retained base reference budget exceeded"
            );
            tracker.budget.references -= 1;
            packs.insert(pack);
        }
        Ok(())
    })?;
    tracker.budget.pages -= pages;
    *budget = tracker.budget;
    Ok(BaseRoots {
        packs,
        legacy_segments,
    })
}

// Whole-window work is independently finite. Each encoded source still keeps
// the unchanged single-manifest wire/spool ceiling below.
const MAX_REPLAY_PAGES: u32 = 1_048_576;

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
    applied: Option<Box<ShardState>>,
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
                && budget.pages <= MAX_REPLAY_PAGES,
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
            applied: None,
        })
    }

    /// Bounded off-path qualification of legacy conditional control flow.
    /// Own the decoded base, not a clone of the full state. Only the explicit
    /// partial-assembly budget is duplicated by the dependency projection.
    pub fn applied(state: ShardState, budget: ReplayBudget) -> anyhow::Result<Self> {
        let base = state
            .last_applied
            .ok_or_else(|| anyhow::anyhow!("applied base has no index"))?
            .index;
        let mut replay = Self::new(base, BTreeMap::new(), budget)?;
        let size = state
            .parts
            .values()
            .try_fold(0usize, |sum, part| sum.checked_add(part.data.len()));
        anyhow::ensure!(
            size.is_some_and(|size| size <= budget.assembly_bytes)
                && state.parts.len() <= budget.entries,
            "retained assembly budget exceeded"
        );
        anyhow::ensure!(
            state.parts.values().all(|part| part.total > part.next
                && part.next > 0
                && part.at_ms.checked_add(crate::state::PART_TTL_MS).is_some()),
            "invalid retained assembly"
        );
        replay.parts = state.parts.clone();
        replay.applied = Some(Box::new(state));
        Ok(replay)
    }

    async fn load_workspace(
        &mut self,
        store: &crate::store::Store,
        entry: &Entry,
        budget: &mut crate::restore::WorkspaceBudget,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(!self.failed, "retained replay previously failed");
        if let Some(state) = self.applied.as_mut() {
            let result = crate::restore::load_workspace_for_replay(
                store,
                state,
                std::slice::from_ref(entry),
                Some(budget),
            )
            .await;
            self.failed |= result.is_err();
            result?;
        }
        Ok(())
    }

    /// Feed canonical ordered entries from sealed or legacy WAL. Decoding and
    /// binding the containing range to selected immutable storage is separate.
    /// Source hashes are observations, not independent shipment witnesses.
    pub fn push(&mut self, entry: &Entry) -> anyhow::Result<()> {
        anyhow::ensure!(!self.failed, "retained replay previously failed");
        let result = if let Some(mut state) = self.applied.take() {
            let result = if entry.log_id.index <= self.base {
                Ok(())
            } else {
                // Validate ordering before applying to the private qualification
                // state. At most one bounded decoded command is cloned, never
                // a second full ShardState or full snapshot buffer.
                if self.last.checked_add(1) != Some(entry.log_id.index) {
                    Err(anyhow::anyhow!("retained replay gap or overlap"))
                } else if state
                    .workspace_targets(std::slice::from_ref(entry))
                    .iter()
                    .any(|id| state.sessions.get(id).is_some_and(|s| s.files.unloaded()))
                {
                    Err(anyhow::anyhow!(
                        "applied retained replay requires its durable workspace list"
                    ))
                } else {
                    state.last_applied = Some(entry.log_id);
                    let outcome = match &entry.payload {
                        openraft::EntryPayload::Normal(command) => {
                            Some(state.apply(command.clone(), &mut Vec::new()))
                        }
                        openraft::EntryPayload::Membership(membership) => {
                            state.membership = openraft::StoredMembership::new(
                                Some(entry.log_id),
                                membership.clone(),
                            );
                            None
                        }
                        openraft::EntryPayload::Blank => None,
                    };
                    // These are runtime disposal/metrics buffers, not
                    // replicated state. The real state machine drains them
                    // after each apply; qualification must not retain every
                    // superseded full session image for the whole WAL window.
                    state.deleted_discard.clear();
                    state.turns_finished.clear();
                    self.push_inner(entry, outcome.as_ref()).and_then(|()| {
                        anyhow::ensure!(
                            self.parts.len() == state.parts.len()
                                && self.parts.iter().all(|(id, part)| state
                                    .parts
                                    .get(id)
                                    .is_some_and(|actual| actual.at_ms == part.at_ms
                                        && actual.total == part.total
                                        && actual.next == part.next
                                        && actual.data == part.data)),
                            "applied assembly projection differs"
                        );
                        Ok(())
                    })
                }
            };
            self.applied = Some(state);
            result
        } else {
            self.push_inner(entry, None)
        };
        self.failed |= result.is_err();
        result
    }

    fn push_inner(&mut self, entry: &Entry, outcome: Option<&Response>) -> anyhow::Result<()> {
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
        let mut legacy = BTreeSet::new();
        if let openraft::EntryPayload::Normal(command) = &entry.payload {
            self.command(command, &mut packs, &mut legacy, 0, false, outcome)?;
        }
        self.roots.push(EntryRoots {
            log_id: entry.log_id,
            packs,
            legacy_segments: legacy,
        });
        self.last = index;
        Ok(())
    }

    fn command(
        &mut self,
        command: &Command,
        packs: &mut BTreeSet<PackId>,
        legacy: &mut BTreeSet<LegacySegment>,
        depth: u32,
        conditional: bool,
        outcome: Option<&Response>,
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
                if let Some(outcome) = outcome {
                    // Full preflight can refuse the whole Batch. Otherwise the
                    // real reducer returns one response per child, including a
                    // Chain's skipped suffix. Never infer execution from time.
                    if let Response::Batch { responses } = outcome {
                        anyhow::ensure!(
                            responses.len() == commands.len(),
                            "applied batch shape differs"
                        );
                        for (child, result) in commands.iter().zip(responses) {
                            self.command(child, packs, legacy, depth + 1, false, Some(result))?;
                            if matches!(command, Command::Chain { .. })
                                && !matches!(result, Response::Ok | Response::Value { .. })
                            {
                                break;
                            }
                        }
                    }
                } else {
                    let conditional =
                        conditional || !parts_only(command, self.budget.commands.saturating_add(1));
                    for command in commands {
                        self.command(command, packs, legacy, depth + 1, conditional, None)?;
                    }
                }
            }
            Command::Part {
                id,
                seq,
                total,
                at_ms,
                data,
            } => {
                // This projection lacks sessions and therefore cannot prove
                // whether a Chain suffix was applied. Refuse that transition,
                // rather than using a skipped fragment to clear live roots.
                anyhow::ensure!(
                    !conditional,
                    "conditional multipart needs an applied witness"
                );
                anyhow::ensure!(*total > 0 && *seq < *total, "invalid retained fragment");
                if *seq == 0 {
                    // Expiry is caused by this committed first fragment, NOT
                    // current wall clock or a failed retry. Mirror apply's
                    // deterministic time while refusing overflow/unknown data.
                    anyhow::ensure!(
                        self.parts
                            .values()
                            .all(|a| a.at_ms.checked_add(crate::state::PART_TTL_MS).is_some()),
                        "retained assembly expiry overflow"
                    );
                    self.parts
                        .retain(|_, a| a.at_ms + crate::state::PART_TTL_MS > *at_ms);
                    anyhow::ensure!(
                        outcome.is_some() || !self.parts.contains_key(id),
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
                if outcome.is_some()
                    && self
                        .parts
                        .get(id)
                        .is_none_or(|part| part.next != *seq || part.total != *total)
                {
                    self.parts.remove(id);
                    return Ok(());
                }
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
                    self.command(&command, packs, legacy, depth + 1, false, outcome)?;
                }
            }
            _ => {
                // These six ref-bearing reducers install their image/segment
                // only on success. A proved rejection owns no new dependency;
                // unknown future variants stay conservative and are still
                // checked by the serializer's contextual completeness guard.
                if outcome
                    .is_some_and(|result| !matches!(result, Response::Ok | Response::Value { .. }))
                    && matches!(
                        command,
                        Command::Stored { .. }
                            | Command::DeleteHistoryPart { .. }
                            | Command::Import { .. }
                            | Command::ImportFork { .. }
                            | Command::Revert { .. }
                            | Command::ScheduleRestore { .. }
                    )
                {
                    return Ok(());
                }
                // These are all typed command fields carrying SegRef or a
                // SessionState. PackId capture below covers nested pack refs;
                // legacy segment keys additionally require the outer session.
                let legacy_occurrences = match command {
                    Command::Stored { session, seg }
                    | Command::DeleteHistoryPart { session, seg, .. } => {
                        self.legacy(*session, std::iter::once(seg), legacy)?
                    }
                    Command::Import { session, image }
                    | Command::ImportFork { session, image }
                    | Command::Revert { session, image, .. }
                    | Command::ScheduleRestore { session, image, .. } => {
                        self.legacy(*session, image.segments.iter(), legacy)?
                    }
                    _ => 0,
                };
                // Count every legacy SegRef during the actual encoding too.
                // A new typed field missed by the contextual walk must fail,
                // rather than silently certify an incomplete closure.
                let prepared = super::capture::encode_with_legacy(
                    command,
                    BudgetWriter(&mut self.budget.encoded_bytes),
                    super::Limits {
                        pages: self.budget.pages.min(super::MAX_PAGES),
                    },
                    legacy_occurrences,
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

    fn legacy<'a>(
        &mut self,
        session: everruns_contracts::typed_id::SessionId,
        segments: impl Iterator<Item = &'a crate::store::SegRef>,
        named: &mut BTreeSet<LegacySegment>,
    ) -> anyhow::Result<u64> {
        let mut occurrences = 0_u64;
        for seg in segments.filter(|seg| seg.pack.is_none()) {
            occurrences = occurrences
                .checked_add(1)
                .ok_or_else(|| anyhow::anyhow!("legacy occurrence count overflow"))?;
            let reference = LegacySegment {
                session,
                from: seg.from,
                to: seg.to,
                branch: seg.branch,
            };
            if !named.contains(&reference) {
                anyhow::ensure!(
                    self.budget.references > 0,
                    "retained replay reference budget exceeded"
                );
                self.budget.references -= 1;
                named.insert(reference);
            }
        }
        Ok(occurrences)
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

/// Closed structural class, not a reimplementation of stateful guards.
/// Bounded independently so a large/nested rejected batch cannot make this
/// safety check an unbounded scan before the ordinary command budget applies.
fn parts_only(command: &Command, mut remaining: usize) -> bool {
    fn visit(command: &Command, remaining: &mut usize, depth: usize) -> bool {
        if *remaining == 0 || depth >= 128 {
            return false;
        }
        *remaining -= 1;
        match command {
            Command::Part { .. } => true,
            Command::Batch { commands } => commands
                .iter()
                .all(|command| visit(command, remaining, depth + 1)),
            _ => false,
        }
    }
    visit(command, &mut remaining, 0)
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
