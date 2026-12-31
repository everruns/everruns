//! Compact primary coverage witnesses, advanced only by verified durable
//! publication. Index maxima cannot substitute for a contiguous prefix.
use super::*;
use crate::types::LogId;

pub(super) fn schema(db: &sqlite::QueryConnection) -> anyhow::Result<()> {
    db.execute_batch("CREATE TABLE coverage(scope BLOB NOT NULL CHECK(length(scope)=12),
        first_index INTEGER NOT NULL CHECK(first_index>=0),last_index INTEGER NOT NULL CHECK(last_index>=first_index),
        PRIMARY KEY(scope,first_index));")?;
    Ok(())
}

#[cfg(test)]
mod tests;
pub(super) fn validate(db: &sqlite::QueryConnection) -> anyhow::Result<()> {
    db.prepare("SELECT scope,first_index,last_index FROM coverage LIMIT 0")?;
    Ok(())
}

/// Existing intervals are disjoint and nonadjacent. All intervals intersecting
/// or adjacent to this new interval therefore coalesce in one indexed query;
/// a long archive outage does not require replaying each historical WAL row.
pub(super) fn published(
    db: &sqlite::QueryConnection,
    scope: &[u8],
    first: i64,
    last: i64,
) -> anyhow::Result<()> {
    let low = first.saturating_sub(1);
    let high = last.saturating_add(1);
    let bounds:(Option<i64>,Option<i64>)=db.query_row(
        "SELECT min(first_index),max(last_index) FROM coverage WHERE scope=?1 AND first_index<=?2 AND last_index>=?3",
        params![scope,high,low],|r|Ok((r.get(0)?,r.get(1)?)))?;
    db.execute(
        "DELETE FROM coverage WHERE scope=?1 AND first_index<=?2 AND last_index>=?3",
        params![scope, high, low],
    )?;
    db.execute(
        "INSERT INTO coverage VALUES(?1,?2,?3)",
        params![
            scope,
            first.min(bounds.0.unwrap_or(first)),
            last.max(bounds.1.unwrap_or(last))
        ],
    )?;
    Ok(())
}

impl Gate {
    /// A newer full image cannot replace the WAL between retained images:
    /// latest-state recovery alone is insufficient for intermediate PITR.
    pub(in crate::storage::custody) fn sparse_archive_prefix(
        &self,
        through: LogId,
    ) -> anyhow::Result<bool> {
        let (_, _, scope) = self.frame_identity()?;
        let base: Option<i64> = self.db.query_row(
            "SELECT min(idx) FROM bases WHERE scope=?1 AND live=1",
            params![&scope],
            |r| r.get(0),
        )?;
        let index = i64::try_from(through.index)?;
        if base.is_some_and(|base| index <= base) {
            return self.db.query_row("SELECT EXISTS(SELECT 1 FROM bases WHERE scope=?1 AND live=1 AND idx=?2 AND log=?3)",params![&scope,index,&super::sources::log_bytes(through)],|r|r.get(0)).map_err(Into::into);
        }
        let first = base.map_or(0, |base| base.saturating_add(1));
        let continuous:bool=self.db.query_row("SELECT EXISTS(SELECT 1 FROM coverage WHERE scope=?1 AND first_index<=?2 AND last_index>=?3)",params![&scope,first,index],|r|r.get(0))?;
        if !continuous {
            return Ok(false);
        }
        self.db.query_row("SELECT EXISTS(SELECT 1 FROM source_entries e JOIN sources s ON s.name=e.source WHERE e.scope=?1 AND e.idx=?2 AND e.log=?3 AND s.live=1)",params![&scope,index,&super::sources::log_bytes(through)],|r|r.get(0)).map_err(Into::into)
    }
    /// Every registered native Node, including coupled members during a
    /// policy transition, preserves intermediate PITR before selecting a base.
    // THREAT[TM-DURABLE-022]: a newer image cannot hide unshipped retained WAL.
    pub(in crate::storage::custody) fn require_native_archive_prefix(
        &self,
        through: LogId,
    ) -> anyhow::Result<()> {
        let (_, _, scope) = self.frame_identity()?;
        let shard = u32::from_le_bytes(scope[..4].try_into()?);
        let (table, filter, domain) = self.actor_storage(2)?;
        let registered:bool=self.db.query_row(&format!("SELECT EXISTS(SELECT 1 FROM streams WHERE shard=?1) AND EXISTS(SELECT 1 FROM {table} WHERE shard=?1 AND phase=1 AND {filter})"),params![shard,domain],|r|r.get(0))?;
        // Unregistered encoding primitives cannot activate a Node. The public
        // constructor must register its durable actor slot before any Raft I/O.
        if !registered {
            return Ok(());
        }
        let armed=match &self.frozen {
            Some(owner)=>self.db.query_row("SELECT EXISTS(SELECT 1 FROM rebuild_plans WHERE shard=?1 AND owner=?2 AND incarnation=?3 AND log=?4 AND phase=1)",params![shard,owner.id().as_bytes(),i64::try_from(u64::from_le_bytes(scope[4..].try_into()?))?,&super::sources::log_bytes(through)],|r|r.get::<_,bool>(0))?,
            None=>false,
        };
        // A new incarnation's first base has a different, durable all-owner
        // lineage proof; it is never an inferred live WAL publication.
        if !armed {
            anyhow::ensure!(
                self.sparse_archive_prefix(through)?,
                "native archive awaits continuous shipped WAL through its exact boundary"
            );
        }
        Ok(())
    }
    pub(in crate::storage::custody) fn qualify_sparse_history(&self) -> anyhow::Result<()> {
        self.require_live_writes()?;
        let (_, _, scope) = self.frame_identity()?;
        let bounds: (Option<i64>, Option<i64>) = self.db.query_row(
            "SELECT min(idx),max(idx) FROM bases WHERE scope=?1 AND live=1",
            params![&scope],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if let (Some(first), Some(last)) = bounds
            && first < last
        {
            let continuous:bool=self.db.query_row("SELECT EXISTS(SELECT 1 FROM coverage WHERE scope=?1 AND first_index<=?2 AND last_index>=?3)",params![&scope,first.saturating_add(1),last],|r|r.get(0))?;
            anyhow::ensure!(
                continuous,
                "existing archives lack continuous retained WAL; sparse cadence refused"
            );
        }
        Ok(())
    }
    pub(in crate::storage::custody) fn archive_due(
        &self,
        period: std::time::Duration,
        now: i64,
    ) -> anyhow::Result<bool> {
        self.require_live_writes()?;
        let (_, _, scope) = self.frame_identity()?;
        let stored: Option<i64> = self.db.query_row(
            "SELECT max(stored) FROM bases WHERE scope=?1 AND live=1",
            params![&scope],
            |r| r.get(0),
        )?;
        Ok(stored.is_none_or(|stored| {
            now.saturating_sub(stored) >= i64::try_from(period.as_millis()).unwrap_or(i64::MAX)
        }))
    }
    pub(in crate::storage::custody) fn primary_witness(
        &self,
    ) -> anyhow::Result<Option<crate::storage::custody::append::PrimaryWitness>> {
        let (_, _, scope) = self.frame_identity()?;
        primary_witness(&self.db, scope)
    }
    pub(in crate::storage::custody) fn covers_base(&self, index: u64) -> anyhow::Result<bool> {
        let (_, _, scope) = self.frame_identity()?;
        self.db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM bases WHERE scope=?1 AND live=1 AND idx>=?2)",
                params![&scope, i64::try_from(index)?],
                |row| row.get(0),
            )
            .map_err(Into::into)
    }

    /// Resume only a selected base plus its contiguous live WAL prefix. A
    /// later disjoint range is not evidence that the missing middle shipped.
    pub(in crate::storage::custody) fn primary_tip(&self) -> anyhow::Result<Option<u64>> {
        let (_, _, scope) = self.frame_identity()?;
        primary_tip(&self.db, scope)
    }
    pub(in crate::storage::custody) fn durable_through(
        &self,
        through: LogId,
    ) -> anyhow::Result<bool> {
        let (_, _, scope) = self.frame_identity()?;
        let index = i64::try_from(through.index)?;
        let newer: Option<Vec<u8>> = self
            .db
            .query_row(
                "SELECT log FROM bases WHERE scope=?1 AND live=1 AND idx>=?2 ORDER BY idx LIMIT 1",
                params![&scope, index],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(newer) = newer {
            let base = super::fences::decode(&newer)?;
            return Ok(base.leader_id >= through.leader_id);
        }
        let base: Option<i64> = self.db.query_row(
            "SELECT max(idx) FROM bases WHERE scope=?1 AND live=1 AND idx<?2",
            params![&scope, index],
            |r| r.get(0),
        )?;
        let next = base.map_or(0, |base| base.saturating_add(1));
        let continuous:bool=self.db.query_row("SELECT EXISTS(SELECT 1 FROM coverage WHERE scope=?1 AND first_index<=?2 AND last_index>=?3)",
            params![&scope,next,index],|r|r.get(0))?;
        if !continuous {
            return Ok(false);
        }
        self.db.query_row("SELECT EXISTS(SELECT 1 FROM source_entries e JOIN sources s ON s.name=e.source WHERE e.scope=?1 AND e.idx=?2 AND e.log=?3 AND s.live=1)",
            params![&scope,index,&super::sources::log_bytes(through)],|r|r.get(0)).map_err(Into::into)
    }
}

// The immutable backup reader shares the exact live contiguous-prefix witness.
fn primary_tip(db: &sqlite::QueryConnection, scope: [u8; 12]) -> anyhow::Result<Option<u64>> {
    let base: Option<i64> = db.query_row(
        "SELECT max(idx) FROM bases WHERE scope=?1 AND live=1",
        params![&scope],
        |r| r.get(0),
    )?;
    let next = base.map_or(Some(0), |base| base.checked_add(1));
    let Some(next) = next else {
        return base.map(u64::try_from).transpose().map_err(Into::into);
    };
    let tail: Option<i64> = db.query_row(
            "SELECT max(last_index) FROM coverage WHERE scope=?1 AND first_index<=?2 AND last_index>=?2",
            params![&scope, next], |r| r.get(0),
        )?;
    tail.or(base)
        .map(u64::try_from)
        .transpose()
        .map_err(Into::into)
}
pub(in crate::storage::custody) fn primary_witness(
    db: &sqlite::QueryConnection,
    scope: [u8; 12],
) -> anyhow::Result<Option<crate::storage::custody::append::PrimaryWitness>> {
    let Some(tip) = primary_tip(db, scope)? else {
        return Ok(None);
    };
    let index = i64::try_from(tip)?;
    let base: Option<Vec<u8>> = db
        .query_row(
            "SELECT log FROM bases WHERE scope=?1 AND idx=?2 AND live=1 LIMIT 1",
            params![&scope, index],
            |row| row.get(0),
        )
        .optional()?;
    let entry:Option<(Vec<u8>,Vec<u8>)>=db.query_row(
            "SELECT e.log,e.entry_sha FROM source_entries e JOIN sources s ON s.name=e.source WHERE e.scope=?1 AND e.idx=?2 AND s.live=1 LIMIT 1",
            params![&scope,index],|row|Ok((row.get(0)?,row.get(1)?))).optional()?;
    let (log, hash) = match (base, entry) {
        (Some(base), Some((log, hash))) => {
            anyhow::ensure!(base == log, "conflicting native tip witnesses");
            (log, Some(hash))
        }
        (None, Some((log, hash))) => (log, Some(hash)),
        (Some(log), None) => (log, None),
        (None, None) => anyhow::bail!("native coverage has no completed primary tip witness"),
    };
    Ok(Some(crate::storage::custody::append::PrimaryWitness {
        log: super::fences::decode(&log)?,
        hash: hash
            .map(|bytes| {
                bytes
                    .try_into()
                    .map_err(|_| anyhow::anyhow!("invalid native entry witness"))
            })
            .transpose()?,
    }))
}
