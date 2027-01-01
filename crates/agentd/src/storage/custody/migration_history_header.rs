//! A bounded commitment to the unchanged legacy archive header. This is not
//! a body/transport verification: the ordinary restore reader must still
//! verify both seals before publishing a state. No archive bytes are rewritten.
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{BufRead, BufReader, Read},
    os::unix::fs::MetadataExt,
};

pub(super) struct Header {
    pub meta: crate::sm::Meta,
    pub body_bytes: u64,
    pub seal: [u8; 32],
    pub header_sha: [u8; 32],
}

#[derive(serde::Deserialize)]
struct Probe {
    agentd_snapshot_format: u8,
    agentd_snapshot_protocol: u32,
    agentd_snapshot_sha256: String,
    agentd_snapshot_len: u64,
}

pub(super) fn probe(file: &File, max_body: u64) -> anyhow::Result<Header> {
    let before = file.metadata()?;
    anyhow::ensure!(
        before.is_file() && before.len() > 0 && max_body > 0 && max_body <= 16 << 30,
        "legacy archive header source is not bounded"
    );
    let decoded = crate::storage::archive_codec::Reader::new(
        BufReader::with_capacity(64 << 10, file.try_clone()?),
        max_body
            .checked_add(64 << 10)
            .ok_or_else(|| anyhow::anyhow!("legacy header bound overflow"))?,
    )?;
    let mut decoded = BufReader::with_capacity(64 << 10, decoded);
    let mut line = Vec::new();
    decoded
        .by_ref()
        .take(64 << 10)
        .read_until(b'\n', &mut line)?;
    anyhow::ensure!(
        line.last() == Some(&b'\n'),
        "legacy archive header is incomplete or oversized"
    );
    let metadata = &line[..line.len() - 1];
    let probe: Probe = serde_json::from_slice(metadata)
        .map_err(|_| anyhow::anyhow!("legacy archive requires a strong bounded seal"))?;
    anyhow::ensure!(
        probe.agentd_snapshot_format == 2
            && probe.agentd_snapshot_protocol == 1
            && probe.agentd_snapshot_len > 0
            && probe.agentd_snapshot_len <= max_body,
        "legacy archive seal version or body bound differs"
    );
    let seal: [u8; 32] = hex::decode(&probe.agentd_snapshot_sha256)
        .map_err(|_| anyhow::anyhow!("legacy archive seal digest is invalid"))?
        .try_into()
        .map_err(|_| anyhow::anyhow!("legacy archive seal digest length differs"))?;
    anyhow::ensure!(
        hex::encode(seal) == probe.agentd_snapshot_sha256,
        "legacy archive seal digest is not canonical"
    );
    let meta: crate::sm::Meta = serde_json::from_slice(metadata)
        .map_err(|_| anyhow::anyhow!("legacy archive metadata is invalid"))?;
    let after = file.metadata()?;
    anyhow::ensure!(
        (
            before.dev(),
            before.ino(),
            before.len(),
            before.mtime(),
            before.mtime_nsec()
        ) == (
            after.dev(),
            after.ino(),
            after.len(),
            after.mtime(),
            after.mtime_nsec()
        ),
        "legacy archive changed during bounded header observation"
    );
    Ok(Header {
        meta,
        body_bytes: probe.agentd_snapshot_len,
        seal,
        header_sha: Sha256::digest(&line).into(),
    })
}
