use super::*;
use crate::storage::custody::catalog::Catalog;
use std::io::Write;
use std::os::unix::fs::symlink;

#[test]
fn collector_reclaims_abandoned_body_links_but_not_live_or_unknown_files() {
    let root = tempfile::tempdir().unwrap();
    let catalog = Catalog::create(&root.path().join(".custody")).unwrap();
    let gate = catalog.gate().unwrap();
    let live = Scratch::new(&gate).unwrap();
    let orphan = Scratch::new(&gate).unwrap();
    let mut output = orphan.file();
    output.write_all(b"immutable bytes").unwrap();
    output.sync_all().unwrap();
    let alias = root.path().join("selected-body");
    std::fs::hard_link(root.path().join(orphan.relative()), &alias).unwrap();
    let orphan = orphan.abandon();
    let scratch = root.path().join(".custody/publications-v1");
    std::fs::write(scratch.join("unknown"), b"preserve").unwrap();
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("body"), b"outside").unwrap();
    let linked = scratch.join(format!("{}.tmp", uuid::Uuid::new_v4()));
    symlink(outside.path().join("body"), &linked).unwrap();
    drop(gate);
    let reopened = Catalog::open(&root.path().join(".custody")).unwrap();
    let mut scan = Scan::default();
    let gate = reopened.gate().unwrap();
    let result = scan.reap(&gate, 128).unwrap();
    assert_eq!(result.removed, 1);
    assert_eq!(result.active, 1);
    assert_eq!(result.unknown, 2);
    assert_eq!(result.unlinked_logical_bytes, 15);
    assert!(!root.path().join(orphan).exists());
    assert_eq!(std::fs::read(alias).unwrap(), b"immutable bytes");
    assert!(root.path().join(live.relative()).exists());
    assert!(linked.symlink_metadata().unwrap().file_type().is_symlink());
    assert_eq!(
        std::fs::read(outside.path().join("body")).unwrap(),
        b"outside"
    );
}

#[test]
fn scratch_cleanup_is_bounded_and_progresses_past_unknown_entries() {
    let root = tempfile::tempdir().unwrap();
    let catalog = Catalog::create(&root.path().join(".custody")).unwrap();
    let gate = catalog.gate().unwrap();
    let scratch = root.path().join(".custody/publications-v1");
    for n in 0..129 {
        std::fs::write(scratch.join(format!("keep-{n}")), b"").unwrap();
    }
    let orphan = Scratch::new(&gate).unwrap().abandon();
    let mut scan = Scan::default();
    let mut removed = 0;
    for _ in 0..3 {
        let result = scan.reap(&gate, 128).unwrap();
        assert!(result.examined <= 128);
        removed += result.removed;
    }
    assert_eq!(removed, 1);
    assert!(!root.path().join(orphan).exists());
    assert_eq!(std::fs::read_dir(scratch).unwrap().count(), 129);
}

#[test]
fn scratch_drop_never_unlinks_a_replacement_inode() {
    let root = tempfile::tempdir().unwrap();
    let catalog = Catalog::create(&root.path().join(".custody")).unwrap();
    let gate = catalog.gate().unwrap();
    let scratch = Scratch::new(&gate).unwrap();
    let path = root.path().join(scratch.relative());
    std::fs::rename(&path, root.path().join("preserved")).unwrap();
    std::fs::write(&path, b"replacement").unwrap();
    drop(scratch);
    assert_eq!(std::fs::read(path).unwrap(), b"replacement");
}

fn checkpoint(directory: &std::path::Path) -> std::fs::File {
    let state = crate::state::ShardState {
        last_applied: Some(openraft::LogId::new(
            openraft::CommittedLeaderId::new(1, 1),
            1,
        )),
        ..Default::default()
    };
    let meta = crate::sm::Meta {
        last_log_id: state.last_applied,
        last_membership: state.membership.clone(),
        snapshot_id: "scratch-fixture".into(),
    };
    crate::sm::write_snapshot_using(directory, &meta, |output| {
        serde_json::to_writer(output, &state).map_err(io::Error::other)
    })
    .unwrap();
    File::open(directory.join("current.snap")).unwrap()
}

#[tokio::test]
async fn actual_compressed_encoder_uses_leased_scratch_and_abandoned_body_is_reclaimed() {
    let root = tempfile::tempdir().unwrap();
    let local = tempfile::tempdir().unwrap();
    let raw =
        crate::store::Store::open(url::Url::from_directory_path(root.path()).unwrap().as_str())
            .unwrap();
    let catalog = Catalog::create(&root.path().join(".custody"))
        .unwrap()
        .scoped(0, 0);
    let input = checkpoint(local.path());
    let binding = catalog.gate().unwrap().frame_identity().unwrap();
    let scratch = super::prepare(&catalog, &raw, binding).await.unwrap();
    let staged = raw
        .stage_compressed_using(0, 1, 0, &input, Some(scratch))
        .await
        .unwrap();
    let gate = catalog.gate().unwrap();
    let mut scan = Scan::default();
    let live = scan.reap(&gate, 128).unwrap();
    assert_eq!(live.active, 1);
    assert_eq!(live.removed, 0);
    drop(gate);
    let path = staged.abandon_for_test();
    let bytes = path.metadata().unwrap().len();
    assert!(bytes > 0);
    assert!(raw.snapshot_copies(0).await.unwrap().is_empty());
    let gate = catalog.gate().unwrap();
    let dead = scan.reap(&gate, 128).unwrap();
    assert_eq!(dead.removed, 1);
    assert_eq!(dead.unlinked_logical_bytes, bytes);
    assert!(!path.exists());
}

#[tokio::test]
async fn native_archive_refuses_a_scratch_file_from_another_physical_root() {
    let root = tempfile::tempdir().unwrap();
    let foreign = tempfile::tempdir().unwrap();
    let local = tempfile::tempdir().unwrap();
    let raw =
        crate::store::Store::open(url::Url::from_directory_path(root.path()).unwrap().as_str())
            .unwrap();
    let other = crate::store::Store::open(
        url::Url::from_directory_path(foreign.path())
            .unwrap()
            .as_str(),
    )
    .unwrap();
    let catalog = Catalog::create(&root.path().join(".custody"))
        .unwrap()
        .scoped(0, 0);
    let input = checkpoint(local.path());
    let binding = catalog.gate().unwrap().frame_identity().unwrap();
    let scratch = super::prepare(&catalog, &raw, binding).await.unwrap();
    assert!(
        other
            .stage_compressed_using(0, 1, 0, &input, Some(scratch))
            .await
            .is_err()
    );
    assert_eq!(std::fs::read_dir(foreign.path()).unwrap().count(), 0);
    assert_eq!(
        std::fs::read_dir(root.path().join(".custody/publications-v1"))
            .unwrap()
            .count(),
        0
    );
}
