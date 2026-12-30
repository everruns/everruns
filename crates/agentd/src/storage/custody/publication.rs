//! The real guarded local WAL writer. Reuses the ordinary sealed WAL wire
//! format; it does not enable a new snapshot codec or archive cadence.
use super::{catalog::Catalog, command::Limited, objects::LocalObjects};
use crate::{store::Store, types::Entry};
use sha2::{Digest, Sha256};
use std::io::Write;
mod recovery;
pub(super) use recovery::resume_base;

pub(super) struct Encoded {
    pub(super) payload: object_store::PutPayload,
    pub(super) sha256: [u8; 32],
    pub(super) entry_hashes: Vec<[u8; 32]>,
}
struct EntryWriter<'a> {
    output: &'a mut Limited,
    hash: Sha256,
}
impl Write for EntryWriter<'_> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let count = self.output.write(bytes)?;
        self.hash.update(&bytes[..count]);
        Ok(count)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.output.flush()
    }
}
/// Same compact JSON array as the existing shipping entry point, encoded
/// once. Per-record seals reject conflicting overlapping ranges without a
/// second serialization, body buffer, or string/payload inspection.
pub(super) fn encode(entries: &[Entry]) -> anyhow::Result<Encoded> {
    anyhow::ensure!(
        !entries.is_empty() && entries.len() <= 4096,
        "publication entry budget exceeded"
    );
    let mut output = Limited {
        bytes: Vec::new(),
        limit: 64 << 20,
    };
    let mut entry_hashes = Vec::with_capacity(entries.len());
    output.write_all(b"[")?;
    for (n, entry) in entries.iter().enumerate() {
        if n > 0 {
            output.write_all(b",")?;
        }
        let mut writer = EntryWriter {
            output: &mut output,
            hash: Sha256::new(),
        };
        serde_json::to_writer(&mut writer, entry)?;
        entry_hashes.push(writer.hash.finalize().into());
    }
    output.write_all(b"]")?;
    let payload = crate::restore_points::log_payload(output.bytes)?;
    let mut hash = Sha256::new();
    for part in payload.iter() {
        hash.update(part);
    }
    Ok(Encoded {
        payload,
        sha256: hash.finalize().into(),
        entry_hashes,
    })
}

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
        gate.require_store(&store)?;
        gate.verify_scope(shard, incarnation)?;
        anyhow::ensure!(
            !entries.is_empty() && entries.len() <= 4096,
            "publication entry budget exceeded"
        );
        let encoded = encode(&entries)?;
        let first = entries[0].log_id.index;
        let last = entries[entries.len() - 1].log_id.index;
        let key = super::relative(&store, &store.log_key(shard, incarnation, first, last))?;
        let objects = LocalObjects::open(&store)?;
        gate.stage_log(super::catalog::WalPublication {
            name: &key,
            sha256: encoded.sha256,
            bytes: encoded.payload.content_length(),
            entries: &entries,
            entry_hashes: &encoded.entry_hashes,
        })?;
        let stamp = objects.publish(&gate, &key, &encoded.payload, encoded.sha256)?;
        gate.source_live(&key, encoded.sha256, stamp.modified_ms()?)?;
        Ok::<_, anyhow::Error>(())
    })
    .await?
}

/// Compression and full stream verification run before acquiring the writer
/// gate. Only root registration and the final durable publication share the
/// gate with admission/collection. No default path enables this mode.
pub(super) async fn snapshot(
    catalog: &Catalog,
    store: &Store,
    captured: impl Into<std::sync::Arc<super::snapshot::Captured>> + Send,
) -> anyhow::Result<crate::restore_points::SnapshotCopy> {
    let captured = captured.into();
    let shard = u32::from_le_bytes(captured.binding.2[..4].try_into()?);
    let incarnation = u64::from_le_bytes(captured.binding.2[4..].try_into()?);
    let index = captured
        .meta
        .last_log_id
        .ok_or_else(|| anyhow::anyhow!("archive has no applied boundary"))?
        .index;
    let id = captured.meta.snapshot_id.clone();
    let scratch = super::scratch::prepare(catalog, store, captured.binding).await?;
    let prepared = store
        .stage_compressed_using(
            incarnation,
            index,
            captured.clock_ms,
            &captured.file,
            Some(scratch),
        )
        .await?;
    anyhow::ensure!(
        prepared.meta() == &captured.meta,
        "staged native snapshot metadata differs"
    );
    let target = prepared.target(store, shard, &id);
    let gate = catalog.acquire().await?;
    let store = store.clone();
    let runtime = tokio::runtime::Handle::current();
    tokio::task::spawn_blocking(move || {
        let mut gate = gate;
        let ticket = gate.stage_base(&store, &target, &captured, 65_536)?;
        let copy = runtime.block_on(store.publish_compressed_snapshot(
            shard,
            &id,
            &ticket.packs,
            prepared,
        ))?;
        gate.base_live(&ticket, &copy, &store)?;
        Ok(copy)
    })
    .await?
}

#[cfg(test)]
mod tests;
