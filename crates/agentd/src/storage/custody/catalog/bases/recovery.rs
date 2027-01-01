//! A descriptor, not a physical file, owns the complete pending closure.
//! Resume only under the all-owner pause and recheck it after streamed proof.
use super::*;

pub(in crate::storage::custody) struct RecoveryBase {
    pub ticket: BaseTicket,
    pub bytes: u64,
    pub log: crate::types::LogId,
    pub objects: Vec<String>,
}
impl Gate {
    pub(in crate::storage::custody) fn recovery_base(
        &self,
        store: &Store,
        copy: &SnapshotCopy,
    ) -> anyhow::Result<RecoveryBase> {
        let owner = self
            .frozen
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("base resume requires all-owner native pause"))?;
        owner.check()?;
        self.require_store(store)?;
        self.verify_scope(
            u32::from_le_bytes(self.frame_identity()?.2[..4].try_into()?),
            copy.inc,
        )?;
        let scope = self.frame_identity()?.2;
        let name = super::super::super::relative(store, &copy.key)?;
        anyhow::ensure!(
            super::super::legacy_history::expected_header(&self.db, &name)?.is_none(),
            "an imported legacy descriptor cannot be a pending native target"
        );
        let (sha,bytes,log):(Vec<u8>,i64,Vec<u8>)=self.db.query_row(
            "SELECT sha256,bytes,log FROM bases WHERE name=?1 AND scope=?2 AND idx=?3 AND clock=?4 AND live IN(0,1)
             AND (stored IS NULL OR stored=?5)",
            params![&name,&scope,i64::try_from(copy.index)?,copy.clock_ms,copy.stored_ms],
            |row|Ok((row.get(0)?,row.get(1)?,row.get(2)?)))?;
        let floor: Option<i64> = self
            .db
            .query_row(
                "SELECT idx FROM scope_floors WHERE scope=?1",
                params![&scope],
                |row| row.get(0),
            )
            .optional()?;
        anyhow::ensure!(
            floor.is_none_or(|floor| i64::try_from(copy.index).is_ok_and(|index| index >= floor)),
            "pending base is obsolete"
        );
        let mut query = self
            .db
            .prepare("SELECT object FROM base_refs WHERE source=?1 ORDER BY object LIMIT 65537")?;
        let objects = query
            .query_map(params![&name], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        anyhow::ensure!(
            objects.len() <= 65536,
            "pending base reference budget exceeded"
        );
        let local = LocalObjects::open(store)?;
        for object in &objects {
            local.durable(object)?;
        }
        Ok(RecoveryBase {
            ticket: BaseTicket {
                name,
                packs: Vec::new(),
                sha256: sha
                    .try_into()
                    .map_err(|_| anyhow::anyhow!("invalid base source digest"))?,
            },
            bytes: u64::try_from(bytes)?,
            log: super::super::fences::decode(&log)?,
            objects,
        })
    }
}
