//! Retention consumes actual qualified physical sources. An arbitrary newer
//! index or a local checkpoint is never a replacement/base proof.
use super::*;
use crate::storage::custody::objects::LocalObjects;
use crate::{
    restore_points::{Collected, SnapshotCopy},
    store::Store,
};
use object_store::ObjectStoreExt;
use std::time::Duration;

impl Gate {
    pub(in crate::storage::custody) fn collect_bases(
        &mut self,
        store: &Store,
        copies: Vec<SnapshotCopy>,
        window: Duration,
        now: i64,
    ) -> anyhow::Result<Collected> {
        let (_, _, scope) = self.frame_identity()?;
        let shard = u32::from_le_bytes(scope[..4].try_into()?);
        let incarnation = u64::from_le_bytes(scope[4..].try_into()?);
        // Fail closed on every physical base, including off-path/mixed
        // publication. No unknown snapshot is mistaken for an empty closure.
        let mut retiring = std::collections::BTreeSet::new();
        let mut present = std::collections::BTreeSet::new();
        for copy in &copies {
            let name = super::super::relative(store, &copy.key)?;
            present.insert(name.clone());
            let known:Option<i64>=self.db.query_row("SELECT live FROM bases WHERE name=?1 AND scope=?5 AND live IN(1,2) AND idx=?2 AND clock=?3 AND stored=?4",params![&name,i64::try_from(copy.index)?,copy.clock_ms,copy.stored_ms,&scope],|r|r.get(0)).optional()?;
            anyhow::ensure!(
                known.is_some(),
                "unqualified or incomplete physical base prevents collection"
            );
            if known == Some(2) {
                retiring.insert(copy.key.clone());
            }
            anyhow::ensure!(
                name.starts_with(&format!("shards/{shard}/snapshots/")),
                "base belongs to another shard"
            );
        }
        {
            let mut query = self
                .db
                .prepare("SELECT name FROM bases WHERE scope=?1 AND live=1")?;
            let mut rows = query.query(params![&scope])?;
            while let Some(row) = rows.next()? {
                anyhow::ensure!(
                    present.contains(&row.get::<_, String>(0)?),
                    "selected base disappeared without retirement intent"
                );
            }
        }
        let requested = crate::restore_points::thin(&copies, window, now);
        let gone: Vec<_> = copies
            .iter()
            .filter(|copy| requested.contains(copy) || retiring.contains(&copy.key))
            .take(512)
            .cloned()
            .collect();
        let local = LocalObjects::open(store)?;
        let runtime = tokio::runtime::Handle::current();
        let mut done = Collected::default();
        // A durable deletion intent precedes the unlink. After a crash, the
        // descriptor is resumed whether the physical file still exists or not.
        // The same Gate prevents a producer from resurrecting that identity.
        let tx = self
            .db
            .transaction_with_behavior(sqlite::TransactionBehavior::Immediate)?;
        for copy in &gone {
            let name = super::super::relative(store, &copy.key)?;
            tx.execute(
                "UPDATE bases SET live=2 WHERE name=?1 AND scope=?2 AND live=1",
                params![name, &scope],
            )?;
        }
        tx.commit()?;
        let pending = {
            let mut query = self.db.prepare(
                "SELECT name FROM bases WHERE scope=?1 AND live=2 ORDER BY name LIMIT 512",
            )?;
            query
                .query_map(params![&scope], |r| r.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()?
        };
        let mut removed = std::collections::BTreeSet::new();
        for name in pending {
            let key = store.key(&name);
            match runtime.block_on(store.inner.head(&key)) {
                Ok(meta) => {
                    let stamp = local.candidate(&name, &meta)?;
                    anyhow::ensure!(
                        local.unlink(self, &name, stamp)?,
                        "base deletion unexpectedly protected"
                    );
                    done.snapshots += 1;
                }
                Err(object_store::Error::NotFound { .. }) => {}
                Err(e) => return Err(e.into()),
            }
            self.db
                .execute("DELETE FROM bases WHERE name=?1 AND live=2", params![&name])?;
            let _ = runtime.block_on(store.inner.delete(&store.pack_refs_key(shard, &key)));
            removed.insert(key);
        }
        let first = copies
            .iter()
            .filter(|c| c.inc == incarnation && !removed.contains(&c.key))
            .map(|c| c.index)
            .min();
        let Some(first) = first else { return Ok(done) };
        let first = i64::try_from(first)?;
        let tx = self
            .db
            .transaction_with_behavior(sqlite::TransactionBehavior::Immediate)?;
        tx.execute("INSERT INTO scope_floors VALUES(?1,?2) ON CONFLICT(scope) DO UPDATE SET idx=max(idx,excluded.idx)",params![&scope,first])?;
        // Includes logical entries in a physical boundary range ending at the
        // base. Its file may remain for bootstrap, but those entries no longer
        // own history; typed base refs/assembly-parent witnesses own it now.
        tx.execute("DELETE FROM source_parents WHERE through_index<=?2 AND source IN(SELECT name FROM sources WHERE scope=?1)",params![&scope,first])?;
        tx.commit()?;
        // Bounded physical range retirement. Metadata survives an unlink
        // failure, and a crash after unlink is an idempotent expired-row case.
        let candidates = {
            let mut query=self.db.prepare("SELECT name FROM sources WHERE scope=?1 AND live=1 AND last_index<?2 AND stored<?3 ORDER BY last_index,name LIMIT 512")?;
            query
                .query_map(
                    params![&scope, first, now - i64::try_from(window.as_millis())?],
                    |r| r.get::<_, String>(0),
                )?
                .collect::<Result<Vec<_>, _>>()?
        };
        for name in candidates {
            let key = store.key(&name);
            match runtime.block_on(store.inner.head(&key)) {
                Ok(meta) => {
                    let stamp = local.candidate(&name, &meta)?;
                    anyhow::ensure!(
                        local.unlink(self, &name, stamp)?,
                        "expired WAL source unexpectedly protected"
                    );
                    done.logs += 1;
                }
                Err(object_store::Error::NotFound { .. }) => {}
                Err(e) => return Err(e.into()),
            }
            self.db
                .execute("DELETE FROM sources WHERE name=?1", params![name])?;
        }
        Ok(done)
    }
}

#[cfg(test)]
mod tests;
