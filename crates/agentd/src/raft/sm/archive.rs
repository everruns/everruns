//! Copies of a shard's snapshots in the object store: the leader's
//! archiver, and what names each copy (split from `sm.rs`).

use everruns_contracts::error_causes::WithCauses as _;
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
    #[cfg(unix)]
    native: Option<(
        crate::storage::custody::Checkpoints,
        Arc<crate::storage::custody::CapturedCheckpoint>,
    )>,
}

impl Copy {
    async fn publish(&self, store: &crate::store::Store, shard: u32) -> anyhow::Result<()> {
        #[cfg(unix)]
        if let Some((custody, image)) = &self.native {
            return custody.publish(image.clone()).await;
        }
        store
            .put_snapshot_file(
                shard,
                &self.id,
                self.inc,
                self.index,
                self.clock_ms,
                &self.file,
                &self.packs,
            )
            .await
    }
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

/// Packs named by live sessions or retained deleted history, sorted once each.
pub(crate) fn packs_in(state: &ShardState) -> Vec<crate::packs::PackId> {
    let mut packs: Vec<_> = state
        .sessions
        .values()
        .flat_map(|s| s.segments.iter())
        .chain(
            state
                .deleted_history
                .values()
                .flat_map(|s| s.segments.iter()),
        )
        .filter_map(|seg| seg.pack)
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
        #[serde(default)]
        deleted_history: HashMap<String, ScanSession>,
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
        .chain(scan.deleted_history.into_values())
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
            #[cfg(unix)]
            let custody = shared.custody_checkpoints.get().cloned();
            let read = tokio::task::spawn_blocking(move || {
                let Some((meta, file)) = open_snapshot_file(&dir)? else {
                    return Ok(None);
                };
                let stamp = match known {
                    Some(stamp) if stamp.id == meta.snapshot_id => stamp,
                    _ => {
                        #[cfg(unix)]
                        if let Some(custody) = custody {
                            // Do not reread a native snapshot body just because
                            // leadership changed during stamp publication.
                            let Ok((inc, clock_ms)) = custody.boundary(&meta) else {
                                custody.request_refresh(&meta);
                                return Ok(None);
                            };
                            SnapshotStamp {
                                id: meta.snapshot_id.clone(),
                                inc,
                                clock_ms,
                                packs: Vec::new(),
                            }
                        } else {
                            scan_snapshot_file(&meta.snapshot_id, &file)?
                        }
                        #[cfg(not(unix))]
                        scan_snapshot_file(&meta.snapshot_id, &file)?
                    }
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
                    #[cfg(unix)]
                    let held = if let Some(custody) = shared.custody_checkpoints.get() {
                        custody.covered(index).await.unwrap_or(false)
                    } else {
                        held
                    };
                    if !held {
                        shared.archive(&meta, file, stamp.packs, stamp.inc, stamp.clock_ms);
                    }
                }
                Ok(Ok(None)) => {}
                Ok(Err(error)) => {
                    tracing::warn!(error = %error.with_causes(), "reading the snapshot to copy failed")
                }
                Err(error) => {
                    tracing::warn!(error = %error.with_causes(), "reading the snapshot to copy failed")
                }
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
        #[cfg(unix)]
        let native = match self.custody_checkpoints.get() {
            Some(custody) => match custody.image(meta) {
                Ok(image) => Some((custody.clone(), image)),
                Err(_) => {
                    custody.request_refresh(meta);
                    tracing::warn!(
                        index = meta.last_log_id.map(|log| log.index),
                        "native archive awaits a witnessed local checkpoint"
                    );
                    return;
                }
            },
            None => None,
        };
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
            #[cfg(unix)]
            native,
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
                    result = copy.publish(&store, shard) => result,
                    _ = generation.changed() => continue,
                };
                if copy.generation != *generation.borrow() {
                    continue;
                }
                if let Err(error) = result {
                    tracing::warn!(error = %error.with_causes(), index = copy.index, "snapshot copy to the object store failed; trying again");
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::packs::{PACK_GRACE, PackBuilder, PackId};
    use crate::store::Store;
    use everruns_contracts::typed_id::{MessageId, SessionId, TurnId};
    use everruns_core::events::{Event, EventContext, SessionActivatedData};
    use std::time::Duration;

    #[tokio::test]
    async fn deleted_history_packs_survive_reopen_file_scan_and_snapshot_gc() {
        let store = Store::open("memory://").unwrap();
        let session = SessionId::new();
        let mut event = Event::new(
            session,
            EventContext::default(),
            SessionActivatedData {
                turn_id: TurnId::new(),
                input_message_id: MessageId::new(),
            },
        );
        event.sequence = Some(1);
        let mut pack = PackBuilder::new(PackId::new(0, 0, 1));
        let retained = pack.add(std::slice::from_ref(&event), 0).unwrap();
        store.put_pack(pack).await.unwrap();
        let mut pack = PackBuilder::new(PackId::new(0, 0, 1));
        let orphan = pack.add(&[event], 0).unwrap();
        store.put_pack(pack).await.unwrap();
        let mut state = ShardState::default();
        state.deleted.insert(session);
        state.deleted_history.insert(
            session,
            crate::deleted_history::DeletedHistory {
                tenant: Some("org".into()),
                segments: vec![retained, retained],
                through: 1,
                ..Default::default()
            },
        );
        let expected = vec![retained.pack.unwrap()];
        assert_eq!(
            packs_in(&state),
            expected,
            "retained-only references are deduplicated"
        );
        let dir = tempfile::tempdir().unwrap();
        let shared = Shared::new(store.clone(), 0);
        let machine = super::super::StateMachine::open(dir.path(), shared).unwrap();
        let meta = Meta {
            last_log_id: None,
            last_membership: Default::default(),
            snapshot_id: "deleted-history".into(),
        };
        machine.write_current_from(&meta, &state).unwrap();
        drop(machine);
        let reopened = Shared::new(store.clone(), 0);
        let _machine = super::super::StateMachine::open(dir.path(), reopened.clone()).unwrap();
        assert_eq!(
            reopened.snapshot_stamp.lock().as_ref().unwrap().packs,
            expected
        );
        let (_, file) = open_snapshot_file(dir.path()).unwrap().unwrap();
        let scanned = scan_snapshot_file(&meta.snapshot_id, &file).unwrap();
        assert_eq!(
            scanned.packs, expected,
            "fallback scanning retains the same references"
        );
        // No explicit custody pin: this tests the archived snapshot sidecar itself.
        store
            .put_snapshot_file(
                0,
                &meta.snapshot_id,
                0,
                10,
                crate::node::now_ms(),
                &file,
                &scanned.packs,
            )
            .await
            .unwrap();
        let window = Duration::from_secs(3600);
        let later = crate::node::now_ms() + (window + PACK_GRACE).as_millis() as i64 + 60_000;
        let swept = store.sweep_packs(window, later).await.unwrap();
        assert_eq!(swept.skipped, None);
        assert_eq!((swept.deleted, swept.kept), (1, 1));
        assert!(store.load(session, &[retained], 1, 1).await.is_ok());
        assert!(store.load(session, &[orphan], 1, 1).await.is_err());
    }
}
