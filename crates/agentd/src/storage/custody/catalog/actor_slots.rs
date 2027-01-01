//! Stable actor-slot census. Listing an unlocked copied file is not proof
//! that its predecessor inode has no live owner. Reserve before file creation;
//! publish its native identity before returning the first CustodyOwner.
use super::*;
use std::collections::BTreeMap;
use std::os::unix::fs::MetadataExt;

pub(super) const MAX_SLOTS: usize = 4096;
pub(super) fn schema(db: &sqlite::QueryConnection) -> anyhow::Result<()> {
    db.execute_batch(
        "CREATE TABLE actor_slots(shard INTEGER NOT NULL CHECK(shard>=0),
        node BLOB NOT NULL CHECK(length(node)=8),phase INTEGER NOT NULL CHECK(phase IN(0,1)),
        stamp BLOB CHECK(stamp IS NULL OR length(stamp)=16),PRIMARY KEY(shard,node),
        CHECK((phase=0 AND stamp IS NULL) OR (phase=1 AND stamp IS NOT NULL)));",
    )?;
    Ok(())
}
pub(super) fn validate(db: &sqlite::QueryConnection) -> anyhow::Result<()> {
    db.prepare("SELECT shard,node,phase,stamp FROM actor_slots LIMIT 0")?;
    if super::physical_domain::present(db)? {
        db.prepare("SELECT domain,shard,node,phase,stamp FROM physical_actor_slots LIMIT 0")?;
    }
    Ok(())
}
pub(super) fn stamp(file: &File) -> std::io::Result<[u8; 16]> {
    let meta = file.metadata()?;
    let mut value = [0; 16];
    value[..8].copy_from_slice(&meta.dev().to_le_bytes());
    value[8..].copy_from_slice(&meta.ino().to_le_bytes());
    Ok(value)
}
impl Gate {
    pub(super) fn actor_slot_is_new(&self, node: u64) -> anyhow::Result<bool> {
        let (_, _, scope) = self.frame_identity()?;
        let shard = u32::from_le_bytes(scope[..4].try_into()?);
        let (table, filter, domain) = self.actor_storage(3)?;
        Ok(self.db.query_row(
            &format!("SELECT NOT EXISTS(SELECT 1 FROM {table} WHERE shard=?1 AND node=?2 AND phase=1 AND {filter})"),
            params![shard, &node.to_le_bytes(), domain],
            |row| row.get(0),
        )?)
    }
    pub(super) fn actor_file(&self, node: u64, path: &Path) -> anyhow::Result<File> {
        let (_, _, scope) = self.frame_identity()?;
        let shard = u32::from_le_bytes(scope[..4].try_into()?);
        let (table, filter, domain) = self.actor_storage(3)?;
        let row: Option<(i64, Option<Vec<u8>>)> = self
            .db
            .query_row(
                &format!("SELECT phase,stamp FROM {table} WHERE shard=?1 AND node=?2 AND {filter}"),
                params![shard, &node.to_le_bytes(), domain],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let named = match std::fs::symlink_metadata(path) {
            Ok(meta) => Some(meta),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(e.into()),
        };
        let (phase, expected) = match row {
            None => {
                anyhow::ensure!(
                    named.is_none(),
                    "unregistered native actor file; no implicit adoption"
                );
                let insert = if domain.is_some() {
                    "INSERT INTO physical_actor_slots(domain,shard,node,phase,stamp) VALUES(?3,?1,?2,0,NULL)"
                } else {
                    "INSERT INTO actor_slots SELECT ?1,?2,0,NULL WHERE ?3 IS NULL"
                };
                self.db
                    .execute(insert, params![shard, &node.to_le_bytes(), domain])?;
                (0, None)
            }
            Some(row) => row,
        };
        anyhow::ensure!(
            phase == 0 || phase == 1,
            "unsupported native actor reservation"
        );
        anyhow::ensure!(
            phase == 0 || named.is_some(),
            "recorded native actor file missing; no implicit repair"
        );
        if let Some(meta) = &named {
            anyhow::ensure!(
                meta.is_file()
                    && meta.mode() & 0o077 == 0
                    && meta.len() <= CustodyToken::MAX_BYTES as u64,
                "unqualified native actor slot"
            );
            if phase == 0 {
                anyhow::ensure!(
                    meta.len() == 0,
                    "unreturned native actor reservation has unexpected body"
                );
            }
        }
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(named.is_none())
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
            .open(path)?;
        let meta = file.metadata()?;
        let parent = File::open(self.directory.join("actors"))?;
        anyhow::ensure!(
            meta.is_file()
                && meta.dev() == parent.metadata()?.dev()
                && meta.mode() & 0o077 == 0
                && meta.len() <= CustodyToken::MAX_BYTES as u64,
            "unqualified native actor domain"
        );
        match file.try_lock() {
            Ok(()) => {}
            Err(std::fs::TryLockError::WouldBlock) => {
                anyhow::bail!("native actor slot has a live owner")
            }
            Err(std::fs::TryLockError::Error(error)) => return Err(error.into()),
        }
        let actual = stamp(&file)?;
        if phase == 1 {
            anyhow::ensure!(
                expected.as_deref() == Some(actual.as_slice()),
                "recorded native actor inode replaced; no implicit rebind"
            );
        } else {
            file.sync_all()?;
            parent.sync_all()?;
            let (_, filter, _) = self.actor_storage(4)?;
            anyhow::ensure!(self.db.execute(&format!("UPDATE {table} SET phase=1,stamp=?3 WHERE shard=?1 AND node=?2 AND phase=0 AND {filter}"),
                params![shard,&node.to_le_bytes(),&actual,domain])?==1,"native actor reservation changed");
        }
        let named = std::fs::symlink_metadata(path)?;
        anyhow::ensure!(
            named.is_file() && (named.dev(), named.ino()) == (meta.dev(), meta.ino()),
            "native actor file replaced during claim"
        );
        Ok(file)
    }

    pub(super) fn actor_inventory(
        &self,
        shard: u32,
    ) -> anyhow::Result<BTreeMap<u64, Option<[u8; 16]>>> {
        self.identity()?;
        let (table, filter, domain) = self.actor_storage(3)?;
        let mut query = self.db.prepare(&format!(
            "SELECT node,stamp FROM {table} WHERE shard=?1 AND {filter} ORDER BY node LIMIT ?2"
        ))?;
        let mut rows = query.query(params![shard, i64::try_from(MAX_SLOTS + 1)?, domain])?;
        let mut slots = BTreeMap::new();
        while let Some(row) = rows.next()? {
            anyhow::ensure!(
                slots.len() < MAX_SLOTS,
                "native actor census exceeds recovery bound"
            );
            let node: Vec<u8> = row.get(0)?;
            let node = u64::from_le_bytes(
                node.try_into()
                    .map_err(|_| anyhow::anyhow!("invalid native actor census node"))?,
            );
            anyhow::ensure!(node > 0, "invalid native actor census identity");
            let bytes: Option<Vec<u8>> = row.get(1)?;
            let expected = bytes
                .map(|bytes| {
                    bytes
                        .try_into()
                        .map_err(|_| anyhow::anyhow!("invalid native actor stamp"))
                })
                .transpose()?;
            slots.insert(node, expected);
        }
        Ok(slots)
    }
}

#[cfg(test)]
mod tests;
