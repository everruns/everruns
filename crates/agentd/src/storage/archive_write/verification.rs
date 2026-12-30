//! Verify an archive without materializing its entire decompressed body on
//! disk or in memory. Seed still uses its separate exact-body staging API.
use crate::{restore_points::SnapshotCopy, store::Store};
use sha2::{Digest, Sha256};
use std::io::{self, BufReader, Read};

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Verified {
    pub(super) meta: crate::sm::Meta,
    pub(super) sha256: [u8; 32],
    pub(super) bytes: u64,
}

struct Hashed<R> {
    input: R,
    hash: Sha256,
    bytes: u64,
}
impl<R: Read> Read for Hashed<R> {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        let count = self.input.read(output)?;
        self.hash.update(&output[..count]);
        self.bytes = self
            .bytes
            .checked_add(count as u64)
            .ok_or_else(|| io::Error::other("archive readback length overflow"))?;
        Ok(count)
    }
}

#[derive(serde::Deserialize)]
struct Protocol {
    #[serde(default)]
    active_protocol_version: u32,
}

pub(super) async fn verify(store: &Store, copy: &SnapshotCopy) -> anyhow::Result<Verified> {
    store
        .with_archived_reader(copy, |input| {
            let mut input = Hashed {
                input,
                hash: Sha256::new(),
                bytes: 0,
            };
            // Native seal, JSON EOF, supported protocol and compressed transport
            // EOF/checksum must all succeed before this proof can be returned.
            let (meta, protocol) = crate::sm::project_archived_reader::<Protocol>(
                BufReader::with_capacity(64 << 10, &mut input),
            )
            .map_err(|_| {
                anyhow::anyhow!("archive readback integrity, schema or EOF validation failed")
            })?;
            crate::protocol::ensure_supported(protocol.active_protocol_version.max(1))?;
            Ok(Verified {
                meta,
                sha256: input.hash.finalize().into(),
                bytes: input.bytes,
            })
        })
        .await
}
