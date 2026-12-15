//! Test-node-only disk faults, consumed by the actual Raft WAL append path.
//!
//! Both the test feature and explicit process opt-in are required. The private
//! marker is in this WAL's directory, so a driver can fault one replica without
//! sharing process-global counters. No public API exposes fault injection.
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::path::Path;

use serde::{Deserialize, Serialize};

#[derive(Deserialize, Serialize)]
struct Fault {
    tag: String,
    remaining_records: usize,
    prefix_bytes: usize,
    errno: i32,
}

pub(super) fn take(dir: &Path) -> io::Result<Option<(usize, usize, i32)>> {
    if std::env::var_os("AGENTD_WAL_FAULTS").as_deref() != Some(std::ffi::OsStr::new("1")) {
        return Ok(None);
    }
    let path = dir.join("inject-write-fault.json");
    let file = match fs::File::open(&path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let mut bytes = Vec::new();
    file.take(4097).read_to_end(&mut bytes)?;
    if bytes.len() > 4096 {
        return Err(io::Error::other("WAL fault marker exceeds 4096 bytes"));
    }
    let fault: Fault = serde_json::from_slice(&bytes).map_err(io::Error::other)?;
    if fault.tag.is_empty()
        || fault.tag.len() > 128
        || !matches!(fault.errno, libc::EIO | libc::ENOSPC)
        || fault.remaining_records > 100
        || !(1..=64).contains(&fault.prefix_bytes)
    {
        return Err(io::Error::other("invalid WAL fault marker"));
    }
    fs::rename(path, dir.join("write-fault-armed.json"))?;
    Ok(Some((
        fault.remaining_records,
        fault.prefix_bytes,
        fault.errno,
    )))
}

pub(super) fn fired(dir: &Path, index: u64, prefix_bytes: usize, errno: i32) -> io::Result<()> {
    let armed = dir.join("write-fault-armed.json");
    // Unit tests can set the internal fault directly without a process marker.
    let body = match fs::read(&armed) {
        Ok(body) => body,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    let fault: Fault = serde_json::from_slice(&body).map_err(io::Error::other)?;
    let report = serde_json::json!({
        "tag": fault.tag, "index": index, "prefix_bytes": prefix_bytes, "errno": errno,
        "pid": std::process::id(), "site": "Wal::write_entries"
    });
    let mut file = OpenOptions::new()
        .create(true)
        .truncate(true)
        .write(true)
        .open(dir.join("write-fault-fired.json"))?;
    file.write_all(&serde_json::to_vec(&report).map_err(io::Error::other)?)?;
    file.sync_all()?;
    fs::remove_file(armed)
}
