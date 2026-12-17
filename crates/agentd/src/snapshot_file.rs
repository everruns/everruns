//! Writing a snapshot file without stalling the node's Raft log.
//!
//! Decision: a snapshot file is flushed to disk as it is written, a few
//! megabytes at a time, not once at the end. A node's snapshot and its Raft
//! log (`wal.rs`) share one disk, and the log fsyncs before every append is
//! acknowledged. Written whole and then synced, a snapshot put tens of
//! megabytes of dirty pages ahead of the log's next fsync, which waited for
//! all of them: on a gp3 volume (125 MB/s) a follower missed the leader's
//! 300 ms append deadline for 0.3 to 2 seconds at every snapshot it built
//! (the production data plane, 2026-12-05: about 150 stalls a day per follower,
//! one snapshot interval apart). Flushed every [`FLUSH_EVERY`] bytes, the
//! log waits behind at most that much.

use std::io::{self, Write};

/// Bytes of snapshot written between flushes: about 30 ms of a gp3
/// volume's baseline throughput.
pub(crate) const FLUSH_EVERY: u64 = 4 << 20;

/// A file that can push its written data to disk.
pub(crate) trait SyncData {
    fn sync_data(&mut self) -> io::Result<()>;
}

impl SyncData for std::fs::File {
    fn sync_data(&mut self) -> io::Result<()> {
        std::fs::File::sync_data(self)
    }
}

/// A writer that flushes its file to disk every `every` bytes.
pub(crate) struct Paced<W> {
    inner: W,
    every: u64,
    since: u64,
}

impl<W: Write + SyncData> Paced<W> {
    pub(crate) fn new(inner: W) -> Self {
        Self::every(inner, FLUSH_EVERY)
    }

    fn every(inner: W, every: u64) -> Self {
        Self {
            inner,
            every: every.max(1),
            since: 0,
        }
    }

    /// The file, with what was written since the last flush not yet synced.
    pub(crate) fn into_inner(self) -> W {
        self.inner
    }
}

impl<W: Write + SyncData> Write for Paced<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        // Never past the next flush point, so one large write is paced too.
        let room = (self.every - self.since).min(buf.len() as u64) as usize;
        let written = self.inner.write(&buf[..room])?;
        self.since += written as u64;
        if self.since >= self.every {
            self.inner.flush()?;
            self.inner.sync_data()?;
            self.since = 0;
        }
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Records the bytes written and where each sync fell.
    #[derive(Default)]
    struct Disk {
        bytes: Vec<u8>,
        synced_at: Vec<usize>,
    }

    impl Write for Disk {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.bytes.extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl SyncData for Disk {
        fn sync_data(&mut self) -> io::Result<()> {
            self.synced_at.push(self.bytes.len());
            Ok(())
        }
    }

    #[test]
    fn a_snapshot_is_synced_every_few_megabytes_as_it_is_written() {
        let data: Vec<u8> = (0..10_000u32).map(|i| i as u8).collect();
        // Buffered as the snapshot builder writes, and in one call as an
        // installed snapshot is.
        let mut buffered = io::BufWriter::with_capacity(1024, Paced::every(Disk::default(), 4096));
        buffered.write_all(&data).unwrap();
        let buffered = buffered.into_inner().map_err(|e| e.into_error()).unwrap();
        let mut whole = Paced::every(Disk::default(), 4096);
        whole.write_all(&data).unwrap();

        for disk in [buffered.into_inner(), whole.into_inner()] {
            assert_eq!(disk.bytes, data);
            assert_eq!(disk.synced_at, vec![4096, 8192]);
        }
    }
}
