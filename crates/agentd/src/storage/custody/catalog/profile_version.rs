//! Writer coordination version, independent of the Raft/data protocol.
//! V2 requires backup/collector exclusion; old binaries must not be given a
//! v1/raw URI for a v2 namespace. This remains cooperative fencing, not an ACL.
use super::*;
impl Catalog {
    /// Close SQLite before moving an unpublished directory, but retain its
    /// admission gate through the rename. A held backup or actor forbids this.
    pub(in crate::storage::custody) fn unstarted_preservation_gate(&self) -> anyhow::Result<File> {
        let gate = self.gate()?;
        let active: bool = gate.db.query_row("SELECT EXISTS(SELECT 1 FROM streams) OR EXISTS(SELECT 1 FROM actor_slots) OR EXISTS(SELECT 1 FROM intents)", [], |r| r.get(0))?;
        anyhow::ensure!(
            !active && !super::physical_domain::any_actor(&gate.db)?,
            "preservation requires a never-registered native preparation"
        );
        for name in ["actors", "dispatch"] {
            anyhow::ensure!(
                std::fs::read_dir(self.directory.join(name))?
                    .next()
                    .is_none(),
                "unregistered physical owner files require inspection"
            );
        }
        let Gate { db, _lock, .. } = gate;
        drop(db);
        Ok(_lock)
    }
    pub(in crate::storage::custody) fn require_import_target(&self) -> anyhow::Result<()> {
        let gate = self.gate()?;
        let active: bool = gate.db.query_row("SELECT EXISTS(SELECT 1 FROM streams) OR EXISTS(SELECT 1 FROM actor_slots) OR EXISTS(SELECT 1 FROM intents)",[],|r|r.get(0))?;
        anyhow::ensure!(
            !active && !super::physical_domain::any_actor(&gate.db)?,
            "metadata import needs an unregistered unpublished target"
        );
        Ok(())
    }
    pub(in crate::storage::custody) fn require_profile(&self, version: u8) -> anyhow::Result<()> {
        let gate = self.gate()?;
        let exists:bool=gate.db.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='profile_contract')",[],|r|r.get(0))?;
        let actual: i64 = if exists {
            gate.db
                .query_row("SELECT version FROM profile_contract", [], |r| r.get(0))?
        } else {
            1
        };
        anyhow::ensure!(
            i64::from(version) == actual,
            "native URI writer version differs from namespace contract"
        );
        if version == 2 {
            anyhow::ensure!(
                super::physical_domain::current(&gate)?.is_some(),
                "native-v2 physical domain contract missing"
            );
            let expected = gate.backup_stamp()?.ok_or_else(|| {
                anyhow::anyhow!("native-v2 requires qualified backup/collector contract")
            })?;
            let file = OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                .open(self.directory.join(super::super::backup_guard::NAME))?;
            anyhow::ensure!(
                actor_slots::stamp(&file)? == expected,
                "native-v2 backup lease replaced"
            );
            let mut marker = OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                .open(
                    self.directory
                        .parent()
                        .ok_or_else(|| anyhow::anyhow!("native root absent"))?
                        .join(".native-store-id"),
                )?;
            use std::io::Read;
            let mut actual = [0; 16];
            anyhow::ensure!(
                marker.metadata()?.len() == 16,
                "native store marker length differs"
            );
            marker.read_exact(&mut actual)?;
            anyhow::ensure!(actual == gate.identity()?.0, "native store marker differs");
        }
        Ok(())
    }
    pub(in crate::storage::custody) fn initialize_profile(
        &self,
        version: u8,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            matches!(version, 1 | 2),
            "unsupported native writer version"
        );
        let gate = self.gate()?;
        let used:bool=gate.db.query_row("SELECT EXISTS(SELECT 1 FROM actor_slots) OR EXISTS(SELECT 1 FROM streams) OR EXISTS(SELECT 1 FROM intents) OR EXISTS(SELECT 1 FROM sources) OR EXISTS(SELECT 1 FROM bases)",[],|r|r.get(0))?;
        anyhow::ensure!(
            !used && !super::physical_domain::any_actor(&gate.db)?,
            "cannot change writer version of an existing native namespace"
        );
        gate.db.execute_batch(
            "CREATE TABLE profile_contract(version INTEGER NOT NULL CHECK(version IN(1,2)));",
        )?;
        gate.db.execute(
            "INSERT INTO profile_contract VALUES(?1)",
            params![i64::from(version)],
        )?;
        if version == 2 {
            super::physical_domain::initialize(&gate)?;
            // Only v2 writers participate. Native-v1 collection remains the
            // pre-existing contract, including older copied catalogues.
            let file = File::open(self.directory.join(super::super::backup_guard::NAME))?;
            let stamp = actor_slots::stamp(&file)?;
            let root = self
                .directory
                .parent()
                .ok_or_else(|| anyhow::anyhow!("native root absent"))?;
            let mut marker = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(root.join(".native-store-id"))?;
            use std::io::Write;
            marker.write_all(&gate.identity()?.0)?;
            marker.sync_all()?;
            File::open(root)?.sync_all()?;
            gate.db
                .execute("INSERT INTO backup_contract VALUES(1,?1)", params![&stamp])?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod preservation_tests {
    use super::*;

    #[test]
    fn unstarted_gate_refuses_every_durable_admission_census_including_ambiguity() {
        for sql in [
            "INSERT INTO streams VALUES(0,0,'[1]',0,NULL,NULL)",
            "INSERT INTO actor_slots VALUES(0,zeroblob(8),0,NULL)",
            "INSERT INTO physical_actor_slots SELECT domain,0,zeroblob(8),0,NULL FROM active_physical_domain",
            "INSERT INTO intents(id,source,phase,prepared_at,touched_at,store,epoch,scope) SELECT zeroblob(16),zeroblob(32),0,0,0,store,epoch,zeroblob(12) FROM metadata",
            "INSERT INTO intents(id,source,phase,prepared_at,touched_at,store,epoch,scope) SELECT zeroblob(16),zeroblob(32),1,0,0,store,epoch,zeroblob(12) FROM metadata",
        ] {
            let root = tempfile::tempdir().unwrap();
            let catalog = Catalog::create(&root.path().join(".custody")).unwrap();
            catalog.initialize_profile(2).unwrap();
            drop(catalog.unstarted_preservation_gate().unwrap());
            catalog.gate().unwrap().db.execute_batch(sql).unwrap();
            assert!(
                catalog.unstarted_preservation_gate().is_err(),
                "an admission record can never be treated as an empty preparation"
            );
        }
    }
}
