//! Physical lock domains are not logical store identities. Retain the census
//! of every captured domain; a new domain never adopts its predecessor's locks.
use super::*;

pub(super) fn present(db: &sqlite::QueryConnection) -> anyhow::Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='physical_domains')",
        [],
        |r| r.get(0),
    )?)
}

pub(super) fn initialize(gate: &Gate) -> anyhow::Result<()> {
    gate.db.execute_batch(
        "CREATE TABLE physical_domains(id BLOB PRIMARY KEY CHECK(length(id)=16),
            fingerprint BLOB NOT NULL CHECK(length(fingerprint)=32),
            parent BLOB REFERENCES physical_domains(id),
            capture BLOB CHECK(capture IS NULL OR length(capture)=32));
         CREATE TABLE active_physical_domain(singleton INTEGER PRIMARY KEY CHECK(singleton=1),
            domain BLOB NOT NULL REFERENCES physical_domains(id));
         CREATE TABLE physical_actor_slots(domain BLOB NOT NULL REFERENCES physical_domains(id),
            shard INTEGER NOT NULL CHECK(shard>=0),node BLOB NOT NULL CHECK(length(node)=8),
            phase INTEGER NOT NULL CHECK(phase IN(0,1)),
            stamp BLOB CHECK(stamp IS NULL OR length(stamp)=16),PRIMARY KEY(domain,shard,node),
            CHECK((phase=0 AND stamp IS NULL) OR (phase=1 AND stamp IS NOT NULL)));",
    )?;
    let id = Uuid::new_v4();
    gate.db.execute(
        "INSERT INTO physical_domains VALUES(?1,?2,NULL,NULL)",
        params![id.as_bytes(), &gate.anchors.fingerprint()],
    )?;
    gate.db.execute(
        "INSERT INTO active_physical_domain VALUES(1,?1)",
        params![id.as_bytes()],
    )?;
    Ok(())
}

pub(super) fn current(gate: &Gate) -> anyhow::Result<Option<Vec<u8>>> {
    if !present(&gate.db)? {
        return Ok(None);
    }
    let (id, fingerprint): (Vec<u8>, Vec<u8>) = gate.db.query_row(
        "SELECT p.id,p.fingerprint FROM physical_domains p JOIN active_physical_domain a ON a.domain=p.id WHERE a.singleton=1",
        [], |r| Ok((r.get(0)?,r.get(1)?)),
    )?;
    anyhow::ensure!(
        id.len() == 16 && fingerprint.as_slice() == gate.anchors.fingerprint(),
        "native physical domain differs; explicit captured recovery required"
    );
    Ok(Some(id))
}

pub(super) fn any_actor(db: &sqlite::QueryConnection) -> anyhow::Result<bool> {
    let old: bool = db.query_row("SELECT EXISTS(SELECT 1 FROM actor_slots)", [], |r| r.get(0))?;
    Ok(old
        || (present(db)?
            && db.query_row(
                "SELECT EXISTS(SELECT 1 FROM physical_actor_slots)",
                [],
                |r| r.get(0),
            )?))
}

impl Gate {
    pub(super) fn actor_storage(
        &self,
        parameter: usize,
    ) -> anyhow::Result<(&'static str, String, Option<Vec<u8>>)> {
        let domain = current(self)?;
        Ok(if domain.is_some() {
            (
                "physical_actor_slots",
                format!("domain=?{parameter}"),
                domain,
            )
        } else {
            ("actor_slots", format!("?{parameter} IS NULL"), None)
        })
    }
}

// Qualification adapter only. The production cold-recovery entry point still
// needs the owned host/registry handoff and resumable publication of this domain.
// Retain the entire captured catalogue, including ambiguous intent roots and
// every predecessor census. Never clear rows to make copied locks look idle.
#[cfg(test)]
impl Catalog {
    pub(in crate::storage::custody) fn cold_inventory_for_test(
        &self,
    ) -> anyhow::Result<(i64, i64, i64)> {
        let gate = self.gate()?;
        Ok(gate.db.query_row("SELECT (SELECT count(*) FROM physical_domains),(SELECT count(*) FROM physical_actor_slots),(SELECT count(*) FROM intents WHERE phase IN(1,2))", [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?)
    }
}
impl Catalog {
    pub(in crate::storage::custody) fn captured_domain(
        mut self,
        capture: [u8; 32],
    ) -> anyhow::Result<Self> {
        self.binding = None;
        let mut gate = self.lock(false)?;
        let version: i64 = gate
            .db
            .query_row("SELECT version FROM profile_contract", [], |r| r.get(0))?;
        anyhow::ensure!(
            version == 2,
            "cold-domain staging requires captured native-v2"
        );
        let parent: Vec<u8> = gate.db.query_row(
            "SELECT domain FROM active_physical_domain WHERE singleton=1",
            [],
            |r| r.get(0),
        )?;
        anyhow::ensure!(parent.len() == 16, "captured physical domain is malformed");
        let fingerprint = gate.anchors.fingerprint();
        let stamp = actor_slots::stamp(&File::open(
            self.directory.join(super::super::backup_guard::NAME),
        )?)?;
        let id = Uuid::new_v4();
        let tx = gate
            .db
            .transaction_with_behavior(sqlite::TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT INTO physical_domains VALUES(?1,?2,?3,?4)",
            params![id.as_bytes(), &fingerprint, &parent, &capture],
        )?;
        anyhow::ensure!(
            tx.execute(
                "UPDATE active_physical_domain SET domain=?1 WHERE singleton=1 AND domain=?2",
                params![id.as_bytes(), &parent]
            )? == 1,
            "captured physical domain changed"
        );
        anyhow::ensure!(
            tx.execute(
                "UPDATE backup_contract SET stamp=?1 WHERE version=1",
                params![&stamp]
            )? == 1,
            "captured backup contract absent"
        );
        tx.commit()?;
        self.binding = Some(gate.identity()?);
        drop(gate);
        self.gate()?.identity()?;
        Ok(self)
    }
}

#[cfg(test)]
mod tests;
