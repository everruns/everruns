//! Offline cold-copy qualification. There is intentionally no public host
//! activation API until the registry/pending-marker crash handoff is qualified.
use super::*;
use crate::storage::custody::backup_read::NativeBackupReader;

pub(super) fn copy_tree(from: &Path, to: &Path, budget: &mut (usize, u64)) {
    for entry in std::fs::read_dir(from).unwrap() {
        assert!(budget.0 > 0);
        budget.0 -= 1;
        let entry = entry.unwrap();
        if entry.file_name() == ".custody" {
            continue;
        }
        let meta = std::fs::symlink_metadata(entry.path()).unwrap();
        let output = to.join(entry.file_name());
        if meta.is_dir() {
            std::fs::DirBuilder::new()
                .mode(0o700)
                .create(&output)
                .unwrap();
            copy_tree(&entry.path(), &output, budget);
        } else {
            assert!(meta.is_file() && meta.len() <= budget.1);
            budget.1 -= meta.len();
            std::fs::copy(entry.path(), &output).unwrap();
            File::open(&output)
                .unwrap()
                .set_times(std::fs::FileTimes::new().set_modified(meta.modified().unwrap()))
                .unwrap();
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn captured_copy_preserves_old_census_and_rebuilds_a_populated_writer_without_old_cache() {
    use crate::state::{Command, SessionState};
    let parent = tempfile::tempdir().unwrap();
    let encoded = format!(
        "native-v2+{}",
        url::Url::from_directory_path(parent.path().join("source")).unwrap()
    );
    let primary = NativePrimary::initialize_empty(&encoded).unwrap();
    let local = private_dir();
    let node = primary
        .start_node(
            config(local.path(), primary.view().unwrap(), 1),
            Arc::new(crate::StandardHost::new()),
            Default::default(),
        )
        .await
        .unwrap();
    node.bootstrap().await.unwrap();
    node.raft
        .wait(Some(std::time::Duration::from_secs(5)))
        .current_leader(1, "cold source leader")
        .await
        .unwrap();
    let append = node.wal.custody().unwrap();
    let old_token = append.actor().unwrap().token();
    let producer = append.producer(
        primary.raw.clone(),
        node.raft.clone(),
        tokio::runtime::Handle::current(),
    );
    let session = everruns_contracts::typed_id::SessionId::new();
    let frames = producer
        .prepare(Command::Import {
            session,
            image: Box::new(SessionState {
                generation: 1,
                definition: Arc::new(serde_json::json!({"synthetic":"preserved"})),
                ..Default::default()
            }),
        })
        .await
        .unwrap()
        .collect();
    producer
        .write(Command::Batch { commands: frames })
        .await
        .unwrap();
    let historical_index = propose(node.clone(), 88).await;
    node.shipper
        .flush(historical_index, 0, || *node.shared.applied.borrow())
        .await
        .unwrap();
    node.shared.set_leading(true);
    node.raft.trigger().snapshot().await.unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(8), async {
        while !node
            .shared
            .custody_checkpoints
            .get()
            .unwrap()
            .covered(historical_index)
            .await
            .unwrap()
        {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let historical_clock = primary
        .raw
        .snapshot_copies(0)
        .await
        .unwrap()
        .into_iter()
        .max_by_key(|base| base.index)
        .unwrap()
        .clock_ms;
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    // One genuinely admitted, unfinished multipart command must remain in the
    // copied catalogue; a new lock domain is not permission to erase it.
    let partial: Vec<_> = producer
        .prepare(Command::Import {
            session: everruns_contracts::typed_id::SessionId::new(),
            image: Box::new(SessionState {
                definition: Arc::new(serde_json::json!({"synthetic":"x".repeat(70_000)})),
                ..Default::default()
            }),
        })
        .await
        .unwrap()
        .collect();
    assert!(partial.len() > 1);
    producer.write(partial[0].clone()).await.unwrap();
    let through = propose(node.clone(), 99).await;
    node.shipper
        .flush(through, 0, || *node.shared.applied.borrow())
        .await
        .unwrap();
    assert!(node.shared.state.read().sessions.contains_key(&session));
    assert_eq!(node.shared.state.read().parts.len(), 1);
    let capture = private_dir();
    let backup = primary
        .capture_backup(capture.path(), 4 << 20)
        .await
        .unwrap();
    let donor = private_dir();
    copy_tree(
        &primary.raw.local_root().unwrap(),
        donor.path(),
        &mut (512, 8 << 20),
    );
    // Exact proposed native host-backup layout: no live coordinator, but the immutable
    // capture remains inside .custody/backup-current and is never moved away.
    let captured = donor.path().join(".custody/backup-current");
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(donor.path().join(".custody"))
        .unwrap();
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&captured)
        .unwrap();
    copy_tree(capture.path(), &captured, &mut (32, 4 << 20));
    let restored_root = private_dir();
    let first_restored = private_dir();
    let second_restored = private_dir();
    let roundtrip = std::env::var_os("EVERRUNS_NATIVE_BACKUP_ROUNDTRIP");
    if let Some(verifier) = &roundtrip {
        // Tiny synthetic state only. The companion uses two local encrypted
        // repositories and real PostgreSQL dump/restore. No production path,
        // credentials, remote repository or automatic public CI dependency.
        let output = std::process::Command::new("python3")
            .arg(verifier)
            .args([donor.path(), first_restored.path(), second_restored.path()])
            .arg(primary.raw.local_root().unwrap())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "paired synthetic backup failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let receipt: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(receipt["trees_equal"], true);
        assert_eq!(receipt["database_restores"], 2);
        assert_eq!(receipt["native_bytes_equal"], true);
        println!("{receipt}");
        let second = NativeBackupReader::open(
            second_restored.path(),
            &second_restored.path().join(".custody/backup-current"),
        )
        .unwrap();
        let state = second.restore_prefix(0).await.unwrap();
        assert_eq!(state.state.feed.acked, (99, 0));
        assert!(state.state.sessions.contains_key(&session));
        assert_eq!(state.state.parts.len(), 1);
        // Restic returns a complete immutable donor, including backup-current.
        // The working tree is separately staged without a live coordinator;
        // never delete/rename the capture merely to make a backup start writing.
        copy_tree(
            first_restored.path(),
            restored_root.path(),
            &mut (512, 8 << 20),
        );
    } else {
        copy_tree(donor.path(), restored_root.path(), &mut (512, 8 << 20));
    }
    drop(backup);
    drop(producer);
    node.raft.shutdown().await.unwrap();
    drop(node);
    local.close().unwrap();

    let backup_root = if roundtrip.is_some() {
        first_restored.path()
    } else {
        donor.path()
    };
    let backup_capture = backup_root.join(".custody/backup-current");
    let reader = NativeBackupReader::open(backup_root, &backup_capture).unwrap();
    let restored = reader.restore_prefix(0).await.unwrap();
    assert!(restored.state.sessions.contains_key(&session));
    assert_eq!(restored.state.parts.len(), 1);
    drop(restored);
    assert!(
        reader.stage_catalogue(backup_root).is_err(),
        "donor cannot become the recovery target"
    );
    let foreign = private_dir();
    std::fs::write(foreign.path().join(".native-store-id"), [0; 16]).unwrap();
    std::fs::set_permissions(
        foreign.path().join(".native-store-id"),
        std::fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    assert!(reader.stage_catalogue(foreign.path()).is_err());
    assert!(!foreign.path().join(".native-preparation-pending").exists());
    let staged = reader.stage_catalogue(restored_root.path()).unwrap();
    assert_eq!(
        reader.restore_prefix(0).await.unwrap().state.feed.acked,
        (99, 0)
    );
    assert!(captured.join("catalog.db").exists());
    assert!(backup_capture.join("catalog.db").exists());
    assert!(
        reader.stage_catalogue(restored_root.path()).is_err(),
        "no replacement or implicit retry of a coordinator"
    );
    let restored_uri = format!(
        "native-v2+{}",
        url::Url::from_directory_path(restored_root.path()).unwrap()
    );
    assert!(
        Store::open(&restored_uri).is_err(),
        "staging must remain disabled after a crash"
    );
    let counts = |catalog: &Catalog| catalog.cold_inventory_for_test().unwrap();
    // Both the old census and the admitted partial command remain recorded.
    assert_eq!(counts(&staged).0, 2);
    assert!(counts(&staged).1 >= 1 && counts(&staged).2 >= 1);
    let recovered = NativePrimary {
        raw: Store::native_local(restored_root.path()).unwrap(),
        catalog: staged,
        cadence: Default::default(),
        writer_version: 2,
    };
    let paused = recovered.pause(0).await.unwrap();
    let fresh = private_dir();
    let active = paused
        .prepare(&BTreeMap::from([(2, "127.0.0.1:1".into())]), 1 << 20)
        .await
        .unwrap()
        .seed(&BTreeMap::from([(2, fresh.path().to_path_buf())]))
        .await
        .unwrap()
        .activate()
        .await
        .unwrap();
    assert_eq!(active.handoff.excluded_partial_assemblies, Some(1));
    assert_eq!(active.handoff.previous_incarnation, 0);
    assert_eq!(active.handoff.incarnation, 2);
    assert!(counts(&active.primary.catalog).1 >= 1);
    assert!(
        counts(&active.primary.catalog).2 >= 1,
        "old uncertainty must survive rebuild"
    );
    let selected = active
        .primary
        .raw
        .snapshot_copies(0)
        .await
        .unwrap()
        .into_iter()
        .find(|copy| copy.key.as_ref() == active.handoff.source)
        .unwrap();
    let owned = active
        .primary
        .catalog
        .clone()
        .scoped(0, active.handoff.incarnation)
        .actor(2)
        .await
        .unwrap();
    let local =
        super::super::super::node::local(fresh.path(), owned.token().local_identity()).unwrap();
    let verified = super::super::super::catalog::verify_unstarted_rebuild_cache(
        fresh.path(),
        &selected,
        active.handoff.owner,
        2,
        1 << 20,
    )
    .unwrap();
    assert_eq!(verified.snapshot_id, active.handoff.owner.to_string());
    assert!(
        super::super::super::catalog::verify_unstarted_rebuild_cache(
            fresh.path(),
            &selected,
            uuid::Uuid::new_v4(),
            2,
            1 << 20,
        )
        .is_err()
    );
    assert!(
        super::super::super::catalog::verify_unstarted_rebuild_cache(
            fresh.path(),
            &selected,
            active.handoff.owner,
            1,
            1 << 20,
        )
        .is_err()
    );
    drop(local);
    drop(owned);
    // Explicit fixture-only publication after the owned metadata handoff. The
    // production resumable host/registry publisher is still a separate gate.
    std::fs::remove_file(restored_root.path().join(".native-preparation-pending")).unwrap();
    File::open(restored_root.path())
        .unwrap()
        .sync_all()
        .unwrap();
    let writer = NativePrimary::open(&restored_uri).unwrap();
    let resumed = writer
        .start_node(
            config(fresh.path(), writer.view().unwrap(), 2),
            Arc::new(crate::StandardHost::new()),
            Default::default(),
        )
        .await
        .unwrap();
    resumed.bootstrap().await.unwrap();
    resumed
        .raft
        .wait(Some(std::time::Duration::from_secs(5)))
        .current_leader(2, "cold restored leader")
        .await
        .unwrap();
    assert!(resumed.shared.state.read().sessions.contains_key(&session));
    assert!(resumed.shared.state.read().parts.is_empty());
    assert!(
        !resumed
            .wal
            .custody()
            .unwrap()
            .actor()
            .unwrap()
            .observe(old_token)
            .unwrap()
    );
    let last = propose(resumed.clone(), 100).await;
    resumed
        .shipper
        .flush(last, 2, || *resumed.shared.applied.borrow())
        .await
        .unwrap();
    assert!(
        super::super::super::catalog::verify_unstarted_rebuild_cache(
            fresh.path(),
            &selected,
            active.handoff.owner,
            2,
            1 << 20,
        )
        .is_err(),
        "a started seed is status/recovery, never fresh host publication"
    );
    let next = private_dir();
    let second = writer.capture_backup(next.path(), 4 << 20).await.unwrap();
    assert_eq!(
        NativeBackupReader::open(restored_root.path(), next.path())
            .unwrap()
            .restore_prefix(0)
            .await
            .unwrap()
            .state
            .feed
            .acked,
        (100, 0)
    );
    let reader = NativeBackupReader::open(restored_root.path(), next.path()).unwrap();
    let historic = reader.restore_at(0, historical_clock).await.unwrap();
    assert_eq!(historic.state.incarnation, 0);
    assert_eq!(historic.state.feed.acked, (88, 0));
    assert!(historic.state.sessions.contains_key(&session));
    assert!(historic.state.parts.is_empty());
    drop(historic);
    // A healthy active incarnation cannot conceal a missing final range in
    // the historical one. The closed ledger is its independent tail witness.
    let (first, last_old) = writer
        .raw
        .shipped(0, 0)
        .await
        .unwrap()
        .into_iter()
        .max_by_key(|range| range.1)
        .unwrap();
    let tail = restored_root
        .path()
        .join(writer.raw.log_key(0, 0, first, last_old).as_ref());
    let held = tail.with_extension("held-for-cold-fixture");
    std::fs::rename(&tail, &held).unwrap();
    assert_eq!(
        reader.restore_prefix(0).await.unwrap().state.feed.acked,
        (100, 0)
    );
    let error = reader.restore_at(0, historical_clock).await.unwrap_err();
    assert!(error.to_string().contains("known shipped tail missing"));
    std::fs::rename(&held, &tail).unwrap();
    assert_eq!(
        reader
            .restore_at(0, historical_clock)
            .await
            .unwrap()
            .state
            .feed
            .acked,
        (88, 0)
    );
    drop(second);
    resumed.raft.shutdown().await.unwrap();
    drop(resumed);
    let restarted = writer
        .start_node(
            config(fresh.path(), writer.view().unwrap(), 2),
            Arc::new(crate::StandardHost::new()),
            Default::default(),
        )
        .await
        .unwrap();
    restarted
        .raft
        .wait(Some(std::time::Duration::from_secs(5)))
        .current_leader(2, "cold writer restart")
        .await
        .unwrap();
    // Election visibility is not state-machine catch-up. Require the exact
    // acknowledged pre-restart index before reading the recovered projection.
    restarted
        .raft
        .wait(Some(std::time::Duration::from_secs(5)))
        .applied_index(Some(last), "cold writer acknowledged prefix replayed")
        .await
        .unwrap();
    assert_eq!(restarted.shared.state.read().feed.acked, (100, 0));
    let last = propose(restarted.clone(), 101).await;
    restarted
        .shipper
        .flush(last, 2, || *restarted.shared.applied.borrow())
        .await
        .unwrap();
    restarted.raft.shutdown().await.unwrap();
}
