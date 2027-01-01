//! Initial registry transfer is a different authority from disaster rebuild.
//! A held, independently witnessed legacy source must precede a selected base;
//! neither an arbitrary incarnation nor a supplied local image authorizes it.
use super::super::legacy_source::LegacyProof;
use super::*;
use crate::{restore_points::SnapshotCopy, store::Store};

impl Catalog {
    /// Reopen only the initial, selected legacy transfer. Any native admission
    /// or generation transition makes this an ordinary recovery, not a retry.
    pub(in crate::storage::custody) async fn legacy_seed_copy(
        &self,
        source: &LegacyProof,
        raw: &Store,
    ) -> anyhow::Result<SnapshotCopy> {
        source.check()?;
        self.require_legacy_reservations(source)?;
        self.require_profile(2)?;
        self.require_store(raw)?;
        let gate = self.gate()?;
        gate.verify_scope(0, source.incarnation())?;
        let (_, _, scope) = gate.frame_identity()?;
        let has_history: bool = gate.db.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='legacy_history')", [], |r| r.get(0))?;
        let clean: bool = if has_history {
            gate.db.query_row("SELECT NOT EXISTS(SELECT 1 FROM intents) AND NOT EXISTS(SELECT 1 FROM source_entries) AND NOT EXISTS(SELECT 1 FROM source_parents) AND NOT EXISTS(SELECT 1 FROM source_frames) AND NOT EXISTS(SELECT 1 FROM sources s LEFT JOIN legacy_history_sources h ON h.source=s.name WHERE h.source IS NULL) AND NOT EXISTS(SELECT 1 FROM rebuild_plans) AND NOT EXISTS(SELECT 1 FROM closed_scopes) AND EXISTS(SELECT 1 FROM legacy_history WHERE scope=?1 AND tip=?2)", params![&scope,&sources::log_bytes(source.committed())], |r| r.get(0))?
        } else {
            gate.db.query_row("SELECT NOT EXISTS(SELECT 1 FROM intents) AND NOT EXISTS(SELECT 1 FROM sources) AND NOT EXISTS(SELECT 1 FROM rebuild_plans) AND NOT EXISTS(SELECT 1 FROM closed_scopes)", [], |r| r.get(0))?
        };
        anyhow::ensure!(
            clean,
            "native history already exists; initial migration cannot be retried"
        );
        let actors = gate.actor_inventory(0)?;
        anyhow::ensure!(
            actors.len() == 1 && actors.get(&1).is_some_and(Option::is_some),
            "initial migration actor census is not the qualified stock voter"
        );
        let members: Vec<_> = source.members().keys().copied().collect();
        let (name, clock, stored): (String, i64, i64) = gate.db.query_row(
            "SELECT b.name,b.clock,b.stored FROM legacy_handoff h JOIN bases b ON b.name=h.source JOIN streams s ON s.shard=h.shard WHERE h.shard=0 AND b.scope=?1 AND b.log=?2 AND h.log=b.log AND b.idx=?3 AND b.live=1 AND s.incarnation=?4 AND s.members=?5 AND s.initialized=1 AND s.frozen IS NULL",
            params![&scope,&sources::log_bytes(source.committed()),i64::try_from(source.committed().index)?,i64::try_from(source.incarnation())?,serde_json::to_vec(&members)?],
            |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?)),
        )?;
        anyhow::ensure!(
            clock == source.clock_ms(),
            "legacy migration clock differs from stopped source"
        );
        drop(gate);
        let copy = raw
            .snapshot_copies(0)
            .await?
            .into_iter()
            .find(|copy| {
                super::super::relative(raw, &copy.key).is_ok_and(|candidate| candidate == name)
            })
            .ok_or_else(|| anyhow::anyhow!("selected legacy migration base is absent"))?;
        anyhow::ensure!(
            copy.stored_ms == stored
                && copy.inc == source.incarnation()
                && copy.index == source.committed().index
                && copy.clock_ms == clock,
            "selected legacy migration base metadata changed"
        );
        source.check()?;
        Ok(copy)
    }
    pub(in crate::storage::custody) fn install_legacy_stream(
        &self,
        source: &LegacyProof,
        raw: &Store,
        copy: &SnapshotCopy,
    ) -> anyhow::Result<()> {
        source.check()?;
        self.require_profile(2)?;
        self.require_import_target()?;
        let mut gate = self.gate()?;
        gate.require_store(raw)?;
        gate.verify_scope(0, source.incarnation())?;
        let (_, _, scope) = gate.frame_identity()?;
        let name = super::super::relative(raw, &copy.key)?;
        let log = source.committed();
        anyhow::ensure!(
            copy.inc == source.incarnation() && copy.index == log.index,
            "migration base differs from the stopped committed source"
        );
        let members: Vec<_> = source.members().keys().copied().collect();
        let selected: bool = gate.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM bases WHERE name=?1 AND scope=?2 AND idx=?3 AND log=?4 AND clock=?5 AND live=1)",
            params![&name,&scope,i64::try_from(copy.index)?,&sources::log_bytes(log),copy.clock_ms],|r|r.get(0))?;
        anyhow::ensure!(
            selected,
            "migration requires its fully published initial base"
        );
        source.check()?;
        let tx = gate
            .db
            .transaction_with_behavior(sqlite::TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT INTO streams VALUES(0,?1,?2,1,NULL,NULL)",
            params![i64::try_from(copy.inc)?, serde_json::to_vec(&members)?],
        )?;
        // Preserve a durable binding to the exact initial base. The type-level
        // source lease remains held through the later cache/config handoff.
        tx.execute_batch("CREATE TABLE legacy_handoff(shard INTEGER PRIMARY KEY,source TEXT NOT NULL,log BLOB NOT NULL)")?;
        tx.execute(
            "INSERT INTO legacy_handoff VALUES(0,?1,?2)",
            params![&name, &sources::log_bytes(log)],
        )?;
        tx.commit()?;
        source.check()?;
        Ok(())
    }
}
