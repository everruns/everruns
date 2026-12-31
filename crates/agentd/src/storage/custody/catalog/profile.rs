//! Read-only operational status and durable handoff receipt. No tenant state.
use super::*;
use crate::storage::custody::profile::{NativeHandoff, NativeStatus};
impl Gate {
    pub(in crate::storage::custody) fn profile_status(
        &self,
        shard: u32,
    ) -> anyhow::Result<NativeStatus> {
        self.identity()?;
        let row: Option<(i64, bool, bool)> = self
            .db
            .query_row(
                "SELECT incarnation,initialized,frozen IS NOT NULL FROM streams WHERE shard=?1",
                params![shard],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let (incarnation, initialized, paused) = row.unwrap_or((0, false, false));
        let incarnation = u64::try_from(incarnation)?;
        let mut scope = [0u8; 12];
        scope[..4].copy_from_slice(&shard.to_le_bytes());
        scope[4..].copy_from_slice(&incarnation.to_le_bytes());
        let row=self.db.query_row("SELECT owner,scope,tip,base,closed_ms,excluded_partial FROM closed_scopes WHERE successor=?1",params![&scope],|r|Ok((r.get::<_,Vec<u8>>(0)?,r.get::<_,Vec<u8>>(1)?,r.get::<_,Vec<u8>>(2)?,r.get::<_,String>(3)?,r.get::<_,i64>(4)?,r.get::<_,Option<i64>>(5)?))).optional()?;
        let last_handoff = match row {
            Some((owner, old, tip, source, closed_ms, excluded)) => {
                let old: [u8; 12] = old
                    .try_into()
                    .map_err(|_| anyhow::anyhow!("invalid native handoff source"))?;
                anyhow::ensure!(old[..4] == scope[..4], "native handoff shard differs");
                let has_points: bool = self.db.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='recovery_points')", [], |r| r.get(0))?;
                let selected_at_ms = if has_points {
                    self.db
                        .query_row(
                            "SELECT at_ms FROM recovery_points WHERE owner=?1",
                            params![&owner],
                            |r| r.get(0),
                        )
                        .optional()?
                } else {
                    None
                };
                Some(NativeHandoff {
                    selected_at_ms,
                    owner: Uuid::from_slice(&owner)?,
                    previous_incarnation: u64::from_le_bytes(old[4..].try_into()?),
                    incarnation,
                    log_index: super::fences::decode(&tip)?.index,
                    source,
                    closed_ms,
                    excluded_partial_assemblies: excluded.map(u64::try_from).transpose()?,
                })
            }
            None => None,
        };
        Ok(NativeStatus {
            incarnation,
            initialized,
            paused,
            last_handoff,
        })
    }
}
