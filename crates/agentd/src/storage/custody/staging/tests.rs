use super::*;
use crate::storage::custody::{backend, catalog::Catalog, publication, snapshot};
use futures::StreamExt;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt, symlink};

fn checkpoint(catalog: &Catalog, local: &std::path::Path) -> snapshot::Captured {
    let state = crate::state::ShardState {
        last_applied: Some(openraft::LogId::new(
            openraft::CommittedLeaderId::new(1, 1),
            1,
        )),
        ..Default::default()
    };
    let gate = catalog.gate().unwrap();
    let context = snapshot::prepare(&gate, 0, &state, 100, 10, 1 << 20).unwrap();
    drop(gate);
    context
        .write(
            local,
            &crate::sm::Meta {
                last_log_id: state.last_applied,
                last_membership: Default::default(),
                snapshot_id: "staging-crash".into(),
            },
        )
        .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stale_retirement_cannot_delete_a_replaced_directory_or_starve_a_different_orphan() {
    let root = tempfile::tempdir().unwrap();
    let local = tempfile::tempdir().unwrap();
    let preserved = tempfile::tempdir().unwrap();
    let raw = Store::open(url::Url::from_directory_path(root.path()).unwrap().as_str()).unwrap();
    let catalog = Catalog::create(&root.path().join(".custody"))
        .unwrap()
        .scoped(0, 0);
    let captured = checkpoint(&catalog, local.path());
    let old = raw
        .stage_compressed_snapshot(0, 1, 0, &captured.file)
        .await
        .unwrap()
        .abandon_for_test();
    let good = raw
        .stage_compressed_snapshot(0, 1, 0, &captured.file)
        .await
        .unwrap()
        .abandon_for_test();
    let meta = std::fs::metadata(&old).unwrap();
    let mut identity = [0; 16];
    identity[..8].copy_from_slice(&meta.dev().to_le_bytes());
    identity[8..].copy_from_slice(&meta.ino().to_le_bytes());
    let name = old.file_name().unwrap().to_str().unwrap().to_owned();
    assert!(
        catalog
            .gate()
            .unwrap()
            .remember_archive_retirement(&name, identity)
            .unwrap()
    );
    std::fs::rename(&old, preserved.path().join("original")).unwrap();
    std::fs::DirBuilder::new().mode(0o700).create(&old).unwrap();
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.create_new(true).write(true).mode(0o600);
    options
        .open(old.join(crate::storage::archive_write::STAGING_LEASE))
        .unwrap();
    options
        .open(old.join("snapshot"))
        .unwrap()
        .write_all(b"replacement")
        .unwrap();
    tokio::task::spawn_blocking(move || {
        let mut scan = Scan::default();
        for _ in 0..20 {
            scan.reap(&catalog.gate()?, &raw, 1)?;
        }
        Ok::<_, anyhow::Error>(())
    })
    .await
    .unwrap()
    .unwrap();
    assert_eq!(std::fs::read(old.join("snapshot")).unwrap(), b"replacement");
    assert!(preserved.path().join("original/snapshot").exists());
    assert!(
        !good.exists(),
        "one stale/unknown identity cannot block unrelated real orphan progress"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn archive_staging_retirement_survives_losing_the_last_marker_before_directory_unlink() {
    for directory_removed in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let local = tempfile::tempdir().unwrap();
        let raw =
            Store::open(url::Url::from_directory_path(root.path()).unwrap().as_str()).unwrap();
        let metadata = root.path().join(".custody");
        let catalog = Catalog::create(&metadata).unwrap().scoped(0, 0);
        let captured = checkpoint(&catalog, local.path());
        let orphan = raw
            .stage_compressed_snapshot(0, 1, 0, &captured.file)
            .await
            .unwrap()
            .abandon_for_test();
        let (worker_catalog, worker_store) = (catalog.clone(), raw.clone());
        let error = tokio::task::spawn_blocking(move || {
            let mut scan = Scan {
                crash_after_unlink: !directory_removed,
                crash_after_directory: directory_removed,
                ..Default::default()
            };
            scan.reap(&worker_catalog.gate()?, &worker_store, 128)
        })
        .await
        .unwrap()
        .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("injected archive staging interruption")
        );
        assert_eq!(orphan.exists(), !directory_removed);
        if !directory_removed {
            assert_eq!(std::fs::read_dir(&orphan).unwrap().count(), 0);
        }
        assert_eq!(
            catalog
                .gate()
                .unwrap()
                .archive_retirements(None, 128)
                .unwrap()
                .len(),
            1
        );
        drop(catalog);
        let reopened = Catalog::open(&metadata).unwrap().scoped(0, 0);
        let worker_reopened = reopened.clone();
        tokio::task::spawn_blocking(move || {
            Scan::default().reap(&worker_reopened.gate()?, &raw, 128)
        })
        .await
        .unwrap()
        .unwrap();
        assert!(
            !orphan.exists(),
            "a known interrupted retirement must resume after its marker is gone"
        );
        assert!(
            reopened
                .gate()
                .unwrap()
                .archive_retirements(None, 128)
                .unwrap()
                .is_empty()
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bounded_staging_reaper_preserves_live_unknown_and_selected_archives_and_reclaims_a_real_orphan()
 {
    let root = tempfile::tempdir().unwrap();
    let local = tempfile::tempdir().unwrap();
    let raw = Store::open(url::Url::from_directory_path(root.path()).unwrap().as_str()).unwrap();
    let catalog = Catalog::create(&root.path().join(".custody"))
        .unwrap()
        .scoped(0, 0);
    let state = crate::state::ShardState {
        last_applied: Some(openraft::LogId::new(
            openraft::CommittedLeaderId::new(1, 1),
            1,
        )),
        ..Default::default()
    };
    let captured = {
        let gate = catalog.gate().unwrap();
        let context = snapshot::prepare(&gate, 0, &state, 100, 10, 1 << 20).unwrap();
        drop(gate);
        context
            .write(
                local.path(),
                &crate::sm::Meta {
                    last_log_id: state.last_applied,
                    last_membership: Default::default(),
                    snapshot_id: "staging".into(),
                },
            )
            .unwrap()
    };
    let file = captured.file.try_clone().unwrap();
    let selected = publication::snapshot(&catalog, &raw, captured)
        .await
        .unwrap();
    let live = raw.stage_compressed_snapshot(0, 1, 0, &file).await.unwrap();
    let orphan = raw
        .stage_compressed_snapshot(0, 1, 0, &file)
        .await
        .unwrap()
        .abandon_for_test();
    assert_eq!(
        std::fs::metadata(&orphan).unwrap().permissions().mode() & 0o077,
        0
    );
    let length = std::fs::metadata(orphan.join("snapshot")).unwrap().len();
    assert!(length > 0);
    let legacy = root.path().join(".archive-stage-legacy");
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&legacy)
        .unwrap();
    std::fs::write(legacy.join("snapshot"), b"unqualified legacy staging").unwrap();
    let foreign = tempfile::tempdir().unwrap();
    std::fs::write(foreign.path().join("keep"), b"not a store object").unwrap();
    let alias = root.path().join(".archive-stage-symlink");
    symlink(foreign.path(), &alias).unwrap();
    let (worker_catalog, worker_store) = (catalog.clone(), raw.clone());
    let totals = tokio::task::spawn_blocking(move || {
        let mut scan = Scan::default();
        let mut totals = Reaped::default();
        // One entry per work unit: non-staging/unknown entries must not starve
        // a later orphan. The cursor is retained across independent Gates.
        for _ in 0..20 {
            let part = scan.reap(&worker_catalog.gate()?, &worker_store, 1)?;
            assert!(part.examined <= 1);
            totals.active += part.active;
            totals.unknown += part.unknown;
            totals.removed += part.removed;
            totals.unlinked_logical_bytes += part.unlinked_logical_bytes;
        }
        Ok::<_, anyhow::Error>(totals)
    })
    .await
    .unwrap()
    .unwrap();
    assert_eq!(totals.removed, 1);
    assert_eq!(totals.unlinked_logical_bytes, length);
    assert!(totals.active > 0 && totals.unknown > 0);
    assert!(!orphan.exists());
    assert!(legacy.join("snapshot").exists());
    assert!(alias.symlink_metadata().unwrap().file_type().is_symlink());
    assert!(foreign.path().join("keep").exists());
    let view = backend::guarded(&raw, &catalog).unwrap();
    assert_eq!(
        view.snapshot_copies(0).await.unwrap(),
        std::slice::from_ref(&selected)
    );
    for _ in 0..2 {
        let restored = view.read_snapshot_state(&selected).await.unwrap();
        assert_eq!(restored.last_applied, state.last_applied);
    }
    for item in view
        .inner
        .list(Some(&view.key("")))
        .collect::<Vec<_>>()
        .await
    {
        let key = crate::storage::custody::relative(&view, &item.unwrap().location).unwrap();
        assert!(!key.starts_with(".archive-stage-"));
    }
    drop(live);
}
