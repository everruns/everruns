//! Compact inherited reservation floor. Active state keeps its incarnation;
//! a later native recovery cannot reuse a previously claimed legacy generation.
use super::*;
impl Gate {
    pub(super) fn inherited_incarnation_floor(&self, shard: u32) -> anyhow::Result<u64> {
        let exists: bool=self.db.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='legacy_incarnation_floor')",[],|r|r.get(0))?;
        let legacy: bool=self.db.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='legacy_handoff')",[],|r|r.get(0))?;
        let migrated = legacy
            && self.db.query_row(
                "SELECT EXISTS(SELECT 1 FROM legacy_handoff WHERE shard=?1)",
                params![shard],
                |r| r.get::<_, bool>(0),
            )?;
        anyhow::ensure!(
            !migrated || exists,
            "legacy migration lacks its reservation witness; qualify the preserved legacy source before recovery"
        );
        if !exists {
            return Ok(0);
        }
        let floor: Option<i64> = self
            .db
            .query_row(
                "SELECT reserved FROM legacy_incarnation_floor WHERE shard=?1",
                params![shard],
                |r| r.get(0),
            )
            .optional()?;
        anyhow::ensure!(
            !migrated || floor.is_some(),
            "legacy reservation witness for this shard is absent"
        );
        u64::try_from(floor.unwrap_or(0)).map_err(Into::into)
    }
}

impl Catalog {
    pub(in crate::storage::custody) fn import_legacy_reservations(
        &self,
        source: &super::super::legacy_source::LegacyProof,
    ) -> anyhow::Result<()> {
        source.check()?;
        self.require_profile(2)?;
        self.require_import_target()?;
        let gate = self.gate()?;
        gate.verify_scope(0, source.incarnation())?;
        gate.db.execute_batch("CREATE TABLE IF NOT EXISTS legacy_incarnation_floor(shard INTEGER PRIMARY KEY CHECK(shard>=0),reserved INTEGER NOT NULL CHECK(reserved>=0));")?;
        gate.db.execute("INSERT INTO legacy_incarnation_floor VALUES(0,?1) ON CONFLICT(shard) DO UPDATE SET reserved=max(reserved,excluded.reserved)",params![i64::try_from(source.reserved_incarnation_floor())?])?;
        source.check()
    }
    pub(in crate::storage::custody) fn require_legacy_reservations(
        &self,
        source: &super::super::legacy_source::LegacyProof,
    ) -> anyhow::Result<()> {
        source.check()?;
        let gate = self.gate()?;
        anyhow::ensure!(
            gate.inherited_incarnation_floor(0)? >= source.reserved_incarnation_floor(),
            "legacy reservation witness advanced; inspect migration before activation"
        );
        Ok(())
    }
}
