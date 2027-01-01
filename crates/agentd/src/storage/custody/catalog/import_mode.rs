//! Only an unregistered migration target may keep a connection open across bulk
//! publication. WAL avoids repeatedly creating/deleting a rollback journal;
//! FULL/fullfsync and every ordinary publication/referent check stay enabled.
//! Successful completion returns to the catalogue's ordinary DELETE mode. A
//! cancelled import can retain a valid WAL, but is never activation authority.
use super::*;

pub(in crate::storage::custody) struct ImportMode {
    connection: sqlite::Connection,
    catalog: Catalog,
}
impl Catalog {
    pub(in crate::storage::custody) async fn import_mode(&self) -> anyhow::Result<ImportMode> {
        self.require_profile(2)?;
        self.require_import_target()?;
        let gate = self.acquire().await?;
        let active: bool = gate.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM streams) OR EXISTS(SELECT 1 FROM intents)",
            [],
            |row| row.get(0),
        )?;
        anyhow::ensure!(
            !active && !super::physical_domain::any_actor(&gate.db)?,
            "bulk import cannot change a registered catalogue journal"
        );
        // Retain the native kernel gate/permit, but close its idle SQLite
        // handle: a second open WAL handle can prevent switching journal mode.
        let Gate {
            db,
            _lock,
            _permit,
            anchors: _anchors,
            owner: _owner,
            frozen: _frozen,
            ..
        } = gate;
        drop(db);
        let connection = sqlite::open_posix_existing(self.directory.join("catalog.db"))?;
        connection.execute_batch("PRAGMA synchronous=FULL; PRAGMA fullfsync=ON; PRAGMA checkpoint_fullfsync=ON; PRAGMA trusted_schema=OFF;")?;
        let mode: String = connection.query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0))?;
        anyhow::ensure!(mode == "wal", "bulk import journal mode was not accepted");
        File::open(&self.directory)?.sync_all()?;
        Ok(ImportMode {
            connection,
            catalog: self.clone(),
        })
    }
}
impl ImportMode {
    pub(in crate::storage::custody) async fn finish(mut self) -> anyhow::Result<()> {
        self.catalog.require_import_target()?;
        let mut gate = self.catalog.acquire().await?;
        // Move the keeper into the ordinary Gate owner, then close its former
        // idle connection. Gate always closes SQLite before releasing the
        // native kernel lock/permit, including every checkpoint/error path.
        std::mem::swap(&mut gate.db, &mut self.connection);
        drop(self.connection);
        let active: bool = gate.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM streams) OR EXISTS(SELECT 1 FROM intents)",
            [],
            |row| row.get(0),
        )?;
        anyhow::ensure!(
            !active && !super::physical_domain::any_actor(&gate.db)?,
            "bulk import target became registered; keep it unpublished"
        );
        let (busy, _, _): (i64, i64, i64) =
            gate.db
                .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
                    Ok((row.get(0)?, row.get(1)?, row.get(2)?))
                })?;
        anyhow::ensure!(
            busy == 0,
            "bulk import checkpoint is busy; keep target unpublished"
        );
        let mode: String = gate
            .db
            .query_row("PRAGMA journal_mode=DELETE", [], |row| row.get(0))?;
        anyhow::ensure!(
            mode == "delete",
            "bulk import did not restore ordinary journal mode"
        );
        File::open(&self.catalog.directory)?.sync_all()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    fn target() -> (tempfile::TempDir, Catalog) {
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let catalog = Catalog::create(&dir.path().join(".custody"))
            .unwrap()
            .scoped(0, 0);
        catalog.initialize_profile(2).unwrap();
        (dir, catalog)
    }
    #[tokio::test]
    async fn unpublished_wal_keeps_full_durability_and_restores_default_after_retry() {
        let (dir, catalog) = target();
        std::fs::write(dir.path().join(".native-preparation-pending"), b"test-only").unwrap();
        let mode = catalog.import_mode().await.unwrap();
        let journal: String = mode
            .connection
            .query_row("PRAGMA journal_mode", [], |r| r.get(0))
            .unwrap();
        assert_eq!(journal, "wal");
        for (pragma, expected) in [
            ("PRAGMA synchronous", 2),
            ("PRAGMA fullfsync", 1),
            ("PRAGMA checkpoint_fullfsync", 1),
        ] {
            let actual: i64 = mode.connection.query_row(pragma, [], |r| r.get(0)).unwrap();
            assert_eq!(actual, expected);
        }
        mode.connection.execute_batch("CREATE TABLE import_fixture(id INTEGER PRIMARY KEY); INSERT INTO import_fixture VALUES(1)").unwrap();
        assert_eq!(
            catalog
                .gate()
                .unwrap()
                .db
                .query_row("SELECT count(*) FROM import_fixture", [], |r| r
                    .get::<_, i64>(0))
                .unwrap(),
            1
        );
        drop(mode); // Cancelled preparation: committed metadata still survives.
        let uri = format!(
            "native-v2+{}",
            url::Url::from_directory_path(dir.path()).unwrap()
        );
        assert!(
            crate::NativePrimary::open(&uri).is_err(),
            "cancelled import never clears pending"
        );
        catalog.import_mode().await.unwrap().finish().await.unwrap();
        let gate = catalog.gate().unwrap();
        assert_eq!(
            gate.db
                .query_row("PRAGMA journal_mode", [], |r| r.get::<_, String>(0))
                .unwrap(),
            "delete"
        );
        assert_eq!(
            gate.db
                .query_row("SELECT count(*) FROM import_fixture", [], |r| r
                    .get::<_, i64>(0))
                .unwrap(),
            1
        );
    }
    #[tokio::test]
    async fn registered_target_refuses_import_mode_without_changing_its_journal() {
        let (_dir, catalog) = target();
        catalog.gate().unwrap().register_stream(&[1]).unwrap();
        assert!(catalog.import_mode().await.is_err());
        assert_eq!(
            catalog
                .gate()
                .unwrap()
                .db
                .query_row("PRAGMA journal_mode", [], |r| r.get::<_, String>(0))
                .unwrap(),
            "delete"
        );
    }
}
