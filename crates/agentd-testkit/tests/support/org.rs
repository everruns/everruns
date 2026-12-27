//! An org enabled on a fleet as a namespace, as the control plane creates
//! one: its sessions and the session commands the control plane
//! sends.

use everruns_agentd::dp::{ConfigChange, ConfigUpdate};
use everruns_agentd::node_control::ControlPlane;
use everruns_agentd_testkit::fake_cp::FakeCp;
use everruns_contracts::dataplane::TenantPolicy;
use everruns_contracts::dataplane_seal as seal;
use everruns_contracts::runtime::capability_catalog::CapabilityCatalog;
use everruns_contracts::typed_id::SessionId;
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};

use super::Fleet;

pub const ORG: &str = "org-a";
/// `ORG`'s data key, as the control plane keeps it: fresh per test run.
pub static DATA_KEY: std::sync::LazyLock<seal::Key> = std::sync::LazyLock::new(seal::random_key);
/// Its id, as agentd names a namespace's key (`install.rs`).
pub const DATA_KEY_ID: &str = "dk-org-a-1";

/// A fleet with `ORG` enabled, running the `echo` agent as `helper`, its
/// policy tapping `events`; and an executor.
pub async fn org_fleet(events: &[&str]) -> (Fleet, FakeCp) {
    org_fleet_with_catalog(events, FakeCp::runtime_catalog).await
}

pub async fn org_fleet_with_catalog(
    events: &[&str],
    catalog: impl FnOnce(&FakeCp) -> CapabilityCatalog,
) -> (Fleet, FakeCp) {
    let cp = FakeCp::start().await.unwrap();
    cp.set_balance(ORG, 1_000_000_000);
    let dp_key = seal::random_key();
    let mut link = ControlPlane::new(cp.url.clone());
    link.dp_key = Some(everruns_agentd::node_control::DpKey(dp_key));
    let mut fleet = Fleet::start_with_install(Some(link)).await;
    // The data plane trusts its configured control plane's origin, as
    // `agentd`'s command line does, so its injected servers on 127.0.0.1
    // pass the private-address check.
    everruns_core::mcp::trust_controller_origin(&cp.url);
    let base = fleet.base();
    cp.ensure_namespace(&base, ORG, &DATA_KEY).await.unwrap();
    let mut package = everruns_agentd_testkit::definition("echo").unwrap();
    package["name"] = json!("helper");
    let policy = TenantPolicy {
        events: events.iter().map(|t| t.to_string()).collect(),
        ..TenantPolicy::default()
    };
    cp.push(
        &base,
        ORG,
        &DATA_KEY,
        &ConfigUpdate {
            epoch: 1,
            version: 1,
            base_version: 0,
            changes: vec![
                ConfigChange::Policy(policy).to_value(),
                json!({ "kind": "Agent", "agent_id": "helper", "revision": 1, "package": package }),
            ],
        },
    )
    .await
    .unwrap();
    fleet
        .executor_with_host(1, everruns_agentd_testkit::host_with_catalog(catalog(&cp)))
        .set_dp_key(dp_key);
    // Its injected servers verify the session tokens the executor signs.
    cp.trust_data_plane(&dp_key);
    // Every shard's leader reads the org's tapped types with the tenants
    // view, once a poll.
    tokio::time::sleep(everruns_agentd::tenants::POLL * 2).await;
    (fleet, cp)
}

/// The executor [`org_fleet`] started.
pub fn org_executor(fleet: &Fleet) -> std::sync::Arc<everruns_agentd::executor::Executor> {
    fleet.executors[&1].0.clone()
}

/// A session of `ORG`, created as the control plane does.
pub async fn session(fleet: &Fleet, cp: &FakeCp) -> String {
    let id = SessionId::new();
    let (status, created) = cp
        .call(
            &fleet.base(),
            Method::POST,
            &format!("/v1/namespaces/{ORG}/sessions"),
            &json!({ "id": id, "agent_id": "helper", "servers": cp.servers() }),
        )
        .await
        .unwrap();
    assert_eq!(status, StatusCode::CREATED, "{created}");
    id.to_string()
}

/// One of the session commands a channel sends; its status and answer.
pub async fn command(
    fleet: &Fleet,
    cp: &FakeCp,
    org: &str,
    session: &str,
    command: &str,
    body: Value,
) -> (StatusCode, Value) {
    cp.call(
        &fleet.base(),
        Method::POST,
        &format!("/v1/namespaces/{org}/sessions/{session}/commands/{command}"),
        &body,
    )
    .await
    .unwrap()
}
