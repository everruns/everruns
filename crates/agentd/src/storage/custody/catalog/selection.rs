//! Per-generation retention consumes qualified physical sources. Indices from
//! different generations are never compared as replacement proofs.
use super::*;
use crate::storage::custody::objects::LocalObjects;
use crate::{
    restore_points::{Collected, SnapshotCopy},
    store::Store,
};
use object_store::ObjectStoreExt;
use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};
mod closed;
mod io;
type Scope = [u8; 12];
fn scope_for(shard: u32, inc: u64) -> Scope {
    let mut scope = [0; 12];
    scope[..4].copy_from_slice(&shard.to_le_bytes());
    scope[4..].copy_from_slice(&inc.to_le_bytes());
    scope
}
impl Gate {
    pub(in crate::storage::custody) fn collect_bases(
        &mut self,
        store: &Store,
        copies: Vec<SnapshotCopy>,
        window: Duration,
        now: i64,
    ) -> anyhow::Result<Collected> {
        self.require_live_writes()?;
        let (_, _, active) = self.frame_identity()?;
        let shard = u32::from_le_bytes(active[..4].try_into()?);
        let mut selected: BTreeMap<Scope, Vec<SnapshotCopy>> = BTreeMap::new();
        let mut present = BTreeSet::new();
        let mut scopes = BTreeSet::from([active]);
        // Qualify every physical copy in its OWN generation. Unknown sources
        // still stop collection; a closed generation is not an unknown source.
        for copy in &copies {
            let scope = scope_for(shard, copy.inc);
            let name = super::super::relative(store, &copy.key)?;
            anyhow::ensure!(
                name.starts_with(&format!("shards/{shard}/snapshots/")),
                "base belongs to another shard"
            );
            let known:Option<i64>=self.db.query_row("SELECT live FROM bases WHERE name=?1 AND scope=?5 AND idx=?2 AND clock=?3 AND ((live IN(0,2) AND stored IS NULL) OR (live IN(1,2) AND stored=?4))",params![&name,i64::try_from(copy.index)?,copy.clock_ms,copy.stored_ms,&scope],|r|r.get(0)).optional()?;
            anyhow::ensure!(
                known.is_some(),
                "unqualified or incomplete physical base prevents collection"
            );
            present.insert(name);
            scopes.insert(scope);
            if known == Some(1) {
                selected.entry(scope).or_default().push(copy.clone());
            }
        }
        {
            let mut query = self
                .db
                .prepare("SELECT name FROM bases WHERE substr(scope,1,4)=?1 AND live=1")?;
            let mut rows = query.query(params![&active[..4]])?;
            while let Some(row) = rows.next()? {
                anyhow::ensure!(
                    present.contains(&row.get::<_, String>(0)?),
                    "selected base disappeared without retirement intent"
                );
            }
        }
        let cutoff = now.saturating_sub(i64::try_from(window.as_millis())?);
        // Also make bounded progress for a closed generation with WAL but no
        // archived base. Completed compact receipts do not starve later work.
        {
            let mut query=self.db.prepare("SELECT scope FROM closed_scopes WHERE shard=?1 AND cleaned=0 AND closed_ms<?2 ORDER BY closed_ms,scope LIMIT 16")?;
            let rows = query.query_map(params![shard, cutoff], |r| r.get::<_, Vec<u8>>(0))?;
            for scope in rows {
                scopes.insert(
                    scope?
                        .try_into()
                        .map_err(|_| anyhow::anyhow!("invalid closed scope"))?,
                );
            }
        }
        let has_active_base = selected.get(&active).is_some_and(|v| !v.is_empty());
        let mut done = Collected::default();
        let mut budget = 512usize;
        let mut parent_budget = 512usize;
        for scope in scopes {
            if budget == 0 {
                break;
            }
            let expired = self.closed_scope_expirable(&scope, &active, cutoff, has_active_base)?;
            let selected = selected.remove(&scope).unwrap_or_default();
            let requested = if expired {
                selected.clone()
            } else {
                crate::restore_points::thin(&selected, window, now)
            };
            let gone: Vec<_> = selected
                .iter()
                .filter(|copy| requested.contains(copy))
                .take(budget)
                .cloned()
                .collect();
            let first = if expired {
                Some(i64::MAX)
            } else {
                selected
                    .iter()
                    .filter(|copy| !gone.contains(copy))
                    .map(|copy| copy.index)
                    .min()
                    .map(i64::try_from)
                    .transpose()?
            };
            let tx = self
                .db
                .transaction_with_behavior(sqlite::TransactionBehavior::Immediate)?;
            for copy in &gone {
                tx.execute(
                    "UPDATE bases SET live=2 WHERE name=?1 AND scope=?2 AND live=1",
                    params![super::super::relative(store, &copy.key)?, &scope],
                )?;
            }
            if let Some(first) = first {
                tx.execute("INSERT INTO scope_floors VALUES(?1,?2) ON CONFLICT(scope) DO UPDATE SET idx=max(idx,excluded.idx)",params![&scope,first])?;
                let obsolete = {
                    let mut query=tx.prepare("SELECT name FROM bases WHERE scope=?1 AND live=0 AND idx<?2 ORDER BY idx,name LIMIT ?3")?;
                    query
                        .query_map(
                            params![&scope, first, i64::try_from(budget - gone.len())?],
                            |r| r.get::<_, String>(0),
                        )?
                        .collect::<Result<Vec<_>, _>>()?
                };
                for name in obsolete {
                    tx.execute(
                        "UPDATE bases SET live=2 WHERE name=?1 AND scope=?2 AND live=0",
                        params![name, &scope],
                    )?;
                }
                // A physical boundary file may remain after its logical prefix
                // is subsumed by the qualified retained base in the SAME scope.
                if !expired && parent_budget > 0 {
                    parent_budget -= prune_boundary_parents(&tx, &scope, first, parent_budget)?;
                }
                // Fully obsolete source rows are removed in bounded physical
                // batches below; their parent roots disappear by FK cascade.
            }
            if expired {
                tx.execute(
                    "UPDATE closed_scopes SET expired=1 WHERE scope=?1",
                    params![&scope],
                )?;
            }
            tx.commit()?;
            // Only the durable all-owner handoff can abandon attempts at the
            // SAME index. Ordinary live publication uncertainty is untouched.
            self.retire_rebuild_attempts(&scope, &selected, &gone, budget)?;
            self.unlink_retired_bases(store, &scope, &mut budget, &mut done)?;
            if let Some(first) = first {
                self.unlink_old_sources(store, &scope, first, &mut budget, &mut done)?;
            }
            if expired {
                self.reap_closed_intents(&scope, &mut budget)?;
            }
            self.reap_legacy_history(&scope, 512)?;
        }
        Ok(done)
    }
}
#[cfg(test)]
mod tests;

/// stage_log admits at most 4096 contiguous entries. Only ranges crossing this
/// floor need logical prefix pruning; never scan all historical source roots.
// THREAT[TM-DOS-068]: bounded indexed deletion, not a historical parent scan.
fn prune_boundary_parents(
    db: &sqlite::QueryConnection,
    scope: &Scope,
    floor: i64,
    budget: usize,
) -> anyhow::Result<usize> {
    Ok(db.execute(
        "DELETE FROM source_parents WHERE rowid IN (
            SELECT p.rowid FROM sources s INDEXED BY source_scope_start
            JOIN source_parents p ON p.source=s.name
            WHERE s.scope=?1 AND s.first_index BETWEEN ?3 AND ?2
            AND s.last_index>=?2 AND s.live=1 AND p.through_index<=?2 LIMIT ?4)",
        params![
            scope,
            floor,
            floor.saturating_sub(4095),
            i64::try_from(budget)?
        ],
    )?)
}
