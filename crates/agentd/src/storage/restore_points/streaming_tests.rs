//! Small synthetic fixtures through the real archived state and seed entry points.
use super::*;
use crate::state::{SessionState, ShardState};
use object_store::ObjectStoreExt;

fn fixture(size: usize) -> (ShardState, crate::sm::Meta, Vec<u8>) {
    let id = openraft::LogId::new(openraft::CommittedLeaderId::new(1, 1), 1);
    let membership = openraft::StoredMembership::new(
        Some(id),
        openraft::Membership::new(
            vec![std::collections::BTreeSet::from([1])],
            std::collections::BTreeMap::from([(
                1,
                openraft::BasicNode {
                    addr: "127.0.0.1:1".into(),
                },
            )]),
        ),
    );
    let state = ShardState {
        last_applied: Some(id),
        membership: membership.clone(),
        incarnation: 1,
        active_protocol_version: crate::protocol::MAX_PROTOCOL_VERSION,
        clock_ms: 1000,
        sessions: std::collections::HashMap::from([(
            SessionId::new(),
            SessionState {
                branch: 7,
                definition: std::sync::Arc::new(serde_json::json!({"fixture": "x".repeat(size)})),
                ..Default::default()
            },
        )]),
        ..Default::default()
    };
    let meta = crate::sm::Meta {
        last_log_id: Some(id),
        last_membership: membership,
        snapshot_id: "stream-fixture".into(),
    };
    let body = serde_json::to_vec(&state).unwrap();
    (state, meta, body)
}
async fn publish(store: &Store, meta: &crate::sm::Meta, body: &[u8]) -> SnapshotCopy {
    store
        .put_snapshot(
            0,
            &meta.snapshot_id,
            1,
            1,
            1000,
            crate::sm::archived_parts(meta, Bytes::copy_from_slice(body)).unwrap(),
        )
        .await
        .unwrap();
    store.snapshot_copies(0).await.unwrap().pop().unwrap()
}
fn sealed(meta: &crate::sm::Meta, body: &[u8]) -> Vec<u8> {
    crate::sm::archived_parts(meta, Bytes::copy_from_slice(body))
        .unwrap()
        .into_iter()
        .flat_map(|p| p.to_vec())
        .collect()
}
fn transport(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    crate::storage::archive_codec::encode(bytes, &mut out, bytes.len() as u64).unwrap();
    out
}

#[tokio::test]
async fn seed_staging_uses_the_measured_cache_filesystem_and_preserves_exact_body() {
    use std::{io::Read, os::unix::fs::MetadataExt};
    let store = Store::open("memory://").unwrap();
    let (_, meta, body) = fixture(256 << 10);
    let copy = publish(&store, &meta, &body).await;
    let cache = tempfile::tempdir().unwrap();
    let (actual, mut staged) = store.stage_snapshot_in(&copy, cache.path()).await.unwrap();
    assert_eq!(actual, meta);
    assert_eq!(
        staged.metadata().unwrap().dev(),
        cache.path().metadata().unwrap().dev()
    );
    assert_eq!(
        std::fs::read_dir(cache.path()).unwrap().count(),
        0,
        "scratch must be unlinked"
    );
    let mut restored = Vec::new();
    staged.read_to_end(&mut restored).unwrap();
    assert_eq!(restored, body);
    store
        .inner
        .put(&copy.key, Bytes::from_static(b"corrupt").into())
        .await
        .unwrap();
    assert!(store.stage_snapshot_in(&copy, cache.path()).await.is_err());
    assert_eq!(std::fs::read_dir(cache.path()).unwrap().count(), 0);
}

#[test]
fn seed_staging_does_not_depend_on_system_temporary_capacity() {
    const CHILD: &str = "EVERRUNS_SEED_SCRATCH_CHILD";
    if let Some(root) = std::env::var_os(CHILD) {
        let root = std::path::PathBuf::from(root);
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let store = Store::open(
                url::Url::from_directory_path(root.join("archive"))
                    .unwrap()
                    .as_str(),
            )
            .unwrap();
            let copy = store.snapshot_copies(0).await.unwrap().pop().unwrap();
            assert!(
                store.stage_snapshot(&copy).await.is_err(),
                "old staging must reproduce unavailable system scratch"
            );
            let (_, file) = store
                .stage_snapshot_in(&copy, &root.join("cache"))
                .await
                .unwrap();
            assert!(file.metadata().unwrap().len() > 256 << 10);
        });
        return;
    }
    let root = tempfile::tempdir().unwrap();
    for name in ["archive", "cache"] {
        std::fs::create_dir(root.path().join(name)).unwrap();
    }
    // A file, rather than a directory, makes system scratch unavailable without
    // changing global environment or allocating a production-sized snapshot.
    let unavailable = root.path().join("not-a-temp-directory");
    std::fs::write(&unavailable, b"").unwrap();
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let store = Store::open(
            url::Url::from_directory_path(root.path().join("archive"))
                .unwrap()
                .as_str(),
        )
        .unwrap();
        let (_, meta, body) = fixture(256 << 10);
        publish(&store, &meta, &body).await;
    });
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "storage::restore_points::streaming_tests::seed_staging_does_not_depend_on_system_temporary_capacity", "--test-threads=1"])
        .env(CHILD,root.path()).env("TMPDIR",&unavailable).env("TMP",&unavailable).env("TEMP",&unavailable)
        .status().unwrap();
    assert!(status.success());
}

#[tokio::test]
async fn streaming_state_and_seed_reject_corrupt_seals_frames_and_trailing_data_before_publish() {
    let store = Store::open("memory://").unwrap();
    let (_, meta, body) = fixture(1024);
    let copy = publish(&store, &meta, &body).await;
    let good = sealed(&meta, &body);
    let mut bad_hash = good.clone();
    let key = b"agentd_snapshot_sha256\":\"";
    let at = bad_hash.windows(key.len()).position(|b| b == key).unwrap() + key.len();
    bad_hash[at] = if bad_hash[at] == b'0' { b'1' } else { b'0' };
    let mut bad_length = good.clone();
    let split = bad_length.iter().position(|b| *b == b'\n').unwrap();
    let mut header: serde_json::Value = serde_json::from_slice(&bad_length[..split]).unwrap();
    header["agentd_snapshot_len"] = serde_json::json!(body.len() + 1);
    bad_length = serde_json::to_vec(&header).unwrap();
    bad_length.push(b'\n');
    bad_length.extend_from_slice(&body);
    let mut legacy_trailing = serde_json::to_vec(&meta).unwrap();
    legacy_trailing.push(b'\n');
    legacy_trailing.extend_from_slice(&body);
    legacy_trailing.extend_from_slice(b" true");
    let packed = transport(&good);
    let mut bad_crc = packed.clone();
    *bad_crc.last_mut().unwrap() ^= 1;
    let mut trailing = packed.clone();
    trailing.extend_from_slice(b"extra");
    let mut decoded_length = packed.clone();
    let at = b"AGENTD-ARCHIVE-ZSTD-V1\n".len();
    decoded_length[at..at + 8].copy_from_slice(&((good.len() + 1) as u64).to_le_bytes());
    let invalid_json = sealed(&meta, b"{\"sessions\":");
    let mut unsupported: serde_json::Value = serde_json::from_slice(&body).unwrap();
    unsupported["active_protocol_version"] =
        serde_json::json!(crate::protocol::MAX_PROTOCOL_VERSION + 1);
    let unsupported = sealed(&meta, &serde_json::to_vec(&unsupported).unwrap());
    for bad in [
        bad_hash,
        bad_length,
        legacy_trailing,
        bad_crc,
        trailing,
        decoded_length,
        packed[..packed.len() - 1].to_vec(),
        invalid_json,
        unsupported,
    ] {
        store
            .inner
            .put(&copy.key, Bytes::from(bad).into())
            .await
            .unwrap();
        assert!(store.read_snapshot_state(&copy).await.is_err());
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("seed");
        assert!(
            crate::restore::seed(&store, 0, 1, 1, &target)
                .await
                .is_err()
        );
        assert!(
            !target.exists(),
            "no target snapshot/vote before complete verification"
        );
    }
}

#[tokio::test]
async fn seed_preserves_unknown_legacy_body_fields_and_membership_vote_in_both_transports() {
    let store = Store::open("memory://").unwrap();
    let (_, meta, body) = fixture(4096);
    let mut value: serde_json::Value = serde_json::from_slice(&body).unwrap();
    value["future_extension"] = serde_json::json!({"value":[1,2,3]});
    let body = serde_json::to_vec(&value).unwrap();
    let copy = publish(&store, &meta, &body).await;
    let mut legacy = serde_json::to_vec(&meta).unwrap();
    legacy.push(b'\n');
    legacy.extend_from_slice(&body);
    for bytes in [legacy.clone(), transport(&legacy)] {
        store
            .inner
            .put(&copy.key, Bytes::from(bytes).into())
            .await
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("seed");
        assert_eq!(
            crate::restore::seed(&store, 0, 1, 1, &target)
                .await
                .unwrap(),
            1
        );
        let (actual, bytes) = crate::sm::read_snapshot_file(&target.join("snapshots"))
            .unwrap()
            .unwrap();
        assert_eq!(actual, meta);
        assert_eq!(
            bytes, body,
            "seed is byte-preserving, not reserialized state"
        );
        let mut wal = crate::wal::Wal::open(target.join("wal")).unwrap();
        use openraft::storage::RaftLogStorage;
        assert_eq!(
            wal.read_vote().await.unwrap(),
            Some(crate::types::Vote::new(1, 1))
        );
    }
}

#[cfg(unix)]
fn usage() -> (u64, u64) {
    let mut info = std::mem::MaybeUninit::<libc::rusage>::uninit();
    assert_eq!(
        unsafe { libc::getrusage(libc::RUSAGE_SELF, info.as_mut_ptr()) },
        0
    );
    let info = unsafe { info.assume_init() };
    let rss = info.ru_maxrss as u64;
    let rss = if cfg!(target_os = "macos") {
        rss
    } else {
        rss * 1024
    };
    let cpu = (info.ru_utime.tv_sec as u64 + info.ru_stime.tv_sec as u64) * 1_000_000
        + info.ru_utime.tv_usec as u64
        + info.ru_stime.tv_usec as u64;
    (rss, cpu)
}
#[cfg(unix)]
#[test]
fn measured_file_restore_case() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .max_blocking_threads(4)
        .enable_all()
        .build()
        .unwrap();
    let Some(path) = std::env::var_os("EVERRUNS_TEST_ARCHIVE_DIRECTORY") else {
        runtime.block_on(async {
            let store = Store::open("memory://").unwrap();
            let (_, meta, body) = fixture(16);
            let copy = publish(&store, &meta, &body).await;
            assert!(store.read_snapshot_state(&copy).await.is_ok());
        });
        return;
    };
    let path = std::path::PathBuf::from(path).canonicalize().unwrap();
    assert!(path.starts_with(std::env::temp_dir().canonicalize().unwrap()));
    assert_eq!(
        std::fs::read(path.join(".synthetic-stream-fixture")).unwrap(),
        b"synthetic-only"
    );
    let store = Store::open(url::Url::from_directory_path(&path).unwrap().as_ref()).unwrap();
    let mode = std::env::var("EVERRUNS_TEST_ARCHIVE_MODE").unwrap();
    let (before, cpu_before) = usage();
    let start = std::time::Instant::now();
    runtime.block_on(async {
        let copy = store.snapshot_copies(0).await.unwrap().pop().unwrap();
        let stored = store.inner.head(&copy.key).await.unwrap().size;
        if mode == "state" || mode == "buffered-state" {
            let (state, control_buffer) = if mode == "buffered-state" {
                let bytes = store.get_snapshot(&copy).await.unwrap();
                (crate::sm::decode_archived(&bytes).unwrap(), Some(bytes))
            } else {
                (crate::restore::state_at(&store, 0, None).await.unwrap().state, None)
            };
            let session = state.sessions.values().next().unwrap();
            assert_eq!(session.branch, 7);
            assert_eq!(session.definition["fixture"].as_str().unwrap().len(), 2 << 20);
            let (after, cpu_after) = usage();
            std::hint::black_box(&control_buffer);
            println!("STREAM_RESTORE_METRICS mode={mode} stored_bytes={stored} state_value_bytes={} elapsed_us={} baseline_peak_rss={before} peak_rss={after} delta_peak_rss={} cpu_us={}", 2 << 20, start.elapsed().as_micros(), after.saturating_sub(before), cpu_after.saturating_sub(cpu_before));
        } else {
            assert_eq!(mode, "seed");
            let dir = tempfile::tempdir().unwrap();
            let target = dir.path().join("seed");
            crate::restore::seed(&store, 0, 1, 1, &target).await.unwrap();
            let (after, cpu_after) = usage();
            println!("STREAM_RESTORE_METRICS mode=seed stored_bytes={stored} state_value_bytes={} elapsed_us={} baseline_peak_rss={before} peak_rss={after} delta_peak_rss={} cpu_us={}", 2 << 20, start.elapsed().as_micros(), after.saturating_sub(before), cpu_after.saturating_sub(cpu_before));
            // Real startup validation follows, outside the seed measurement.
            let shared = crate::sm::Shared::new(store.clone(), 0);
            let _machine = crate::sm::StateMachine::open(target.join("snapshots"), shared.clone()).unwrap();
            assert_eq!(shared.state.read().sessions.values().next().unwrap().definition["fixture"].as_str().unwrap().len(), 2 << 20);
        }
    });
}
#[cfg(unix)]
#[tokio::test]
async fn actual_file_state_and_seed_memory_receipts_on_two_mib_fixture() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join(".synthetic-stream-fixture"),
        b"synthetic-only",
    )
    .unwrap();
    let store = Store::open(url::Url::from_directory_path(dir.path()).unwrap().as_ref()).unwrap();
    let (state, meta, body) = fixture(2 << 20);
    let copy = publish(&store, &meta, &body).await;
    let plain = sealed(&meta, &body);
    let packed = transport(&plain);
    drop(state);
    drop(body);
    for (format, bytes) in [("plain", plain), ("zstd", packed)] {
        store
            .inner
            .put(&copy.key, Bytes::from(bytes).into())
            .await
            .unwrap();
        for mode in ["state", "seed", "buffered-state"] {
            let exe = std::env::current_exe().unwrap();
            let output = tokio::process::Command::new(exe)
                .args([
                    "--exact",
                    "storage::restore_points::streaming_tests::measured_file_restore_case",
                    "--nocapture",
                ])
                .env("EVERRUNS_TEST_ARCHIVE_DIRECTORY", dir.path())
                .env("EVERRUNS_TEST_ARCHIVE_MODE", mode)
                .output()
                .await
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            println!(
                "format={format} {}",
                String::from_utf8_lossy(&output.stdout)
            );
            assert!(String::from_utf8_lossy(&output.stdout).contains("STREAM_RESTORE_METRICS"));
        }
    }
}

mod faults;
