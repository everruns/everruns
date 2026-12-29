//! The real guarded local WAL writer. Reuses the ordinary sealed WAL wire
//! format; it does not enable a new snapshot codec or archive cadence.
use super::{catalog::Catalog, command::Limited, objects::LocalObjects};
use crate::{store::Store, types::Entry};
use sha2::{Digest, Sha256};

pub(super) async fn log(
    catalog: &Catalog,
    store: &Store,
    shard: u32,
    incarnation: u64,
    entries: Vec<Entry>,
) -> anyhow::Result<()> {
    let gate = catalog.acquire().await?;
    let store = store.clone();
    tokio::task::spawn_blocking(move || {
        let mut gate = gate;
        gate.verify_scope(shard, incarnation)?;
        anyhow::ensure!(
            !entries.is_empty() && entries.len() <= 4096,
            "publication entry budget exceeded"
        );
        let mut output = Limited {
            bytes: Vec::new(),
            limit: 64 << 20,
        };
        serde_json::to_writer(&mut output, &entries)?;
        let payload = crate::restore_points::log_payload(output.bytes)?;
        let hash = {
            let mut h = Sha256::new();
            for b in payload.iter() {
                h.update(b);
            }
            <[u8; 32]>::from(h.finalize())
        };
        let first = entries[0].log_id.index;
        let last = entries[entries.len() - 1].log_id.index;
        let key = super::relative(&store, &store.log_key(shard, incarnation, first, last))?;
        let objects = LocalObjects::open(&store)?;
        gate.stage_log(&key, hash, payload.content_length(), &entries)?;
        objects.publish(&key, &payload, hash)?;
        gate.source_live(&key, hash)?;
        Ok::<_, anyhow::Error>(())
    })
    .await?
}

#[cfg(test)]
mod tests;
