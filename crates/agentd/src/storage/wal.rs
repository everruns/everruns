//! The write-ahead log: Raft's log, in segment files, with group commit.
//!
//! Records are `len: u32 | crc32: u32 | json(entry)`, appended to the active
//! segment `wal/<first-index>.seg`. A segment rolls at [`SEGMENT_BYTES`].
//! `append` only buffers; a flusher task fsyncs and then acknowledges every
//! append that reached the file before the fsync started, so one fsync covers
//! all sessions' steps that arrived meanwhile (group commit). Raft counts an
//! entry once a quorum has acknowledged it, which is when the shard acknowledges
//! the client.
//!
//! Only a compact disk index remains resident. Replication decodes records
//! off the Raft runtime; purging after snapshots bounds the index and disk backlog.
//!
//! Decisions (the storage proof, `wal_tests.rs`, found the first two):
//! - A rewrite (truncation) commits by a rename. It writes the whole log to
//!   `rewrite.tmp`, syncs it, renames it to `rewrite.ready` (the commit
//!   point), then replaces the segments. Open finishes a ready rewrite and
//!   drops a tmp one. It used to delete the segments before renaming the
//!   rewrite in, so a crash between the two left an empty log: every entry
//!   the node had acknowledged, gone.
//! - Open refuses a log with a hole. Only the active segment can end torn
//!   (a roll syncs the old one first), and its tail is cut so new records
//!   follow intact ones. A tear anywhere else is corruption, and loading
//!   the segments after it would hand Raft a log with a gap, which it
//!   cannot reason about; the node stops instead and is rebuilt from its
//!   peers.

use std::collections::BTreeMap;
use std::fmt::Debug;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufWriter, Read, Seek, SeekFrom, Write};
use std::ops::RangeBounds;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use openraft::storage::{LogFlushed, LogState, RaftLogStorage};
use openraft::{OptionalSend, RaftLogReader, StorageIOError};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use tokio::sync::Notify;

use crate::types::{Entry, LogId, StorageError, TypeConfig, Vote};

/// Segment size at which a new segment starts.
pub const SEGMENT_BYTES: u64 = 64 * 1024 * 1024;

/// Counters for the benchmark: how many fsyncs covered how many appends.
#[derive(Debug, Default, Clone, Copy, Serialize, Deserialize)]
pub struct WalStats {
    pub fsyncs: u64,
    pub entries: u64,
    pub appends: u64,
}

/// One coherent metrics sample, captured without making an async worker wait
/// behind disk I/O. Encoded backlog drives snapshots; resident payload drives
/// the memory ledger, so they must never be substituted for one another.
#[derive(Debug, Default, Clone, Copy)]
pub struct WalDiagnostics {
    pub stats: WalStats,
    pub held_bytes: u64,
    pub resident_bytes: u64,
}

/// A location pins its segment through purge/unlink and replacement rewrites.
/// Readers own a separate descriptor from the writer; seeking is serialized
/// only with readers of the same segment, on blocking workers.
#[derive(Clone)]
struct IndexedEntry {
    log_id: LogId,
    reader: Arc<Mutex<File>>,
    offset: u64,
    len: u32,
    crc: u32,
}

impl IndexedEntry {
    fn record_len(&self) -> u64 {
        8 + u64::from(self.len)
    }

    // THREAT[TM-FS-026]: retain the exact segment and recheck indexed identity.
    fn record(&self) -> io::Result<Vec<u8>> {
        let mut reader = self.reader.lock();
        reader.seek(SeekFrom::Start(self.offset))?;
        let mut header = [0u8; 8];
        reader.read_exact(&mut header)?;
        let len = u32::from_le_bytes(header[..4].try_into().map_err(io::Error::other)?);
        let crc = u32::from_le_bytes(header[4..].try_into().map_err(io::Error::other)?);
        if len != self.len || crc != self.crc {
            return Err(io::Error::other("WAL record header changed after indexing"));
        }
        let mut record = Vec::with_capacity(self.len as usize + 8);
        record.extend_from_slice(&header);
        record.resize(self.len as usize + 8, 0);
        reader.read_exact(&mut record[8..])?;
        if crc32fast::hash(&record[8..]) != self.crc {
            return Err(io::Error::other(
                "WAL record checksum changed after indexing",
            ));
        }
        Ok(record)
    }

    fn entry(&self) -> io::Result<Entry> {
        let record = self.record()?;
        let entry: Entry = serde_json::from_slice(&record[8..]).map_err(|e| {
            io::Error::other(format!(
                "intact WAL record is unreadable by this build: {e}"
            ))
        })?;
        if entry.log_id != self.log_id {
            return Err(io::Error::other(
                "WAL record identity changed after indexing",
            ));
        }
        Ok(entry)
    }
}

struct Segment {
    first: u64,
    path: PathBuf,
}

struct Inner {
    // Group fsync/diagnostics own Inner after their original Wal/caller drops.
    // Keep its native actor or recovery lease until I/O finishes, not merely
    // until the Raft handle disappears.
    #[cfg(unix)]
    _custody_lease: Option<crate::storage::custody::AppendCustody>,
    dir: PathBuf,
    entries: BTreeMap<u64, IndexedEntry>,
    /// Encoded disk backlog drives snapshot spacing, separately from memory.
    held: u64,
    active_reader: Arc<Mutex<File>>,
    segments: Vec<Segment>,
    writer: BufWriter<File>,
    written: u64,
    purged: Option<LogId>,
    vote: Option<Vote>,
    committed: Option<LogId>,
    /// When `committed` was last written to [`COMMITTED_FILE`].
    committed_saved: Option<std::time::Instant>,
    pending: Vec<Ack>,
    /// Once disk persistence fails, no caller may read the speculative map.
    failed: Option<String>,
    #[cfg(test)]
    fail_next_sync: bool,
    /// Successful records before a torn write, bytes of that record, errno.
    #[cfg(any(test, feature = "store-faults"))]
    write_fault: Option<(usize, usize, i32)>,
    #[cfg(test)]
    crash_at: Option<&'static str>,
    /// Size at which the active segment rolls ([`SEGMENT_BYTES`]).
    segment_bytes: u64,
    stats: WalStats,
}

/// Raft log storage over segment files. Cheap to clone; clones share state.
#[derive(Clone)]
pub struct Wal {
    #[cfg(unix)]
    custody: Option<crate::storage::custody::AppendCustody>,
    inner: Arc<Mutex<Inner>>,
    flush: Arc<Notify>,
    /// Keeps blocking writes in call order even if their async waiter is cancelled.
    io_gate: Arc<tokio::sync::Mutex<()>>,
    /// Lagging replicas cannot queue unbounded decoded reads or convoy writes.
    /// A blocking read owns its slot even after its async caller is cancelled.
    read_gate: Arc<tokio::sync::Semaphore>,
}

#[derive(Serialize, Deserialize, Default)]
struct Meta {
    purged: Option<LogId>,
    vote: Option<Vote>,
    committed: Option<LogId>,
}

fn io_err(error: impl std::error::Error + 'static) -> StorageError {
    StorageIOError::write_logs(openraft::AnyError::new(&error)).into()
}

fn segment_path(dir: &Path, first: u64) -> PathBuf {
    dir.join(format!("{first:020}.seg"))
}

fn encode(entry: &Entry) -> io::Result<Vec<u8>> {
    let payload = serde_json::to_vec(entry)?;
    let len = u32::try_from(payload.len()).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "WAL record exceeds its u32 length format",
        )
    })?;
    let mut record = Vec::with_capacity(payload.len() + 8);
    record.extend_from_slice(&len.to_le_bytes());
    record.extend_from_slice(&crc32fast::hash(&payload).to_le_bytes());
    record.extend_from_slice(&payload);
    Ok(record)
}

/// Rebuild offsets one record at a time, checking CRC and decoding before
/// discarding the temporary entry. An intact unknown command is never a tear.
fn read_segment(path: &Path) -> io::Result<(Vec<IndexedEntry>, u64)> {
    let reader = Arc::new(Mutex::new(File::open(path)?));
    let mut file = reader.lock();
    let bytes = file.metadata()?.len();
    let mut entries = Vec::new();
    let mut at = 0u64;
    while bytes.saturating_sub(at) >= 8 {
        let mut header = [0u8; 8];
        file.read_exact(&mut header)?;
        let len = u32::from_le_bytes(header[..4].try_into().map_err(io::Error::other)?);
        let crc = u32::from_le_bytes(header[4..].try_into().map_err(io::Error::other)?);
        if u64::from(len) > bytes - at - 8 {
            break;
        }
        let mut payload = vec![0u8; len as usize];
        file.read_exact(&mut payload)?;
        if crc32fast::hash(&payload) != crc {
            break;
        }
        let entry: Entry = serde_json::from_slice(&payload).map_err(|error| {
            io::Error::other(format!("{}: record at byte {at} is intact but unreadable by this build (written by a newer shard?): {error}", path.display()))
        })?;
        entries.push(IndexedEntry {
            log_id: entry.log_id,
            reader: reader.clone(),
            offset: at,
            len,
            crc,
        });
        at += 8 + u64::from(len);
    }
    Ok((entries, at))
}

fn sync_dir(dir: &Path) -> io::Result<()> {
    File::open(dir)?.sync_all()
}

/// Who waits for an append to be durable.
enum Ack {
    Raft(LogFlushed<TypeConfig>),
    #[cfg(test)]
    Test(tokio::sync::oneshot::Sender<io::Result<()>>),
}

impl Ack {
    fn done(self, result: io::Result<()>) {
        match self {
            Self::Raft(callback) => callback.log_io_completed(result),
            #[cfg(test)]
            Self::Test(tx) => {
                let _ = tx.send(result);
            }
        }
    }
}

/// The last committed index, written and fsynced at most once a second
/// (`Wal::save_committed`).
const COMMITTED_FILE: &str = "committed.json";

const REWRITE_TMP: &str = "rewrite.tmp";
const REWRITE_READY: &str = "rewrite.ready";

/// Finish a rewrite a crash interrupted: a ready one replaces every
/// segment, a tmp one never committed and is dropped.
fn recover_rewrite(dir: &Path) -> io::Result<()> {
    let ready = dir.join(REWRITE_READY);
    if ready.exists() {
        let (records, _) = read_segment(&ready)?;
        for entry in fs::read_dir(dir)? {
            let path = entry?.path();
            if path.extension().is_some_and(|ext| ext == "seg") {
                fs::remove_file(&path)?;
            }
        }
        let first = records.first().map(|entry| entry.log_id.index);
        match first {
            Some(first) => fs::rename(&ready, segment_path(dir, first))?,
            None => fs::remove_file(&ready)?,
        }
        sync_dir(dir)?;
    }
    match fs::remove_file(dir.join(REWRITE_TMP)) {
        Ok(()) => sync_dir(dir),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

/// Where a crash test may stop the log, as if the process died there.
#[cfg(test)]
pub(crate) mod crash {
    use std::cell::RefCell;
    use std::io;

    thread_local! {
        static ARMED: RefCell<Option<&'static str>> = const { RefCell::new(None) };
    }

    /// Stop at `point` the next time the log reaches it.
    pub(crate) fn arm(point: &'static str) {
        ARMED.with(|armed| *armed.borrow_mut() = Some(point));
    }

    pub(crate) fn point(name: &'static str) -> io::Result<()> {
        ARMED.with(|armed| {
            let mut armed = armed.borrow_mut();
            if *armed == Some(name) {
                *armed = None;
                return Err(io::Error::other(format!("crash at {name}")));
            }
            Ok(())
        })
    }
}

impl Wal {
    /// Open (or create) the WAL in `dir`, recovering intact records.
    pub fn open(dir: impl AsRef<Path>) -> io::Result<Self> {
        let dir = dir.as_ref().to_path_buf();
        fs::create_dir_all(&dir)?;
        recover_rewrite(&dir)?;
        let meta: Meta = match fs::read(dir.join("meta.json")) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(io::Error::other)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => Meta::default(),
            Err(error) => return Err(error),
        };
        let mut firsts: Vec<u64> = fs::read_dir(&dir)?
            .filter_map(|entry| entry.ok())
            .filter_map(|entry| {
                let name = entry.file_name().into_string().ok()?;
                name.strip_suffix(".seg")?.parse().ok()
            })
            .collect();
        firsts.sort_unstable();
        let mut entries = BTreeMap::new();
        let mut segments = Vec::new();
        let mut tail_len = 0;
        let mut active_tail = None;
        for (i, first) in firsts.iter().enumerate() {
            let path = segment_path(&dir, *first);
            let (records, intact) = read_segment(&path)?;
            for entry in records {
                entries.insert(entry.log_id.index, entry);
            }
            let is_last = i + 1 == firsts.len();
            if !is_last && intact != fs::metadata(&path)?.len() {
                return Err(io::Error::other(format!(
                    "segment {} is torn before the active one: the log has a hole",
                    path.display()
                )));
            }
            if is_last {
                // Validate the fsynced commit boundary before discarding a
                // torn tail. A corrupt committed record cannot be recovered
                // by treating it as an uncommitted append.
                active_tail = Some((path.clone(), intact));
                tail_len = intact;
            }
            segments.push(Segment {
                first: *first,
                path,
            });
        }
        if let Some(committed) = meta.committed
            && meta
                .purged
                .is_none_or(|purged| purged.index < committed.index)
            && entries.get(&committed.index).map(|entry| entry.log_id) != Some(committed)
        {
            return Err(io::Error::other(format!(
                "committed log entry {} is missing or corrupt",
                committed.index
            )));
        }
        if let Some((path, intact)) = active_tail {
            // Only the active segment may have an uncommitted torn suffix.
            let file = OpenOptions::new().write(true).open(&path)?;
            file.set_len(intact)?;
            file.sync_all()?;
        }
        if let Some(purged) = meta.purged {
            entries.retain(|index, _| *index > purged.index);
        }
        let committed = restart_committed(&dir, meta.committed, &entries);
        if segments.is_empty() {
            let first = meta.purged.map(|p| p.index + 1).unwrap_or(0);
            segments.push(Segment {
                first,
                path: segment_path(&dir, first),
            });
        }
        let Some(active) = segments.last() else {
            return Err(io::Error::other("the log has no segment"));
        };
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&active.path)?;
        sync_dir(&dir)?;
        let held = entries.values().map(IndexedEntry::record_len).sum();
        let active_reader = Arc::new(Mutex::new(File::open(&active.path)?));
        let wal = Self {
            #[cfg(unix)]
            custody: None,
            inner: Arc::new(Mutex::new(Inner {
                #[cfg(unix)]
                _custody_lease: None,
                dir,
                entries,
                held,
                active_reader,
                segments,
                writer: BufWriter::with_capacity(1 << 20, file),
                written: tail_len,
                purged: meta.purged,
                vote: meta.vote,
                committed,
                committed_saved: None,
                pending: Vec::new(),
                failed: None,
                #[cfg(test)]
                fail_next_sync: false,
                #[cfg(any(test, feature = "store-faults"))]
                write_fault: None,
                #[cfg(test)]
                crash_at: None,
                segment_bytes: SEGMENT_BYTES,
                stats: WalStats::default(),
            })),
            flush: Arc::new(Notify::new()),
            io_gate: Arc::new(tokio::sync::Mutex::new(())),
            read_gate: Arc::new(tokio::sync::Semaphore::new(2)),
        };
        wal.spawn_flusher();
        Ok(wal)
    }

    /// Configure only during construction, before cloning into Raft or
    /// exposing this writer. The ordinary WAL has no custody side effects.
    #[cfg(unix)]
    pub(crate) fn with_custody(mut self, custody: crate::storage::custody::AppendCustody) -> Self {
        self.inner.lock()._custody_lease = Some(custody.clone());
        self.custody = Some(custody);
        self
    }

    #[cfg(unix)]
    pub(crate) fn custody(&self) -> Option<&crate::storage::custody::AppendCustody> {
        self.custody.as_ref()
    }

    /// Startup checks only local index metadata here, not a full second WAL
    /// decode/buffer. The actual witnessed boundary entry is checked separately.
    #[cfg(unix)]
    pub(crate) async fn covers_local_prefix(&self, first: u64, last: u64) -> io::Result<bool> {
        if first > last {
            return Ok(true);
        }
        self.blocking(move |wal| {
            let inner = wal.inner.lock();
            inner.ensure_healthy()?;
            let mut next = first;
            for (&index, _) in inner.entries.range(first..=last) {
                if index != next {
                    return Ok(false);
                }
                if index == last {
                    return Ok(true);
                }
                next += 1;
            }
            Ok(false)
        })
        .await
    }

    /// Buffer `entries` and queue `ack` for the next group fsync.
    fn write_entries(&self, entries: impl IntoIterator<Item = Entry>, ack: Ack) -> io::Result<()> {
        let entries: Vec<_> = entries.into_iter().collect();
        #[cfg(unix)]
        if let Some(custody) = &self.custody {
            custody.validate(&entries)?;
        }
        let mut inner = self.inner.lock();
        inner.ensure_healthy()?;
        #[cfg(feature = "store-faults")]
        if let Some(fault) = crate::storage::wal_faults::take(&inner.dir)? {
            inner.write_fault = Some(fault);
        }
        let result = (|| -> io::Result<()> {
            for entry in entries {
                if inner.written >= inner.segment_bytes {
                    inner.roll(entry.log_id.index)?;
                }
                let record = encode(&entry)?;
                let location = IndexedEntry {
                    log_id: entry.log_id,
                    reader: inner.active_reader.clone(),
                    offset: inner.written,
                    len: u32::from_le_bytes(record[..4].try_into().map_err(io::Error::other)?),
                    crc: u32::from_le_bytes(record[4..8].try_into().map_err(io::Error::other)?),
                };
                #[cfg(any(test, feature = "store-faults"))]
                if let Some((remaining, bytes, errno)) = inner.write_fault {
                    if remaining == 0 {
                        inner.write_fault = None;
                        inner.writer.write_all(&record[..bytes.min(record.len())])?;
                        #[cfg(feature = "store-faults")]
                        {
                            inner.writer.flush()?;
                            inner.writer.get_ref().sync_data()?;
                            crate::storage::wal_faults::fired(
                                &inner.dir,
                                entry.log_id.index,
                                bytes.min(record.len()),
                                errno,
                            )?;
                        }
                        return Err(io::Error::from_raw_os_error(errno));
                    }
                    inner.write_fault = Some((remaining - 1, bytes, errno));
                }
                inner.writer.write_all(&record)?;
                inner.written += record.len() as u64;
                inner.stats.entries += 1;
                inner.held += record.len() as u64;
                if let Some(old) = inner.entries.insert(entry.log_id.index, location) {
                    inner.held -= old.record_len();
                }
            }
            inner.stats.appends += 1;
            inner.pending.push(ack);
            Ok(())
        })();
        if let Err(error) = result {
            inner.fence(&error);
            return Err(error);
        }
        drop(inner);
        self.flush.notify_one();
        Ok(())
    }

    async fn blocking<R: Send + 'static>(
        &self,
        action: impl FnOnce(Self) -> io::Result<R> + Send + 'static,
    ) -> io::Result<R> {
        let permit = self.io_gate.clone().lock_owned().await;
        let wal = self.clone();
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            action(wal)
        })
        .await
        .map_err(io::Error::other)?
    }

    pub async fn diagnostics(&self) -> io::Result<WalDiagnostics> {
        let inner = self.inner.clone();
        tokio::task::spawn_blocking(move || {
            let inner = inner.lock();
            WalDiagnostics {
                stats: inner.stats,
                held_bytes: inner.held,
                // B-tree node slack, segment handles and transient decodes
                // remain unaccounted, rather than mistaking disk bytes for RAM.
                resident_bytes: (inner.entries.len() * std::mem::size_of::<(u64, IndexedEntry)>()
                    + inner.writer.capacity()) as u64,
            }
        })
        .await
        .map_err(io::Error::other)
    }

    /// Encoded disk backlog after `index`, for snapshot and purge spacing.
    pub async fn held_after(&self, index: u64) -> io::Result<u64> {
        let inner = self.inner.clone();
        tokio::task::spawn_blocking(move || {
            inner
                .lock()
                .entries
                .range(index.saturating_add(1)..)
                .map(|(_, entry)| entry.record_len())
                .sum()
        })
        .await
        .map_err(io::Error::other)
    }

    /// The group-commit loop: fsync once for everything written so far, then
    /// acknowledge it all.
    fn spawn_flusher(&self) {
        let inner = Arc::downgrade(&self.inner);
        let notify = self.flush.clone();
        tokio::spawn(async move {
            loop {
                notify.notified().await;
                let Some(inner) = inner.upgrade() else { return };
                // The buffered flush, descriptor clone and mutex wait are disk
                // work too. Keep the whole batch off the heartbeat runtime, but
                // release Inner before fsync so new appends can form its next batch.
                let batch = inner.clone();
                if let Err(error) = tokio::task::spawn_blocking(move || flush_batch(&batch)).await {
                    let _ = tokio::task::spawn_blocking(move || {
                        inner.lock().fence(&io::Error::other(error));
                    })
                    .await;
                }
            }
        });
    }
}

/// The one in-flight group fsync. Appenders may keep filling the writer while
/// this descriptor is syncing; their callbacks stay for the next notification.
fn flush_batch(inner: &Mutex<Inner>) {
    let (file, callbacks, fail_sync) = {
        let mut guard = inner.lock();
        if guard.pending.is_empty() {
            return;
        }
        if let Err(error) = guard.ensure_healthy() {
            guard.fence(&error);
            return;
        }
        let flushed = guard.writer.flush();
        let file = flushed.and_then(|_| guard.writer.get_ref().try_clone());
        guard.stats.fsyncs += 1;
        #[cfg(test)]
        let fail_sync = std::mem::take(&mut guard.fail_next_sync);
        #[cfg(not(test))]
        let fail_sync = false;
        (file, std::mem::take(&mut guard.pending), fail_sync)
    };
    let t = std::time::Instant::now();
    let n = callbacks.len() as u64;
    let result = file.and_then(|file| {
        if fail_sync {
            return Err(io::Error::other("injected WAL sync error"));
        }
        let result = file.sync_data();
        crate::prof::add("fsync", t, 1);
        result
    });
    if let Err(error) = &result {
        inner.lock().fence(error);
    }
    crate::prof::add("fsync_callbacks", std::time::Instant::now(), n);
    for callback in callbacks {
        let result = match &result {
            Ok(()) => Ok(()),
            Err(error) => Err(io::Error::new(error.kind(), error.to_string())),
        };
        callback.done(result);
    }
}

fn write_committed(dir: &Path, committed: LogId) -> io::Result<()> {
    let tmp = dir.join("committed.json.tmp");
    let mut file = File::create(&tmp)?;
    file.write_all(&serde_json::to_vec(&committed)?)?;
    file.sync_all()?;
    fs::rename(&tmp, dir.join(COMMITTED_FILE))?;
    sync_dir(dir)
}

/// The commit index to restart with: the newer of the fsynced meta's and
/// the one [`COMMITTED_FILE`] holds, never past the last entry this log
/// holds (an unsynced index can be ahead of what reached the disk), and
/// with the term of the entry held at that index.
fn restart_committed(
    dir: &Path,
    meta: Option<LogId>,
    entries: &BTreeMap<u64, IndexedEntry>,
) -> Option<LogId> {
    let written: Option<LogId> = fs::read(dir.join(COMMITTED_FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok());
    let wanted = match (meta, written) {
        (Some(a), Some(b)) => Some(if b.index > a.index { b } else { a }),
        (a, b) => a.or(b),
    }?;
    if Some(wanted) == meta {
        return meta;
    }
    // The newer index came from the best-effort hint: use it only as far as
    // this log reaches, with the term of the entry it names.
    let index = entries
        .keys()
        .next_back()
        .map_or(wanted.index, |last| wanted.index.min(*last));
    match entries.get(&index) {
        Some(entry) => Some(entry.log_id),
        None => meta,
    }
}

impl Inner {
    #[cfg(test)]
    fn crash_point(&mut self, name: &'static str) -> io::Result<()> {
        if self.crash_at == Some(name) {
            self.crash_at = None;
            return Err(io::Error::other(format!("crash at {name}")));
        }
        crash::point(name)
    }

    #[cfg(not(test))]
    #[inline(always)]
    fn crash_point(&mut self, _name: &'static str) -> io::Result<()> {
        Ok(())
    }

    fn ensure_healthy(&self) -> io::Result<()> {
        match &self.failed {
            Some(reason) => Err(io::Error::other(format!(
                "WAL fenced after I/O failure: {reason}"
            ))),
            None => Ok(()),
        }
    }

    fn fence(&mut self, error: &io::Error) {
        let reason = self.failed.get_or_insert_with(|| error.to_string()).clone();
        for callback in std::mem::take(&mut self.pending) {
            callback.done(Err(io::Error::other(format!(
                "WAL fenced after I/O failure: {reason}"
            ))));
        }
    }

    fn save_meta(&self) -> io::Result<()> {
        let meta = Meta {
            purged: self.purged,
            vote: self.vote,
            committed: self.committed,
        };
        let tmp = self.dir.join("meta.json.tmp");
        let mut file = File::create(&tmp)?;
        file.write_all(&serde_json::to_vec(&meta)?)?;
        file.sync_all()?;
        fs::rename(&tmp, self.dir.join("meta.json"))?;
        sync_dir(&self.dir)
    }

    fn roll(&mut self, first: u64) -> io::Result<()> {
        self.writer.flush()?;
        self.writer.get_ref().sync_data()?;
        let path = segment_path(&self.dir, first);
        let file = OpenOptions::new().create(true).append(true).open(&path)?;
        self.crash_point("roll:created")?;
        sync_dir(&self.dir)?;
        self.active_reader = Arc::new(Mutex::new(File::open(&path)?));
        self.writer = BufWriter::with_capacity(1 << 20, file);
        self.written = 0;
        self.segments.push(Segment { first, path });
        Ok(())
    }

    /// Make everything written durable and acknowledge waiting appends.
    fn sync_now(&mut self) -> io::Result<()> {
        self.writer.flush()?;
        self.writer.get_ref().sync_data()?;
        for callback in std::mem::take(&mut self.pending) {
            callback.done(Ok(()));
        }
        Ok(())
    }

    /// Copy indexed records to one replacement segment without decoding or
    /// reserializing them. Retarget offsets only after the durable commit point.
    fn rewrite_all(&mut self) -> io::Result<()> {
        self.sync_now()?;
        let first = self
            .entries
            .keys()
            .next()
            .copied()
            .unwrap_or_else(|| self.purged.map(|p| p.index + 1).unwrap_or(0));
        let tmp = self.dir.join(REWRITE_TMP);
        let ready = self.dir.join(REWRITE_READY);
        let mut file = BufWriter::new(File::create(&tmp)?);
        let mut written = 0;
        for entry in self.entries.values() {
            let record = entry.record()?;
            written += record.len() as u64;
            file.write_all(&record)?;
        }
        file.flush()?;
        file.get_ref().sync_all()?;
        self.crash_point("rewrite:tmp-synced")?;
        // The commit point: from here a crash finishes the rewrite on open.
        fs::rename(&tmp, &ready)?;
        sync_dir(&self.dir)?;
        self.crash_point("rewrite:ready")?;
        let retired = std::mem::take(&mut self.segments);
        for segment in retired {
            fs::remove_file(&segment.path)?;
            self.crash_point("rewrite:segment-removed")?;
        }
        let path = segment_path(&self.dir, first);
        fs::rename(&ready, &path)?;
        sync_dir(&self.dir)?;
        self.writer =
            BufWriter::with_capacity(1 << 20, OpenOptions::new().append(true).open(&path)?);
        let reader = Arc::new(Mutex::new(File::open(&path)?));
        let mut offset = 0;
        for entry in self.entries.values_mut() {
            entry.reader = reader.clone();
            entry.offset = offset;
            offset += entry.record_len();
        }
        self.active_reader = reader;
        self.segments.push(Segment { first, path });
        self.written = written;
        Ok(())
    }
}

impl Wal {
    /// Select a prefix from the encoded index before decoding. Replication's
    /// network budget must not repeatedly decode the suffix it cannot send.
    async fn read_indexed(
        &self,
        bounds: (std::ops::Bound<u64>, std::ops::Bound<u64>),
        budget: Option<u64>,
    ) -> io::Result<Vec<Entry>> {
        let read_slot = self
            .read_gate
            .clone()
            .acquire_owned()
            .await
            .map_err(io::Error::other)?;
        // Flush and capture one coherent indexed view in mutation order. Once
        // pinned, old segments are immutable except for appending beyond their
        // indexed offsets: purge unlinks them and truncate renames replacements.
        // Openraft's independent replication readers may decode that view while
        // another task appends, votes, purges or replaces the current log.
        let mutation = self.io_gate.clone().lock_owned().await;
        let wal = self.clone();
        tokio::task::spawn_blocking(move || {
            let _read_slot = read_slot;
            let mut inner = wal.inner.lock();
            inner.ensure_healthy()?;
            if let Err(error) = inner.writer.flush() {
                inner.fence(&error);
                return Err(error);
            }
            let mut locations = Vec::new();
            let mut bytes = 0u64;
            for (_, entry) in inner.entries.range(bounds) {
                let next = bytes.saturating_add(entry.record_len());
                // A first oversized entry must make progress, matching the
                // network's existing admission rule for an older log.
                if !locations.is_empty() && budget.is_some_and(|limit| next > limit) {
                    break;
                }
                bytes = next;
                locations.push(entry.clone());
            }
            drop(inner);
            // Disk seeks and JSON decoding can take far longer than selecting
            // the index. Never retain the write-order gate during that work.
            drop(mutation);
            let result = locations
                .iter()
                .map(IndexedEntry::entry)
                .collect::<io::Result<Vec<_>>>();
            let mut inner = wal.inner.lock();
            if let Err(error) = &result {
                inner.fence(error);
            }
            inner.ensure_healthy()?;
            result
        })
        .await
        .map_err(io::Error::other)?
    }
}

impl RaftLogReader<TypeConfig> for Wal {
    async fn try_get_log_entries<RB: RangeBounds<u64> + Clone + Debug + OptionalSend>(
        &mut self,
        range: RB,
    ) -> Result<Vec<Entry>, StorageError> {
        // Full reads serve apply/recovery and must preserve the entire range.
        let bounds = (range.start_bound().cloned(), range.end_bound().cloned());
        self.read_indexed(bounds, None).await.map_err(io_err)
    }

    async fn limited_get_log_entries(
        &mut self,
        start: u64,
        end: u64,
    ) -> Result<Vec<Entry>, StorageError> {
        use std::ops::Bound::{Excluded, Included};
        self.read_indexed(
            (Included(start), Excluded(end)),
            Some(crate::network::APPEND_BUDGET_BYTES as u64),
        )
        .await
        .map_err(io_err)
    }
}

impl RaftLogStorage<TypeConfig> for Wal {
    type LogReader = Self;

    async fn get_log_state(&mut self) -> Result<LogState<TypeConfig>, StorageError> {
        self.blocking(move |wal| {
            let inner = wal.inner.lock();
            inner.ensure_healthy()?;
            let last = inner
                .entries
                .iter()
                .next_back()
                .map(|(_, entry)| entry.log_id)
                .or(inner.purged);
            Ok(LogState {
                last_purged_log_id: inner.purged,
                last_log_id: last,
            })
        })
        .await
        .map_err(io_err)
    }

    async fn get_log_reader(&mut self) -> Self::LogReader {
        self.clone()
    }

    async fn save_vote(&mut self, vote: &Vote) -> Result<(), StorageError> {
        let vote = *vote;
        self.blocking(move |wal| {
            let mut inner = wal.inner.lock();
            inner.ensure_healthy()?;
            inner.vote = Some(vote);
            if let Err(error) = inner.save_meta() {
                inner.fence(&error);
                return Err(error);
            }
            Ok(())
        })
        .await
        .map_err(|error| StorageIOError::write_vote(openraft::AnyError::new(&error)).into())
    }

    async fn read_vote(&mut self) -> Result<Option<Vote>, StorageError> {
        self.blocking(move |wal| {
            let inner = wal.inner.lock();
            inner.ensure_healthy()?;
            Ok(inner.vote)
        })
        .await
        .map_err(io_err)
    }

    async fn save_committed(&mut self, committed: Option<LogId>) -> Result<(), StorageError> {
        // Not written on every commit: the state machine rebuilds from the
        // snapshot plus the log, and Raft re-learns the commit index.
        //
        // Decision: but it is written down, at most once a second and
        // with a file and directory sync. A node that restarts with a stale
        // commit index applies its own log only when its leader's commit
        // reaches it, and Raft then reads and applies the whole range in one
        // batch. On EKS
        // (runs 43747035567 and 43942107229) that was some 18 000 entries
        // on top of the restored state, and the node was killed out of
        // memory five times before it caught up. With the index on disk,
        // Raft re-applies the log at startup 64 entries at a time. A lost
        // write only makes the index older, which is the old behaviour.
        // The lock can wait behind a rolling segment or rewrite. Serialize
        // the entire hint update on blocking workers, including after a caller
        // cancels its waiter, so an older write cannot replace a newer hint.
        self.blocking(move |wal| {
            let write = {
                let mut inner = wal.inner.lock();
                inner.ensure_healthy()?;
                inner.committed = committed;
                let due = inner
                    .committed_saved
                    .is_none_or(|at| at.elapsed() >= std::time::Duration::from_secs(1));
                if due {
                    inner.committed_saved = Some(std::time::Instant::now());
                }
                due.then(|| inner.dir.clone())
            };
            if let (Some(dir), Some(committed)) = (write, committed) {
                // Best effort: the index is a hint, so a failed write is not an error.
                let _ = write_committed(&dir, committed);
            }
            Ok(())
        })
        .await
        .map_err(io_err)
    }

    async fn read_committed(&mut self) -> Result<Option<LogId>, StorageError> {
        self.blocking(move |wal| {
            let inner = wal.inner.lock();
            inner.ensure_healthy()?;
            Ok(inner.committed)
        })
        .await
        .map_err(io_err)
    }

    async fn append<I>(
        &mut self,
        entries: I,
        callback: LogFlushed<TypeConfig>,
    ) -> Result<(), StorageError>
    where
        I: IntoIterator<Item = Entry> + OptionalSend,
        I::IntoIter: OptionalSend,
    {
        let entries: Vec<_> = entries.into_iter().collect();
        let started = std::time::Instant::now();
        let result = self
            .blocking(move |wal| wal.write_entries(entries, Ack::Raft(callback)))
            .await
            .map_err(io_err);
        crate::prof::add("wal_append", started, 1);
        result
    }

    async fn truncate(&mut self, log_id: LogId) -> Result<(), StorageError> {
        self.blocking(move |wal| {
            let mut inner = wal.inner.lock();
            inner.ensure_healthy()?;
            let dropped: u64 = inner
                .entries
                .split_off(&log_id.index)
                .values()
                .map(IndexedEntry::record_len)
                .sum();
            inner.held -= dropped;
            if let Err(error) = inner.rewrite_all() {
                inner.fence(&error);
                return Err(error);
            }
            Ok(())
        })
        .await
        .map_err(io_err)
    }

    async fn purge(&mut self, log_id: LogId) -> Result<(), StorageError> {
        let started = std::time::Instant::now();
        #[cfg(unix)]
        if let Some(custody) = &self.custody {
            custody.wait_primary(log_id).await.map_err(io_err)?;
        }
        let result = self
            .blocking(move |wal| {
                let mut inner = wal.inner.lock();
                inner.ensure_healthy()?;
                let result = (|| -> io::Result<()> {
                    inner.sync_now()?;
                    inner.purged = Some(log_id);
                    inner.save_meta()?;
                    inner.crash_point("purge:meta-saved")?;
                    let kept = inner.entries.split_off(&(log_id.index + 1));
                    let dropped: u64 = std::mem::replace(&mut inner.entries, kept)
                        .values()
                        .map(IndexedEntry::record_len)
                        .sum();
                    inner.held -= dropped;
                    // A segment is wholly purged when the next one starts at or before
                    // the first entry we keep.
                    while inner.segments.len() > 1 && inner.segments[1].first <= log_id.index + 1 {
                        let segment = inner.segments.remove(0);
                        let _ = fs::remove_file(&segment.path);
                    }
                    Ok(())
                })();
                if let Err(error) = &result {
                    inner.fence(error);
                }
                result
            })
            .await
            .map_err(io_err);
        crate::prof::add("wal_purge", started, 1);
        result
    }
}

#[cfg(test)]
pub(crate) mod tests;
