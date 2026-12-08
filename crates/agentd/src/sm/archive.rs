//! Copies of a shard's snapshots in the object store: the leader's
//! archiver, and what names each copy (split from `sm.rs`).

use std::collections::HashMap;
use std::fs;
use std::io;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use tokio::sync::watch;

use super::{Meta, Shared, open_snapshot_file};
use crate::state::ShardState;

/// One snapshot copy waiting for the object store.
#[derive(Clone)]
pub(crate) struct Copy {
    pub(crate) generation: u64,
    pub(crate) id: String,
    pub(crate) inc: u64,
    pub(crate) index: u64,
    pub(crate) clock_ms: i64,
    /// The snapshot file as stored (header and body), open: a newer
    /// snapshot replacing `current.snap` does not change these bytes.
    pub(crate) file: Arc<fs::File>,
    /// The packs its sessions' segments name (`packs.rs` sidecar).
    pub(crate) packs: Arc<Vec<crate::packs::PackId>>,
}

/// Snapshot copies to the object store: one in flight, the newest waiting.
pub(crate) struct Archiver {
    pub(crate) busy: std::sync::atomic::AtomicBool,
    pub(crate) next: parking_lot::Mutex<Option<Copy>>,
    pub(crate) generation: watch::Sender<u64>,
}

impl Default for Archiver {
    fn default() -> Self {
        Self {
            busy: Default::default(),
            next: Default::default(),
            generation: watch::channel(0).0,
        }
    }
}

/// What an archived copy of one snapshot is named by, and the packs its
/// sidecar keeps (`packs.rs`).
#[derive(Clone, Debug)]
pub(crate) struct SnapshotStamp {
    pub(crate) id: String,
    pub(crate) inc: u64,
    pub(crate) clock_ms: i64,
    pub(crate) packs: Vec<crate::packs::PackId>,
}

impl SnapshotStamp {
    pub(crate) fn of(id: &str, state: &ShardState) -> Self {
        Self {
            id: id.to_owned(),
            inc: state.incarnation,
            clock_ms: state.clock_ms,
            packs: packs_in(state),
        }
    }
}

/// The packs a shard state's sessions name, sorted, once each.
pub(crate) fn packs_in(state: &ShardState) -> Vec<crate::packs::PackId> {
    let mut packs: Vec<_> = state
        .sessions
        .values()
        .flat_map(|s| s.segments.iter().filter_map(|seg| seg.pack))
        .collect();
    packs.sort_unstable();
    packs.dedup();
    packs
}

/// Name a stored snapshot's copy by streaming through its file, holding
/// only the names: for a snapshot this process did not decode or build.
fn scan_snapshot_file(id: &str, file: &fs::File) -> io::Result<SnapshotStamp> {
    use std::io::{Read, Seek, SeekFrom};
    #[derive(serde::Deserialize)]
    struct Scan {
        #[serde(default)]
        incarnation: u64,
        #[serde(default)]
        clock_ms: i64,
        #[serde(default)]
        sessions: HashMap<String, ScanSession>,
    }
    #[derive(serde::Deserialize)]
    struct ScanSession {
        #[serde(default)]
        segments: Vec<ScanSeg>,
    }
    #[derive(serde::Deserialize)]
    struct ScanSeg {
        #[serde(rename = "p", default)]
        pack: Option<crate::packs::PackId>,
    }
    let mut file = file.try_clone()?;
    file.seek(SeekFrom::Start(0))?;
    let mut input = io::BufReader::with_capacity(1 << 20, file);
    let mut header = Vec::new();
    io::BufRead::read_until(&mut (&mut input).take(64 * 1024), b'\n', &mut header)?;
    let scan: Scan = serde_json::from_reader(input)?;
    let mut packs: Vec<_> = scan
        .sessions
        .into_values()
        .flat_map(|s| s.segments.into_iter().filter_map(|seg| seg.pack))
        .collect();
    packs.sort_unstable();
    packs.dedup();
    Ok(SnapshotStamp {
        id: id.to_owned(),
        inc: scan.incarnation,
        clock_ms: scan.clock_ms,
        packs,
    })
}

impl Shared {
    /// The ship loop's view of whether this replica leads. A replica that
    /// starts leading copies its current snapshot: the log it ships starts
    /// after that snapshot when the snapshot purged entries it had not
    /// shipped (`ship.rs`), and restore needs a copy at or past that gap.
    pub fn set_leading(self: &Arc<Self>, leading: bool) {
        if !leading {
            self.leading.store(false, Ordering::Release);
            let mut next = self.archiver.next.lock();
            next.take();
            self.archiver
                .generation
                .send_modify(|generation| *generation += 1);
            return;
        }
        if self.leading.swap(true, Ordering::Relaxed) {
            return;
        }
        let Some(dir) = self.snapshot_dir.get().cloned() else {
            return;
        };
        let shared = self.clone();
        tokio::spawn(async move {
            let known = shared.snapshot_stamp.lock().clone();
            let read = tokio::task::spawn_blocking(move || {
                let Some((meta, file)) = open_snapshot_file(&dir)? else {
                    return Ok(None);
                };
                let stamp = match known {
                    Some(stamp) if stamp.id == meta.snapshot_id => stamp,
                    _ => scan_snapshot_file(&meta.snapshot_id, &file)?,
                };
                io::Result::Ok(Some((meta, file, stamp)))
            })
            .await;
            match read {
                Ok(Ok(Some((meta, file, stamp)))) => {
                    let index = meta.last_log_id.map_or(0, |id| id.index);
                    // Decision: a new leader skips a snapshot the store
                    // already holds. After a restart the copy is usually
                    // there already, and copying it again read the whole
                    // file into memory while the node was starting.
                    let held =
                        shared
                            .store
                            .snapshot_copies(shared.shard)
                            .await
                            .is_ok_and(|copies| {
                                copies
                                    .iter()
                                    .any(|c| c.inc == stamp.inc && c.index == index)
                            });
                    if !held {
                        shared.archive(&meta, file, stamp.packs, stamp.inc, stamp.clock_ms);
                    }
                }
                Ok(Ok(None)) => {}
                Ok(Err(error)) => {
                    tracing::warn!(%error, "reading the snapshot to copy failed")
                }
                Err(error) => tracing::warn!(%error, "reading the snapshot to copy failed"),
            }
        });
    }

    /// Copy a snapshot to the object store; best effort, and only while
    /// this replica leads. It streams `file` (the stored snapshot, open)
    /// instead of holding its bytes.
    ///
    /// Decision: the leader's copies only, one upload at a time, and the
    /// newest snapshot waiting replaces an older one. Every replica's
    /// snapshot of a shard is the same state and restore takes the newest
    /// copy whoever wrote it, so three copies bought nothing and tripled
    /// the upload. In EKS run 43827766384 all nine nodes uploaded a whole
    /// shard state every few minutes through a NAT whose burst ran out, and
    /// once S3 slowed every spawned upload held its snapshot in memory
    /// until it finished or failed. Now a node holds at most two.
    ///
    /// Decision: a failed upload is tried again (backing off to 10 s, the shipping cadence) until
    /// it lands or a newer snapshot replaces it. While the object store is
    /// down the shard still snapshots and purges its log, and the shipper
    /// can then only ship from past the purge (`ship.rs`); restore bridges
    /// that gap with an archived snapshot at or past it. A copy given up
    /// on left the shipped log with a hole no snapshot covered, and the
    /// shard could not be rebuilt (10-minute store outage on the Mac mini,
    /// 2026-11-24: "shipped log ... has a hole: 565 to 1025").
    pub(crate) fn archive(
        &self,
        meta: &Meta,
        file: fs::File,
        packs: Vec<crate::packs::PackId>,
        inc: u64,
        clock_ms: i64,
    ) {
        if !self.leading.load(Ordering::Relaxed) {
            return;
        }
        let mut next = self.archiver.next.lock();
        if !self.leading.load(Ordering::Acquire) {
            return;
        }
        *next = Some(Copy {
            generation: *self.archiver.generation.borrow(),
            id: meta.snapshot_id.clone(),
            inc,
            index: meta.last_log_id.map_or(0, |id| id.index),
            clock_ms,
            file: Arc::new(file),
            packs: Arc::new(packs),
        });
        drop(next);
        if self.archiver.busy.swap(true, Ordering::AcqRel) {
            return;
        }
        let (archiver, store, shard) = (self.archiver.clone(), self.store.clone(), self.shard);
        let mut generation = archiver.generation.subscribe();
        tokio::spawn(async move {
            let mut backoff = std::time::Duration::from_secs(1);
            loop {
                generation.borrow_and_update();
                let next = archiver.next.lock().take();
                let Some(copy) = next else {
                    archiver.busy.store(false, Ordering::Release);
                    // A copy queued after the take and before the store
                    // went unseen: go on unless another upload took it.
                    if archiver.next.lock().is_none() || archiver.busy.swap(true, Ordering::AcqRel)
                    {
                        break;
                    }
                    continue;
                };
                if copy.generation != *generation.borrow() {
                    continue;
                }
                let result = tokio::select! {
                    result = store.put_snapshot_file(
                        shard,
                        &copy.id,
                        copy.inc,
                        copy.index,
                        copy.clock_ms,
                        &copy.file,
                        &copy.packs,
                    ) => result,
                    _ = generation.changed() => continue,
                };
                if copy.generation != *generation.borrow() {
                    continue;
                }
                if let Err(error) = result {
                    tracing::warn!(%error, index = copy.index, "snapshot copy to the object store failed; trying again");
                    {
                        let mut next = archiver.next.lock();
                        if next.is_none() {
                            *next = Some(copy);
                        }
                    }
                    tokio::select! {
                        _ = tokio::time::sleep(backoff) => {},
                        _ = generation.changed() => {},
                    }
                    backoff = (backoff * 2).min(std::time::Duration::from_secs(10));
                } else {
                    backoff = std::time::Duration::from_secs(1);
                }
            }
        });
    }
}
