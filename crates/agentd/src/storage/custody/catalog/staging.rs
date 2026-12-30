//! Durable authority for the last unlink of an unselected archive directory.
use super::*;

pub(super) fn schema(db: &sqlite::QueryConnection) -> anyhow::Result<()> {
    db.execute_batch(
        "CREATE TABLE archive_retirements(name TEXT PRIMARY KEY,
        identity BLOB NOT NULL CHECK(length(identity)=16));",
    )?;
    Ok(())
}
pub(super) fn validate(db: &sqlite::QueryConnection) -> anyhow::Result<()> {
    db.prepare("SELECT name,identity FROM archive_retirements LIMIT 0")?;
    Ok(())
}

impl Gate {
    pub(in crate::storage::custody) fn remember_archive_retirement(
        &self,
        name: &str,
        identity: [u8; 16],
    ) -> anyhow::Result<bool> {
        self.identity()?;
        anyhow::ensure!(
            super::super::staging::valid_name(name),
            "invalid archive retirement name"
        );
        self.db.execute(
            "INSERT OR IGNORE INTO archive_retirements VALUES(?1,?2)",
            params![name, &identity],
        )?;
        self.db
            .query_row(
                "SELECT identity=?2 FROM archive_retirements WHERE name=?1",
                params![name, &identity],
                |r| r.get(0),
            )
            .map_err(Into::into)
    }

    pub(in crate::storage::custody) fn archive_retirements(
        &self,
        after: Option<&str>,
        budget: usize,
    ) -> anyhow::Result<Vec<(String, [u8; 16])>> {
        self.identity()?;
        anyhow::ensure!(
            (1..=128).contains(&budget),
            "archive retirement query exceeds bound"
        );
        let mut query=self.db.prepare("SELECT name,identity FROM archive_retirements WHERE ?1 IS NULL OR name>?1 ORDER BY name LIMIT ?2")?;
        let rows = query
            .query_map(params![after, i64::try_from(budget)?], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        rows.into_iter()
            .map(|(name, bytes)| {
                Ok((
                    name,
                    bytes
                        .try_into()
                        .map_err(|_| anyhow::anyhow!("invalid archive retirement identity"))?,
                ))
            })
            .collect()
    }

    pub(in crate::storage::custody) fn forget_archive_retirement(
        &self,
        name: &str,
        identity: [u8; 16],
    ) -> anyhow::Result<()> {
        self.identity()?;
        let changed = self.db.execute(
            "DELETE FROM archive_retirements WHERE name=?1 AND identity=?2",
            params![name, &identity],
        )?;
        anyhow::ensure!(changed == 1, "archive retirement identity changed");
        Ok(())
    }
}
