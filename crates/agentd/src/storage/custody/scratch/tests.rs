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
