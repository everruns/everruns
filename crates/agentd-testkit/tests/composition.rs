//! Plain agentd is the product data plane node: the same capabilities, and
//! the control plane serves the rest whole over MCP.
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

use everruns_agentd::Host;
use std::collections::BTreeSet;

fn ids(registry: &everruns_core::capabilities::CapabilityRegistry) -> BTreeSet<String> {
    registry
        .list()
        .iter()
        .map(|capability| capability.id().to_string())
        .collect()
}

#[test]
fn plain_agentd_carries_every_capability_a_product_node_does() {
    let grade = everruns_core::DeploymentGrade::from_env();
    let plain = ids(&everruns_agentd::StandardHost::new().capability_registry());
    let node = ids(
        &everruns_capabilities::integrations_catalog::data_plane_capability_registry_for_grade(
            grade,
        ),
    );
    assert_eq!(plain, node);
}

#[test]
fn a_node_leaves_out_exactly_the_capabilities_the_server_serves() {
    let grade = everruns_core::DeploymentGrade::from_env();
    let full =
        ids(&everruns_capabilities::integrations_catalog::oss_capability_registry_for_grade(grade));
    let node = ids(&everruns_agentd::StandardHost::new().capability_registry());
    let mut served = everruns_core::capabilities::CapabilityRegistry::new();
    everruns_capabilities::capabilities::register_served_capabilities(&mut served);
    let served = ids(&served);
    assert_eq!(
        served,
        [
            "knowledge",
            "model_scout",
            "openrouter_workspace",
            "personal_browser",
            "platform",
            "plugins",
            "poppy_client",
            "self_setup",
            "slack",
            "user_mcp"
        ]
        .map(String::from)
        .into(),
    );
    assert!(node.is_subset(&full));
    assert_eq!(
        full.difference(&node).cloned().collect::<BTreeSet<_>>(),
        served
    );
}

#[test]
fn plain_agentd_releases_leases_and_runs_decision_models() {
    let host = everruns_agentd::StandardHost::new();
    assert!(host.lease_cleanup().is_some());
    assert!(host.decision_model_executor().is_some());
}
