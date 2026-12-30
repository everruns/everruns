use super::*;

fn count(gate: &Gate, table: &str) -> i64 {
    // Test-only table names are static literals from the schema.
    gate.db
        .query_row(&format!("SELECT count(*) FROM {table}"), [], |row| {
            row.get(0)
        })
        .unwrap()
}

#[test]
fn a_live_catalogue_handle_cannot_rebind_to_copied_metadata_or_a_replaced_lock_domain() {
    for replaced in [
        "root",
        "catalogue",
        "gate",
        "catalog.db",
        "dispatch",
        "actors",
        "publications-v1",
    ] {
        let parent = tempfile::tempdir().unwrap();
        let primary = parent.path().join("primary");
        std::fs::create_dir(&primary).unwrap();
        let metadata = primary.join(".custody");
        let catalog = Catalog::create(&metadata).unwrap();
        let held = catalog.gate().unwrap();
        let logical = held.identity().unwrap();
        let saved = parent.path().join("preserved");
        match replaced {
            "root" | "catalogue" => {
                std::fs::rename(
                    if replaced == "root" {
                        &primary
                    } else {
                        &metadata
                    },
                    &saved,
                )
                .unwrap();
                std::fs::create_dir_all(metadata.join("dispatch")).unwrap();
                std::fs::create_dir(metadata.join("actors")).unwrap();
                std::fs::DirBuilder::new()
                    .mode(0o700)
                    .create(metadata.join("publications-v1"))
                    .unwrap();
                let origin = if replaced == "root" {
                    saved.join(".custody")
                } else {
                    saved.clone()
                };
                for name in ["gate", "catalog.db"] {
                    std::fs::copy(origin.join(name), metadata.join(name)).unwrap();
                }
            }
            "dispatch" | "actors" | "publications-v1" => {
                std::fs::rename(metadata.join(replaced), &saved).unwrap();
                std::fs::create_dir(metadata.join(replaced)).unwrap();
            }
            name => {
                std::fs::rename(metadata.join(name), &saved).unwrap();
                std::fs::copy(&saved, metadata.join(name)).unwrap();
            }
        }
        assert!(
            held.identity().is_err(),
            "an owned Gate must notice replaced {replaced}, even with the same logical UUID/epoch"
        );
        drop(held);
        assert!(
            catalog.gate().is_err(),
            "an old handle cannot silently join the replacement lock domain"
        );
        // Explicit quiesced reopen binds the new native identities. This is
        // logical-metadata portability, not activation/backup consistency proof.
        assert_eq!(
            Catalog::open(&metadata)
                .unwrap()
                .gate()
                .unwrap()
                .identity()
                .unwrap(),
            logical
        );
    }
}

#[test]
fn reopening_never_recreates_missing_or_unknown_metadata() {
    let parent = tempfile::tempdir().unwrap();
    let path = parent.path().join("custody");
    assert!(Catalog::open(&path).is_err());
    assert!(!path.exists());
    let catalog = Catalog::create(&path).unwrap();
    assert!(Catalog::create(&path).is_err());
    {
        let gate = catalog.gate().unwrap();
        gate.db.execute_batch("DROP TABLE metadata; CREATE TABLE metadata(version); INSERT INTO metadata VALUES(2)").unwrap();
    }
    assert!(Catalog::open(&path).is_err());
    std::fs::remove_file(path.join("catalog.db")).unwrap();
    assert!(catalog.gate().is_err());
    assert!(!path.join("catalog.db").exists());
}

#[test]
fn preparation_is_atomic_bounded_and_not_a_data_pin() {
    let parent = tempfile::tempdir().unwrap();
    let catalog = Catalog::create(&parent.path().join("custody")).unwrap();
    let mut gate = catalog.gate().unwrap();
    assert!(
        gate.fixture_prepare([1; 32], ["packs/a".into(), "packs/b".into()], 1, 1)
            .is_err()
    );
    assert_eq!(count(&gate, "intents"), 0);
    assert_eq!(count(&gate, "dependencies"), 0);
    assert!(
        gate.fixture_prepare([1; 32], ["/packs/a".into()], 1, 1)
            .is_err()
    );
    assert_eq!(count(&gate, "intents"), 0);
    let intent = gate
        .fixture_prepare([1; 32], ["packs/a".into(), "packs/a".into()], 1, 2)
        .unwrap();
    assert_eq!(count(&gate, "dependencies"), 1);
    assert_eq!(gate.phase(intent.id).unwrap(), Some(Phase::Prepared));
    assert!(!gate.protected("packs/a").unwrap());
    assert_eq!(gate.expire_prepared(2, 1).unwrap(), 1);
    assert!(gate.fixture_queued(&intent, 3).is_err());
    assert_eq!(count(&gate, "dependencies"), 0);
}

#[test]
fn an_ambiguous_dispatch_survives_reopen_and_cannot_be_cleared_by_retry_or_age() {
    let parent = tempfile::tempdir().unwrap();
    let path = parent.path().join("custody");
    let catalog = Catalog::create(&path).unwrap();
    let intent;
    {
        let mut gate = catalog.gate().unwrap();
        intent = gate
            .fixture_prepare([1; 32], ["packs/a".into()], 1, 1)
            .unwrap();
        let wrong = Intent {
            id: intent.id,
            source: [2; 32],
        };
        assert!(gate.fixture_queued(&wrong, 2).is_err());
        gate.fixture_queued(&intent, 2).unwrap();
    }
    let reopened = Catalog::open(&path).unwrap();
    let mut gate = reopened.gate().unwrap();
    assert_eq!(gate.phase(intent.id).unwrap(), Some(Phase::Queued));
    assert!(gate.protected("packs/a").unwrap());
    assert!(!gate.protected("packs/orphan").unwrap());
    assert!(gate.fixture_queued(&intent, 3).is_err());
    assert_eq!(gate.expire_prepared(i64::MAX, 100).unwrap(), 0);
    gate.fencing(intent.id, 4).unwrap();
    assert_eq!(gate.phase(intent.id).unwrap(), Some(Phase::Fencing));
    assert!(gate.protected("packs/a").unwrap());
    assert!(gate.fixture_queued(&intent, 5).is_err());
    assert_eq!(gate.expire_prepared(i64::MAX, 100).unwrap(), 0);
}

#[test]
fn independent_collectors_wait_for_the_same_admission_gate() {
    use std::sync::mpsc;
    use std::time::Duration;
    let parent = tempfile::tempdir().unwrap();
    let catalog = Catalog::create(&parent.path().join("custody")).unwrap();
    let gate = catalog.gate().unwrap();
    let other = catalog.clone();
    let (started_tx, started_rx) = mpsc::channel();
    let (held_tx, held_rx) = mpsc::channel();
    let collector = std::thread::spawn(move || {
        started_tx.send(()).unwrap();
        let gate = other.gate().unwrap();
        held_tx.send(()).unwrap();
        drop(gate);
    });
    started_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(held_rx.recv_timeout(Duration::from_millis(50)).is_err());
    drop(gate);
    held_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    collector.join().unwrap();
}

#[test]
fn bounded_orphan_preparation_cleanup_preserves_live_dispatches() {
    let parent = tempfile::tempdir().unwrap();
    let catalog = Catalog::create(&parent.path().join("custody")).unwrap();
    let mut gate = catalog.gate().unwrap();
    for at in 0..4 {
        gate.fixture_prepare([1; 32], ["packs/orphan".into()], at, 1)
            .unwrap();
    }
    let live = gate
        .fixture_prepare([2; 32], ["packs/live".into()], 0, 1)
        .unwrap();
    gate.fixture_queued(&live, 1).unwrap();
    assert_eq!(gate.expire_prepared(3, 2).unwrap(), 2);
    assert_eq!(gate.expire_prepared(3, 2).unwrap(), 1);
    assert_eq!(gate.expire_prepared(3, 2).unwrap(), 0);
    assert_eq!(count(&gate, "intents"), 2);
    assert!(gate.protected("packs/live").unwrap());
    assert_eq!(gate.expire_prepared(4, 10).unwrap(), 1);
    assert_eq!(count(&gate, "intents"), 1);
    assert_eq!(count(&gate, "dependencies"), 1);
}
