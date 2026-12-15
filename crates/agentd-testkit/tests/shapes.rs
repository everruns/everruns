//! v2 parity S2: agentd takes every production shape the control plane
//! compiles (S1) and runs one turn of it.
//!
//! The declarations come from `verifiers/v2-parity/shapes/v2.json`, which
//! the server's `data_plane/tests/shapes.rs` writes from the real create
//! path, so this runs what the control plane would send, not a copy made
//! here. The outcomes go to `shapes/agentd.json`, which the verifier's S2
//! check reads.
//!
//! Decisions:
//! - Each declaration's model is swapped for a simulated one that answers:
//!   the point is what agentd does with the rest of the declaration, and no
//!   test may call a real provider.
//! - A shape runs when agentd's session check takes it
//!   (`/dp/v1/orgs/{org}/session-checks`, what the control plane asks
//!   before a move), the create takes it, and one turn completes.
//! - The file is checked like the wiring manifests: the test fails when it
//!   is stale; `UPDATE_SHAPES=1 cargo test -p everruns-agentd-testkit
//!   --test shapes` rewrites it, and the test always runs.

#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

mod support;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use everruns_agentd::Host;
use everruns_agentd::dp::{ConfigAck, ConfigUpdate};
use everruns_agentd_testkit::fake_cp::FakeCp;
use everruns_contracts::typed_id::SessionId;
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use support::Fleet;
use support::org::{ORG, org_fleet};

fn shapes_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../verifiers/v2-parity/shapes")
}

fn agent_id(shape: &str) -> String {
    format!("shape-{}", shape.replace([':', '_'], "-"))
}

fn reason(error: &str) -> String {
    error.lines().next().unwrap_or(error).trim().to_owned()
}

/// The session check, the create and one turn of `agent`; why not, if not.
async fn run(fleet: &Fleet, cp: &FakeCp, agent: &str) -> Result<(), String> {
    let id = SessionId::new();
    let body = json!({ "id": id, "agent_ref": agent, "servers": cp.servers() });
    let (status, checked) = cp
        .call(
            &fleet.base(),
            Method::POST,
            &format!("/dp/v1/orgs/{ORG}/session-checks"),
            &body,
        )
        .await
        .unwrap();
    if status != StatusCode::NO_CONTENT {
        return Err(format!(
            "session check refused ({status}): {}",
            checked["error"]
        ));
    }
    let (status, created) = cp
        .call(
            &fleet.base(),
            Method::POST,
            &format!("/dp/v1/orgs/{ORG}/sessions"),
            &body,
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
            return Ok(());
        }
        if Instant::now() > deadline {
            return Err("turn did not finish in 30 s".into());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn agentd_runs_every_compiled_production_shape() {
    let compiled: Value = serde_json::from_str(
        &std::fs::read_to_string(shapes_dir().join("v2.json")).expect("S1's results"),
    )
    .unwrap();
    let host = everruns_agentd_testkit::host();
    let (fleet, cp) = org_fleet(&[]).await;

    let mut found = BTreeMap::new();
    let mut changes = Vec::new();
    let mut pushed = Vec::new();
    for (shape, entry) in compiled["shapes"].as_object().unwrap() {
        if entry["outcome"] != "compiles" {
            found.insert(shape.clone(), json!({ "outcome": "not compiled (S1)" }));
            continue;
        }
        let mut definition = entry["definition"].clone();
        definition["name"] = json!(agent_id(shape));
        definition["model"] = json!({ "provider": "llmsim", "model": "shapes" });
        match host.agent(&definition) {
            Err(error) => {
                found.insert(
                    shape.clone(),
                    json!({ "outcome": format!("refused: {}", reason(&error)) }),
                );
            }
            Ok(_) => {
                changes.push(json!({
                    "kind": "Agent", "agent_id": agent_id(shape), "revision": 1, "package": definition,
                }));
                pushed.push(shape.clone());
            }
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
    for shape in pushed {
        let outcome = match run(&fleet, &cp, &agent_id(&shape)).await {
            Ok(()) => "runs".to_owned(),
            Err(why) => why,
        };
        found.insert(shape, json!({ "outcome": outcome }));
    }

    let found = json!({
        "_comment": "Generated by crates/agentd-testkit/tests/shapes.rs (UPDATE_SHAPES=1). Do not edit by hand.",
        "shapes": found,
    });
    let path = shapes_dir().join("agentd.json");
    if std::env::var_os("UPDATE_SHAPES").is_some() {
        let mut text = serde_json::to_string_pretty(&found).unwrap();
        text.push('\n');
        std::fs::write(&path, text).unwrap();
        return;
    }
    let recorded: Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap_or_else(|_| "{}".to_owned()))
            .unwrap();
    // The whole expected file is in the message, as the server half's.
    assert!(
        recorded["shapes"] == found["shapes"],
        "what agentd does with the production shapes changed; regenerate {} with UPDATE_SHAPES=1, \
         or replace it with the file between the markers:\n----- shapes/agentd.json -----\n{}\n----- end -----",
        path.display(),
        serde_json::to_string(&found).unwrap()
    );
}
