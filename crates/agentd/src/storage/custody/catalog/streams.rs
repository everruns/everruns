//! Native Node bootstrap registry. A fresh cache may join an existing group,
//! but may never initialize a second group from the original seed membership.
use super::*;

pub(super) fn schema(db: &sqlite::QueryConnection) -> anyhow::Result<()> {
    db.execute_batch(
        "CREATE TABLE streams(shard INTEGER PRIMARY KEY CHECK(shard>=0),
        incarnation INTEGER NOT NULL CHECK(incarnation>=0),members BLOB NOT NULL,
        initialized INTEGER NOT NULL CHECK(initialized IN(0,1)));",
    )?;
    Ok(())
}
pub(super) fn validate(db: &sqlite::QueryConnection) -> anyhow::Result<()> {
    db.prepare("SELECT shard,incarnation,members,initialized FROM streams LIMIT 0")?;
    Ok(())
}
impl Gate {
    pub(super) fn require_active_stream(&self) -> anyhow::Result<()> {
        let Some(scope) = self.scope else {
            return Ok(());
        };
        let shard = u32::from_le_bytes(scope[..4].try_into()?);
        let incarnation = u64::from_le_bytes(scope[4..].try_into()?);
        let active: Option<i64> = self
            .db
            .query_row(
                "SELECT incarnation FROM streams WHERE shard=?1",
                params![shard],
                |r| r.get(0),
            )
            .optional()?;
        anyhow::ensure!(
            active.is_none_or(|active| u64::try_from(active) == Ok(incarnation)),
            "native shard stream is not active"
        );
        Ok(())
    }

    pub(in crate::storage::custody) fn register_stream(
        &self,
        members: &[u64],
    ) -> anyhow::Result<()> {
        let (_, _, scope) = self.frame_identity()?;
        anyhow::ensure!(
            !members.is_empty()
                && members.len() <= 128
                && members[0] > 0
                && members.windows(2).all(|pair| pair[0] < pair[1]),
            "native seed membership must be sorted, unique and bounded"
        );
        let shard = u32::from_le_bytes(scope[..4].try_into()?);
        let incarnation = u64::from_le_bytes(scope[4..].try_into()?);
        // Advancing an incarnation requires the separate all-owner recovery
        // fence. No implicit adoption from a local image or supplied number.
        anyhow::ensure!(
            incarnation == 0,
            "native initial stream requires incarnation zero"
        );
        let encoded = serde_json::to_vec(members)?;
        self.db.execute(
            "INSERT OR IGNORE INTO streams VALUES(?1,0,?2,0)",
            params![shard, &encoded],
        )?;
        let same: bool = self.db.query_row(
            "SELECT initialized=1 OR members=?2 FROM streams WHERE shard=?1",
            params![shard, &encoded],
            |r| r.get(0),
        )?;
        // Once initialized, topology is only a seed. Actual changes go through
        // Raft membership; a new learner must not initialize its own group.
        anyhow::ensure!(same, "native initial membership changed");
        Ok(())
    }

    pub(in crate::storage::custody) fn bootstrap_needed(&self) -> anyhow::Result<bool> {
        let (_, _, scope) = self.frame_identity()?;
        let shard = u32::from_le_bytes(scope[..4].try_into()?);
        let initialized: bool = self.db.query_row(
            "SELECT initialized FROM streams WHERE shard=?1",
            params![shard],
            |r| r.get(0),
        )?;
        Ok(!initialized)
    }
    pub(in crate::storage::custody) fn initialized(&self) -> anyhow::Result<()> {
        let (_, _, scope) = self.frame_identity()?;
        let shard = u32::from_le_bytes(scope[..4].try_into()?);
        anyhow::ensure!(
            self.db.execute(
                "UPDATE streams SET initialized=1 WHERE shard=?1",
                params![shard]
            )? == 1,
            "native stream registration absent"
        );
        Ok(())
    }
}
