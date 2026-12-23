#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

use everruns_agentd::Host;
#[test]
fn product_composition_keeps_integrations_and_leaves_served_capabilities_to_the_server() {
    let generic = everruns_agentd::StandardHost::new().capability_registry();
    assert!(!generic.has("platform"));
    let hosted = everruns_agentd_hosted::host().capability_registry();
    for id in [
        "browser_use",
        "modal",
        "platform_management",
        "slack_model_view",
    ] {
        assert!(hosted.has(id), "{id}");
    }
    // Served whole by the control plane over MCP, its docs mount included
    // (`server::injected::platform_chat`): nodes carry no copy.
    for id in ["platform", "knowledge", "slack", "plugins"] {
        assert!(!hosted.has(id), "{id}");
    }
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
