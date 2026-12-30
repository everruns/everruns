//! Crash readback of an already-linked archive, without the original encoder
//! or a second serialization/full-state buffer. Failure preserves its pending
//! root and every earlier selected base. No default path invokes this.
use super::*;
use crate::{packs::PackId, restore_points::SnapshotCopy};
use std::{
    collections::BTreeSet,
    io::{self, Read},
};

struct BodyHash<R> {
    input: R,
    header: usize,
    body: bool,
    hash: Sha256,
    archive_hash: Sha256,
    bytes: u64,
    limit: u64,
}
impl<R: Read> Read for BodyHash<R> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let n = self.input.read(out)?;
        self.archive_hash.update(&out[..n]);
        let start = if self.body {
            0
        } else if let Some(end) = out[..n].iter().position(|byte| *byte == b'\n') {
            self.header += end + 1;
            self.body = true;
            end + 1
        } else {
            self.header += n;
            n
        };
        if self.header > 64 << 10 {
            return Err(io::Error::other("native archive header exceeds bound"));
        }
        self.hash.update(&out[start..n]);
        self.bytes = self
            .bytes
            .checked_add((n - start) as u64)
            .filter(|bytes| *bytes <= self.limit)
            .ok_or_else(|| io::Error::other("native archive exceeds captured source bound"))?;
        Ok(n)
    }
}
#[derive(Default, serde::Deserialize)]
#[serde(default)]
struct Projection {
    active_protocol_version: u32,
    incarnation: u64,
    clock_ms: i64,
    last_applied: Option<crate::types::LogId>,
    membership: openraft::StoredMembership<u64, openraft::BasicNode>,
}

fn sidecar_closure(data: &[u8], objects: &[String], store: &Store) -> anyhow::Result<()> {
    let packs: Vec<PackId> = serde_json::from_slice(data)?;
    anyhow::ensure!(
        packs.len() <= 65536 && packs.windows(2).all(|pair| pair[0] < pair[1]),
        "pending sidecar is not canonical and bounded"
    );
    let actual = packs
        .iter()
        .map(|pack| super::super::relative(store, &store.pack_key(*pack)))
        .collect::<anyhow::Result<BTreeSet<_>>>()?;
    let wanted = objects
        .iter()
        .filter(|name| name.starts_with("packs/"))
        .cloned()
        .collect::<BTreeSet<_>>();
    anyhow::ensure!(
        actual == wanted,
        "pending sidecar differs from descriptor closure"
    );
    Ok(())
}

pub(in crate::storage::custody) async fn resume_base(
    catalog: &Catalog,
    store: &Store,
    copy: SnapshotCopy,
) -> anyhow::Result<()> {
    let gate = catalog.acquire().await?;
    let raw = store.clone();
    let boundary = copy.clone();
    let (expected, archive_stamp, sidecar_stamp, shard) = tokio::task::spawn_blocking(move || {
        let expected = gate.recovery_base(&raw, &boundary)?;
        let local = LocalObjects::open(&raw)?;
        let shard = u32::from_le_bytes(gate.frame_identity()?.2[..4].try_into()?);
        let sidecar = super::super::relative(&raw, &raw.pack_refs_key(shard, &boundary.key))?;
        let archive_stamp = local.durable(&expected.ticket.name)?;
        anyhow::ensure!(
            archive_stamp.modified_ms()? == boundary.stored_ms,
            "pending archive timestamp differs"
        );
        let sidecar_stamp = local.durable(&sidecar)?;
        let sidecar_data = local.read_small(&sidecar, 8 << 20)?;
        sidecar_closure(&sidecar_data, &expected.objects, &raw)?;
        Ok::<_, anyhow::Error>((expected, archive_stamp, sidecar_stamp, shard))
    })
    .await??;
    let limit = expected.bytes;
    let owner = catalog.clone();
    let (meta, state, hash, bytes, archive_hash) = store
        .with_archived_reader(&copy, move |input| {
            let _lease = owner.clone();
            let mut input = BodyHash {
                input,
                header: 0,
                body: false,
                hash: Sha256::new(),
                archive_hash: Sha256::new(),
                bytes: 0,
                limit,
            };
            // Existing decoder verifies native seal, complete JSON, trailing bytes
            // and compressed transport EOF before any descriptor is selected.
            let (meta, state) = crate::sm::project_archived_reader::<Projection>(
                io::BufReader::with_capacity(64 << 10, &mut input),
            )?;
            Ok((
                meta,
                state,
                <[u8; 32]>::from(input.hash.finalize()),
                input.bytes,
                hex::encode(input.archive_hash.finalize()),
            ))
        })
        .await?;
    crate::protocol::ensure_supported(state.active_protocol_version.max(1))?;
    anyhow::ensure!(
        hash == expected.ticket.sha256
            && bytes == expected.bytes
            && meta.last_log_id == Some(expected.log)
            && state.last_applied == meta.last_log_id
            && meta.last_membership == state.membership
            && state.incarnation == copy.inc
            && state.clock_ms == copy.clock_ms,
        "pending archive differs from captured source binding"
    );
    anyhow::ensure!(
        store.key(&crate::restore_points::snapshot_name(
            shard,
            &format!("{}-zstd1-{archive_hash}", meta.snapshot_id),
            copy.inc,
            copy.index,
            copy.clock_ms
        )) == copy.key,
        "pending archive header/key identity differs"
    );
    let sidecar_key = store.pack_refs_key(shard, &copy.key);
    let gate = catalog.acquire().await?;
    let raw = store.clone();
    tokio::task::spawn_blocking(move || {
        let current = gate.recovery_base(&raw, &copy)?;
        gate.require_recovery_base_write(current.log, false, Some(&meta.snapshot_id))?;
        anyhow::ensure!(
            current.ticket.sha256 == hash
                && current.bytes == bytes
                && current.objects == expected.objects,
            "pending descriptor changed during readback"
        );
        let local = LocalObjects::open(&raw)?;
        let sidecar = super::super::relative(&raw, &sidecar_key)?;
        anyhow::ensure!(
            local.durable(&current.ticket.name)? == archive_stamp
                && local.durable(&sidecar)? == sidecar_stamp,
            "pending archive or sidecar changed during readback"
        );
        gate.base_live(&current.ticket, &copy, &raw)
    })
    .await?
}

#[cfg(test)]
mod tests {
    use super::*;
    fn input(bytes: &[u8], limit: u64) -> BodyHash<std::io::Cursor<&[u8]>> {
        BodyHash {
            input: std::io::Cursor::new(bytes),
            header: 0,
            body: false,
            hash: Sha256::new(),
            archive_hash: Sha256::new(),
            bytes: 0,
            limit,
        }
    }
    #[test]
    fn fragmented_header_and_body_have_independent_exact_bindings() {
        let source = b"header\n{\"synthetic\":1}";
        let mut stream = input(source, 15);
        let mut chunk = [0; 3];
        while stream.read(&mut chunk).unwrap() != 0 {}
        assert_eq!(stream.bytes, 15);
        assert_eq!(
            stream.hash.finalize().as_slice(),
            Sha256::digest(&source[7..]).as_slice()
        );
        assert_eq!(
            stream.archive_hash.finalize().as_slice(),
            Sha256::digest(source).as_slice()
        );
    }
    #[test]
    fn pending_descriptor_and_header_limits_stop_streaming_readback() {
        let mut over = input(b"header\n12345", 4);
        assert!(io::copy(&mut over, &mut io::sink()).is_err());
        let header = vec![b'x'; (64 << 10) + 1];
        let mut over = input(&header, 1);
        assert!(io::copy(&mut over, &mut io::sink()).is_err());
    }
}
