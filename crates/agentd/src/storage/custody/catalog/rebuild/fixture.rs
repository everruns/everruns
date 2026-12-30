//! Metadata-only publication crash cut. Physical publish/readback has its
//! own real-store fixtures; this deliberately supplies no selectable body.
use super::*;
impl PreparedRebuild {
    pub(in crate::storage::custody) fn unlinked_attempt_for_test(&self) -> anyhow::Result<String> {
        let ready = super::super::super::relative(&self.raw, &self.copy.key)?;
        let (stem, _) = ready
            .rsplit_once("_zstd1_")
            .ok_or_else(|| anyhow::anyhow!("test source name"))?;
        let name = format!("{stem}_zstd1_{}.snap", "0".repeat(64));
        anyhow::ensure!(name != ready, "test identity collision");
        let gate = self.target.gate()?;
        gate.db.execute("INSERT INTO bases SELECT ?1,sha256,bytes,scope,idx,log,clock,NULL,0 FROM bases WHERE name=?2",params![&name,&ready])?;
        gate.db.execute(
            "INSERT INTO base_refs SELECT ?1,object FROM base_refs WHERE source=?2",
            params![&name, &ready],
        )?;
        Ok(name)
    }
}
impl Catalog {
    pub(in crate::storage::custody) fn unrelated_pending_for_test(
        &self,
        store: &Store,
        copy: &SnapshotCopy,
    ) -> anyhow::Result<String> {
        let ready = super::super::super::relative(store, &copy.key)?;
        let name = crate::restore_points::snapshot_name(
            0,
            &format!("{}-zstd1-{}", Uuid::new_v4(), "1".repeat(64)),
            copy.inc,
            copy.index,
            copy.clock_ms,
        );
        let gate = self.gate()?;
        gate.db.execute("INSERT INTO bases SELECT ?1,sha256,bytes,scope,idx,log,clock,NULL,0 FROM bases WHERE name=?2",params![&name,&ready])?;
        gate.db.execute(
            "INSERT INTO base_refs SELECT ?1,object FROM base_refs WHERE source=?2",
            params![&name, &ready],
        )?;
        Ok(name)
    }
    pub(in crate::storage::custody) fn has_base_for_test(
        &self,
        name: &str,
    ) -> anyhow::Result<bool> {
        Ok(self.gate()?.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM bases WHERE name=?1)",
            params![name],
            |r| r.get(0),
        )?)
    }
}
