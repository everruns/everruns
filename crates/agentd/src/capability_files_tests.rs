use std::sync::Arc;

use serde_json::{Value, json};

fn with(capabilities: Value) -> Arc<Value> {
    Arc::new(json!({
        "name": "docs",
        "instructions": "Answer.",
        "model": { "provider": "llmsim", "model": "echo" },
        "capabilities": capabilities,
    }))
}

fn registry() -> Arc<everruns_core::capabilities::CapabilityRegistry> {
    Arc::new(
        everruns_capabilities::capabilities::hosted_capability_registry_for_grade(
            everruns_core::DeploymentGrade::Prod,
        ),
    )
}

#[tokio::test]
async fn an_agent_without_mounting_capabilities_gets_nothing() {
    let definition = with(json!([{ "ref": "current_time" }]));
    let backends = super::attach(
        everruns_core::host::HostBackends::in_memory(),
        &definition,
        &registry(),
    );
    assert!(backends.file_mounts.is_empty());
    assert!(super::starter_files(&definition, &registry()).is_empty());
}

#[test]
fn inline_capability_files_are_starter_files() {
    let definition = with(json!([{ "ref": "data_knowledge" }]));
    let files = super::starter_files(&definition, &registry());
    let index = files
        .iter()
        .find(|f| f.path == "/knowledge/index.md")
        .unwrap_or_else(|| panic!("{files:?}"));
    assert!(index.is_readonly);
    assert!(files.iter().any(|f| f.path == "/knowledge/tables/index.md"));
    // No virtual tree among them: those are mounted, not copied.
    assert!(
        super::starter_files(&with(json!([{ "ref": "platform" }])), &registry())
            .iter()
            .all(|f| !f.path.starts_with("/docs"))
    );
}
