//! Bounded idempotent native unlink. Descriptors outlive both archive and
//! sidecar cleanup, so crashes cannot manufacture a missing live source.
use super::*;
impl Gate {
    pub(super) fn unlink_retired_bases(
        &mut self,
        store: &Store,
        scope: &[u8; 12],
        budget: &mut usize,
        done: &mut Collected,
    ) -> anyhow::Result<()> {
        let local = LocalObjects::open(store)?;
        let runtime = tokio::runtime::Handle::current();
        let shard = u32::from_le_bytes(scope[..4].try_into()?);
        let pending = {
            let mut query = self.db.prepare(
                "SELECT name FROM bases WHERE scope=?1 AND live=2 ORDER BY name LIMIT ?2",
            )?;
            query
                .query_map(params![scope, i64::try_from(*budget)?], |r| {
                    r.get::<_, String>(0)
                })?
                .collect::<Result<Vec<_>, _>>()?
        };
        for name in pending {
            *budget -= 1;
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
            let sidecar = store.pack_refs_key(shard, &key);
            match runtime.block_on(store.inner.head(&sidecar)) {
                Ok(meta) => {
                    let name = crate::storage::custody::relative(store, &sidecar)?;
                    let stamp = local.candidate(&name, &meta)?;
                    anyhow::ensure!(
                        local.unlink(self, &name, stamp)?,
                        "retired sidecar unexpectedly protected"
                    );
                }
                Err(object_store::Error::NotFound { .. }) => {}
                Err(error) => return Err(error.into()),
            }
            // Keep the durable retirement row through BOTH physical unlinks.
            // A failed sidecar cleanup must remain discoverable on restart.
            self.db
                .execute("DELETE FROM bases WHERE name=?1 AND live=2", params![&name])?;
        }
        Ok(())
    }
    pub(super) fn unlink_old_sources(
        &mut self,
        store: &Store,
        scope: &[u8; 12],
        first: i64,
        budget: &mut usize,
        done: &mut Collected,
    ) -> anyhow::Result<()> {
        let local = LocalObjects::open(store)?;
        let runtime = tokio::runtime::Handle::current();
        let candidates = {
            let mut query=self.db.prepare("SELECT name FROM sources WHERE scope=?1 AND last_index<?2 ORDER BY last_index,name LIMIT ?3")?;
            query
                .query_map(params![scope, first, i64::try_from(*budget)?], |r| {
                    r.get::<_, String>(0)
                })?
                .collect::<Result<Vec<_>, _>>()?
        };
        for name in candidates {
            *budget -= 1;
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
        Ok(())
    }
}
