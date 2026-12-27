//! The leader finalizes each protocol version on its own once every member
//! has advertised it for the configured delay, one step at a time, with
//! turns running throughout.

#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

use crate::support;

use std::time::Duration;

use support::Fleet;

#[tokio::test(flavor = "multi_thread")]
async fn the_leader_finalizes_once_every_member_advertises_the_version() {
    everruns_agentd::node::protocol::set_finalize_after(Some(Duration::from_secs(1)));
    let mut fleet = Fleet::start_isolated().await;
    fleet.executor(1);
    let session = fleet.create_in("slow", 0).await;
    fleet.say(&session, "during the ratchet").await;

    let max = everruns_agentd::protocol::MAX_PROTOCOL_VERSION;
    for (_, addr) in fleet.addrs(0) {
        fleet
            .until("every member reaches the newest protocol", || async {
                let inspected: serde_json::Value = fleet
                    .http
                    .get(format!("http://{addr}/shard/inspect"))
                    .send()
                    .await
                    .unwrap()
                    .json()
                    .await
                    .unwrap();
                inspected["active_protocol_version"] == max
            })
            .await;
    }
    fleet.turns(&session, 1).await;
    fleet.say(&session, "after").await;
    fleet.turns(&session, 2).await;
}
