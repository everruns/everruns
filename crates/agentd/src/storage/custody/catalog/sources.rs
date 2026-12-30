//! Atomic transfer from admitted commands to exact durable primary WAL
//! objects. Pending publication retains refs on every uncertain outcome.
//! This is not source expiration/selection or an archive cadence policy.
use super::*;
use crate::state::Command;
use crate::types::{Entry, LogId};

pub(in crate::storage::custody) struct WalPublication<'a> {
    pub name: &'a str,
    pub sha256: [u8; 32],
    pub bytes: usize,
    pub entries: &'a [Entry],
    pub entry_hashes: &'a [[u8; 32]],
}

pub(super) fn schema(tx: &sqlite::QueryConnection) -> anyhow::Result<()> {
    tx.execute_batch(
        "CREATE TABLE sources(
             name TEXT PRIMARY KEY, sha256 BLOB NOT NULL CHECK(length(sha256)=32),
             bytes INTEGER NOT NULL CHECK(bytes>0), scope BLOB NOT NULL CHECK(length(scope)=12),
             first_index INTEGER NOT NULL CHECK(first_index>=0),
             last_index INTEGER NOT NULL CHECK(last_index>=first_index),
             live INTEGER NOT NULL CHECK(live IN(0,1)),stored INTEGER);
         CREATE INDEX source_scope_end ON sources(scope,last_index,name);
         CREATE INDEX source_scope_start ON sources(scope,first_index,name);
         CREATE TABLE source_parents(
             source TEXT NOT NULL REFERENCES sources(name) ON DELETE CASCADE,
             intent BLOB NOT NULL REFERENCES intents(id),through_index INTEGER NOT NULL,
             PRIMARY KEY(source,intent));
         CREATE INDEX source_parent_intent ON source_parents(intent,source);
         CREATE TABLE source_frames(
             source TEXT NOT NULL REFERENCES sources(name) ON DELETE CASCADE,
             intent BLOB NOT NULL, seq INTEGER NOT NULL, assigned BLOB NOT NULL CHECK(length(assigned)=24),
             PRIMARY KEY(source,intent,seq));
         CREATE INDEX source_frame_identity ON source_frames(intent,seq,assigned,source);
         CREATE TABLE source_entries(
             source TEXT NOT NULL REFERENCES sources(name) ON DELETE CASCADE,
             scope BLOB NOT NULL CHECK(length(scope)=12),
             idx INTEGER NOT NULL CHECK(idx>=0), log BLOB NOT NULL CHECK(length(log)=24),
             entry_sha BLOB NOT NULL CHECK(length(entry_sha)=32),
             PRIMARY KEY(source,idx));
         CREATE INDEX source_entry_scope ON source_entries(scope,idx);"
    )?;
    Ok(())
}

pub(super) fn validate(db: &sqlite::QueryConnection) -> anyhow::Result<()> {
    db.prepare(
        "SELECT name,sha256,bytes,scope,first_index,last_index,live,stored FROM sources LIMIT 0",
    )?;
    db.prepare("SELECT source,intent,through_index FROM source_parents LIMIT 0")?;
    db.prepare("SELECT source,intent,seq,assigned FROM source_frames LIMIT 0")?;
    db.prepare("SELECT source,scope,idx,log,entry_sha FROM source_entries LIMIT 0")?;
    Ok(())
}

pub(super) fn log_bytes(log: LogId) -> [u8; 24] {
    let mut bytes = [0; 24];
    bytes[..8].copy_from_slice(&log.leader_id.term.to_le_bytes());
    bytes[8..16].copy_from_slice(&log.leader_id.node_id.to_le_bytes());
    bytes[16..].copy_from_slice(&log.index.to_le_bytes());
    bytes
}

impl Gate {
    /// Register the exact immutable publication BEFORE its first file write.
    /// bind_entries checks the real source command/frame and assigned LogId,
    /// including ambiguous commands and multipart prefixes. It never infers
    /// roots from strings or silently treats unframed refs as an empty set.
    pub(in crate::storage::custody) fn stage_log(
        &mut self,
        source: WalPublication<'_>,
    ) -> anyhow::Result<()> {
        self.require_live_writes()?;
        let WalPublication {
            name,
            sha256,
            bytes,
            entries,
            entry_hashes,
        } = source;
        self.identity()?;
        let scope = self
            .scope
            .ok_or_else(|| anyhow::anyhow!("source has no stream scope"))?;
        anyhow::ensure!(
            !entries.is_empty() && entries.len() <= 4096,
            "source entry budget exceeded"
        );
        anyhow::ensure!(
            entry_hashes.len() == entries.len(),
            "source entry witnesses differ"
        );
        let first = entries[0].log_id.index;
        let last = entries[entries.len() - 1].log_id.index;
        let shard = u32::from_le_bytes(scope[..4].try_into()?);
        let incarnation = u64::from_le_bytes(scope[4..].try_into()?);
        anyhow::ensure!(
            name == format!("shards/{shard}/log/i{incarnation}/{first:020}-{last:020}.json"),
            "source name does not match stream and range"
        );
        anyhow::ensure!(
            entries
                .iter()
                .enumerate()
                .all(|(n, e)| first.checked_add(n as u64) == Some(e.log_id.index)),
            "source WAL range is not contiguous"
        );
        self.bind_entries(entries)?;
        let tx = self
            .db
            .transaction_with_behavior(sqlite::TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT OR IGNORE INTO sources VALUES(?1,?2,?3,?4,?5,?6,0,NULL)",
            params![
                name,
                &sha256,
                i64::try_from(bytes)?,
                &scope,
                i64::try_from(first)?,
                i64::try_from(last)?
            ],
        )?;
        let same: bool = tx.query_row("SELECT sha256=?2 AND bytes=?3 AND scope=?4 AND first_index=?5 AND last_index=?6 FROM sources WHERE name=?1",
            params![name, &sha256, i64::try_from(bytes)?, &scope, i64::try_from(first)?, i64::try_from(last)?], |r|r.get(0))?;
        anyhow::ensure!(same, "conflicting immutable WAL source");
        let mut copy = RootCopy {
            db: &tx,
            source: name,
            intents: std::collections::BTreeMap::new(),
        };
        let floor: Option<i64> = tx
            .query_row(
                "SELECT idx FROM scope_floors WHERE scope=?1",
                params![&scope],
                |r| r.get(0),
            )
            .optional()?;
        for (entry, entry_sha) in entries.iter().zip(entry_hashes) {
            let assigned = log_bytes(entry.log_id);
            let conflict: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM source_entries WHERE scope=?1 AND idx=?2 AND (log!=?3 OR entry_sha!=?4))",
                params![&scope, i64::try_from(entry.log_id.index)?, &assigned,entry_sha],
                |r| r.get(0),
            )?;
            anyhow::ensure!(!conflict, "conflicting committed primary WAL identity");
            tx.execute(
                "INSERT OR IGNORE INTO source_entries VALUES(?1,?2,?3,?4,?5)",
                params![
                    name,
                    &scope,
                    i64::try_from(entry.log_id.index)?,
                    &assigned,
                    entry_sha
                ],
            )?;
            if floor.is_none_or(|floor| {
                i64::try_from(entry.log_id.index).is_ok_and(|index| index > floor)
            }) && let openraft::EntryPayload::Normal(command) = &entry.payload
            {
                copy.walk(command, entry.log_id, 0, &mut 4096)?;
            }
        }
        // Sources own the immutable admitted parent, not another copy of its
        // full closure for every frame/range. The indexed parent FK prevents
        // metadata reaping while any retained source still needs those roots.
        anyhow::ensure!(
            copy.intents.len() <= 65_536,
            "source parent budget exceeded"
        );
        for (id, through) in copy.intents {
            tx.execute("INSERT INTO source_parents VALUES(?1,?2,?3)
                ON CONFLICT(source,intent) DO UPDATE SET through_index=max(through_index,excluded.through_index)",params![name,id.as_bytes(),i64::try_from(through)?])?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Called only after the exact publication's fsync/readback succeeded.
    pub(in crate::storage::custody) fn source_live(
        &self,
        name: &str,
        hash: [u8; 32],
        stored_ms: i64,
    ) -> anyhow::Result<()> {
        self.require_live_writes()?;
        self.identity()?;
        let tx = self.db.unchecked_transaction()?;
        let (scope,first,last):(Vec<u8>,i64,i64)=tx.query_row("SELECT scope,first_index,last_index FROM sources WHERE name=?1 AND sha256=?2 AND scope IS ?3",
            params![name,&hash,self.scope.as_ref().map(|s|s.as_slice())],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?;
        let count = tx.execute(
            "UPDATE sources SET live=1,stored=coalesce(stored,?4) WHERE name=?1 AND sha256=?2 AND scope IS ?3",
            params![name, &hash, self.scope.as_ref().map(|s| s.as_slice()),stored_ms],
        )?;
        anyhow::ensure!(count == 1, "WAL publication identity changed");
        super::coverage::published(&tx, &scope, first, last)?;
        tx.commit()?;
        Ok(())
    }

    /// Completion means every prepared frame was admitted AND is owned by a
    /// verified primary source at its exact LogId. No local append, aged row,
    /// failed retry, or partially shipped multipart command can substitute.
    pub(in crate::storage::custody) fn transfer(&self, id: Uuid, now: i64) -> anyhow::Result<()> {
        self.identity()?;
        let count = self.db.execute(
            "UPDATE intents SET phase=4,touched_at=?2 WHERE id=?1 AND phase=1
             AND store=(SELECT store FROM metadata) AND epoch=(SELECT epoch FROM metadata) AND scope IS ?3
             AND frame_count>0 AND next_frame=frame_count
             AND NOT EXISTS(SELECT 1 FROM frames f WHERE f.intent=intents.id AND
                 (f.assigned IS NULL OR NOT EXISTS(
                    SELECT 1 FROM source_frames sf JOIN sources s ON s.name=sf.source
                    WHERE sf.intent=f.intent AND sf.seq=f.seq AND sf.assigned=f.assigned
                    AND s.scope=intents.scope AND s.live=1)))",
            params![id.as_bytes(),now,self.scope.as_ref().map(|s|s.as_slice())])?;
        anyhow::ensure!(
            count == 1,
            "command does not have complete durable primary custody"
        );
        Ok(())
    }

    /// A bounded actual publication supplied this source's frame identities.
    /// Complete only parents whose EVERY admitted frame has a live exact
    /// primary owner, including frames in earlier multipart-prefix sources.
    pub(in crate::storage::custody) fn complete_source(
        &self,
        name: &str,
        now: i64,
    ) -> anyhow::Result<usize> {
        self.identity()?;
        let live: bool = self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM sources WHERE name=?1 AND live=1 AND scope IS ?2)",
            params![name, self.scope.as_ref().map(|s| s.as_slice())],
            |r| r.get(0),
        )?;
        anyhow::ensure!(live, "completion source is not live in this stream");
        self.db
            .execute(
                "UPDATE intents SET phase=4,touched_at=?2
             WHERE phase=1 AND frame_count>0 AND next_frame=frame_count
             AND store=(SELECT store FROM metadata) AND epoch=(SELECT epoch FROM metadata)
             AND scope IS ?3 AND id IN(SELECT intent FROM source_frames WHERE source=?1)
             AND NOT EXISTS(SELECT 1 FROM frames f WHERE f.intent=intents.id AND
                 (f.assigned IS NULL OR NOT EXISTS(
                    SELECT 1 FROM source_frames sf JOIN sources s ON s.name=sf.source
                    WHERE sf.intent=f.intent AND sf.seq=f.seq AND sf.assigned=f.assigned
                    AND s.scope=intents.scope AND s.live=1)))",
                params![name, now, self.scope.as_ref().map(|s| s.as_slice())],
            )
            .map_err(Into::into)
    }
}

struct RootCopy<'a> {
    db: &'a sqlite::QueryConnection,
    source: &'a str,
    intents: std::collections::BTreeMap<Uuid, u64>,
}
impl RootCopy<'_> {
    fn walk(
        &mut self,
        command: &Command,
        log: LogId,
        depth: usize,
        left: &mut usize,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            depth < 128 && *left > 0,
            "source command traversal budget exceeded"
        );
        *left -= 1;
        match command {
            Command::Batch { commands } | Command::Chain { commands } => {
                for command in commands {
                    self.walk(command, log, depth + 1, left)?;
                }
            }
            Command::Part { id, seq, .. } => {
                let assigned = log_bytes(log);
                self.db.execute(
                    "INSERT OR IGNORE INTO source_frames VALUES(?1,?2,?3,?4)",
                    params![self.source, id.as_bytes(), seq, &assigned],
                )?;
                let same: bool = self.db.query_row(
                "SELECT assigned=?4 FROM source_frames WHERE source=?1 AND intent=?2 AND seq=?3",
                params![self.source, id.as_bytes(), seq, &assigned],
                |r| r.get(0),
            )?;
                anyhow::ensure!(same, "source repeats a frame at another WAL identity");
                self.intents
                    .entry(*id)
                    .and_modify(|index| *index = (*index).max(log.index))
                    .or_insert(log.index);
            }
            _ => {} // bind_entries already required a verified ref-free command.
        }
        Ok(())
    }
}
