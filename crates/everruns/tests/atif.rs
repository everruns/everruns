//! Framework consumers can export existing event logs without server dependencies.
use everruns::atif::{AtifOptions, build_trajectory};

#[test]
fn framework_exposes_shared_atif_export() {
    let exported = build_trajectory(
        Some("session_synthetic"),
        &[],
        Default::default(),
        AtifOptions::default(),
    );
    assert_eq!(exported.document["schema_version"], "ATIF-v1.7");
    assert_eq!(exported.document["session_id"], "session_synthetic");
    assert_eq!(exported.document["final_metrics"]["total_steps"], 0);
}
