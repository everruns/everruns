//! An all-owner close receipt is stronger than a guessed failed command.
//! Its roots expire only after the full historical window and a qualified
//! successor chain reaches the active generation's physically present base.
use super::*;
impl Gate {
    pub(super) fn closed_scope_expirable(
        &self,
        scope: &Scope,
        active: &Scope,
        cutoff: i64,
        has_active_base: bool,
    ) -> anyhow::Result<bool> {
        if scope == active || !has_active_base {
            return Ok(false);
        }
        let closed: Option<i64> = self
            .db
            .query_row(
                "SELECT closed_ms FROM closed_scopes WHERE scope=?1",
                params![scope],
                |r| r.get(0),
            )
            .optional()?;
        if closed.is_none_or(|time| time >= cutoff) {
            return Ok(false);
        }
        let mut cursor = *scope;
        for _ in 0..4096 {
            let next: Option<Vec<u8>> = self
                .db
                .query_row(
                    "SELECT successor FROM closed_scopes WHERE scope=?1",
                    params![&cursor],
                    |r| r.get(0),
                )
                .optional()?;
            let Some(next) = next else { return Ok(false) };
            let next: Scope = next
                .try_into()
                .map_err(|_| anyhow::anyhow!("invalid closed successor"))?;
            anyhow::ensure!(
                next[..4] == active[..4]
                    && u64::from_le_bytes(next[4..].try_into()?)
                        > u64::from_le_bytes(cursor[4..].try_into()?),
                "invalid closed successor chronology"
            );
            if next == *active {
                return Ok(true);
            }
            if u64::from_le_bytes(next[4..].try_into()?)
                > u64::from_le_bytes(active[4..].try_into()?)
            {
                return Ok(false);
            }
            cursor = next;
        }
        anyhow::bail!("closed successor chain exceeds bound")
    }
    pub(super) fn retire_rebuild_attempts(
        &self,
        scope: &Scope,
        selected: &[SnapshotCopy],
        gone: &[SnapshotCopy],
        budget: usize,
    ) -> anyhow::Result<()> {
        let receipt: Option<(Vec<u8>, Vec<u8>)> = self
            .db
            .query_row(
                "SELECT owner,tip FROM closed_scopes WHERE successor=?1",
                params![scope],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((owner, tip)) = receipt else {
            return Ok(());
        };
        let owner = Uuid::from_slice(&owner)?;
        let log = super::super::fences::decode(&tip)?;
        if !selected
            .iter()
            .any(|copy| copy.index >= log.index && !gone.contains(copy))
        {
            return Ok(());
        }
        // The new generation had no live actor before this handoff. These
        // exact-owner attempts were never visible through the ordinary Store.
        // A delayed worker still owns the obsolete recovery fence and cannot
        // publish once activation has committed. Keep roots through unlink.
        let marker = format!("-{}_zstd1_", owner.to_string().replace('-', "_"));
        let names = {
            let mut query=self.db.prepare("SELECT name FROM bases WHERE scope=?1 AND live=0 AND idx=?2 AND log=?3 AND instr(name,?4)>0 ORDER BY name LIMIT ?5")?;
            query
                .query_map(
                    params![
                        scope,
                        i64::try_from(log.index)?,
                        &tip,
                        &marker,
                        i64::try_from(budget)?
                    ],
                    |r| r.get::<_, String>(0),
                )?
                .collect::<Result<Vec<_>, _>>()?
        };
        for name in names {
            self.db.execute(
                "UPDATE bases SET live=2 WHERE name=?1 AND scope=?2 AND live=0",
                params![name, scope],
            )?;
        }
        Ok(())
    }
    pub(super) fn reap_closed_intents(
        &self,
        scope: &Scope,
        budget: &mut usize,
    ) -> anyhow::Result<()> {
        // The scope is inactive and fenced forever. Never infer an individual
        // command outcome, and do not drop roots still held by any source.
        let ids = {
            let mut query=self.db.prepare("SELECT id FROM intents WHERE scope=?1 AND NOT EXISTS(SELECT 1 FROM source_parents WHERE intent=intents.id) AND NOT EXISTS(SELECT 1 FROM base_parents WHERE intent=intents.id) ORDER BY id LIMIT ?2")?;
            query
                .query_map(params![scope, i64::try_from(*budget)?], |r| {
                    r.get::<_, Vec<u8>>(0)
                })?
                .collect::<Result<Vec<_>, _>>()?
        };
        for bytes in ids {
            let id = Uuid::from_slice(&bytes)?;
            let lease = match self.fence_dispatch(id) {
                Err(e) if e.downcast_ref::<ActiveDispatch>().is_some() => continue,
                other => other?,
            };
            if let Some(lease) = lease {
                lease.retire()?;
            }
            self.db.execute(
                "DELETE FROM intents WHERE id=?1 AND scope=?2",
                params![id.as_bytes(), scope],
            )?;
            *budget -= 1;
        }
        self.db.execute("UPDATE closed_scopes SET cleaned=1 WHERE scope=?1 AND expired=1 AND NOT EXISTS(SELECT 1 FROM bases WHERE scope=?1) AND NOT EXISTS(SELECT 1 FROM sources WHERE scope=?1) AND NOT EXISTS(SELECT 1 FROM intents WHERE scope=?1)",params![scope])?;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
