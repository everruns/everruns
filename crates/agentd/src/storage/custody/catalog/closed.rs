//! Durable all-owner generation boundaries. A closed scope is not an inferred
//! failed command: its restore points/WAL stay owned through the full window.
use super::*;

pub(super) fn schema(db: &sqlite::QueryConnection) -> anyhow::Result<()> {
    db.execute_batch("CREATE TABLE closed_scopes(
        scope BLOB PRIMARY KEY CHECK(length(scope)=12),shard INTEGER NOT NULL CHECK(shard>=0),
        successor BLOB NOT NULL CHECK(length(successor)=12),owner BLOB NOT NULL UNIQUE CHECK(length(owner)=16),
        tip BLOB NOT NULL CHECK(length(tip)=24),base TEXT NOT NULL CHECK(length(base)<=1024),
        sha BLOB NOT NULL CHECK(length(sha)=32),bytes INTEGER NOT NULL CHECK(bytes>=0),
        closed_ms INTEGER NOT NULL,expired INTEGER NOT NULL DEFAULT 0 CHECK(expired IN(0,1)),
        cleaned INTEGER NOT NULL DEFAULT 0 CHECK(cleaned IN(0,1)),
        excluded_partial INTEGER CHECK(excluded_partial IS NULL OR excluded_partial>=0));
        CREATE UNIQUE INDEX closed_successor ON closed_scopes(successor);
        CREATE INDEX closed_shard_time ON closed_scopes(shard,cleaned,closed_ms,scope);
        CREATE INDEX intent_prepared_time ON intents(phase,prepared_at,id);
        CREATE INDEX intent_scope_id ON intents(scope,id);
        CREATE INDEX base_shard_phase ON bases(substr(scope,1,4),live,name);
        CREATE INDEX source_scope_stored ON sources(scope,live,stored);
        CREATE INDEX base_scope_stored ON bases(scope,live,stored);")?;
    Ok(())
}
pub(super) fn validate(db: &sqlite::QueryConnection) -> anyhow::Result<()> {
    db.prepare("SELECT scope,shard,successor,owner,tip,base,sha,bytes,closed_ms,expired,cleaned,excluded_partial FROM closed_scopes LIMIT 0")?;
    Ok(())
}

/// An older prefix is authorized by the durable, all-owner transition ledger,
/// not by finding an object with an older incarnation number. Every successor
/// must reach the captured active branch and remain inside retained history.
pub(in crate::storage::custody) fn captured_witness(
    db: &sqlite::QueryConnection,
    mut scope: [u8; 12],
    active: [u8; 12],
) -> anyhow::Result<crate::types::LogId> {
    let mut selected = None;
    for _ in 0..1024 {
        anyhow::ensure!(
            scope[..4] == active[..4],
            "captured history crossed its shard"
        );
        if scope == active {
            return selected.ok_or_else(|| anyhow::anyhow!("closed history source is active"));
        }
        let row: Option<(Vec<u8>, Vec<u8>, bool)> = db
            .query_row(
                "SELECT successor,tip,expired FROM closed_scopes WHERE scope=?1",
                params![&scope],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let (successor, tip, expired) =
            row.ok_or_else(|| anyhow::anyhow!("captured history has no closed lineage"))?;
        let next: [u8; 12] = successor
            .try_into()
            .map_err(|_| anyhow::anyhow!("captured history successor malformed"))?;
        let old = u64::from_le_bytes(scope[4..].try_into()?);
        let new = u64::from_le_bytes(next[4..].try_into()?);
        anyhow::ensure!(
            !expired
                && next[..4] == scope[..4]
                && new > old
                && new <= u64::from_le_bytes(active[4..].try_into()?),
            "captured history is expired or not an ancestor"
        );
        let log = super::fences::decode(&tip)?;
        selected.get_or_insert(log);
        scope = next;
    }
    anyhow::bail!("captured history lineage exceeds recovery bound")
}
