//! Per-pin roots close the actual mark/publication/unlink race. Existing
//! permanent custody pins keep their explicit lifecycle; only timed pins age.
use super::*;
use crate::storage::custody::{objects::LocalObjects, pins};
use crate::{packs::PackId, store::Store};
use std::time::Duration;

pub(super) fn schema(db: &sqlite::QueryConnection) -> anyhow::Result<()> {
    db.execute_batch("CREATE TABLE pins(name TEXT PRIMARY KEY,sha256 BLOB NOT NULL CHECK(length(sha256)=32),bytes INTEGER NOT NULL CHECK(bytes BETWEEN 0 AND 4194304),
        kind INTEGER NOT NULL CHECK(kind IN(0,1,2)),stored INTEGER,live INTEGER NOT NULL CHECK(live IN(0,1,2)));
        CREATE TABLE pin_refs(source TEXT NOT NULL REFERENCES pins(name) ON DELETE CASCADE,object TEXT NOT NULL,PRIMARY KEY(source,object));
        CREATE INDEX pin_object ON pin_refs(object);")?;
    Ok(())
}
pub(super) fn validate(db: &sqlite::QueryConnection) -> anyhow::Result<()> {
    db.prepare("SELECT name,sha256,bytes,kind,stored,live FROM pins LIMIT 0")?;
    db.prepare("SELECT source,object FROM pin_refs LIMIT 0")?;
    Ok(())
}

impl Gate {
    pub(in crate::storage::custody) fn stage_pin(
        &mut self,
        store: &Store,
        name: &str,
        bytes: &[u8],
        sha: [u8; 32],
        kind: i64,
        refs: &[PackId],
    ) -> anyhow::Result<()> {
        self.identity()?;
        anyhow::ensure!(
            pins::kind(name)? == kind
                && bytes.len() <= pins::MAX_BYTES
                && refs.len() <= pins::MAX_REFS,
            "pin descriptor differs"
        );
        let local = LocalObjects::open(store)?;
        let tx = self
            .db
            .transaction_with_behavior(sqlite::TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT OR IGNORE INTO pins VALUES(?1,?2,?3,?4,NULL,0)",
            params![name, &sha, i64::try_from(bytes.len())?, kind],
        )?;
        let same: bool = tx.query_row(
            "SELECT sha256=?2 AND bytes=?3 AND kind=?4 AND live IN(0,1) FROM pins WHERE name=?1",
            params![name, &sha, i64::try_from(bytes.len())?, kind],
            |r| r.get(0),
        )?;
        anyhow::ensure!(same, "immutable pin descriptor differs or is retiring");
        for pack in refs {
            let object = super::super::relative(store, &store.pack_key(*pack))?;
            if kind != 2 {
                local.durable(&object)?;
            }
            tx.execute(
                "INSERT OR IGNORE INTO pin_refs VALUES(?1,?2)",
                params![name, object],
            )?;
        }
        tx.commit()?;
        Ok(())
    }
    pub(in crate::storage::custody) fn pin_live(
        &self,
        name: &str,
        sha: [u8; 32],
        stored: i64,
    ) -> anyhow::Result<()> {
        self.identity()?;
        let changed=self.db.execute("UPDATE pins SET live=1,stored=coalesce(stored,?3) WHERE name=?1 AND sha256=?2 AND live IN(0,1)",params![name,&sha,stored])?;
        anyhow::ensure!(changed == 1, "pin publication identity changed");
        Ok(())
    }
    pub(in crate::storage::custody) fn reap_pins(
        &mut self,
        store: &Store,
        window: Duration,
        now: i64,
    ) -> anyhow::Result<()> {
        self.identity()?;
        let age = window
            .checked_add(crate::packs::PACK_GRACE)
            .ok_or_else(|| anyhow::anyhow!("pin age overflow"))?;
        let horizon = now
            .checked_sub(i64::try_from(age.as_millis())?)
            .ok_or_else(|| anyhow::anyhow!("pin age overflow"))?;
        let pending = {
            let mut query=self.db.prepare("SELECT name,sha256,bytes,live FROM pins WHERE live IN(0,2) OR (kind=0 AND stored<?1) ORDER BY name LIMIT 512")?;
            query
                .query_map(params![horizon], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, Vec<u8>>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, i64>(3)?,
                    ))
                })?
                .collect::<Result<Vec<_>, _>>()?
        };
        let local = LocalObjects::open(store)?;
        for (name, sha, bytes, phase) in pending {
            anyhow::ensure!(
                (0..=pins::MAX_BYTES as i64).contains(&bytes),
                "pin integrity metadata exceeds byte budget"
            );
            let sha = sha
                .try_into()
                .map_err(|_| anyhow::anyhow!("invalid pin integrity metadata"))?;
            let actual = match local.verify(&name, u64::try_from(bytes)?, sha) {
                Err(error)
                    if error
                        .downcast_ref::<std::io::Error>()
                        .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound) =>
                {
                    None
                }
                other => Some(other?),
            };
            if phase == 0 {
                if let Some(stamp) = actual {
                    self.pin_live(&name, sha, stamp.modified_ms()?)?;
                    continue;
                }
            } else {
                self.db
                    .execute("UPDATE pins SET live=2 WHERE name=?1", params![&name])?;
                if let Some(stamp) = actual {
                    anyhow::ensure!(
                        local.unlink(self, &name, stamp)?,
                        "pin itself has unresolved ownership"
                    );
                }
            }
            // No publisher can be between registration and native publication
            // while this Gate is held. A retry must register its roots afresh.
            self.db
                .execute("DELETE FROM pins WHERE name=?1", params![name])?;
        }
        Ok(())
    }
}
