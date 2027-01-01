//! Native Node bootstrap registry. A fresh cache may join an existing group,
//! but may never initialize a second group from the original seed membership.
use super::*;

pub(super) fn schema(db: &sqlite::QueryConnection) -> anyhow::Result<()> {
    db.execute_batch(
        "CREATE TABLE streams(shard INTEGER PRIMARY KEY CHECK(shard>=0),
        incarnation INTEGER NOT NULL CHECK(incarnation>=0),members BLOB NOT NULL,
        initialized INTEGER NOT NULL CHECK(initialized IN(0,1)),
        frozen BLOB CHECK(frozen IS NULL OR length(frozen)=16),
        frozen_lock BLOB CHECK(frozen_lock IS NULL OR length(frozen_lock)=16),
        CHECK((frozen IS NULL)=(frozen_lock IS NULL)));",
    )?;
    Ok(())
}
pub(super) fn validate(db: &sqlite::QueryConnection) -> anyhow::Result<()> {
    db.prepare(
        "SELECT shard,incarnation,members,initialized,frozen,frozen_lock FROM streams LIMIT 0",
    )?;
    Ok(())
}
impl Gate {
    /// Recovery can read/verify selected history and prepare a new base, but
    /// cannot admit commands or extend Raft/WAL history through a live adapter.
    pub(in crate::storage::custody) fn require_live_writes(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.frozen.is_none(),
            "recovery capability cannot admit or extend live history"
        );
        Ok(())
    }

    pub(in crate::storage::custody) fn require_active_stream(&self) -> anyhow::Result<()> {
        let Some(scope) = self.scope else {
            return Ok(());
        };
        let shard = u32::from_le_bytes(scope[..4].try_into()?);
        let incarnation = u64::from_le_bytes(scope[4..].try_into()?);
        type StreamFence = (i64, Option<Vec<u8>>, Option<Vec<u8>>);
        let active: Option<StreamFence> = self
            .db
            .query_row(
                "SELECT incarnation,frozen,frozen_lock FROM streams WHERE shard=?1",
                params![shard],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        if let Some((active, frozen, mutex)) = active {
            let active = u64::try_from(active)?;
            if active != incarnation {
                let planned=match &self.frozen {
                    Some(owner)=>self.db.query_row(
                        "SELECT EXISTS(SELECT 1 FROM rebuild_plans WHERE shard=?1 AND owner=?2 AND incarnation=?3 AND phase=1)",
                        params![shard,owner.id().as_bytes(),i64::try_from(incarnation)?],|row|row.get::<_,bool>(0))?,
                    None=>false,
                };
                anyhow::ensure!(
                    planned,
                    "native shard stream is not active or owned armed target"
                );
            }
            let actual = frozen.map(|bytes| Uuid::from_slice(&bytes)).transpose()?;
            match &self.frozen {
                Some(owner) => {
                    owner.check()?;
                    anyhow::ensure!(
                        actual == Some(owner.id())
                            && mutex.as_deref() == Some(owner.stamp()?.as_slice()),
                        "native recovery lock domain changed"
                    );
                }
                None => anyhow::ensure!(
                    actual.is_none() && mutex.is_none(),
                    "native stream recovery fence differs; explicit resume required"
                ),
            }
        } else {
            anyhow::ensure!(
                self.frozen.is_none(),
                "native recovery registration disappeared"
            );
        }
        Ok(())
    }

    pub(in crate::storage::custody) fn joinable_stream(&self) -> anyhow::Result<bool> {
        let (_, _, scope) = self.frame_identity()?;
        self.db.query_row("SELECT EXISTS(SELECT 1 FROM streams WHERE shard=?1 AND incarnation=?2 AND initialized=1)",params![u32::from_le_bytes(scope[..4].try_into()?),i64::try_from(u64::from_le_bytes(scope[4..].try_into()?))?],|r|r.get(0)).map_err(Into::into)
    }
    pub(in crate::storage::custody) fn register_stream(
        &self,
        members: &[u64],
    ) -> anyhow::Result<()> {
        self.require_live_writes()?;
        let (_, _, scope) = self.frame_identity()?;
        if members.is_empty() {
            anyhow::ensure!(
                self.joinable_stream()?,
                "empty native membership may only join an initialized group"
            );
            return Ok(());
        }
        anyhow::ensure!(
            !members.is_empty()
                && members.len() <= 128
                && members[0] > 0
                && members.windows(2).all(|pair| pair[0] < pair[1]),
            "native seed membership must be sorted, unique and bounded"
        );
        let shard = u32::from_le_bytes(scope[..4].try_into()?);
        let incarnation = u64::from_le_bytes(scope[4..].try_into()?);
        let existing: Option<i64> = self
            .db
            .query_row(
                "SELECT incarnation FROM streams WHERE shard=?1",
                params![shard],
                |row| row.get(0),
            )
            .optional()?;
        // Only a verified handoff creates a nonzero active registry. An
        // arbitrary supplied number/local image cannot initialize one.
        match existing {
            Some(active) => anyhow::ensure!(
                u64::try_from(active)? == incarnation,
                "native registry scope differs"
            ),
            None => anyhow::ensure!(
                incarnation == 0,
                "native initial stream requires incarnation zero"
            ),
        }
        let encoded = serde_json::to_vec(members)?;
        self.db.execute(
            "INSERT OR IGNORE INTO streams VALUES(?1,0,?2,0,NULL,NULL)",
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
        self.require_live_writes()?;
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
