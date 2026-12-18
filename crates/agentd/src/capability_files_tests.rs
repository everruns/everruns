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

/// A capability that mounts a small read-only inline tree, the shape skills and
/// plugin capabilities contribute.
struct Scaffold;

impl everruns_core::capabilities::Capability for Scaffold {
    fn id(&self) -> &str {
        "scaffold"
    }

    fn name(&self) -> &str {
        "Scaffold"
    }

    fn description(&self) -> &str {
        "Mounts a read-only scaffold."
    }

    fn mounts(&self) -> Vec<everruns_core::capability_types::MountPoint> {
        use everruns_core::capability_types::{MountDirectoryBuilder, MountPoint};
        let tree = MountDirectoryBuilder::new()
            .file("index.md", "# Index")
            .dir(
                "tables",
                MountDirectoryBuilder::new().file("index.md", "# Tables"),
            )
            .build();
        vec![MountPoint::readonly("/knowledge", tree, self.id())]
    }
}

fn registry() -> Arc<everruns_core::capabilities::CapabilityRegistry> {
    let mut registry = everruns_capabilities::capabilities::hosted_capability_registry_for_grade(
        everruns_core::DeploymentGrade::Prod,
    );
    registry.register(Scaffold);
    Arc::new(registry)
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
    let definition = with(json!([{ "ref": "scaffold" }]));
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
