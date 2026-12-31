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
    if seal.is_some() {
        let mut hash = snapshot_hasher(&meta)?;
        hash.update(body);
        verify_seal(seal, body.len() as u64, hash)?;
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

/// Hash the bytes a streaming reader hands on, so a body is verified as
/// it is decoded instead of after being read into memory whole.
struct HashingReader<R> {
    inner: R,
    hash: sha2::Sha256,
    len: u64,
}

impl<R: Read> Read for HashingReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let read = self.inner.read(buf)?;
        self.hash.update(&buf[..read]);
        self.len = self
            .len
            .checked_add(read as u64)
            .ok_or_else(|| io::Error::other("snapshot length overflow"))?;
        Ok(read)
    }
}

/// The current snapshot file in `dir`, if there is one.
fn open_current(dir: &Path) -> io::Result<Option<fs::File>> {
    match fs::File::open(dir.join("current.snap")) {
        Ok(file) => Ok(Some(file)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Read a stored snapshot's header line, leaving `input` at its body.
fn read_header(input: &mut impl BufRead) -> io::Result<(Meta, Option<(u64, String)>)> {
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
    parse_header(&header)
}

fn verify_seal(seal: Option<(u64, String)>, len: u64, hash: sha2::Sha256) -> io::Result<()> {
    if let Some((length, digest)) = seal
        && (length != len || digest != hex::encode(hash.finalize()))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "snapshot metadata or body failed SHA-256 or length verification",
        ));
    }
    Ok(())
}

/// The current snapshot in `dir` decoded straight from the file: its
/// metadata and the shard state, verified against the header's digest.
///
/// Decision: a node starts by streaming its snapshot into the state, never
/// by reading the file into memory first. The buffer was as large as the
/// file and lived beside the state it decoded into: the production data plane's cell
/// (2.5 GB snapshot, mostly workspace files) peaked at 15.4 GB starting
/// and was killed at 8 GiB on every start (2026-12-08). The body is checked
/// after it decodes; a state that fails the check is dropped unused.
pub(super) fn decode_snapshot_file(dir: &Path) -> io::Result<Option<(Meta, ShardState)>> {
    let Some(file) = open_current(dir)? else {
        return Ok(None);
    };
    decode_snapshot_reader(io::BufReader::with_capacity(1 << 20, file), 1 << 20).map(Some)
}

fn decode_snapshot_reader<T: serde::de::DeserializeOwned>(
    input: impl BufRead,
    buffer: usize,
) -> io::Result<(Meta, T)> {
    decode_snapshot_with_policy(input, buffer, false)
}

fn decode_snapshot_with_policy<T: serde::de::DeserializeOwned>(
    mut input: impl BufRead,
    buffer: usize,
    require_seal: bool,
) -> io::Result<(Meta, T)> {
    let (meta, seal) = read_header(&mut input)?;
    if require_seal && seal.is_none() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "shipping gap requires a sealed archive; archive a verified current checkpoint before retrying",
        ));
    }
    let mut body = io::BufReader::with_capacity(
        buffer,
        HashingReader {
            inner: input,
            hash: snapshot_hasher(&meta)?,
            len: 0,
        },
    );
    let state = {
        let mut decoder = serde_json::Deserializer::from_reader(&mut body);
        let state = T::deserialize(&mut decoder).map_err(io::Error::other)?;
        decoder.end().map_err(io::Error::other)?;
        state
    };
    io::copy(&mut body, &mut io::sink())?;
    let reader = body.into_inner();
    verify_seal(seal, reader.len, reader.hash)?;
    Ok((meta, state))
}

/// A fully verified state, never an intermediate value while integrity is pending.
pub(crate) fn decode_archived_reader(input: impl BufRead) -> anyhow::Result<ShardState> {
    let (_, mut state): (_, ShardState) = decode_snapshot_reader(input, 64 << 10)?;
    crate::protocol::ensure_supported(state.active_protocol_version())?;
    state.resolve_definitions();
    Ok(state)
}

/// A read-only projection still consumes and verifies the complete sealed
/// body, including ignored fields and transport EOF, before returning it.
pub(crate) fn project_archived_reader<T: serde::de::DeserializeOwned>(
    input: impl BufRead,
) -> anyhow::Result<(Meta, T)> {
    decode_snapshot_reader(input, 64 << 10).map_err(Into::into)
}

/// Stronger authority than compatibility restoration: a new shipping cursor
/// must not bridge absent WAL with an unsealed historical body. Ordinary legacy
/// restore/projection keeps its existing weaker, read-only compatibility.
pub(crate) fn project_sealed_archived_reader<T: serde::de::DeserializeOwned>(
    input: impl BufRead,
) -> anyhow::Result<(Meta, T)> {
    decode_snapshot_with_policy(input, 64 << 10, true).map_err(Into::into)
}

/// Seed preserves the exact body and metadata, including unknown legacy fields.
/// Use an unlinked temporary body file, not a full decoded memory buffer. It is
/// dropped on error and never reaches the target node before seal/EOF success.
pub(crate) fn stage_archived_reader(input: impl BufRead) -> io::Result<(Meta, fs::File)> {
    stage_archived_reader_to(input, tempfile::tempfile()?)
}

pub(crate) fn stage_archived_reader_to(
    mut input: impl BufRead,
    mut file: fs::File,
) -> io::Result<(Meta, fs::File)> {
    use serde::Deserialize as _;
    #[derive(serde::Deserialize)]
    struct StateProtocol {
        #[serde(default)]
        active_protocol_version: u32,
    }
    struct Tee<R, W> {
        input: R,
        output: W,
    }
    impl<R: Read, W: Write> Read for Tee<R, W> {
        fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
            let count = self.input.read(bytes)?;
            self.output.write_all(&bytes[..count])?;
            Ok(count)
        }
    }
    let (meta, seal) = read_header(&mut input)?;
    if file.metadata()?.len() != 0 || file.stream_position()? != 0 {
        return Err(io::Error::other(
            "snapshot staging requires an empty owned file",
        ));
    }
    let output = io::BufWriter::with_capacity(64 << 10, file);
    let reader = HashingReader {
        inner: Tee { input, output },
        hash: snapshot_hasher(&meta)?,
        len: 0,
    };
    let mut body = io::BufReader::with_capacity(64 << 10, reader);
    let protocol = {
        let mut decoder = serde_json::Deserializer::from_reader(&mut body);
        let protocol = StateProtocol::deserialize(&mut decoder).map_err(io::Error::other)?;
        decoder.end().map_err(io::Error::other)?;
        protocol.active_protocol_version.max(1)
    };
    io::copy(&mut body, &mut io::sink())?;
    let mut reader = body.into_inner();
    verify_seal(seal, reader.len, reader.hash)?;
    crate::protocol::ensure_supported(protocol).map_err(io::Error::other)?;
    reader.inner.output.flush()?;
    let mut file = reader
        .inner
        .output
        .into_inner()
        .map_err(|error| error.into_error())?;
    file.seek(SeekFrom::Start(0))?;
    Ok((meta, file))
}

/// The current snapshot in `dir` as an open file, from its first byte, and
/// its metadata: what a leader uploads as its archived copy (the stored
/// file is header and body, the archived format). The open file keeps
/// these bytes even after a newer snapshot replaces `current.snap`.
pub(crate) fn open_snapshot_file(dir: &Path) -> io::Result<Option<(Meta, fs::File)>> {
    let Some(file) = open_current(dir)? else {
        return Ok(None);
    };
    let mut input = io::BufReader::new(file);
    let (meta, _) = read_header(&mut input)?;
    let mut file = input.into_inner();
    file.seek(SeekFrom::Start(0))?;
    Ok(Some((meta, file)))
}

pub(super) fn read_snapshot_stream(dir: &Path) -> io::Result<Option<(Meta, fs::File)>> {
    let Some(file) = open_current(dir)? else {
        return Ok(None);
    };
    // OpenRaft serializes this request with apply. Match the snapshot
    // decoder's buffer so copying a dense shard to the outgoing file
    // does not issue tens of thousands of small reads and writes.
    let mut input = io::BufReader::with_capacity(1 << 20, file);
    let (meta, seal) = read_header(&mut input)?;
    let mut output = tempfile::tempfile_in(dir)?;
    let mut writer = HashingWriter {
        inner: &mut output,
        hash: snapshot_hasher(&meta)?,
        len: 0,
    };
    io::copy(&mut input, &mut writer)?;
    verify_seal(seal, writer.len, writer.hash)?;
    output.seek(SeekFrom::Start(0))?;
    Ok(Some((meta, output)))
}

/// Persist a received body using the existing v2 header and checksum.
pub(crate) fn write_snapshot_stream(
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
        inner: io::BufWriter::with_capacity(
            1 << 20,
            crate::storage::snapshot_file::Paced::new(file),
        ),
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
    let mut file = crate::storage::snapshot_file::Paced::new(fs::File::create(&tmp)?);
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
    write_snapshot_using(dir, meta, |output| {
        serde_json::to_writer(output, state).map_err(io::Error::other)
    })
}

/// One actual encoding pass into the existing integrity-sealed snapshot.
/// The caller may capture fixed typed metadata while bytes pass through; no
/// second serialization, full JSON buffer or snapshot-body read is required.
pub(crate) fn write_snapshot_using<T>(
    dir: &Path,
    meta: &Meta,
    encode: impl FnOnce(&mut dyn Write) -> io::Result<T>,
) -> io::Result<T> {
    fs::create_dir_all(dir)?;
    let tmp = dir.join("current.snap.tmp");
    let (file, captured) = encode_snapshot_file(fs::File::create(&tmp)?, meta, encode)?;
    fs::rename(&tmp, dir.join("current.snap"))?;
    fs::File::open(dir)?.sync_all()?;
    drop(file);
    Ok(captured)
}

/// Same byte-exact native header/body encoder, into an owned EMPTY file.
/// Caller owns publication/rename and its worker lease; no old file truncation.
pub(crate) fn encode_snapshot_file<T>(
    mut file: fs::File,
    meta: &Meta,
    encode: impl FnOnce(&mut dyn Write) -> io::Result<T>,
) -> io::Result<(fs::File, T)> {
    if file.metadata()?.len() != 0 || file.stream_position()? != 0 {
        return Err(io::Error::other(
            "snapshot encoder requires an empty owned file",
        ));
    }
    // Reserve the longest possible v2 header for this metadata. The
    // digest and actual length are known only after streaming the body.
    let reserved = snapshot_header_with_digest(meta, "0".repeat(64), u64::MAX)?;
    file.write_all(&reserved)?;
    let mut writer = HashingWriter {
        inner: io::BufWriter::with_capacity(
            1 << 20,
            crate::storage::snapshot_file::Paced::new(file),
        ),
        hash: snapshot_hasher(meta)?,
        len: 0,
    };
    let captured = encode(&mut writer)?;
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
    file.seek(SeekFrom::Start(0))?;
    Ok((file, captured))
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
