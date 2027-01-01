//! Typed feed archive publication. Existing completed custody pins retain
//! referenced history; publication must not turn opaque JSON into new roots.
use super::{catalog::Catalog, objects::LocalObjects};
use crate::{
    dp::{FeedRecord, Record},
    store::Store,
};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io::Write;

type Position = (u64, u32);
// A held prefix is below 1 MiB before one bounded ingest batch is appended.
pub(super) const MAX_BYTES: usize = (1 << 20) + crate::dp::FEED_INGEST_MAX_BYTES;

struct TypedHash(Sha256);
impl Write for TypedHash {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.update(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn identity(name: &str) -> anyhow::Result<(u32, u64, Position, Position)> {
    let parts: Vec<_> = name.split('/').collect();
    let ["feed", source, incarnation, leaf] = parts.as_slice() else {
        anyhow::bail!("invalid native feed archive key");
    };
    let shard: u32 = source.strip_prefix("shard-").unwrap_or("").parse()?;
    let incarnation: u64 = incarnation.parse()?;
    let fields: Vec<_> = leaf
        .strip_suffix(".native1.json")
        .unwrap_or("")
        .split('-')
        .collect();
    let [a, b, c, d] = fields.as_slice() else {
        anyhow::bail!("invalid native feed archive range");
    };
    let first = (a.parse::<u64>()?, b.parse::<u32>()?);
    let last = (c.parse::<u64>()?, d.parse::<u32>()?);
    anyhow::ensure!(
        incarnation > 0
            && first.0 > 0
            && first <= last
            && name
                == format!(
                    "feed/shard-{shard}/{incarnation}/{:020}-{:010}-{:020}-{:010}.native1.json",
                    first.0, first.1, last.0, last.1
                ),
        "noncanonical native feed archive identity"
    );
    Ok((shard, incarnation, first, last))
}

pub(super) fn valid_name(name: &str) -> bool {
    identity(name).is_ok()
}

pub(super) async fn put(
    catalog: &Catalog,
    store: &Store,
    name: String,
    bytes: Vec<u8>,
) -> anyhow::Result<()> {
    anyhow::ensure!(
        bytes.len() <= MAX_BYTES,
        "native feed archive exceeds byte bound"
    );
    let mut gate = catalog.acquire().await?;
    let store = store.clone();
    tokio::task::spawn_blocking(move || {
        gate.require_live_writes()?;
        gate.require_active_stream()?;
        gate.require_store(&store)?;
        let (shard, incarnation, first, last) = identity(&name)?;
        let (_, _, scope) = gate.frame_identity()?;
        anyhow::ensure!(
            shard == u32::from_le_bytes(scope[..4].try_into()?)
                && incarnation == u64::from_le_bytes(scope[4..].try_into()?).max(1),
            "native feed archive stream differs"
        );
        let records: Vec<FeedRecord> = serde_json::from_slice(&bytes)?;
        let hash: [u8; 32] = Sha256::digest(&bytes).into();
        let mut typed = TypedHash(Sha256::new());
        serde_json::to_writer(&mut typed, &records)?;
        anyhow::ensure!(
            <[u8; 32]>::from(typed.0.finalize()) == hash,
            "native feed archive contains noncanonical or unknown fields"
        );
        anyhow::ensure!(
            !records.is_empty()
                && records.len() <= crate::dp::FEED_INGEST_MAX_RECORDS
                && records
                    .first()
                    .is_some_and(|r| (r.index, r.ordinal) == first)
                && records.last().is_some_and(|r| (r.index, r.ordinal) == last)
                && records
                    .windows(2)
                    .all(|r| (r[0].index, r[0].ordinal) < (r[1].index, r[1].ordinal)),
            "native feed archive records differ from ordered range"
        );
        let mut pointers: BTreeMap<&str, Vec<&FeedRecord>> = BTreeMap::new();
        for record in &records {
            if let Record::Events {
                history_branch,
                custody,
                ..
            } = &record.record
            {
                anyhow::ensure!(
                    history_branch.is_some(),
                    "native feed archive needs explicit history custody"
                );
                let custody = custody.as_ref().ok_or_else(|| {
                    anyhow::anyhow!("native feed archive has an unsealed event pointer")
                })?;
                anyhow::ensure!(
                    crate::event_custody::valid_hash(&custody.manifest_sha256),
                    "invalid native feed archive manifest"
                );
                pointers
                    .entry(&custody.manifest_sha256)
                    .or_default()
                    .push(record);
            }
        }
        let objects = LocalObjects::open(&store)?;
        let mut metadata_bytes = 0usize;
        for (digest, rows) in pointers {
            let key = super::metadata::key(digest, false)?;
            gate.require_indirect(&store, &key)?;
            let body = objects.read_small(&key, crate::event_custody::MAX_MANIFEST_BYTES as u64)?;
            metadata_bytes = metadata_bytes
                .checked_add(body.len())
                .filter(|n| *n <= 32 << 20)
                .ok_or_else(|| anyhow::anyhow!("native feed archive reference budget exceeded"))?;
            anyhow::ensure!(
                crate::event_custody::hash(&body) == digest,
                "native feed archive manifest digest differs"
            );
            let manifest: crate::event_custody::Manifest = serde_json::from_slice(&body)?;
            anyhow::ensure!(
                manifest.version == 1
                    && manifest.source == format!("shard-{shard}")
                    && manifest.incarnation == incarnation,
                "native feed archive manifest stream differs"
            );
            for row in rows {
                let Record::Events {
                    session_id,
                    from,
                    to,
                    types,
                    history_branch: Some(branch),
                    ..
                } = &row.record
                else {
                    unreachable!()
                };
                anyhow::ensure!(
                    manifest.entries.iter().any(|entry| entry.index == row.index
                        && entry.ordinal == row.ordinal
                        && entry.org == row.org_id
                        && entry.session.to_string() == *session_id
                        && entry.branch == *branch
                        && entry.from == *from
                        && entry.to == *to
                        && entry.types == *types),
                    "native feed archive pointer differs from completed manifest"
                );
            }
        }
        gate.stage_feed_archive(
            &name,
            bytes.len(),
            hash,
            crate::event_custody::native::Proof::Feed {
                shard,
                incarnation,
                first,
                last,
            },
        )?;
        objects.publish(&gate, &name, &bytes.into(), hash)?;
        gate.indirect_live(&name, hash)?;
        Ok(())
    })
    .await?
}
