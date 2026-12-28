//! The feature endpoint fences old CP Acks, and mode survives Raft restart.
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]
use crate::support;
use everruns_agentd::platform::Op;
use everruns_agentd::session_records::RecordOp;
use everruns_agentd::state::Command;
use everruns_agentd_testkit::fake_cp::FakeCp;
use everruns_contracts::runtime::session_resource::{
    RegisterSessionResource, SessionResourceStatus,
};
use everruns_contracts::typed_id::{EventId, SessionId};
use serde_json::{Value, json};
use support::Fleet;
fn mutation(session: SessionId, name: &str) -> Value {
    serde_json::to_value(Command::Platform {
        session,
        action: Op::Records(RecordOp::RegisterResource {
            entry: RegisterSessionResource {
                session_id: session,
                resource_id: "same".into(),
                kind: "browser".into(),
                display_name: name.into(),
                status: SessionResourceStatus::Active,
                metadata: json!({}),
            },
        }),
        now_ms: chrono::Utc::now().timestamp_millis(),
        seed: EventId::new(),
    })
    .unwrap()
}
async fn finalize(fleet: &Fleet, version: u32) {
    let leader = fleet.leader(0).await;
    let addr = fleet
        .addrs(0)
        .into_iter()
        .find(|(id, _)| *id == leader)
        .unwrap()
        .1;
    let reply = fleet
        .http
        .post(format!("http://{addr}/shard/protocol/finalize"))
        .json(&json!({"version":version}))
        .send()
        .await
        .unwrap();
    assert!(
        reply.status().is_success(),
        "{}",
        reply.text().await.unwrap()
    );
    fleet
        .until("protocol committed", || async {
            let inspected: Value = fleet
                .http
                .get(format!("http://{addr}/shard/inspect"))
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            inspected["active_protocol_version"] == version
        })
        .await;
}
#[tokio::test(flavor = "multi_thread")]
async fn old_cp_keeps_pre4_wire_while_bootstrap_proof_gates_only_mirrors_after_restart() {
    let cp = FakeCp::start().await.unwrap();
    let key = everruns_contracts::dataplane_seal::random_key();
    cp.set_mutable_key(key);
    // CP callback bearer differs from the node's private fleet credential.
    cp.set_mutable_callback_token("cp-link-credential-not-fleet".into());
    cp.set_link_token("private-fleet-credential");
    let mut link = everruns_agentd::node_control::ControlPlane::new(cp.url.clone());
    link.dp_key = Some(everruns_agentd::node_control::DpKey(key));
    link.token = Some("private-fleet-credential".into());
    let mut fleet = Fleet::start_with_cp(Some(link)).await;
    cp.set_mutable_gateway(fleet.base());
    let session = fleet.create_in("chat", 0).await;
    let id: SessionId = session.parse().unwrap();
    assert_eq!(
        fleet
            .propose(0, json!({"op":"assign","session":session,"tenant":"org-a"}))
            .await["result"],
        "ok"
    );
    finalize(&fleet, 2).await;
    finalize(&fleet, 3).await;
    cp.set_mutable_enabled(true);
    assert_eq!(
        fleet.propose(0, mutation(id, "active3-legacy")).await["result"],
        "value"
    );
    assert!(
        cp.mutable_records().unwrap().is_empty(),
        "readable4/active3 must not opt in"
    );
    cp.set_mutable_enabled(false);
    finalize(&fleet, 4).await;
    // The ratchet adds only a projection fence: admission and actual epoch
    // claims remain available while an older CP cannot authorize the baseline.
    let admitted = fleet
        .say(
            &session,
            "work remains admissible during projection recovery",
        )
        .await;
    assert_eq!(admitted["status"], "accepted");
    let leader = fleet.leader(0).await;
    let claimed = fleet
        .propose(
            0,
            serde_json::to_value(Command::Claim {
                injected_runtime: false,
                session: id,
                holder: "bootstrap-liveness".into(),
                node: leader,
                ttl_ms: 1000,
                now_ms: chrono::Utc::now().timestamp_millis(),
                claim_id: Some(EventId::new()),
            })
            .unwrap(),
        )
        .await;
    assert_eq!(claimed["result"], "value");
    assert!(
        claimed["value"]["fence"]
            .as_u64()
            .is_some_and(|fence| fence > 0),
        "pending projection must not freeze claims: {claimed}"
    );
    let addr = fleet
        .addrs(0)
        .into_iter()
        .find(|(node, _)| *node == leader)
        .unwrap()
        .1;
    // Do one request, since Fleet::propose intentionally retries transport
    // failures and this unavailable proof is the observed result under test.
    let held = fleet
        .http
        .post(format!("http://{addr}/shard/propose"))
        .json(&mutation(id, "must-wait-for-proof"))
        .send()
        .await
        .unwrap();
    assert_eq!(
        held.status(),
        reqwest::StatusCode::SERVICE_UNAVAILABLE,
        "mirrored mutation must wait for current-fleet proof"
    );
    fleet
        .until("legacy feed delivered", || async {
            fleet.stats(0).await["feed_pending"] == 0
        })
        .await;
    assert!(cp.mutable_records().unwrap().is_empty());
    check_callback_auth(&fleet, id, &key).await;
    cp.set_mutable_enabled(true);
    // Restart resets process-local discovery cooldown. The durable pending
    // marker survives, and current-fleet proof enables the mirrored mutation.
    let nodes: Vec<_> = fleet.addrs(0).into_iter().map(|(id, _)| id).collect();
    for node in &nodes {
        fleet.restart_with(0, *node, |_| {});
    }
    fleet.leader(0).await;
    // A new leader proves the current fleet shortly after it is elected;
    // until then the mutation is rejected and changes nothing, so it is
    // tried again (CI flake 2026-12-15: proposed before the proof).
    fleet
        .until("mirrored mutation admitted after proof", || async {
            fleet.propose(0, mutation(id, "modern")).await["result"] == "value"
        })
        .await;
    fleet
        .until("proven baseline and projection delivered", || async {
            let records = cp.mutable_records().unwrap();
            records.iter().any(|r| r["type"] == "MutableReset")
                && records.iter().any(|r| {
                    r["type"] == "Session"
                        && r["projection_only"] == true
                        && r["history_branch"].is_u64()
                })
        })
        .await;
    fleet
        .until("modern prefix drained", || async {
            fleet.stats(0).await["feed_pending"] == 0
        })
        .await;
    let seen = cp.mutable_records().unwrap().len();
    cp.set_mutable_enabled(false);
    for node in &nodes {
        fleet.restart_with(0, *node, |_| {});
    }
    fleet.leader(0).await;
    assert_eq!(
        fleet
            .propose(0, mutation(id, "queued-after-downgrade"))
            .await["result"],
        "value"
    );
    assert!(fleet.stats(0).await["feed_pending"].as_u64().unwrap() > 0);
    assert_eq!(
        cp.mutable_records().unwrap().len(),
        seen,
        "old endpoint must never Ack modern records"
    );
    cp.set_mutable_enabled(true);
    fleet
        .until("retained modern record delivered", || async {
            cp.mutable_records().unwrap().iter().any(|r| {
                r["resource"]["display_name"] == "queued-after-downgrade"
                    && r["stamp"]["revision"].as_u64().unwrap_or(0) > 0
            })
        })
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn whole_shard_pit_attests_a_new_branch_before_resuming_mutable_writes() {
    let cp = FakeCp::start().await.unwrap();
    cp.set_mutable_enabled(true);
    let key = everruns_contracts::dataplane_seal::random_key();
    cp.set_mutable_key(key);
    // CP callback bearer differs from the node's private fleet credential.
    cp.set_mutable_callback_token("cp-link-credential-not-fleet".into());
    cp.set_link_token("private-fleet-credential");
    let mut link = everruns_agentd::node_control::ControlPlane::new(cp.url.clone());
    link.dp_key = Some(everruns_agentd::node_control::DpKey(key));
    link.token = Some("private-fleet-credential".into());
    let mut fleet = Fleet::start_with_cp(Some(link)).await;
    cp.set_mutable_gateway(fleet.base());
    let session = fleet.create_in("chat", 0).await;
    let id: SessionId = session.parse().unwrap();
    assert_eq!(
        fleet
            .propose(0, json!({"op":"assign","session":session,"tenant":"org-a"}))
            .await["result"],
        "ok"
    );
    for version in 2..=4 {
        finalize(&fleet, version).await;
    }
    assert_eq!(
        fleet.propose(0, mutation(id, "before-point")).await["result"],
        "value"
    );
    let store = fleet.store();
    fleet
        .until("initial mutable state shipped", || async {
            everruns_agentd::restore::state_at(&store, 0, None)
                .await
                .is_ok_and(|r| {
                    r.state
                        .sessions
                        .get(&id)
                        .is_some_and(|s| s.mutable_projection && s.mutation_revision >= 2)
                })
        })
        .await;
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let point = chrono::Utc::now().timestamp_millis();
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    assert_eq!(
        fleet.propose(0, mutation(id, "future-history")).await["result"],
        "value"
    );
    fleet
        .until("future mutable state shipped past PIT", || async {
            everruns_agentd::restore::state_at(&store, 0, None)
                .await
                .is_ok_and(|r| {
                    r.state.clock_ms > point
                        && r.state
                            .sessions
                            .get(&id)
                            .is_some_and(|s| s.mutation_revision >= 3)
                })
        })
        .await;
    fleet.rebuild(0, Some(point)).await;
    fleet
        .until("new branch's authorized baseline delivered", || async {
            cp.mutable_records().unwrap().iter().any(|record| {
                record["type"] == "SessionResource"
                    && record["resource"]["display_name"] == "before-point"
                    && record["stamp"]["history_branch"]
                        .as_u64()
                        .is_some_and(|branch| branch != 0)
            })
        })
        .await;
    assert_eq!(
        fleet.propose(0, mutation(id, "after-recovery")).await["result"],
        "value"
    );
    fleet
        .until("post-recovery mutation uses attested branch", || async {
            cp.mutable_records().unwrap().iter().any(|record| {
                record["resource"]["display_name"] == "after-recovery"
                    && record["stamp"]["history_branch"]
                        .as_u64()
                        .is_some_and(|branch| branch != 0)
            })
        })
        .await;
    fleet.check();
}

async fn check_callback_auth(
    fleet: &Fleet,
    id: SessionId,
    key: &everruns_contracts::dataplane_seal::Key,
) {
    use everruns_contracts::{
        dataplane::{MutableAuthority, MutableRecoveryCall},
        dataplane_seal as seal,
    };
    let call = MutableRecoveryCall {
        expires_unix_ms: chrono::Utc::now().timestamp_millis() + 15_000,
        step: None,
    };
    let make = |key: &seal::Key, org: &str| {
        seal::seal(
            key,
            "mutable-recovery",
            org,
            &format!("mutable-recovery/{id}"),
            1,
            &serde_json::to_vec(&call).unwrap(),
            seal::random_nonce(),
        )
        .unwrap()
    };
    let url = format!(
        "{}/v1/namespaces/org-a/sessions/{id}/mutable-recovery",
        fleet.base()
    );
    // The callback does not need the private fleet secret; a distinct CP link
    // bearer plus this plane's wrapping-key proof is sufficient.
    let accepted = fleet
        .http
        .post(&url)
        .bearer_auth("cp-link-credential-not-fleet")
        .json(&make(key, "org-a"))
        .send()
        .await
        .unwrap();
    assert!(
        accepted.status().is_success(),
        "{}",
        accepted.text().await.unwrap()
    );
    let accepted: MutableAuthority = accepted.json().await.unwrap();
    assert_eq!(accepted.session, id);
    assert_eq!(accepted.org, "org-a");
    let other_key = seal::random_key();
    let wrong_plane = fleet
        .http
        .post(&url)
        .bearer_auth("second-plane-link")
        .json(&make(&other_key, "org-a"))
        .send()
        .await
        .unwrap();
    assert_eq!(wrong_plane.status().as_u16(), 401);
    let wrong_org = fleet
        .http
        .post(format!(
            "{}/v1/namespaces/org-b/sessions/{id}/mutable-recovery",
            fleet.base()
        ))
        .bearer_auth("cp-link-credential-not-fleet")
        .json(&make(key, "org-b"))
        .send()
        .await
        .unwrap();
    assert_eq!(wrong_org.status().as_u16(), 404);
}
