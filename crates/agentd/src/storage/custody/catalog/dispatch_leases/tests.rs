use super::*;

fn frame(id: Uuid) -> Command {
    Command::Part {
        id,
        seq: 0,
        total: 1,
        at_ms: 1,
        data: "{}".into(),
    }
}

#[test]
fn shared_live_senders_never_split_the_inode_lock_domain() {
    let root = tempfile::tempdir().unwrap();
    let catalog = Catalog::create(&root.path().join("custody")).unwrap();
    let mut gate = catalog.gate().unwrap();
    let intent = gate.fixture_prepare([1; 32], [], 1, 1).unwrap();
    let first = gate.dispatch_leases(&[frame(intent.id)]).unwrap();
    gate.fixture_queued(&intent, 2).unwrap();
    let second = gate.dispatch_leases(&[frame(intent.id)]).unwrap();
    let path = gate.directory.join("dispatch").join(intent.id.to_string());
    let inode = std::fs::metadata(&path).unwrap().ino();
    assert!(
        gate.fencing(intent.id, 3)
            .unwrap_err()
            .is::<ActiveDispatch>()
    );
    assert_eq!(gate.phase(intent.id).unwrap(), Some(Phase::Queued));
    first.cleanup(&gate).unwrap();
    assert_eq!(std::fs::metadata(&path).unwrap().ino(), inode);
    assert!(
        gate.fencing(intent.id, 4)
            .unwrap_err()
            .is::<ActiveDispatch>()
    );
    second.cleanup(&gate).unwrap();
    assert!(
        !path.exists(),
        "last actual sender removes the ephemeral file"
    );
    // File absence alone never resolves the durable unknown outcome.
    assert_eq!(gate.phase(intent.id).unwrap(), Some(Phase::Queued));
    gate.fencing(intent.id, 5).unwrap();
    assert_eq!(gate.phase(intent.id).unwrap(), Some(Phase::Fencing));
    assert!(gate.dispatch_leases(&[frame(intent.id)]).is_err());
}

#[test]
fn bounded_prepared_reaping_removes_abandoned_files_but_not_live_senders() {
    let root = tempfile::tempdir().unwrap();
    let catalog = Catalog::create(&root.path().join("custody")).unwrap();
    let mut gate = catalog.gate().unwrap();
    let abandoned = gate.fixture_prepare([1; 32], [], 1, 1).unwrap();
    let live = gate.fixture_prepare([2; 32], [], 1, 1).unwrap();
    drop(gate.dispatch_leases(&[frame(abandoned.id)]).unwrap());
    let sending = gate.dispatch_leases(&[frame(live.id)]).unwrap();
    assert!(gate.expire_prepared(2, 513).is_err());
    assert_eq!(gate.expire_prepared(2, 2).unwrap(), 1);
    assert_eq!(gate.phase(abandoned.id).unwrap(), None);
    assert_eq!(gate.phase(live.id).unwrap(), Some(Phase::Prepared));
    let directory = gate.directory.join("dispatch");
    assert!(!directory.join(abandoned.id.to_string()).exists());
    assert!(directory.join(live.id.to_string()).exists());
    drop(sending); // models loss of the owning runtime/process, not a failed retry
    assert_eq!(gate.expire_prepared(2, 2).unwrap(), 1);
    assert_eq!(std::fs::read_dir(directory).unwrap().count(), 0);
}
