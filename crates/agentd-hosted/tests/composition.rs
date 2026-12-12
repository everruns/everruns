#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

use everruns_agentd::Host;
#[test]
fn product_composition_preserves_integrations_without_changing_generic_default() {
    let generic = everruns_agentd::StandardHost::new().capability_registry();
    assert!(!generic.has("platform"));
    let hosted = everruns_agentd_hosted::host().capability_registry();
    for id in ["platform", "data_knowledge", "browser_use", "modal"] {
        assert!(hosted.has(id), "{id}");
    }
    let platform = hosted.get("platform").unwrap();
    let docs = platform
        .mounts()
        .into_iter()
        .find(|mount| mount.path == "/docs")
        .unwrap();
    let everruns_core::capability_types::MountSource::Virtual { tree } = docs.source else {
        panic!("product docs must be a readonly virtual tree")
    };
    assert!(tree.all_files().next().is_some());
}

#[test]
fn product_services_are_explicit_and_generic_services_remain_unconfigured() {
    let generic = everruns_agentd::StandardHost::new();
    assert!(generic.lease_cleanup().is_none());
    assert!(generic.decision_model_executor().is_none());
    let hosted = everruns_agentd_hosted::host();
    assert!(hosted.lease_cleanup().is_some());
    assert!(hosted.decision_model_executor().is_some());
}
