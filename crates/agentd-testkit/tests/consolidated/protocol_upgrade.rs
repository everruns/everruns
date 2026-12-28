//! The replicated protocol ratchet keeps live turns running while all Raft
//! members move from decode-only support to the new active write version.

#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

use crate::support;

use serde_json::json;
use support::Fleet;

#[tokio::test(flavor = "multi_thread")]
async fn ratchet_requires_the_checked_path_and_keeps_turns_running() {
    let mut fleet = Fleet::start_isolated_with_token("protocol-test-token").await;
    fleet.executor(1);
    let session = fleet.create_in("slow", 0).await;
    fleet.say(&session, "before").await;

    let leader = fleet.leader(0).await;
    let addr = fleet
        .addrs(0)
        .into_iter()
        .find(|(id, _)| *id == leader)
        .unwrap()
        .1;
    let raw = fleet
        .http
        .post(format!("http://{addr}/shard/propose"))
        .json(&json!({"op":"bump_protocol", "version":2, "members":[1,2,3]}))
        .send()
        .await
        .unwrap();
    assert!(
        !raw.status().is_success(),
        "generic proposals cannot ratchet"
    );

    let finalized = fleet
        .http
        .post(format!("http://{addr}/shard/protocol/finalize"))
        .json(&json!({"version":2}))
        .send()
        .await
        .unwrap();
    assert!(
        finalized.status().is_success(),
        "{}",
        finalized.text().await.unwrap()
    );
    fleet.turns(&session, 1).await;
    fleet.say(&session, "after").await;
    fleet.turns(&session, 2).await;

    for (_, addr) in fleet.addrs(0) {
        fleet
            .until("every member applies the ratchet", || async {
                let inspected: serde_json::Value = fleet
                    .http
                    .get(format!("http://{addr}/shard/inspect"))
                    .send()
                    .await
                    .unwrap()
                    .json()
                    .await
                    .unwrap();
                inspected["active_protocol_version"] == 2
            })
            .await;
    }
}
