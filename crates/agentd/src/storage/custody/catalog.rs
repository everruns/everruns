//! Durable per-intent transitions. Preparing metadata is not admission; only
//! dispatching roots protect data. A failed retry cannot erase prior uncertainty.
use std::fs::{File, OpenOptions};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use everruns::sqlite::{self, OptionalExtension, params};
use uuid::Uuid;

#[derive(Clone)]
pub(super) struct Catalog {
    directory: PathBuf,
}

/// Process-shared gate, retained across durable queued registration and the
/// actual local Raft enqueue. Never unlink or replace the gate inode.
pub(super) struct Gate {
    _lock: File,
    db: sqlite::Connection,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i64)]
pub(super) enum Phase {
    Prepared = 0,
    Queued = 1,
    Fencing = 2,
    Aborted = 3,
    Complete = 4,
}

pub(super) struct Intent {
    pub id: Uuid,
    pub source: [u8; 32],
}

impl Catalog {
    /// Called only by explicit generation preparation, never default Store::open.
    pub(super) fn create(directory: &Path) -> anyhow::Result<Self> {
        // A partially prepared generation must not be mistaken for an active
        // one. Never repair or replace an existing directory during opening.
        std::fs::DirBuilder::new().mode(0o700).create(directory)?;
        let catalog = Self {
            directory: directory.to_owned(),
        };
        for name in ["gate", "catalog.db"] {
            OpenOptions::new()
                .create_new(true)
                .read(true)
                .write(true)
                .mode(0o600)
                .open(directory.join(name))?
                .sync_all()?;
        }
        let gate = catalog.lock(false)?;
        gate.db.execute_batch(
            "PRAGMA foreign_keys=ON;
             PRAGMA synchronous=FULL;
             PRAGMA fullfsync=ON;
             PRAGMA checkpoint_fullfsync=ON;
             PRAGMA trusted_schema=OFF;
             BEGIN IMMEDIATE;
             CREATE TABLE IF NOT EXISTS metadata(version INTEGER NOT NULL CHECK(version=1));
             INSERT INTO metadata(version) SELECT 1 WHERE NOT EXISTS(SELECT 1 FROM metadata);
             CREATE TABLE IF NOT EXISTS intents(
                 id BLOB PRIMARY KEY CHECK(length(id)=16),
                 source BLOB NOT NULL CHECK(length(source)=32),
                 phase INTEGER NOT NULL CHECK(phase BETWEEN 0 AND 4),
                 prepared_at INTEGER NOT NULL,
                 touched_at INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS dependencies(
                 intent BLOB NOT NULL REFERENCES intents(id) ON DELETE CASCADE,
                 object TEXT NOT NULL,
                 PRIMARY KEY(intent,object));
             CREATE INDEX IF NOT EXISTS dependency_object ON dependencies(object,intent);
             COMMIT;",
        )?;
        File::open(directory)?.sync_all()?;
        File::open(
            directory
                .parent()
                .ok_or_else(|| anyhow::anyhow!("custody parent absent"))?,
        )?
        .sync_all()?;
        Ok(catalog)
    }

    pub(super) fn open(directory: &Path) -> anyhow::Result<Self> {
        let catalog = Self {
            directory: directory.to_owned(),
        };
        drop(catalog.gate()?);
        Ok(catalog)
    }

    pub(super) fn gate(&self) -> anyhow::Result<Gate> {
        self.lock(true)
    }

    fn lock(&self, validate: bool) -> anyhow::Result<Gate> {
        anyhow::ensure!(
            std::fs::symlink_metadata(&self.directory)?.is_dir(),
            "custody directory invalid"
        );
        for name in ["gate", "catalog.db"] {
            anyhow::ensure!(
                std::fs::symlink_metadata(self.directory.join(name))?.is_file(),
                "custody metadata invalid"
            );
        }
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .open(self.directory.join("gate"))?;
        lock.lock()?;
        // No CREATE flag: losing metadata can never reset queued uncertainty.
        let db = sqlite::open_posix_existing(self.directory.join("catalog.db"))?;
        db.execute_batch("PRAGMA foreign_keys=ON; PRAGMA synchronous=FULL; PRAGMA fullfsync=ON; PRAGMA trusted_schema=OFF;")?;
        if validate {
            let version: (i64, i64) =
                db.query_row("SELECT count(*),min(version) FROM metadata", [], |row| {
                    Ok((row.get(0)?, row.get(1)?))
                })?;
            anyhow::ensure!(version == (1, 1), "unsupported custody metadata");
            // Validate the state tables, not merely the version marker.
            db.prepare("SELECT i.id,i.source,i.phase,i.prepared_at,i.touched_at,d.object FROM intents i LEFT JOIN dependencies d ON d.intent=i.id LIMIT 0")?;
        }
        Ok(Gate { _lock: lock, db })
    }
}

impl Gate {
    pub(super) fn prepare(
        &mut self,
        source: [u8; 32],
        references: impl IntoIterator<Item = String>,
        now_ms: i64,
        max_references: usize,
    ) -> anyhow::Result<Intent> {
        self.prepare_with(source, now_ms, max_references, |visit| {
            for object in references {
                visit(object)?;
            }
            Ok(())
        })
    }

    /// Consume a bounded private manifest without building a second complete
    /// vector. Failure rolls back the entire preparation, including its refs.
    pub(super) fn prepare_with(
        &mut self,
        source: [u8; 32],
        now_ms: i64,
        max_references: usize,
        enumerate: impl FnOnce(&mut dyn FnMut(String) -> anyhow::Result<()>) -> anyhow::Result<()>,
    ) -> anyhow::Result<Intent> {
        let intent = Intent {
            id: Uuid::new_v4(),
            source,
        };
        let tx = self
            .db
            .transaction_with_behavior(sqlite::TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT INTO intents VALUES(?1,?2,0,?3,?3)",
            params![intent.id.as_bytes(), &source, now_ms],
        )?;
        let mut count = 0;
        enumerate(&mut |object| {
            anyhow::ensure!(
                count < max_references && object.len() <= 1024,
                "custody reference budget exceeded"
            );
            count += 1;
            anyhow::ensure!(
                !object.is_empty() && object_store::path::Path::parse(&object)?.as_ref() == object,
                "custody object key is not canonical"
            );
            tx.execute(
                "INSERT OR IGNORE INTO dependencies VALUES(?1,?2)",
                params![intent.id.as_bytes(), object],
            )?;
            Ok(())
        })?;
        tx.commit()?;
        Ok(intent)
    }

    /// This commit precedes client_write_ff while the same Gate remains held.
    /// Validate all referents under this gate before calling it. A caller must
    /// never send after failing this transition or automatically retry Queued.
    pub(super) fn queued(&mut self, intent: &Intent, now_ms: i64) -> anyhow::Result<()> {
        let changed = self.db.execute(
            "UPDATE intents SET phase=1,touched_at=?3 WHERE id=?1 AND source=?2 AND phase=0",
            params![intent.id.as_bytes(), &intent.source, now_ms],
        )?;
        anyhow::ensure!(changed == 1, "custody intent cannot be dispatched");
        Ok(())
    }

    /// Reject later parts/dispatches before enqueueing the ordered Raft barrier.
    /// Data remains protected while that barrier or primary shipment is unknown.
    pub(super) fn fencing(&mut self, id: Uuid, now_ms: i64) -> anyhow::Result<()> {
        let changed = self.db.execute(
            "UPDATE intents SET phase=2,touched_at=?2 WHERE id=?1 AND phase=1",
            params![id.as_bytes(), now_ms],
        )?;
        anyhow::ensure!(changed == 1, "custody intent cannot be fenced");
        Ok(())
    }

    pub(super) fn phase(&self, id: Uuid) -> anyhow::Result<Option<Phase>> {
        self.db
            .query_row(
                "SELECT phase FROM intents WHERE id=?1",
                params![id.as_bytes()],
                |row| {
                    let phase: i64 = row.get(0)?;
                    match phase {
                        0 => Ok(Phase::Prepared),
                        1 => Ok(Phase::Queued),
                        2 => Ok(Phase::Fencing),
                        3 => Ok(Phase::Aborted),
                        4 => Ok(Phase::Complete),
                        _ => Err(sqlite::Error::InvalidQuery),
                    }
                },
            )
            .optional()
            .map_err(Into::into)
    }

    /// Exact object protection, not a global pin. Prepared metadata cannot send
    /// without revalidating referents; completed roots transfer to selected WAL.
    pub(super) fn protected(&self, object: &str) -> anyhow::Result<bool> {
        self.db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM dependencies d JOIN intents i ON i.id=d.intent
             WHERE d.object=?1 AND i.phase IN (1,2))",
                params![object],
                |row| row.get(0),
            )
            .map_err(Into::into)
    }

    /// Safe orphan metadata reclamation: Prepared never admitted anything.
    /// If the row disappears before dispatch, queued() refuses that attempt.
    pub(super) fn expire_prepared(
        &mut self,
        before_ms: i64,
        count: usize,
    ) -> anyhow::Result<usize> {
        let count = i64::try_from(count)?;
        self.db.execute(
            "DELETE FROM intents WHERE id IN (SELECT id FROM intents WHERE phase=0 AND prepared_at<?1 ORDER BY prepared_at,id LIMIT ?2)",
            params![before_ms, count],
        ).map_err(Into::into)
    }
}

#[cfg(test)]
mod tests;
