//! Failure boundaries for the deletion authority, independent of thinning.
use super::*;
fn link(gate: &Gate, from: Scope, to: Scope, time: i64) {
    let owner = Uuid::new_v4();
    gate.db.execute("INSERT INTO closed_scopes(scope,shard,successor,owner,tip,base,sha,bytes,closed_ms) VALUES(?1,0,?2,?3,?4,'synthetic',?5,0,?6)",
        params![&from,&to,owner.as_bytes(),&[0u8;24],&[1u8;32],time]).unwrap();
}
#[test]
fn closed_window_and_missing_successor_never_authorize_reclaim() {
    let root = tempfile::tempdir().unwrap();
    let catalog = Catalog::create(&root.path().join(".custody"))
        .unwrap()
        .scoped(0, 0);
    let gate = catalog.gate().unwrap();
    let old = scope_for(0, 0);
    let middle = scope_for(0, 2);
    let active = scope_for(0, 3);
    link(&gate, old, middle, 100);
    assert!(
        !gate
            .closed_scope_expirable(&old, &middle, 100, true)
            .unwrap(),
        "full window includes boundary"
    );
    assert!(
        !gate
            .closed_scope_expirable(&old, &middle, 101, false)
            .unwrap(),
        "no qualified physical replacement"
    );
    assert!(
        gate.closed_scope_expirable(&old, &middle, 101, true)
            .unwrap()
    );
    assert!(
        !gate
            .closed_scope_expirable(&old, &active, 101, true)
            .unwrap(),
        "missing chain is not an implicit handoff"
    );
    link(&gate, middle, active, 200);
    assert!(
        gate.closed_scope_expirable(&old, &active, 101, true)
            .unwrap(),
        "old close may expire through durable later successor"
    );
    assert!(
        !gate
            .closed_scope_expirable(&middle, &active, 101, true)
            .unwrap(),
        "newer generation retains its own complete window"
    );
    assert!(
        !gate
            .closed_scope_expirable(&active, &active, i64::MAX, true)
            .unwrap(),
        "active generation never expires wholesale"
    );
    assert!(
        !gate
            .closed_scope_expirable(&scope_for(0, 1), &active, i64::MAX, true)
            .unwrap(),
        "unknown historical roots do not age into authority"
    );
}
#[test]
fn malformed_generation_chain_is_fail_closed() {
    let root = tempfile::tempdir().unwrap();
    let catalog = Catalog::create(&root.path().join(".custody"))
        .unwrap()
        .scoped(0, 0);
    let gate = catalog.gate().unwrap();
    let old = scope_for(0, 0);
    let middle = scope_for(0, 2);
    let active = scope_for(0, 3);
    link(&gate, old, middle, 100);
    link(&gate, middle, old, 100);
    assert!(
        gate.closed_scope_expirable(&old, &active, 101, true)
            .is_err()
    );
}
