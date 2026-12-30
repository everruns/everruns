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
