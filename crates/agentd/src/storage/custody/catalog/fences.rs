//! A fence is a real committed Raft barrier plus a verified primary prefix,
//! never a timeout, age, failed retry, or fabricated dispatch receipt.
use super::*;
use crate::types::LogId;

pub(super) fn schema(db: &sqlite::QueryConnection) -> anyhow::Result<()> {
    db.execute_batch("CREATE TABLE fences(intent BLOB PRIMARY KEY REFERENCES intents(id) ON DELETE CASCADE, log BLOB NOT NULL CHECK(length(log)=24));")?;
    Ok(())
}
pub(super) fn validate(db: &sqlite::QueryConnection) -> anyhow::Result<()> {
    db.prepare("SELECT intent,log FROM fences LIMIT 0")?;
    Ok(())
}
pub(super) fn decode(bytes: &[u8]) -> anyhow::Result<LogId> {
    anyhow::ensure!(bytes.len() == 24, "invalid custody log identity");
    Ok(LogId::new(
        openraft::CommittedLeaderId::new(
            u64::from_le_bytes(bytes[..8].try_into()?),
            u64::from_le_bytes(bytes[8..16].try_into()?),
        ),
        u64::from_le_bytes(bytes[16..].try_into()?),
    ))
}
impl Gate {
    pub(in crate::storage::custody) fn record_fence(
        &self,
        id: Uuid,
        log: LogId,
    ) -> anyhow::Result<()> {
        self.identity()?;
        let valid:bool=self.db.query_row("SELECT EXISTS(SELECT 1 FROM intents WHERE id=?1 AND phase=2 AND scope IS ?2 AND store=(SELECT store FROM metadata) AND epoch=(SELECT epoch FROM metadata))",params![id.as_bytes(),self.scope.as_ref().map(|s|s.as_slice())],|r|r.get(0))?;
        anyhow::ensure!(valid, "intent is not fenced in this stream");
        let old: Option<Vec<u8>> = self
            .db
            .query_row(
                "SELECT log FROM fences WHERE intent=?1",
                params![id.as_bytes()],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(old) = old {
            anyhow::ensure!(decode(&old)? <= log, "fence barrier would move backward");
        }
        self.db.execute(
            "INSERT INTO fences VALUES(?1,?2) ON CONFLICT(intent) DO UPDATE SET log=excluded.log",
            params![id.as_bytes(), &super::sources::log_bytes(log)],
        )?;
        Ok(())
    }

    /// Discharge only the ambiguous admission root. Published WAL/base roots
    /// keep their separate ownership. This does NOT report the domain command
    /// as failed: it may have executed before the fence; its outcome stays in
    /// the normal command/session receipts rather than being inferred here.
    pub(in crate::storage::custody) fn retire_fenced(
        &self,
        id: Uuid,
        now: i64,
    ) -> anyhow::Result<()> {
        self.identity()?;
        let scope = self
            .scope
            .ok_or_else(|| anyhow::anyhow!("fence has no stream scope"))?;
        let bytes:Vec<u8>=self.db.query_row("SELECT f.log FROM fences f JOIN intents i ON i.id=f.intent WHERE i.id=?1 AND i.phase=2 AND i.scope=?2 AND i.store=(SELECT store FROM metadata) AND i.epoch=(SELECT epoch FROM metadata)",params![id.as_bytes(),&scope],|r|r.get(0))?;
        let barrier = decode(&bytes)?;
        let durable:bool=self.db.query_row("SELECT EXISTS(SELECT 1 FROM source_entries e JOIN sources s ON s.name=e.source WHERE e.scope=?1 AND e.idx=?2 AND e.log=?3 AND s.live=1)",params![&scope,i64::try_from(barrier.index)?,&bytes],|r|r.get(0))?;
        anyhow::ensure!(durable, "fence barrier is not verified on primary");
        let mut first = barrier.index;
        let mut query = self.db.prepare(
            "SELECT assigned FROM frames WHERE intent=?1 AND assigned IS NOT NULL ORDER BY seq",
        )?;
        let mut rows = query.query(params![id.as_bytes()])?;
        while let Some(row) = rows.next()? {
            let log = decode(&row.get::<_, Vec<u8>>(0)?)?;
            anyhow::ensure!(
                log.leader_id <= barrier.leader_id,
                "fence precedes a newer WAL term"
            );
            if log.index <= barrier.index {
                first = first.min(log.index);
            } else {
                anyhow::ensure!(
                    log.leader_id < barrier.leader_id,
                    "fence precedes an in-flight WAL assignment"
                );
            }
        }
        let count = barrier.index - first + 1;
        anyhow::ensure!(
            count <= 65_536,
            "fence prefix exceeds bounded qualification; selected base proof required"
        );
        let present:u32=self.db.query_row("SELECT count(DISTINCT e.idx) FROM source_entries e JOIN sources s ON s.name=e.source WHERE e.scope=?1 AND e.idx BETWEEN ?2 AND ?3 AND s.live=1",params![&scope,i64::try_from(first)?,i64::try_from(barrier.index)?],|r|r.get(0))?;
        anyhow::ensure!(
            u64::from(present) == count,
            "fence primary prefix has a gap"
        );
        let changed = self.db.execute(
            "UPDATE intents SET phase=3,touched_at=?2 WHERE id=?1 AND phase=2",
            params![id.as_bytes(), now],
        )?;
        anyhow::ensure!(changed == 1, "fence phase changed");
        Ok(())
    }
}

#[cfg(test)]
mod tests;
