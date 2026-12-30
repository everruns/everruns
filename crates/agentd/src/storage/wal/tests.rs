//! The storage proof for the write-ahead log: what a crash can leave on
//! disk, and what the log must still hold after it.
//!
//! The crash model: the process dies at any point. Bytes not yet fsynced may
//! be lost, and a record being written may be cut anywhere (a torn tail).
//! Named crash points (`crash::arm`) stop the log between the steps of a
//! multi-file change (a rewrite, a roll, a purge). After every crash the log
//! is reopened and checked:
//! - every acknowledged entry is there, unchanged;
//! - the entries form one run with no hole;
//! - nothing appears that was never appended;
//! - new appends after recovery survive the next crash too.
//!
//! Each seeded run is deterministic: a failing seed replays exactly.

use std::collections::BTreeMap;
use std::path::Path;

use openraft::storage::RaftLogStorage;
use openraft::{CommittedLeaderId, RaftLogReader};

use super::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn a_slow_wal_write_does_not_block_the_raft_runtime() {
    let dir = tempfile::tempdir().unwrap();
    let wal = Wal::open(dir.path()).unwrap();
    let (locked_tx, locked_rx) = tokio::sync::oneshot::channel();
    let inner = wal.inner.clone();
    let held = tokio::task::spawn_blocking(move || {
        let _guard = inner.lock();
        let _ = locked_tx.send(());
        std::thread::sleep(std::time::Duration::from_millis(900));
    });
    locked_rx.await.unwrap();

    let mut writer = wal.clone();
    let vote = tokio::spawn(async move { writer.save_vote(&Vote::new(1, 1)).await });
    tokio::task::yield_now().await;
    let started = std::time::Instant::now();
    tokio::time::sleep(std::time::Duration::from_millis(30)).await;
    assert!(
        started.elapsed() < std::time::Duration::from_millis(300),
        "the Raft runtime waited behind WAL disk work"
    );
    held.await.unwrap();
    vote.await.unwrap().unwrap();
}

/// Group commit itself waits for the same disk mutex as a segment roll. That
/// wait must not stop the only heartbeat worker, even before reaching fsync.
#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn a_slow_group_flush_does_not_block_the_raft_runtime() {
    let dir = tempfile::tempdir().unwrap();
    let wal = Wal::open(dir.path()).unwrap();
    let (locked_tx, locked_rx) = tokio::sync::oneshot::channel();
    let (ack_tx, ack_rx) = tokio::sync::oneshot::channel();
    let inner = wal.inner.clone();
    let flush = wal.flush.clone();
    let disk_wait = tokio::task::spawn_blocking(move || {
        let mut guard = inner.lock();
        guard.pending.push(Ack::Test(ack_tx));
        flush.notify_one();
        locked_tx.send(()).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(900));
    });
    let started = std::time::Instant::now();
    locked_rx.await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(30)).await;
    assert!(
        started.elapsed() < std::time::Duration::from_millis(300),
        "the Raft runtime waited behind group-commit disk work"
    );
    disk_wait.await.unwrap();
    ack_rx.await.unwrap().unwrap();
    append_durable(&wal, vec![entry(1, 1)]).await;
    drop(wal);
    assert_eq!(held(&Wal::open(dir.path()).unwrap()).await.len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn a_slow_commit_hint_does_not_block_the_raft_runtime() {
    let dir = tempfile::tempdir().unwrap();
    let wal = Wal::open(dir.path()).unwrap();
    append_durable(&wal, vec![entry(1, 1)]).await;
    let (locked_tx, locked_rx) = tokio::sync::oneshot::channel();
    let inner = wal.inner.clone();
    let held = tokio::task::spawn_blocking(move || {
        let _guard = inner.lock();
        locked_tx.send(()).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(900));
    });
    locked_rx.await.unwrap();
    let started = std::time::Instant::now();
    let (saving_tx, saving_rx) = tokio::sync::oneshot::channel();
    let mut writer = wal.clone();
    let saved = tokio::spawn(async move {
        saving_tx.send(()).unwrap();
        writer.save_committed(Some(entry(1, 1).log_id)).await
    });
    saving_rx.await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(30)).await;
    assert!(
        started.elapsed() < std::time::Duration::from_millis(300),
        "the Raft runtime waited behind the committed-index mutex"
    );
    held.await.unwrap();
    saved.await.unwrap().unwrap();
    drop(wal);
    let mut reopened = Wal::open(dir.path()).unwrap();
    assert_eq!(
        reopened.read_committed().await.unwrap(),
        Some(entry(1, 1).log_id)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn wal_diagnostics_and_snapshot_backlog_do_not_block_the_raft_runtime() {
    for snapshot_backlog in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let wal = Wal::open(dir.path()).unwrap();
        append_durable(&wal, vec![entry(1, 1)]).await;
        let expected = wal.diagnostics().await.unwrap().held_bytes;
        let (locked_tx, locked_rx) = tokio::sync::oneshot::channel();
        let inner = wal.inner.clone();
        let held = tokio::task::spawn_blocking(move || {
            let _guard = inner.lock();
            locked_tx.send(()).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(900));
        });
        locked_rx.await.unwrap();
        let started = std::time::Instant::now();
        let (reading_tx, reading_rx) = tokio::sync::oneshot::channel();
        let reader = wal.clone();
        let read = tokio::spawn(async move {
            reading_tx.send(()).unwrap();
            if snapshot_backlog {
                reader.held_after(0).await.unwrap()
            } else {
                reader.diagnostics().await.unwrap().held_bytes
            }
        });
        reading_rx.await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(30)).await;
        assert!(
            started.elapsed() < std::time::Duration::from_millis(300),
            "the Raft runtime waited behind WAL diagnostics (snapshot={snapshot_backlog})"
        );
        held.await.unwrap();
        assert_eq!(read.await.unwrap(), expected);
    }
}

#[tokio::test]
async fn a_cancelled_vote_waiter_cannot_reorder_persisted_votes() {
    let dir = tempfile::tempdir().unwrap();
    let wal = Wal::open(dir.path()).unwrap();
    let (locked_tx, locked_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let inner = wal.inner.clone();
    let held = tokio::task::spawn_blocking(move || {
        let _guard = inner.lock();
        let _ = locked_tx.send(());
        release_rx.recv().unwrap();
    });
    locked_rx.await.unwrap();

    let mut first = wal.clone();
    let first_vote = tokio::spawn(async move { first.save_vote(&Vote::new(1, 1)).await });
    tokio::time::timeout(std::time::Duration::from_secs(1), async {
        while wal.io_gate.try_lock().is_ok() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    first_vote.abort();
    let mut second = wal.clone();
    let second_vote = tokio::spawn(async move { second.save_vote(&Vote::new(2, 1)).await });
    release_tx.send(()).unwrap();
    held.await.unwrap();
    second_vote.await.unwrap().unwrap();
    assert_eq!(wal.inner.lock().vote, Some(Vote::new(2, 1)));
    drop(wal);
    assert_eq!(
        Wal::open(dir.path()).unwrap().inner.lock().vote,
        Some(Vote::new(2, 1))
    );
}

#[tokio::test]
async fn previous_release_wal_still_decodes() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/protocol-v1/wal");
    let dir = tempfile::tempdir().unwrap();
    for name in ["meta.json", "committed.json", "00000000000000000000.seg"] {
        std::fs::copy(fixture.join(name), dir.path().join(name)).unwrap();
    }
    let mut wal = Wal::open(dir.path()).unwrap();
    let entries = wal.try_get_log_entries(..).await.unwrap();
    assert!(entries.len() >= 100, "previous release WAL truncated");
    assert_eq!(entries[0].log_id.index, 0);
}

/// A small deterministic generator (xorshift64*), so a seed replays exactly
/// without a dependency.
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n.max(1)
    }
    fn chance(&mut self, percent: u64) -> bool {
        self.below(100) < percent
    }
}

pub(crate) fn entry(term: u64, index: u64) -> Entry {
    openraft::testing::blank_ent::<TypeConfig>(term, 1, index)
}

fn open(dir: &Path, segment_bytes: u64) -> Wal {
    let wal = Wal::open(dir).expect("the log opens");
    wal.inner.lock().segment_bytes = segment_bytes;
    wal
}

/// Append and wait for the group fsync, as Raft does before it counts the
/// entries.
pub(crate) async fn append_durable(wal: &Wal, entries: Vec<Entry>) {
    let (tx, rx) = tokio::sync::oneshot::channel();
    wal.write_entries(entries, Ack::Test(tx)).expect("append");
    rx.await.expect("the flusher answers").expect("fsync");
}

/// Hold the actual mutation gate, before any entry is bound or written.
pub(crate) async fn pause_mutations(wal: &Wal) -> tokio::sync::OwnedMutexGuard<()> {
    wal.io_gate.clone().lock_owned().await
}

/// Append without waiting: the entries may or may not survive a crash.
fn append_unacked(wal: &Wal, entries: Vec<Entry>) {
    let (tx, _rx) = tokio::sync::oneshot::channel();
    wal.write_entries(entries, Ack::Test(tx)).expect("append");
}

/// The log ids the log holds, by index (entries compare by their id).
async fn held(wal: &Wal) -> BTreeMap<u64, LogId> {
    let mut reader = wal.clone();
    reader
        .try_get_log_entries(..)
        .await
        .expect("read")
        .into_iter()
        .map(|entry| (entry.log_id.index, entry.log_id))
        .collect()
}

fn segments(dir: &Path) -> Vec<std::path::PathBuf> {
    let mut paths: Vec<_> = fs::read_dir(dir)
        .expect("dir")
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| path.extension().is_some_and(|ext| ext == "seg"))
        .collect();
    paths.sort();
    paths
}

/// Kill the process: drop the log, then cut the active segment anywhere
/// past the last acknowledged byte and maybe leave garbage where the next
/// record was being written.
fn crash(wal: Wal, dir: &Path, durable_len: u64, rng: &mut Rng) {
    // The flusher may still own the writer after the last Wal is dropped.
    // Drain userspace bytes under its lock before cutting the file so no
    // buffered write can land after the simulated crash. Do not fsync or
    // advance durable_len: all unacknowledged bytes remain eligible for loss.
    wal.inner.lock().writer.flush().expect("drain before crash");
    drop(wal);
    let Some(active) = segments(dir).pop() else {
        return;
    };
    let len = fs::metadata(&active).expect("segment").len();
    let floor = durable_len.min(len);
    let cut = floor + rng.below(len - floor + 1);
    let file = OpenOptions::new()
        .write(true)
        .open(&active)
        .expect("segment");
    file.set_len(cut).expect("cut");
    if rng.chance(30) {
        let garbage: Vec<u8> = (0..rng.below(40) + 1).map(|_| rng.next() as u8).collect();
        let mut file = OpenOptions::new()
            .append(true)
            .open(&active)
            .expect("segment");
        file.write_all(&garbage).expect("garbage");
    }
}

fn active_len(dir: &Path) -> u64 {
    segments(dir)
        .pop()
        .map(|path| fs::metadata(path).expect("segment").len())
        .unwrap_or(0)
}

fn check_run(entries: &BTreeMap<u64, LogId>, seed: u64) {
    let indexes: Vec<u64> = entries.keys().copied().collect();
    for pair in indexes.windows(2) {
        assert_eq!(
            pair[1],
            pair[0] + 1,
            "seed {seed}: a hole after {}",
            pair[0]
        );
    }
}

#[tokio::test]
async fn acknowledged_entries_survive_any_crash_and_torn_tail() {
    for seed in 0..200 {
        let dir = tempfile::tempdir().expect("tempdir");
        let dir = dir.path();
        let mut rng = Rng::new(seed);
        // Small segments, so rolls happen in most runs.
        let segment_bytes = 256 + rng.below(2048);
        let mut acked: BTreeMap<u64, LogId> = BTreeMap::new();
        let mut written: BTreeMap<u64, LogId> = BTreeMap::new();
        let mut term = 1;
        let mut next = 1;
        for _round in 0..6 {
            let wal = open(dir, segment_bytes);
            let after = held(&wal).await;
            check_run(&after, seed);
            for (index, entry) in &acked {
                assert_eq!(
                    after.get(index),
                    Some(entry),
                    "seed {seed}: acked {index} lost"
                );
            }
            for (index, entry) in &after {
                assert_eq!(
                    written.get(index),
                    Some(entry),
                    "seed {seed}: {index} was never appended"
                );
            }
            // What survived unacknowledged is now part of the log.
            acked = after.clone();
            next = after.keys().next_back().map_or(next, |last| last + 1);
            let mut durable_len = active_len(dir);
            for _ in 0..rng.below(6) + 1 {
                // Sometimes a new leader overwrites the unacknowledged end.
                if rng.chance(15) && next > 2 {
                    let from = next - 1 - rng.below(next.min(4) - 1);
                    if acked.keys().next_back().is_none_or(|last| *last < from) {
                        let mut store = wal.clone();
                        store
                            .truncate(openraft::LogId::new(CommittedLeaderId::new(term, 1), from))
                            .await
                            .expect("truncate");
                        written.split_off(&from);
                        next = from;
                        term += 1;
                        durable_len = active_len(dir);
                    }
                }
                let batch: Vec<Entry> = (0..rng.below(8) + 1)
                    .map(|i| entry(term, next + i))
                    .collect();
                next += batch.len() as u64;
                for entry in &batch {
                    written.insert(entry.log_id.index, entry.log_id);
                }
                if rng.chance(70) {
                    for entry in &batch {
                        acked.insert(entry.log_id.index, entry.log_id);
                    }
                    append_durable(&wal, batch).await;
                    durable_len = active_len(dir);
                } else {
                    append_unacked(&wal, batch);
                }
            }
            crash(wal, dir, durable_len, &mut rng);
        }
    }
}

/// The bug the proof found: a truncation rewrote the log by deleting the
/// segments, then renaming the rewrite in. A crash between the two left an
/// empty log.
#[tokio::test]
async fn a_crash_anywhere_in_a_rewrite_keeps_every_entry_before_the_truncation() {
    for point in [
        "rewrite:tmp-synced",
        "rewrite:ready",
        "rewrite:segment-removed",
    ] {
        let dir = tempfile::tempdir().expect("tempdir");
        let dir = dir.path();
        let wal = open(dir, 300);
        let entries: Vec<Entry> = (1..=40).map(|index| entry(1, index)).collect();
        append_durable(&wal, entries.clone()).await;
        assert!(segments(dir).len() > 2, "the log spans segments");
        wal.inner.lock().crash_at = Some(point);
        let mut store = wal.clone();
        let truncated = store
            .truncate(openraft::LogId::new(CommittedLeaderId::new(1, 1), 30))
            .await;
        assert!(truncated.is_err(), "{point}: the crash point fired");
        assert!(
            store.try_get_log_entries(..).await.is_err(),
            "{point}: a failed rewrite must fence speculative in-memory entries"
        );
        drop(store);
        drop(wal);
        let after = held(&open(dir, 300)).await;
        check_run(&after, 0);
        for entry in &entries[..29] {
            assert_eq!(
                after.get(&entry.log_id.index),
                Some(&entry.log_id),
                "{point}"
            );
        }
        // Before the commit point the old tail may come back (Raft
        // truncates it again); after it, the rewrite wins.
        let expected_last = if point == "rewrite:tmp-synced" {
            40
        } else {
            29
        };
        assert_eq!(after.keys().next_back(), Some(&expected_last), "{point}");
        assert!(!dir.join(REWRITE_TMP).exists() && !dir.join(REWRITE_READY).exists());
    }
}

#[tokio::test]
async fn a_group_sync_failure_refuses_every_batched_callback() {
    let dir = tempfile::tempdir().unwrap();
    let wal = open(dir.path(), SEGMENT_BYTES);
    wal.inner.lock().fail_next_sync = true;
    let mut callbacks = Vec::new();
    // No await until every append is buffered, so one fsync covers them all.
    for index in 1..=4 {
        let (tx, rx) = tokio::sync::oneshot::channel();
        wal.write_entries(vec![entry(1, index)], Ack::Test(tx))
            .unwrap();
        callbacks.push(rx);
    }
    for callback in callbacks {
        let error = callback
            .await
            .unwrap()
            .expect_err("the shared fsync failed");
        assert!(error.to_string().contains("injected WAL sync error"));
    }
    let mut reader = wal.clone();
    assert!(reader.try_get_log_entries(..).await.is_err());
    let (tx, _rx) = tokio::sync::oneshot::channel();
    assert!(wal.write_entries(vec![entry(1, 5)], Ack::Test(tx)).is_err());
}

#[tokio::test]
async fn a_failed_fsync_fences_speculative_entries_and_future_appends() {
    let dir = tempfile::tempdir().expect("tempdir");
    let wal = open(dir.path(), SEGMENT_BYTES);
    wal.inner.lock().fail_next_sync = true;
    let (tx, rx) = tokio::sync::oneshot::channel();
    wal.write_entries(vec![entry(1, 1)], Ack::Test(tx))
        .expect("buffer append");
    let error = rx.await.expect("flusher answers").expect_err("sync failed");
    assert!(error.to_string().contains("injected WAL sync error"));
    let mut reader = wal.clone();
    assert!(reader.try_get_log_entries(..).await.is_err());
    assert!(reader.get_log_state().await.is_err());
    let (tx, _rx) = tokio::sync::oneshot::channel();
    assert!(wal.write_entries(vec![entry(1, 2)], Ack::Test(tx)).is_err());
}

#[tokio::test]
async fn a_crash_after_a_purge_is_recorded_keeps_what_follows_it() {
    let dir = tempfile::tempdir().expect("tempdir");
    let dir = dir.path();
    let wal = open(dir, 300);
    let entries: Vec<Entry> = (1..=40).map(|index| entry(1, index)).collect();
    append_durable(&wal, entries.clone()).await;
    wal.inner.lock().crash_at = Some("purge:meta-saved");
    let mut store = wal.clone();
    let purged = store
        .purge(openraft::LogId::new(CommittedLeaderId::new(1, 1), 20))
        .await;
    assert!(purged.is_err());
    drop(store);
    drop(wal);
    let mut reopened = open(dir, 300);
    let state = reopened.get_log_state().await.expect("state");
    assert_eq!(state.last_purged_log_id.map(|id| id.index), Some(20));
    let after = held(&reopened).await;
    assert_eq!(after.keys().next(), Some(&21));
    assert_eq!(after.keys().next_back(), Some(&40));
}

#[tokio::test]
async fn a_crash_while_rolling_a_segment_keeps_what_was_acknowledged() {
    let dir = tempfile::tempdir().expect("tempdir");
    let dir = dir.path();
    let wal = open(dir, 300);
    let first: Vec<Entry> = (1..=8).map(|index| entry(1, index)).collect();
    append_durable(&wal, first.clone()).await;
    crash::arm("roll:created");
    let more: Vec<Entry> = (9..=40).map(|index| entry(1, index)).collect();
    assert!(
        wal.write_entries(more, Ack::Test(tokio::sync::oneshot::channel().0))
            .is_err()
    );
    drop(wal);
    let wal = open(dir, 300);
    let after = held(&wal).await;
    check_run(&after, 0);
    for entry in &first {
        assert_eq!(after.get(&entry.log_id.index), Some(&entry.log_id));
    }
    let next = after.keys().next_back().map_or(1, |last| last + 1);
    append_durable(&wal, vec![entry(1, next)]).await;
    drop(wal);
    assert_eq!(held(&open(dir, 300)).await.keys().next_back(), Some(&next));
}

#[tokio::test]
async fn a_tear_before_the_active_segment_refuses_to_open() {
    let dir = tempfile::tempdir().expect("tempdir");
    let dir = dir.path();
    let wal = open(dir, 300);
    append_durable(&wal, (1..=40).map(|index| entry(1, index)).collect()).await;
    drop(wal);
    let older = segments(dir).remove(0);
    let len = fs::metadata(&older).expect("segment").len();
    OpenOptions::new()
        .write(true)
        .open(&older)
        .expect("segment")
        .set_len(len - 3)
        .expect("tear");
    let error = Wal::open(dir).err().expect("a hole refuses to open");
    assert!(error.to_string().contains("hole"), "{error}");
}

/// A downgrade: an older build opening a log a newer one wrote. A record
/// whose checksum holds but whose command this build cannot read must stop
/// the open, not be cut away with everything after it as a torn tail.
#[tokio::test]
async fn an_intact_record_this_build_cannot_read_refuses_to_open() {
    let dir = tempfile::tempdir().expect("tempdir");
    let dir = dir.path();
    let wal = open(dir, 1 << 20);
    append_durable(&wal, (1..=3).map(|index| entry(1, index)).collect()).await;
    drop(wal);
    let active = segments(dir).pop().expect("segment");
    let before = fs::metadata(&active).expect("segment").len();
    let payload = br#"{"log_id":{"leader_id":{"term":1,"node_id":1},"index":4},"payload":{"Normal":{"FromTheFuture":{}}}}"#;
    let mut record = Vec::new();
    record.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    record.extend_from_slice(&crc32fast::hash(payload).to_le_bytes());
    record.extend_from_slice(payload);
    OpenOptions::new()
        .append(true)
        .open(&active)
        .expect("segment")
        .write_all(&record)
        .expect("record");
    let error = Wal::open(dir)
        .err()
        .expect("an unreadable record refuses to open");
    assert!(error.to_string().contains("unreadable"), "{error}");
    assert_eq!(
        fs::metadata(&active).expect("segment").len(),
        before + record.len() as u64,
        "the log is left as it was"
    );
}

/// openraft's own storage conformance suite, against the log and the state
/// machine a node runs.
#[test]
fn the_log_and_state_machine_pass_openraft_storage_suite() {
    struct Builder;

    impl
        openraft::testing::StoreBuilder<TypeConfig, Wal, crate::sm::StateMachine, tempfile::TempDir>
        for Builder
    {
        async fn build(
            &self,
        ) -> Result<(tempfile::TempDir, Wal, crate::sm::StateMachine), StorageError> {
            let dir = tempfile::tempdir().expect("tempdir");
            let wal = Wal::open(dir.path().join("wal")).expect("wal");
            let store = crate::store::Store::open("memory:///").expect("store");
            let shared = crate::sm::Shared::new(store, 0);
            let sm = crate::sm::StateMachine::open(dir.path().join("snapshots"), shared)
                .expect("state machine");
            Ok((dir, wal, sm))
        }
    }

    openraft::testing::Suite::test_all(Builder).expect("openraft's storage suite");
}

/// The node snapshots on the log written since the last snapshot, not on
/// the tail kept behind it for lagging followers.
#[tokio::test]
async fn held_after_counts_only_the_entries_past_an_index() {
    let dir = tempfile::tempdir().expect("tempdir");
    let wal = open(dir.path(), 1 << 20);
    append_durable(&wal, (1..=40).map(|index| entry(1, index)).collect()).await;
    let all = wal.diagnostics().await.unwrap().held_bytes;
    assert_eq!(wal.held_after(0).await.unwrap(), all);
    assert_eq!(wal.held_after(40).await.unwrap(), 0);
    let tail = wal.held_after(30).await.unwrap();
    assert!(
        tail > 0
            && tail < wal.held_after(20).await.unwrap()
            && wal.held_after(20).await.unwrap() < all
    );
    let mut store = wal.clone();
    store
        .purge(openraft::LogId::new(CommittedLeaderId::new(1, 1), 20))
        .await
        .expect("purge");
    assert_eq!(
        wal.diagnostics().await.unwrap().held_bytes,
        wal.held_after(20).await.unwrap()
    );
    assert_eq!(wal.held_after(30).await.unwrap(), tail);
}

/// A restarted node re-applies its own log at startup only up to the
/// commit index it reads back, so the index is written down; one ahead of
/// the log that reached the disk is cut back to the last held entry.
#[tokio::test]
async fn the_commit_index_survives_a_restart_and_never_passes_the_log() {
    let dir = tempfile::tempdir().expect("tempdir");
    let wal = open(dir.path(), 1 << 20);
    append_durable(&wal, (1..=40).map(|index| entry(1, index)).collect()).await;
    let mut store = wal.clone();
    store
        .save_committed(Some(entry(1, 30).log_id))
        .await
        .expect("save");
    drop((wal, store));
    let mut reopened = open(dir.path(), 1 << 20);
    assert_eq!(
        reopened.read_committed().await.expect("read"),
        Some(entry(1, 30).log_id)
    );

    // An index written before its entries reached the disk.
    write_committed(dir.path(), entry(1, 90).log_id).expect("write");
    drop(reopened);
    let mut reopened = open(dir.path(), 1 << 20);
    assert_eq!(
        reopened.read_committed().await.expect("read"),
        Some(entry(1, 40).log_id)
    );

    // A missing or unreadable file falls back to the fsynced meta.
    std::fs::write(dir.path().join(COMMITTED_FILE), b"not json").expect("write");
    drop(reopened);
    let mut reopened = open(dir.path(), 1 << 20);
    assert_eq!(reopened.read_committed().await.expect("read"), None);
}

#[tokio::test]
async fn an_active_torn_tail_before_the_fsynced_commit_refuses_to_open() {
    let dir = tempfile::tempdir().expect("tempdir");
    let wal = open(dir.path(), 1 << 20);
    append_durable(&wal, (1..=3).map(|index| entry(1, index)).collect()).await;
    drop(wal);
    let committed = entry(1, 3).log_id;
    std::fs::write(
        dir.path().join("meta.json"),
        serde_json::to_vec(&Meta {
            committed: Some(committed),
            ..Meta::default()
        })
        .expect("meta"),
    )
    .expect("meta");
    let active = segments(dir.path()).pop().expect("segment");
    let truncated = std::fs::metadata(&active).expect("segment").len() - 3;
    OpenOptions::new()
        .write(true)
        .open(&active)
        .expect("segment")
        .set_len(truncated)
        .expect("tear");
    let error = Wal::open(dir.path())
        .err()
        .expect("committed torn entry must stop recovery");
    assert!(error.to_string().contains("committed"), "{error}");
    assert_eq!(
        std::fs::metadata(&active).expect("segment").len(),
        truncated
    );
}

/// Replication reads include the writer's buffered tail before its group fsync.
#[tokio::test]
async fn indexed_reads_include_buffered_appends() {
    let dir = tempfile::tempdir().unwrap();
    let wal = open(dir.path(), 1 << 20);
    let expected = entry(7, 1);
    append_unacked(&wal, vec![expected.clone()]);
    let mut reader = wal.clone();
    let found = reader.try_get_log_entries(1..=1).await.unwrap();
    assert_eq!(
        serde_json::to_value(found).unwrap(),
        serde_json::json!([expected])
    );
}

/// A stalled disk/index lookup must not stall the one-thread Raft runtime.
#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn a_slow_wal_read_does_not_block_the_raft_runtime() {
    let dir = tempfile::tempdir().unwrap();
    let wal = open(dir.path(), 1 << 20);
    append_durable(&wal, vec![entry(1, 1)]).await;
    let (locked_tx, locked_rx) = tokio::sync::oneshot::channel();
    let inner = wal.inner.clone();
    let held = tokio::task::spawn_blocking(move || {
        let _guard = inner.lock();
        locked_tx.send(()).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(900));
    });
    locked_rx.await.unwrap();
    let started = std::time::Instant::now();
    let (reading_tx, reading_rx) = tokio::sync::oneshot::channel();
    let mut reader = wal.clone();
    let read = tokio::spawn(async move {
        reading_tx.send(()).unwrap();
        reader.try_get_log_entries(1..=1).await
    });
    reading_rx.await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(30)).await;
    assert!(
        started.elapsed() < std::time::Duration::from_millis(300),
        "the Raft runtime waited behind WAL reads"
    );
    held.await.unwrap();
    assert_eq!(read.await.unwrap().unwrap()[0].log_id.index, 1);
}

/// A read selected before a purge owns its descriptor even after the segment
/// name is removed. Reopening by pathname would lose this valid read.
#[tokio::test]
async fn a_pinned_read_survives_segment_purge() {
    let dir = tempfile::tempdir().unwrap();
    let wal = open(dir.path(), 1);
    let expected = entry(1, 1);
    append_durable(&wal, vec![expected.clone(), entry(1, 2)]).await;
    let location = wal.inner.lock().entries.get(&1).unwrap().clone();
    let old_path = segments(dir.path())[0].clone();
    let mut store = wal.clone();
    store.purge(expected.log_id).await.unwrap();
    assert!(!old_path.exists(), "the old segment name was removed");
    assert_eq!(
        serde_json::to_value(location.entry().unwrap()).unwrap(),
        serde_json::to_value(expected).unwrap()
    );
    let found = store.try_get_log_entries(1..=2).await.unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].log_id.index, 2);
}

/// Bit rot after startup cannot be served from a stale parsed in-memory copy.
#[tokio::test]
async fn corruption_after_indexing_fences_reads_and_appends() {
    let dir = tempfile::tempdir().unwrap();
    let wal = open(dir.path(), 1 << 20);
    append_durable(&wal, vec![entry(1, 1)]).await;
    let path = segments(dir.path()).remove(0);
    let mut disk = OpenOptions::new().write(true).open(path).unwrap();
    disk.seek(SeekFrom::Start(8)).unwrap();
    disk.write_all(b"!").unwrap();
    disk.sync_all().unwrap();
    let mut reader = wal.clone();
    assert!(reader.try_get_log_entries(1..=1).await.is_err());
    assert!(reader.get_log_state().await.is_err());
    let (tx, _rx) = tokio::sync::oneshot::channel();
    assert!(wal.write_entries(vec![entry(1, 2)], Ack::Test(tx)).is_err());
}

/// A real errno after a partial write leaves no acknowledged speculative prefix.
/// Restart keeps the old quorum-acknowledged run and discards only the torn tail.
#[tokio::test]
async fn eio_and_enospc_after_a_prefix_fence_the_index_and_preserve_acknowledged_entries() {
    for errno in [libc::EIO, libc::ENOSPC] {
        let dir = tempfile::tempdir().unwrap();
        let wal = open(dir.path(), 1 << 20);
        append_durable(&wal, (1..=3).map(|index| entry(1, index)).collect()).await;
        let mut store = wal.clone();
        store
            .save_committed(Some(entry(1, 3).log_id))
            .await
            .unwrap();
        wal.inner.lock().write_fault = Some((1, 9, errno));
        let (tx, rx) = tokio::sync::oneshot::channel();
        let error = wal
            .write_entries((4..=6).map(|index| entry(1, index)), Ack::Test(tx))
            .unwrap_err();
        assert_eq!(error.raw_os_error(), Some(errno));
        assert!(rx.await.is_err(), "the failed batch was never acknowledged");
        assert!(store.try_get_log_entries(1..=6).await.is_err());
        assert!(store.get_log_state().await.is_err());
        let (tx, _rx) = tokio::sync::oneshot::channel();
        assert!(wal.write_entries(vec![entry(1, 7)], Ack::Test(tx)).is_err());
        drop(store);
        drop(wal);
        tokio::task::yield_now().await;
        let mut reopened = Wal::open(dir.path()).unwrap();
        let recovered = reopened.try_get_log_entries(1..=6).await.unwrap();
        let acknowledged: Vec<_> = recovered
            .iter()
            .filter(|entry| entry.log_id.index <= 3)
            .map(|entry| entry.log_id)
            .collect();
        assert_eq!(
            acknowledged,
            (1..=3)
                .map(|index| entry(1, index).log_id)
                .collect::<Vec<_>>()
        );
        assert!(
            recovered.iter().all(|entry| entry.log_id.index <= 4),
            "no torn entry recovered"
        );
    }
}

fn payload_entry(index: u64, bytes: usize) -> Entry {
    let mut entry = entry(1, index);
    entry.payload = openraft::EntryPayload::Normal(crate::state::Command::Part {
        id: uuid::Uuid::new_v4(),
        seq: 0,
        total: 1,
        at_ms: 1,
        data: "x".repeat(bytes),
    });
    entry
}

#[tokio::test]
async fn replication_decodes_only_the_encoded_prefix_it_can_send() {
    let dir = tempfile::tempdir().unwrap();
    let wal = open(dir.path(), 1 << 20);
    append_durable(
        &wal,
        (1..=5)
            .map(|index| payload_entry(index, 90 * 1024))
            .collect(),
    )
    .await;
    let mut reader = wal.clone();
    // Apply and recovery still receive the complete requested range.
    assert_eq!(reader.try_get_log_entries(1..6).await.unwrap().len(), 5);
    let first = reader.limited_get_log_entries(1, 6).await.unwrap();
    assert_eq!(
        first.iter().map(|e| e.log_id.index).collect::<Vec<_>>(),
        vec![1, 2]
    );
    let second = reader.limited_get_log_entries(3, 6).await.unwrap();
    assert_eq!(
        second.iter().map(|e| e.log_id.index).collect::<Vec<_>>(),
        vec![3, 4]
    );
    assert_eq!(
        reader.limited_get_log_entries(5, 6).await.unwrap()[0]
            .log_id
            .index,
        5
    );
    assert!(
        reader
            .limited_get_log_entries(3, 3)
            .await
            .unwrap()
            .is_empty()
    );

    // Corrupt a suffix the first network page cannot send. Reading that
    // prefix must not decode/discard the suffix and fail on its checksum.
    let location = wal.inner.lock().entries[&3].clone();
    let path = segments(dir.path()).remove(0);
    let mut disk = OpenOptions::new().write(true).open(path).unwrap();
    disk.seek(SeekFrom::Start(location.offset + 8)).unwrap();
    disk.write_all(b"!").unwrap();
    disk.sync_all().unwrap();
    assert_eq!(reader.limited_get_log_entries(1, 6).await.unwrap().len(), 2);
    assert!(reader.limited_get_log_entries(3, 6).await.is_err());
    assert!(reader.get_log_state().await.is_err());
}

#[tokio::test]
async fn replication_makes_progress_with_one_older_oversized_record() {
    let dir = tempfile::tempdir().unwrap();
    let wal = open(dir.path(), 1 << 20);
    append_durable(
        &wal,
        vec![
            payload_entry(1, crate::network::APPEND_BUDGET_BYTES + 1),
            payload_entry(2, 1),
        ],
    )
    .await;
    let mut reader = wal.clone();
    let first = reader.limited_get_log_entries(1, 3).await.unwrap();
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].log_id.index, 1);
    assert_eq!(
        reader.limited_get_log_entries(2, 3).await.unwrap()[0]
            .log_id
            .index,
        2
    );
    assert_eq!(reader.try_get_log_entries(1..3).await.unwrap().len(), 2);
}

/// Stall a selected segment read without holding the WAL's index/mutation lock.
async fn stall_segment(
    reader: Arc<Mutex<File>>,
) -> (std::sync::mpsc::Sender<()>, tokio::task::JoinHandle<()>) {
    let (locked_tx, locked_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let stalled = tokio::task::spawn_blocking(move || {
        let _guard = reader.lock();
        locked_tx.send(()).unwrap();
        let _ = release_rx.recv();
    });
    locked_rx.await.unwrap();
    (release_tx, stalled)
}

async fn wait_for_selected_read(reader: &Arc<Mutex<File>>, before: usize) {
    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        while Arc::strong_count(reader) <= before {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the read pinned its selected segment before decoding");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn a_stalled_decode_does_not_block_appends_or_votes() {
    let dir = tempfile::tempdir().unwrap();
    let wal = open(dir.path(), 1 << 20);
    append_durable(&wal, vec![entry(1, 1)]).await;
    let descriptor = wal.inner.lock().entries[&1].reader.clone();
    let (release, stalled) = stall_segment(descriptor.clone()).await;
    let before = Arc::strong_count(&descriptor);
    let mut reader = wal.clone();
    let read = tokio::spawn(async move { reader.try_get_log_entries(1..=1).await });
    wait_for_selected_read(&descriptor, before).await;

    // Use the production write-order helper, not the test's synchronous append.
    let writer = wal.clone();
    let (ack_tx, ack_rx) = tokio::sync::oneshot::channel();
    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        writer
            .blocking(move |wal| wal.write_entries(vec![entry(1, 2)], Ack::Test(ack_tx)))
            .await
            .unwrap();
        ack_rx.await.unwrap().unwrap();
        let mut voter = wal.clone();
        voter.save_vote(&Vote::new(2, 1)).await.unwrap();
        assert_eq!(voter.read_vote().await.unwrap(), Some(Vote::new(2, 1)));
    })
    .await
    .expect("append and vote complete while the older read remains stalled");
    assert!(!read.is_finished());
    release.send(()).unwrap();
    stalled.await.unwrap();
    assert_eq!(read.await.unwrap().unwrap()[0].log_id, entry(1, 1).log_id);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn cancelled_reads_keep_their_bounded_slots_until_blocking_work_finishes() {
    let dir = tempfile::tempdir().unwrap();
    let wal = open(dir.path(), 1 << 20);
    append_durable(&wal, vec![entry(1, 1)]).await;
    let descriptor = wal.inner.lock().entries[&1].reader.clone();
    let (release, stalled) = stall_segment(descriptor.clone()).await;
    let mut tasks = Vec::new();
    for _ in 0..2 {
        let before = Arc::strong_count(&descriptor);
        let mut reader = wal.clone();
        tasks.push(tokio::spawn(async move {
            reader.try_get_log_entries(1..=1).await
        }));
        wait_for_selected_read(&descriptor, before).await;
    }
    assert_eq!(wal.read_gate.available_permits(), 0);
    for task in tasks {
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
    }
    assert_eq!(
        wal.read_gate.available_permits(),
        0,
        "cancelling waiters must not admit more blocking reads"
    );
    assert!(wal.read_gate.clone().try_acquire_owned().is_err());

    // Even two abandoned blocking reads never retain the mutation queue.
    let mut voter = wal.clone();
    tokio::time::timeout(
        std::time::Duration::from_secs(2),
        voter.save_vote(&Vote::new(3, 1)),
    )
    .await
    .unwrap()
    .unwrap();
    release.send(()).unwrap();
    stalled.await.unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        while wal.read_gate.available_permits() != 2 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("both blocking reads release their slots on completion");
    let mut reader = wal.clone();
    assert_eq!(reader.try_get_log_entries(1..=1).await.unwrap().len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn an_in_flight_read_keeps_its_selected_view_across_purge() {
    let dir = tempfile::tempdir().unwrap();
    let wal = open(dir.path(), 1);
    append_durable(&wal, vec![entry(1, 1), entry(1, 2), entry(1, 3)]).await;
    let old_path = segments(dir.path())[0].clone();
    let descriptor = wal.inner.lock().entries[&1].reader.clone();
    let (release, stalled) = stall_segment(descriptor.clone()).await;
    let before = Arc::strong_count(&descriptor);
    let mut reader = wal.clone();
    let read = tokio::spawn(async move { reader.try_get_log_entries(1..=3).await });
    wait_for_selected_read(&descriptor, before).await;
    let mut writer = wal.clone();
    tokio::time::timeout(
        std::time::Duration::from_secs(2),
        writer.purge(entry(1, 2).log_id),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(!old_path.exists());
    release.send(()).unwrap();
    stalled.await.unwrap();
    let pinned = read.await.unwrap().unwrap();
    assert_eq!(
        pinned.iter().map(|entry| entry.log_id).collect::<Vec<_>>(),
        vec![entry(1, 1).log_id, entry(1, 2).log_id, entry(1, 3).log_id]
    );
    assert_eq!(
        writer
            .try_get_log_entries(1..=3)
            .await
            .unwrap()
            .iter()
            .map(|entry| entry.log_id)
            .collect::<Vec<_>>(),
        vec![entry(1, 3).log_id]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn an_in_flight_read_keeps_one_term_view_across_truncate_and_replacement() {
    let dir = tempfile::tempdir().unwrap();
    let wal = open(dir.path(), 1);
    append_durable(&wal, vec![entry(1, 1), entry(1, 2), entry(1, 3)]).await;
    // Block only the removed suffix. The rewrite can copy the retained prefix
    // from its other segment descriptors while this read still owns the old one.
    let descriptor = wal.inner.lock().entries[&3].reader.clone();
    let (release, stalled) = stall_segment(descriptor.clone()).await;
    let before = Arc::strong_count(&descriptor);
    let mut reader = wal.clone();
    let read = tokio::spawn(async move { reader.try_get_log_entries(1..=3).await });
    wait_for_selected_read(&descriptor, before).await;
    let mut writer = wal.clone();
    tokio::time::timeout(
        std::time::Duration::from_secs(2),
        writer.truncate(entry(1, 3).log_id),
    )
    .await
    .unwrap()
    .unwrap();
    append_durable(&wal, vec![entry(2, 3)]).await;
    release.send(()).unwrap();
    stalled.await.unwrap();
    let pinned = read.await.unwrap().unwrap();
    assert_eq!(
        pinned.iter().map(|entry| entry.log_id).collect::<Vec<_>>(),
        vec![entry(1, 1).log_id, entry(1, 2).log_id, entry(1, 3).log_id]
    );
    let current = writer.try_get_log_entries(1..=3).await.unwrap();
    assert_eq!(
        current.iter().map(|entry| entry.log_id).collect::<Vec<_>>(),
        vec![entry(1, 1).log_id, entry(1, 2).log_id, entry(2, 3).log_id]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn a_concurrent_crc_failure_fences_an_already_selected_healthy_read() {
    let dir = tempfile::tempdir().unwrap();
    let wal = open(dir.path(), 1);
    append_durable(&wal, vec![entry(1, 1), entry(1, 2)]).await;
    let descriptor = wal.inner.lock().entries[&1].reader.clone();
    let (release, stalled) = stall_segment(descriptor.clone()).await;
    let before = Arc::strong_count(&descriptor);
    let mut reader = wal.clone();
    let good = tokio::spawn(async move { reader.try_get_log_entries(1..=1).await });
    wait_for_selected_read(&descriptor, before).await;
    let path = segments(dir.path()).remove(1);
    let mut disk = OpenOptions::new().write(true).open(path).unwrap();
    disk.seek(SeekFrom::Start(8)).unwrap();
    disk.write_all(b"!").unwrap();
    disk.sync_all().unwrap();
    let mut corrupt = wal.clone();
    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        assert!(corrupt.try_get_log_entries(2..=2).await.is_err());
    })
    .await
    .expect("a second reader can detect corruption independently");
    release.send(()).unwrap();
    stalled.await.unwrap();
    assert!(
        good.await.unwrap().is_err(),
        "post-decode health check rejects the speculative healthy view"
    );
    let mut writer = wal.clone();
    assert!(writer.save_vote(&Vote::new(3, 1)).await.is_err());
    let (tx, _rx) = tokio::sync::oneshot::channel();
    assert!(
        wal.blocking(move |wal| wal.write_entries(vec![entry(1, 3)], Ack::Test(tx)))
            .await
            .is_err()
    );
}

// Exact shared resource retained by the real flusher and diagnostics workers.
// This handle performs no fake I/O; custody tests exercise its lease lifetime.
pub(crate) struct OwnedIo {
    _inner: Arc<Mutex<Inner>>,
}
pub(crate) fn retain_owned_io(wal: &Wal) -> OwnedIo {
    OwnedIo {
        _inner: wal.inner.clone(),
    }
}
