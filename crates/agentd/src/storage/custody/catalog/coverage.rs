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
