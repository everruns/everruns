//! Snapshot ownership and the logical replay floor. Physical boundary WAL
//! files can remain after all their entries have been subsumed by a base.
use super::*;
use crate::storage::custody::{objects::LocalObjects, snapshot::Captured};
use crate::{packs::PackId, restore_points::SnapshotCopy, store::Store};
mod recovery;

pub(in crate::storage::custody) struct BaseTicket {
    pub name: String,
    pub packs: Vec<PackId>,
    pub sha256: [u8; 32],
}

pub(super) fn schema(db: &sqlite::QueryConnection) -> anyhow::Result<()> {
    db.execute_batch("CREATE TABLE bases(
        name TEXT PRIMARY KEY,sha256 BLOB NOT NULL CHECK(length(sha256)=32),
        bytes INTEGER NOT NULL CHECK(bytes>=0),scope BLOB NOT NULL CHECK(length(scope)=12),
        idx INTEGER NOT NULL CHECK(idx>=0),log BLOB NOT NULL CHECK(length(log)=24),
        clock INTEGER NOT NULL,stored INTEGER,live INTEGER NOT NULL CHECK(live IN(0,1,2)));
      CREATE INDEX base_scope_phase_index ON bases(scope,live,idx,name);
      CREATE INDEX base_scope_phase_name ON bases(scope,live,name);
      CREATE TABLE base_refs(
        source TEXT NOT NULL REFERENCES bases(name) ON DELETE CASCADE,object TEXT NOT NULL,
        PRIMARY KEY(source,object));
      CREATE INDEX base_object ON base_refs(object);
      CREATE TABLE base_parents(
        source TEXT NOT NULL REFERENCES bases(name) ON DELETE CASCADE,intent BLOB NOT NULL,
        prefix_sha BLOB NOT NULL CHECK(length(prefix_sha)=32),
        command_sha BLOB NOT NULL CHECK(length(command_sha)=32),
        terminal BLOB CHECK(terminal IS NULL OR length(terminal)=24),PRIMARY KEY(source,intent));
      CREATE INDEX base_parent_intent ON base_parents(intent,source);
      CREATE TABLE scope_floors(scope BLOB PRIMARY KEY CHECK(length(scope)=12),idx INTEGER NOT NULL CHECK(idx>=0));")?;
    Ok(())
}
pub(super) fn validate(db: &sqlite::QueryConnection) -> anyhow::Result<()> {
    db.prepare("SELECT name,sha256,bytes,scope,idx,log,clock,stored,live FROM bases LIMIT 0")?;
    db.prepare("SELECT source,object FROM base_refs LIMIT 0")?;
    db.prepare("SELECT source,intent,prefix_sha,command_sha,terminal FROM base_parents LIMIT 0")?;
    db.prepare("SELECT scope,idx FROM scope_floors LIMIT 0")?;
    Ok(())
}

impl Gate {
    pub(in crate::storage::custody) fn stage_base(
        &mut self,
        store: &Store,
        copy: &SnapshotCopy,
        captured: &Captured,
        max_objects: usize,
    ) -> anyhow::Result<BaseTicket> {
        self.require_store(store)?;
        let Captured {
            packs,
            legacy,
            metadata,
            parents,
            binding,
            meta,
            clock_ms,
            file: _,
            ..
        } = captured;
        anyhow::ensure!(
            self.frame_identity()? == *binding,
            "snapshot custody generation changed"
        );
        let log = meta
            .last_log_id
            .ok_or_else(|| anyhow::anyhow!("base has no applied boundary"))?;
        self.require_recovery_base_write(log, true, Some(&meta.snapshot_id))?;
        let shard = u32::from_le_bytes(binding.2[..4].try_into()?);
        let inc = u64::from_le_bytes(binding.2[4..].try_into()?);
        anyhow::ensure!(
            copy.inc == inc && copy.index == log.index && copy.clock_ms == *clock_ms,
            "archive/base boundary differs"
        );
        let name = super::super::relative(store, &copy.key)?;
        anyhow::ensure!(
            name.starts_with(&format!("shards/{shard}/snapshots/")),
            "archive outside snapshot namespace"
        );
        let floor: Option<i64> = self
            .db
            .query_row(
                "SELECT idx FROM scope_floors WHERE scope=?1",
                params![&binding.2],
                |r| r.get(0),
            )
            .optional()?;
        anyhow::ensure!(
            floor.is_none_or(|floor| i64::try_from(log.index).is_ok_and(|index| index >= floor)),
            "archive precedes selected replay floor"
        );
        let (sha256, bytes) = packs.source_binding();
        let local = LocalObjects::open(store)?;
        for name in metadata {
            self.require_indirect(store, name)?;
        }
        let tx = self
            .db
            .transaction_with_behavior(sqlite::TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT OR IGNORE INTO bases VALUES(?1,?2,?3,?4,?5,?6,?7,NULL,0)",
            params![
                &name,
                &sha256,
                i64::try_from(bytes)?,
                &binding.2,
                i64::try_from(log.index)?,
                &super::sources::log_bytes(log),
                clock_ms
            ],
        )?;
        let same:bool=tx.query_row("SELECT sha256=?2 AND bytes=?3 AND scope=?4 AND idx=?5 AND log=?6 AND clock=?7 AND live IN(0,1) FROM bases WHERE name=?1",params![&name,&sha256,i64::try_from(bytes)?,&binding.2,i64::try_from(log.index)?,&super::sources::log_bytes(log),clock_ms],|r|r.get(0))?;
        anyhow::ensure!(same, "conflicting immutable base descriptor");
        let mut refs = References {
            db: &tx,
            source: &name,
            local: &local,
            remaining: max_objects,
        };
        let mut named = std::collections::BTreeSet::new();
        packs.visit_ref(|pack| {
            refs.object(super::super::relative(store, &store.pack_key(pack))?)?;
            named.insert(pack);
            Ok(())
        })?;
        for name in metadata {
            refs.object(name.clone())?;
        }
        for segment in legacy {
            for key in segment.keys(store) {
                refs.object(super::super::relative(store, &key)?)?;
            }
        }
        for (id, prefix_sha) in parents {
            let (source,phase):(Vec<u8>,i64)=tx.query_row("SELECT source,phase FROM intents WHERE id=?1 AND scope=?2 AND store=?3 AND epoch=?4",params![id.as_bytes(),&binding.2,&binding.0,binding.1],|r|Ok((r.get(0)?,r.get(1)?)))?;
            anyhow::ensure!(
                matches!(phase, 1 | 2 | 3 | 4),
                "snapshot parent is not admitted"
            );
            let terminal = terminal(&tx, *id, phase, log)?;
            tx.execute(
                "INSERT OR IGNORE INTO base_parents VALUES(?1,?2,?3,?4,?5)",
                params![
                    &name,
                    id.as_bytes(),
                    &prefix_sha,
                    source,
                    terminal.as_ref().map(|v| v.as_slice())
                ],
            )?;
            if terminal.is_none() {
                let mut query =
                    tx.prepare("SELECT object FROM dependencies WHERE intent=?1 ORDER BY object")?;
                let mut rows = query.query(params![id.as_bytes()])?;
                while let Some(row) = rows.next()? {
                    refs.object(row.get(0)?)?;
                }
            }
        }
        tx.commit()?;
        Ok(BaseTicket {
            name,
            packs: named.into_iter().collect(),
            sha256,
        })
    }

    /// The caller's qualified writer has already verified and durably linked
    /// this exact archive. A pending descriptor alone cannot advance GC.
    pub(in crate::storage::custody) fn base_live(
        &self,
        ticket: &BaseTicket,
        copy: &SnapshotCopy,
        store: &Store,
    ) -> anyhow::Result<()> {
        self.identity()?;
        anyhow::ensure!(
            super::super::relative(store, &copy.key)? == ticket.name,
            "published base identity differs"
        );
        let log: Vec<u8> = self.db.query_row(
            "SELECT log FROM bases WHERE name=?1 AND sha256=?2 AND scope IS ?3 AND live IN(0,1)",
            params![
                &ticket.name,
                &ticket.sha256,
                self.scope.as_ref().map(|s| s.as_slice())
            ],
            |row| row.get(0),
        )?;
        let log = super::fences::decode(&log)?;
        if self.frozen.is_some() {
            self.require_recovery_base_write(log, false, None)?;
        }
        // Recheck under the final publication Gate, not only before a potentially
        // long encode. A linked/read-back file is still pending on failure.
        self.require_native_archive_prefix(log)?;
        let changed = self.db.execute(
            "UPDATE bases SET live=1,stored=?3 WHERE name=?1 AND sha256=?2 AND scope IS ?4 AND live IN(0,1)",
            params![
                &ticket.name,
                &ticket.sha256,
                copy.stored_ms,
                self.scope.as_ref().map(|s| s.as_slice())
            ],
        )?;
        anyhow::ensure!(changed == 1, "base descriptor changed before publication");
        Ok(())
    }
}

struct References<'a> {
    db: &'a sqlite::QueryConnection,
    source: &'a str,
    local: &'a LocalObjects,
    remaining: usize,
}
impl References<'_> {
    fn object(&mut self, key: String) -> anyhow::Result<()> {
        let added = self.db.execute(
            "INSERT OR IGNORE INTO base_refs VALUES(?1,?2)",
            params![self.source, &key],
        )?;
        if added != 0 {
            anyhow::ensure!(self.remaining > 0, "base reference budget exceeded");
            self.remaining -= 1;
            self.local.durable(&key)?;
        }
        Ok(())
    }
}

fn terminal(
    db: &sqlite::QueryConnection,
    id: Uuid,
    phase: i64,
    base: crate::types::LogId,
) -> anyhow::Result<Option<[u8; 24]>> {
    if phase == 3 {
        let fence: Vec<u8> = db.query_row(
            "SELECT log FROM fences WHERE intent=?1",
            params![id.as_bytes()],
            |r| r.get(0),
        )?;
        let log = super::fences::decode(&fence)?;
        return Ok((log.index <= base.index && log.leader_id <= base.leader_id)
            .then(|| super::sources::log_bytes(log)));
    }
    if phase == 4 {
        let mut query = db.prepare("SELECT assigned FROM frames WHERE intent=?1 ORDER BY seq")?;
        let mut rows = query.query(params![id.as_bytes()])?;
        let mut last = None;
        while let Some(row) = rows.next()? {
            let encoded: Option<Vec<u8>> = row.get(0)?;
            let Some(encoded) = encoded else {
                return Ok(None);
            };
            let log = super::fences::decode(&encoded)?;
            if log.index > base.index || log.leader_id > base.leader_id {
                return Ok(None);
            }
            last = Some(last.map_or(log, |previous: crate::types::LogId| previous.max(log)));
        }
        return Ok(last.map(super::sources::log_bytes));
    }
    Ok(None)
}
