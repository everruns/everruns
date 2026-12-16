//! What a shard turn's tools get, per capability: the agentd half of the v2
//! parity verifier's wiring diff (`verifiers/v2-parity`, point W1).
//!
//! Every capability in the hosted catalog (`docs/api/capability-catalog.json`)
//! is named alone by an agent on a fleet. Its simulated model calls a
//! `wiring` tool, which reports what its context carries (services and
//! extensions, by name) and the tools registered for the turn, then answers
//! with that and the tools the turn offered the model. The result per capability is kept in
//! `verifiers/v2-parity/wiring/agentd.json`; the v1 half,
//! `wiring/v1.json`, was frozen when v1 retired, and the verifier's W1
//! check compares the two.
//!
//! Decisions:
//! - Each half is checked against its own file, so a change to either
//!   plane's wiring fails here first and the regenerated file shows it in
//!   review. Regenerate with `UPDATE_WIRING=1 cargo test -p
//!   everruns-agentd-testkit --test wiring`; the variable only rewrites the
//!   file, the test always runs.
//! - Each session is made as the control plane makes one in production: an
//!   org enabled on the fleet, the agent pushed in its config, the session
//!   created with the control plane's injected servers. A v1 worker always
//!   has its control plane, so a shard without one would differ in what it
//!   cannot reach, not in what it forgot to install.
//! - Parallel's hosted MCP server owns its tool list and may be unavailable
//!   or change it independently of agentd. The wiring snapshot records the
//!   local service and tools but omits provider-owned tool discovery; the
//!   Parallel capability's own tests check the server URL and configuration.

#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

mod support;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use everruns_agentd::Host;
use everruns_agentd::dp::{ConfigAck, ConfigUpdate};
use everruns_agentd_testkit::fake_cp::FakeCp;
use everruns_contracts::runtime::capabilities::injected::injected_server_url;
use everruns_contracts::runtime::capability_catalog::{CapabilityCatalog, RuntimeMcpEndpoint};
use everruns_contracts::typed_id::SessionId;
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use support::Fleet;
use support::org::{ORG, org_fleet_with_catalog};

/// The row of a session that names no capability (the worker half's).
const NONE: &str = "(none)";

const CATALOG: &str = include_str!("../../../docs/api/capability-catalog.json");

fn manifest_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../verifiers/v2-parity/wiring/agentd.json")
}

fn catalog() -> Vec<String> {
    let catalog: Value = serde_json::from_str(CATALOG).unwrap();
    catalog["capabilities"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["id"].as_str().unwrap().to_owned())
        .collect()
}

/// As the capability matrix: what an operator turns on for both planes.
fn deployment_flags() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        // SAFETY: set once, before this binary starts any fleet thread or
        // builds the hosted catalog.
        unsafe {
            std::env::set_var("FEATURE_CONTAINER_SANDBOX", "internal");
        }
    });
}

/// The smallest valid config of a capability with required settings (the
/// capability matrix's, and the worker half's).
fn config_for(id: &str) -> Option<Value> {
    Some(match id {
        "completion_requirements" => json!({
            "checks": [{ "type": "final_json", "schema": {} }]
        }),
        "dreaming" => json!({
            "destinations": [{ "mount": "/memory/user", "path": "/notes.md" }]
        }),
        "roles" => json!({ "role_set": "Maintainers" }),
        "sandbox_desktop" => json!({
            "provider": "daytona",
            "provider_config": { "desktop": true }
        }),
        _ => return None,
    })
}

/// The pushed agent of capability `id`'s row.
fn agent_id(id: &str) -> String {
    if id == NONE {
        "wiring-none".to_owned()
    } else {
        format!("wiring-{}", id.replace('_', "-"))
    }
}

fn agent_with(id: &str) -> Value {
    let mut definition = everruns_agentd_testkit::definition("wiring").unwrap();
    definition["name"] = json!(agent_id(id));
    definition["capabilities"] = if id == NONE {
        json!([])
    } else {
        json!([match config_for(id) {
            Some(config) => json!({ "ref": id, "config": config }),
            None => json!({ "ref": id }),
        }])
    };
    definition
}

fn reason(error: &str) -> String {
    error.lines().next().unwrap_or(error).trim().to_owned()
}

/// One turn of the probe in a session of `agent`, created as the control
/// plane creates one; its answer, or why there is none.
async fn probe(fleet: &Fleet, cp: &FakeCp, agent: &str) -> Result<Value, String> {
    let id = SessionId::new();
    let (status, created) = cp
        .call(
            &fleet.base(),
            Method::POST,
            &format!("/dp/v1/orgs/{ORG}/sessions"),
            &json!({ "id": id, "agent_ref": agent, "servers": cp.servers() }),
        )
        .await
        .unwrap();
    if status != StatusCode::CREATED {
        return Err(format!("session refused ({status}): {}", created["error"]));
    }
    let session = id.to_string();
    fleet.say(&session, "hello").await;
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let events = fleet.events(&session).await;
        if let Some(failed) = events.iter().find(|e| e["type"] == "turn.failed") {
            let error = failed["data"]["error"].as_str().unwrap_or("turn failed");
            return Err(format!("turn failed: {}", reason(error)));
        }
        if events.iter().any(|e| e["type"] == "turn.completed") {
            let answer = support::answers(&events)
                .into_iter()
                .rev()
                .find_map(|text| serde_json::from_str::<Value>(&text).ok());
            return answer.ok_or_else(|| "no wiring answer".to_owned());
        }
        if Instant::now() > deadline {
            return Err("turn did not finish in 30 s".into());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// The server projection test checks these declarations against its actual
/// catalog. W1 observes the resulting tool context, without invoking the
/// authority or runtime queries. Other FakeCp tests need their own catalog.
fn wiring_catalog(cp: &FakeCp) -> CapabilityCatalog {
    let mut catalog = cp.runtime_catalog();
    let bindings: Value = serde_json::from_str(include_str!(
        "../../../verifiers/v2-parity/wiring/controller.json"
    ))
    .unwrap();
    for mapping in &mut catalog.mappings {
        if let Some(deps) = bindings["dependencies"].get(&mapping.source) {
            mapping.target.capability.dependencies = serde_json::from_value(deps.clone()).unwrap();
        }
    }
    let url = |name: &str| injected_server_url(&cp.url, name);
    let authority = bindings["authority"].as_str().unwrap();
    catalog.hooks.authority = Some(RuntimeMcpEndpoint {
        name: authority.into(),
        url: url(authority),
    });
    for (name, services) in bindings["always"].as_object().unwrap() {
        catalog.always.push(
            serde_json::from_value(json!({
                "name":name, "description":"Controller context", "server":{"url":url(name)},
                "runtime_services":services, "tools":"native"
            }))
            .unwrap(),
        );
    }
    catalog
}

#[tokio::test(flavor = "multi_thread")]
async fn a_shard_turn_gets_the_wiring_its_manifest_records() {
    deployment_flags();
    let host = everruns_agentd_testkit::host();
    let (fleet, cp) = org_fleet_with_catalog(&[], wiring_catalog).await;

    // Every capability's agent in one config push, as the control plane
    // pushes an org's agents; one the host refuses is recorded, not pushed.
    let rows: Vec<String> = std::iter::once(NONE.to_owned()).chain(catalog()).collect();
    let mut found = BTreeMap::new();
    let mut changes = Vec::new();
    for id in &rows {
        let definition = agent_with(id);
        match host.agent(&definition) {
            Err(error) => {
                found.insert(
                    id.clone(),
                    json!({ "outcome": format!("refused: {}", reason(&error)) }),
                );
            }
            Ok(_) => changes.push(json!({
                "kind": "Agent", "agent_id": agent_id(id), "revision": 1, "package": definition,
            })),
        }
    }
    let ack = cp
        .push_config(
            &fleet.base(),
            ORG,
            &ConfigUpdate {
                epoch: 1,
                version: 2,
                base_version: 1,
                changes,
            },
        )
        .await
        .unwrap();
    assert_eq!(ack, ConfigAck::Ok { applied_version: 2 });

    let pushed: Vec<String> = rows
        .iter()
        .filter(|id| !found.contains_key(*id))
        .cloned()
        .collect();
    for id in &pushed {
        let entry = match probe(&fleet, &cp, &agent_id(id)).await {
            Err(why) => json!({ "outcome": why }),
            Ok(answer) => {
                // The probe's own tool is the test's, not the capability's.
                let without_probe = |list: &Value| -> Vec<Value> {
                    list.as_array()
                        .cloned()
                        .unwrap_or_default()
                        .into_iter()
                        .filter(|t| {
                            if t == "wiring" {
                                return false;
                            }
                            if id.as_str() != "parallel_search" {
                                return true;
                            }
                            // These come from live provider discovery, not
                            // from agentd's capability wiring.
                            !t.as_str().is_some_and(|name| {
                                name.starts_with("mcp_parallel__")
                                    || matches!(name, "list_mcp_resources" | "read_mcp_resource")
                            })
                        })
                        .collect()
                };
                json!({
                    "outcome": "runs",
                    "tools": without_probe(&answer["registered"]),
                    "offered": without_probe(&answer["tools"]),
                    "installed": answer["installed"],
                })
            }
        };
        found.insert(id.clone(), entry);
    }
    let found = json!({
        "_comment": "Generated by crates/agentd-testkit/tests/wiring.rs (UPDATE_WIRING=1). Do not edit by hand.",
        "capabilities": found,
    });

    let path = manifest_path();
    if std::env::var_os("UPDATE_WIRING").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut text = serde_json::to_string_pretty(&found).unwrap();
        text.push('\n');
        std::fs::write(&path, text).unwrap();
        return;
    }
    let recorded: Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap_or_else(|_| "{}".to_owned()))
            .unwrap();
    assert_eq!(
        recorded["capabilities"],
        found["capabilities"],
        "a shard turn's wiring changed; regenerate {} with UPDATE_WIRING=1",
        path.display()
    );
}
