//! Off-path legacy source seals. These are integrity observations, never
//! native admission, custody, GC or activation authority. The migration must
//! separately hold every old writer out and preserve complete PITR inputs.
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{BufRead, BufReader, Read},
    os::unix::fs::MetadataExt,
};

#[derive(Clone, Debug)]
pub(super) struct SealedSnapshot {
    pub meta: crate::sm::Meta,
    pub body_sha256: [u8; 32],
    pub frame_sha256: [u8; 32],
    pub body_bytes: u64,
}
#[derive(serde::Deserialize)]
struct Probe {
    agentd_snapshot_format: u8,
    agentd_snapshot_protocol: u32,
    agentd_snapshot_sha256: String,
    agentd_snapshot_len: u64,
}
fn line(input: &mut impl BufRead) -> anyhow::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    input.take(65537).read_until(b'\n', &mut bytes)?;
    anyhow::ensure!(
        bytes.len() <= 65536 && bytes.last() == Some(&b'\n'),
        "legacy source header bound or delimiter invalid"
    );
    Ok(bytes)
}
fn stable(before: &std::fs::Metadata, after: &std::fs::Metadata) -> bool {
    before.is_file()
        && after.is_file()
        && before.dev() == after.dev()
        && before.ino() == after.ino()
        && before.len() == after.len()
        && before.mtime() == after.mtime()
        && before.mtime_nsec() == after.mtime_nsec()
}
/// Verify native snapshot seals by streaming fixed buffers. A historical JSON
/// schema/reducer replay is a different gate; no source payload is logged.
pub(super) fn snapshot(file: File, max_body_bytes: u64) -> anyhow::Result<SealedSnapshot> {
    let before = file.metadata()?;
    anyhow::ensure!(
        before.is_file() && before.len() <= max_body_bytes.saturating_add(65536),
        "legacy snapshot outside byte bound"
    );
    let mut input = BufReader::with_capacity(64 << 10, file);
    let header = line(&mut input)?;
    let probe: Probe = serde_json::from_slice(&header)
        .map_err(|_| anyhow::anyhow!("legacy snapshot needs a sealed format-2 header"))?;
    anyhow::ensure!(
        probe.agentd_snapshot_format == 2
            && probe.agentd_snapshot_protocol == 1
            && probe.agentd_snapshot_len <= max_body_bytes,
        "legacy snapshot envelope unsupported or oversized"
    );
    let meta: crate::sm::Meta = serde_json::from_slice(&header)
        .map_err(|_| anyhow::anyhow!("legacy snapshot metadata invalid"))?;
    let mut seal = Sha256::new();
    seal.update(serde_json::to_vec(&meta)?);
    seal.update(b"\n");
    let mut body = Sha256::new();
    let mut frame = Sha256::new();
    frame.update(&header);
    let mut count = 0u64;
    let mut buffer = [0; 64 << 10];
    loop {
        let n = input.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        count = count
            .checked_add(n as u64)
            .filter(|n| *n <= probe.agentd_snapshot_len)
            .ok_or_else(|| anyhow::anyhow!("legacy snapshot exceeds declared length"))?;
        body.update(&buffer[..n]);
        frame.update(&buffer[..n]);
        seal.update(&buffer[..n]);
    }
    anyhow::ensure!(
        count == probe.agentd_snapshot_len
            && probe.agentd_snapshot_sha256 == hex::encode(seal.finalize()),
        "legacy snapshot seal or EOF differs"
    );
    anyhow::ensure!(
        stable(&before, &input.get_ref().metadata()?),
        "legacy snapshot changed during observation"
    );
    Ok(SealedSnapshot {
        meta,
        body_sha256: body.finalize().into(),
        frame_sha256: frame.finalize().into(),
        body_bytes: count,
    })
}

#[derive(serde::Deserialize)]
struct LogProbe {
    format: u8,
    sha256: String,
    len: u64,
}
#[derive(Clone, Debug)]
pub(super) struct SealedLog {
    pub frame_sha256: [u8; 32],
    pub bytes: u64,
}
/// Header/byte integrity only. Typed contiguous entry replay is mandatory
/// before these observations can become a retained source selection.
pub(super) fn log(file: File, max_body_bytes: u64) -> anyhow::Result<SealedLog> {
    let before = file.metadata()?;
    anyhow::ensure!(
        before.is_file() && before.len() <= max_body_bytes.saturating_add(65536),
        "legacy WAL outside byte bound"
    );
    let mut input = BufReader::with_capacity(64 << 10, file);
    let header = line(&mut input)?;
    let data = header
        .strip_prefix(b"AGENTD-LOG-V2 ")
        .ok_or_else(|| anyhow::anyhow!("legacy WAL needs a sealed version-2 envelope"))?;
    let probe: LogProbe =
        serde_json::from_slice(data).map_err(|_| anyhow::anyhow!("legacy WAL header invalid"))?;
    anyhow::ensure!(
        probe.format == 2 && probe.len <= max_body_bytes,
        "legacy WAL envelope unsupported or oversized"
    );
    let mut body = Sha256::new();
    let mut frame = Sha256::new();
    frame.update(&header);
    let mut count = 0u64;
    let mut buffer = [0; 64 << 10];
    loop {
        let n = input.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        count = count
            .checked_add(n as u64)
            .filter(|n| *n <= probe.len)
            .ok_or_else(|| anyhow::anyhow!("legacy WAL exceeds declared length"))?;
        body.update(&buffer[..n]);
        frame.update(&buffer[..n]);
    }
    anyhow::ensure!(
        count == probe.len && probe.sha256 == hex::encode(body.finalize()),
        "legacy WAL seal or EOF differs"
    );
    anyhow::ensure!(
        stable(&before, &input.get_ref().metadata()?),
        "legacy WAL changed during observation"
    );
    Ok(SealedLog {
        frame_sha256: frame.finalize().into(),
        bytes: before.len(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn observed_snapshot_binds_exact_body_and_rejects_corruption_or_short_budget() {
        let dir = tempfile::tempdir().unwrap();
        let last = openraft::LogId::new(openraft::CommittedLeaderId::new(1, 1), 7);
        let state = crate::state::ShardState {
            last_applied: Some(last),
            active_protocol_version: crate::protocol::MAX_PROTOCOL_VERSION,
            ..Default::default()
        };
        let meta = crate::sm::Meta {
            last_log_id: Some(last),
            last_membership: Default::default(),
            snapshot_id: "migration-integrity-fixture".into(),
        };
        crate::sm::write_snapshot_file(dir.path(), &meta, &serde_json::to_vec(&state).unwrap())
            .unwrap();
        let path = dir.path().join("current.snap");
        let bytes = std::fs::read(&path).unwrap();
        let at = bytes.iter().position(|b| *b == b'\n').unwrap() + 1;
        let observed = snapshot(File::open(&path).unwrap(), 1 << 20).unwrap();
        assert_eq!(observed.meta, meta);
        assert_eq!(observed.body_bytes, (bytes.len() - at) as u64);
        assert_eq!(
            observed.body_sha256,
            <[u8; 32]>::from(Sha256::digest(&bytes[at..]))
        );
        assert_eq!(
            observed.frame_sha256,
            <[u8; 32]>::from(Sha256::digest(&bytes))
        );
        assert!(snapshot(File::open(&path).unwrap(), 1).is_err());
        let mut bad = bytes;
        *bad.last_mut().unwrap() ^= 1;
        std::fs::write(&path, bad).unwrap();
        assert!(snapshot(File::open(&path).unwrap(), 1 << 20).is_err());
    }
    #[test]
    fn observed_wal_rejects_trailing_and_truncated_transport() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("source");
        let body = b"[]";
        let payload = crate::restore_points::log_payload(body.to_vec()).unwrap();
        let bytes: Vec<u8> = payload.iter().flat_map(|b| b.iter().copied()).collect();
        std::fs::write(&path, &bytes).unwrap();
        let seal = log(File::open(&path).unwrap(), 4096).unwrap();
        assert_eq!(seal.bytes, bytes.len() as u64);
        assert_eq!(seal.frame_sha256, <[u8; 32]>::from(Sha256::digest(&bytes)));
        for bad in [
            bytes[..bytes.len() - 1].to_vec(),
            [bytes.as_slice(), b"extra"].concat(),
        ] {
            std::fs::write(&path, bad).unwrap();
            assert!(log(File::open(&path).unwrap(), 4096).is_err());
        }
    }
}
