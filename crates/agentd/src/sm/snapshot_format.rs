//! Versioned local and archived snapshot bytes. Legacy metadata-only
//! headers remain readable for old restore points.

use std::fs;
use std::io::{self, BufRead, Read, Seek, SeekFrom, Write};
use std::path::Path;

use sha2::Digest;

use super::Meta;
use crate::state::ShardState;

/// The header of a stored snapshot (the node's file and the archived copy).
/// The shard state's JSON follows as it is, without an escaped JSON envelope.
///
/// Decision: no envelope around the state. Wrapping it in a JSON document
/// escaped every quote (a 45% larger file) and serializing the envelope
/// copied the state twice more. With 40 000 sessions a shard state is about
/// 120 MB, and those copies, made every few seconds, are what pushed nodes
/// out of memory in the 75 000-session run.
const SNAPSHOT_PROTOCOL: u32 = 1;

#[derive(serde::Serialize)]
struct SnapshotHeader<M> {
    agentd_snapshot_format: u8,
    agentd_snapshot_protocol: u32,
    agentd_snapshot_sha256: String,
    agentd_snapshot_len: u64,
    // Older agentd binaries deserialize the first line as SnapshotMeta and
    // ignore these additional fields during a rolling upgrade.
    #[serde(flatten)]
    meta: M,
}

#[derive(serde::Deserialize)]
struct SnapshotProbe {
    agentd_snapshot_format: Option<u8>,
    agentd_snapshot_protocol: Option<u32>,
    agentd_snapshot_sha256: Option<String>,
    agentd_snapshot_len: Option<u64>,
}

fn snapshot_header_with_digest(meta: &Meta, sha256: String, len: u64) -> io::Result<Vec<u8>> {
    let mut header = serde_json::to_vec(&SnapshotHeader {
        agentd_snapshot_format: 2,
        agentd_snapshot_protocol: SNAPSHOT_PROTOCOL,
        agentd_snapshot_sha256: sha256,
        agentd_snapshot_len: len,
        meta,
    })?;
    header.push(b'\n');
    Ok(header)
}

fn snapshot_hasher(meta: &Meta) -> io::Result<sha2::Sha256> {
    let mut hash = sha2::Sha256::new();
    hash.update(serde_json::to_vec(meta)?);
    hash.update(b"\n");
    Ok(hash)
}

pub(super) fn snapshot_header(meta: &Meta, data: &[u8]) -> io::Result<Vec<u8>> {
    let mut hash = snapshot_hasher(meta)?;
    hash.update(data);
    snapshot_header_with_digest(meta, hex::encode(hash.finalize()), data.len() as u64)
}

/// Hash the bytes accepted by a streaming serializer without buffering a
/// second copy of a large shard state.
struct HashingWriter<W> {
    inner: W,
    hash: sha2::Sha256,
    len: u64,
}

impl<W: Write> Write for HashingWriter<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let written = self.inner.write(bytes)?;
        self.hash.update(&bytes[..written]);
        self.len = self
            .len
            .checked_add(written as u64)
            .ok_or_else(|| io::Error::other("snapshot length overflow"))?;
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

/// A stored snapshot's metadata and where its state starts. Compact JSON
/// has no raw newline, so the first one ends the header. Legacy metadata-only
/// headers remain readable until every old restore point has expired.
pub(crate) fn split_snapshot(bytes: &[u8]) -> io::Result<(Meta, usize)> {
    let end = bytes
        .iter()
        .position(|b| *b == b'\n')
        .ok_or_else(|| io::Error::other("snapshot without a header"))?;
    let body = &bytes[end + 1..];
    let (meta, seal) = parse_header(&bytes[..end])?;
    if let Some((length, digest)) = seal {
        let mut hash = snapshot_hasher(&meta)?;
        hash.update(body);
        if length != body.len() as u64 || digest != hex::encode(hash.finalize()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "snapshot metadata or body failed SHA-256 or length verification",
            ));
        }
    }
    Ok((meta, end + 1))
}

fn parse_header(header_bytes: &[u8]) -> io::Result<(Meta, Option<(u64, String)>)> {
    // Deserialize Meta directly from JSON bytes. Round-tripping through
    // serde_json::Value breaks numeric keys in populated Raft membership.
    let probe: SnapshotProbe = serde_json::from_slice(header_bytes)?;
    let is_versioned = probe.agentd_snapshot_format.is_some()
        || probe.agentd_snapshot_protocol.is_some()
        || probe.agentd_snapshot_sha256.is_some()
        || probe.agentd_snapshot_len.is_some();
    if !is_versioned {
        return Ok((serde_json::from_slice(header_bytes)?, None));
    }
    // Flattened deserialization also buffers membership map keys as strings.
    // Decode both the version fields and Meta from the original bytes.
    let meta: Meta = serde_json::from_slice(header_bytes)?;
    let format = probe
        .agentd_snapshot_format
        .ok_or_else(|| io::Error::other("snapshot format missing"))?;
    let protocol = probe
        .agentd_snapshot_protocol
        .ok_or_else(|| io::Error::other("snapshot protocol missing"))?;
    let length = probe
        .agentd_snapshot_len
        .ok_or_else(|| io::Error::other("snapshot length missing"))?;
    let digest = probe
        .agentd_snapshot_sha256
        .ok_or_else(|| io::Error::other("snapshot digest missing"))?;
    if format != 2 || protocol != SNAPSHOT_PROTOCOL {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "unsupported snapshot format {} protocol {}",
                format, protocol
            ),
        ));
    }
    Ok((meta, Some((length, digest))))
}

/// Copy the verified body into an unlinked file for OpenRaft's async stream.
/// This runs on a blocking worker; only the small header is buffered.
pub(super) fn read_snapshot_stream(dir: &Path) -> io::Result<Option<(Meta, fs::File)>> {
    let file = match fs::File::open(dir.join("current.snap")) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let mut input = io::BufReader::new(file);
    let mut header = Vec::new();
    input
        .by_ref()
        .take(64 * 1024)
        .read_until(b'\n', &mut header)?;
    if header.last() != Some(&b'\n') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "snapshot header too large or missing",
        ));
    }
    header.pop();
    let (meta, seal) = parse_header(&header)?;
    let mut output = tempfile::tempfile_in(dir)?;
    let mut writer = HashingWriter {
        inner: &mut output,
        hash: snapshot_hasher(&meta)?,
        len: 0,
    };
    io::copy(&mut input, &mut writer)?;
    if let Some((length, digest)) = seal
        && (length != writer.len || digest != hex::encode(writer.hash.finalize()))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "snapshot metadata or body failed SHA-256 or length verification",
        ));
    }
    output.seek(SeekFrom::Start(0))?;
    Ok(Some((meta, output)))
}

/// Persist a received body using the existing v2 header and checksum.
pub(super) fn write_snapshot_stream(
    dir: &Path,
    meta: &Meta,
    body: &mut fs::File,
) -> io::Result<u64> {
    fs::create_dir_all(dir)?;
    body.seek(SeekFrom::Start(0))?;
    let tmp = dir.join("current.snap.tmp");
    let mut file = fs::File::create(&tmp)?;
    let reserved = snapshot_header_with_digest(meta, "0".repeat(64), u64::MAX)?;
    file.write_all(&reserved)?;
    let mut writer = HashingWriter {
        inner: io::BufWriter::with_capacity(1 << 20, crate::snapshot_file::Paced::new(file)),
        hash: snapshot_hasher(meta)?,
        len: 0,
    };
    io::copy(body, &mut writer)?;
    let length = writer.len;
    let header = snapshot_header_with_digest(meta, hex::encode(writer.hash.finalize()), length)?;
    let mut file = writer
        .inner
        .into_inner()
        .map_err(|e| e.into_error())?
        .into_inner();
    if header.len() > reserved.len() {
        return Err(io::Error::other("snapshot header exceeded reserved length"));
    }
    let mut padded = vec![b' '; reserved.len()];
    padded[..header.len() - 1].copy_from_slice(&header[..header.len() - 1]);
    *padded
        .last_mut()
        .ok_or_else(|| io::Error::other("empty snapshot header"))? = b'\n';
    file.seek(SeekFrom::Start(0))?;
    file.write_all(&padded)?;
    file.sync_all()?;
    fs::rename(&tmp, dir.join("current.snap"))?;
    fs::File::open(dir)?.sync_all()?;
    Ok(length)
}

/// Write `data` (a shard state's JSON) as the current snapshot in `dir`, a
/// node's snapshot directory: what a node opens on start.
pub(crate) fn write_snapshot_file(
    dir: &std::path::Path,
    meta: &Meta,
    data: &[u8],
) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    let tmp = dir.join("current.snap.tmp");
    let mut file = crate::snapshot_file::Paced::new(fs::File::create(&tmp)?);
    file.write_all(&snapshot_header(meta, data)?)?;
    file.write_all(data)?;
    file.into_inner().sync_all()?;
    fs::rename(&tmp, dir.join("current.snap"))?;
    fs::File::open(dir)?.sync_all()?;
    Ok(())
}

/// The header and body of an archived snapshot of `state`, as
/// `put_snapshot` stores it.
pub(crate) fn archived_parts(meta: &Meta, data: bytes::Bytes) -> io::Result<[bytes::Bytes; 2]> {
    Ok([bytes::Bytes::from(snapshot_header(meta, &data)?), data])
}

/// The current snapshot in `dir`, a node's snapshot directory: its
/// metadata and state. The state is the file's own buffer with the header
/// cut off, not a copy.
pub(crate) fn read_snapshot_file(dir: &std::path::Path) -> io::Result<Option<(Meta, Vec<u8>)>> {
    match fs::read(dir.join("current.snap")) {
        Ok(mut bytes) => {
            let (meta, at) = split_snapshot(&bytes)?;
            bytes.drain(..at);
            Ok(Some((meta, bytes)))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

pub(super) fn write_snapshot_from(dir: &Path, meta: &Meta, state: &ShardState) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    let tmp = dir.join("current.snap.tmp");
    let mut file = fs::File::create(&tmp)?;
    // Reserve the longest possible v2 header for this metadata. The
    // digest and actual length are known only after streaming the body.
    let reserved = snapshot_header_with_digest(meta, "0".repeat(64), u64::MAX)?;
    file.write_all(&reserved)?;
    let mut writer = HashingWriter {
        inner: io::BufWriter::with_capacity(1 << 20, crate::snapshot_file::Paced::new(file)),
        hash: snapshot_hasher(meta)?,
        len: 0,
    };
    serde_json::to_writer(&mut writer, state)?;
    let sha256 = hex::encode(writer.hash.finalize());
    let header = snapshot_header_with_digest(meta, sha256, writer.len)?;
    let mut file = writer
        .inner
        .into_inner()
        .map_err(|e| e.into_error())?
        .into_inner();
    if header.len() > reserved.len() {
        return Err(io::Error::other("snapshot header exceeded reserved length"));
    }
    let mut padded = vec![b' '; reserved.len()];
    padded[..header.len() - 1].copy_from_slice(&header[..header.len() - 1]);
    *padded
        .last_mut()
        .ok_or_else(|| io::Error::other("empty snapshot header"))? = b'\n';
    file.seek(SeekFrom::Start(0))?;
    file.write_all(&padded)?;
    file.sync_all()?;
    fs::rename(&tmp, dir.join("current.snap"))?;
    fs::File::open(dir)?.sync_all()?;
    Ok(())
}

/// An archived snapshot copy (`Store::put_snapshot`) as the shard state it
/// holds.
pub fn decode_archived(bytes: &[u8]) -> anyhow::Result<ShardState> {
    let (_, at) = split_snapshot(bytes)?;
    let mut state: ShardState = serde_json::from_slice(&bytes[at..])?;
    crate::protocol::ensure_supported(state.active_protocol_version())?;
    state.resolve_definitions();
    Ok(state)
}
