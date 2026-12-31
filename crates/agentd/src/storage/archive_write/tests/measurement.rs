//! Tiny file-path comparison, isolated per case; no external state or provider.
use super::*;
use sha2::Digest;

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .max_blocking_threads(4)
        .enable_all()
        .build()
        .unwrap()
}
fn usage() -> (u64, u64) {
    let mut value = std::mem::MaybeUninit::<libc::rusage>::uninit();
    assert_eq!(
        unsafe { libc::getrusage(libc::RUSAGE_SELF, value.as_mut_ptr()) },
        0
    );
    let value = unsafe { value.assume_init() };
    let rss = value.ru_maxrss as u64 * if cfg!(target_os = "macos") { 1 } else { 1024 };
    let cpu = (value.ru_utime.tv_sec as u64 + value.ru_stime.tv_sec as u64) * 1_000_000
        + value.ru_utime.tv_usec as u64
        + value.ru_stime.tv_usec as u64;
    (rss, cpu)
}

#[test]
fn file_writer_case() {
    let Some(root) = std::env::var_os("EVERRUNS_TEST_WRITER_ROOT") else {
        runtime().block_on(async {
            let root = tempfile::tempdir().unwrap();
            let node = tempfile::tempdir().unwrap();
            let store = local(root.path())
                .with_archive_encoding(ArchiveEncoding::Zstd)
                .unwrap();
            let (_, state, file) = snapshot(node.path(), &store, 16).await;
            store
                .put_snapshot_file(0, "tiny", 1, 1, 1000, &file, &refs(&state))
                .await
                .unwrap();
            assert_eq!(
                crate::restore::state_at(&store, 0, None)
                    .await
                    .unwrap()
                    .last,
                1
            );
        });
        return;
    };
    let root = std::path::PathBuf::from(root).canonicalize().unwrap();
    assert!(root.starts_with(std::env::temp_dir().canonicalize().unwrap()));
    assert_eq!(
        std::fs::read(root.join(".synthetic-writer")).unwrap(),
        b"synthetic-only"
    );
    assert!(!root.join("store").exists());
    assert!(!root.join("node").exists());
    let codec = std::env::var("EVERRUNS_TEST_WRITER_CODEC").unwrap();
    let shape = std::env::var("EVERRUNS_TEST_WRITER_SHAPE").unwrap();
    let encoding = match codec.as_str() {
        "plain" => ArchiveEncoding::Plain,
        "zstd" => ArchiveEncoding::Zstd,
        _ => panic!("invalid synthetic codec"),
    };
    let runtime = runtime();
    runtime.block_on(async {
        let store = local(&root.join("store")).with_archive_encoding(encoding).unwrap();
        let (_, mut state) = fixture(if shape == "compressible" { 2 << 20 } else { 0 });
        if shape == "hex" {
            // Deterministic low-compressibility bytes, encoded as valid JSON text.
            let mut word = 0x9e37_79b9_7f4a_7c15u64;
            let bytes: Vec<u8> = (0..128 * 1024).map(|_| { word ^= word << 13; word ^= word >> 7; word ^= word << 17; word as u8 }).collect();
            state.sessions.values_mut().next().unwrap().definition = Arc::new(serde_json::json!({"fixture":hex::encode(bytes)}));
        } else { assert_eq!(shape, "compressible"); }
        add_pack(&store, &mut state).await;
        let text = state.sessions.values().next().unwrap().definition["fixture"].as_str().unwrap();
        let expected = sha2::Sha256::digest(text.as_bytes());
        let (_, state, file) = checkpoint(&root.join("node"), &store, state).await;
        let packs = refs(&state);
        drop(state);
        let raw_bytes = file.metadata().unwrap().len();
        let (baseline, cpu) = usage();
        let started = std::time::Instant::now();
        store.put_snapshot_file(0, "measure", 1, 1, 1000, &file, &packs).await.unwrap();
        let elapsed = started.elapsed().as_micros();
        let (peak, after_cpu) = usage();
        let copy = store.snapshot_copies(0).await.unwrap().pop().unwrap();
        let stored = store.inner.head(&copy.key).await.unwrap().size;
        let restore_start = std::time::Instant::now();
        let restored = crate::restore::state_at(&store, 0, None).await.unwrap();
        let restore_us = restore_start.elapsed().as_micros();
        assert_eq!(restored.last, 1);
        let value = restored.state.sessions.values().next().unwrap().definition["fixture"].as_str().unwrap();
        assert_eq!(sha2::Sha256::digest(value.as_bytes()), expected);
        no_staging(&root.join("store"));
        println!("ARCHIVE_WRITER_METRICS codec={codec} shape={shape} raw_bytes={raw_bytes} stored_bytes={stored} write_us={elapsed} cpu_us={} baseline_peak_rss={baseline} peak_rss={peak} delta_peak_rss={} restore_us={restore_us}", after_cpu.saturating_sub(cpu), peak.saturating_sub(baseline));
    });
}

#[test]
fn file_writer_measurements_on_bounded_synthetic_cases() {
    for shape in ["compressible", "hex"] {
        for codec in ["plain", "zstd"] {
            let root = tempfile::tempdir().unwrap();
            std::fs::write(root.path().join(".synthetic-writer"), b"synthetic-only").unwrap();
            let result = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "storage::archive_write::tests::measurement::file_writer_case",
                    "--nocapture",
                    "--test-threads=1",
                ])
                .env("EVERRUNS_TEST_WRITER_ROOT", root.path())
                .env("EVERRUNS_TEST_WRITER_CODEC", codec)
                .env("EVERRUNS_TEST_WRITER_SHAPE", shape)
                .output()
                .unwrap();
            print!("{}", String::from_utf8_lossy(&result.stdout));
            assert!(
                result.status.success(),
                "synthetic file writer child failed: {}",
                String::from_utf8_lossy(&result.stderr)
            );
            assert!(String::from_utf8_lossy(&result.stdout).contains("ARCHIVE_WRITER_METRICS"));
        }
    }
}

/// The ordinary writer's unselected stage/readback path. An operator may supply
/// an explicitly marked private offline copy; no source store or provider is
/// contacted, no selectable archive is published, and no payload is logged.
#[test]
fn offline_file_stage_verifies_exact_input_without_publication() {
    use std::io::Read;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let rt = runtime();
    rt.block_on(async {
        let generated = tempfile::tempdir().unwrap();
        let (file, inc, index, clock, expected) = if let Some(root) = std::env::var_os("EVERRUNS_OFFLINE_ARCHIVE_CASE") {
            let root = std::path::PathBuf::from(root).canonicalize().unwrap();
            let meta = std::fs::symlink_metadata(&root).unwrap();
            assert!(meta.is_dir() && meta.mode() & 0o077 == 0);
            let mut marker = Vec::new();
            std::fs::OpenOptions::new().read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                .open(root.join("offline-case.json")).unwrap().take(4097)
                .read_to_end(&mut marker).unwrap();
            assert!(marker.len() <= 4096);
            let marker: serde_json::Value = serde_json::from_slice(&marker).unwrap();
            assert_eq!(marker["scope"], "authorized-offline-copy");
            let file = std::fs::OpenOptions::new().read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                .open(root.join("input.snap")).unwrap();
            let metadata = file.metadata().unwrap();
            assert!(metadata.is_file() && metadata.mode() & 0o077 == 0);
            let bytes = metadata.len();
            assert!(bytes > 0 && bytes <= 1 << 30);
            assert_eq!(marker["bytes"].as_u64(), Some(bytes));
            (file, marker["incarnation"].as_u64().unwrap(), marker["index"].as_u64().unwrap(),
                marker["clock_ms"].as_i64().unwrap(), marker["sha256"].as_str().unwrap().to_owned())
        } else {
            let source = local(generated.path());
            let node = tempfile::tempdir().unwrap();
            let (_, _, mut file) = snapshot(node.path(), &source, 1024).await;
            use std::io::{Read, Seek, SeekFrom};
            file.seek(SeekFrom::Start(0)).unwrap();
            let mut hash = sha2::Sha256::new();
            let mut buffer = [0; 64 << 10];
            loop { let count = file.read(&mut buffer).unwrap(); if count == 0 { break; } hash.update(&buffer[..count]); }
            (file, 1, 1, 1000, hex::encode(hash.finalize()))
        };
        let target = tempfile::tempdir().unwrap();
        let store = local(target.path()).with_archive_encoding(ArchiveEncoding::Zstd).unwrap();
        let start = std::time::Instant::now();
        let before = usage();
        let staged = store.stage_compressed_snapshot(inc, index, clock, &file).await.unwrap();
        let encoded = store.inner.head(&staged.staged.key).await.unwrap().size;
        assert!(staged.content == expected, "offline content digest differs");
        assert!(hex::encode(staged.verified.sha256) == expected, "offline readback digest differs");
        assert_eq!(staged.verified.bytes, file.metadata().unwrap().len());
        assert!(store.snapshot_copies(0).await.unwrap().is_empty());
        let after = usage();
        println!("{}", serde_json::json!({"scope":"unselected actual Store archive writer/readback", "plain_bytes":staged.verified.bytes,"encoded_bytes":encoded,"elapsed_ms":start.elapsed().as_millis(),"cpu_us":after.1-before.1,"process_peak_rss_bytes":after.0,"selectable_archives":0}));
        drop(staged);
        no_staging(target.path());
    });
}
