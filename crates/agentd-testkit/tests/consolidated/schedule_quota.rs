//! Real multi-shard quota race: two separate node gateways compete for the
//! last organization slot. The directory Raft authority must admit only one.
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]
use crate::support;
use everruns_agentd::dp::{ConfigChange, ConfigUpdate, TenantPolicy};
use everruns_agentd::platform::Op;
use everruns_agentd::state::Command;
use everruns_contracts::typed_id::SessionId;
use serde_json::{Value, json};
use std::sync::Arc;
use support::{Fleet, now_ms};

async fn create(
    fleet: &Fleet,
    address: String,
    session: String,
    barrier: Arc<tokio::sync::Barrier>,
) -> (u16, Value) {
    let id: SessionId = session.parse().unwrap();
    let now = chrono::Utc::now();
    let schedule = everruns_agentd::platform_store::build(
        id,
        "tomorrow".into(),
        None,
        Some(now + chrono::Duration::days(1)),
        "UTC".into(),
        now,
    )
    .unwrap();
    barrier.wait().await;
    let response = fleet
        .http
        .post(format!(
            "http://{address}/shard/sessions/{session}/schedules"
        ))
        .json(&json!({"action":Op::CreateSchedule {schedule:Box::new(schedule)}}))
        .send()
        .await
        .unwrap();
    let status = response.status().as_u16();
    (status, response.json().await.unwrap_or(Value::Null))
}

#[tokio::test(flavor = "multi_thread")]
async fn two_node_coordinators_on_different_shards_cannot_exceed_the_last_org_slot() {
    let fleet = Fleet::start().await;
    let a = fleet.create_in("worker", 0).await;
    let b = fleet.create_in("worker", 1).await;
    let policy = TenantPolicy {
        limits: json!({"max_session_schedules_per_org":1}),
        ..TenantPolicy::default()
    };
    let configured = fleet
        .propose(
            0,
            json!(Command::Config {
                org: "quota-org".into(),
                update: ConfigUpdate {
                    epoch: 1,
                    version: 1,
                    base_version: 0,
                    changes: vec![ConfigChange::Policy(policy).to_value()]
                },
                now_ms: now_ms()
            }),
        )
        .await;
    assert_eq!(configured["result"], "value", "{configured}");
    for (shard, session) in [(0, &a), (1, &b)] {
        let assigned = fleet
            .propose(
                shard,
                json!({"op":"assign","session":session,"tenant":"quota-org","labels":{}}),
            )
            .await;
        assert_eq!(assigned["result"], "ok", "{assigned}");
    }
    fleet
        .until("both physical shards are in the directory", || async {
            let registry = fleet.get("/shard/registry").await;
            registry["shards"].get("0").is_some() && registry["shards"].get("1").is_some()
        })
        .await;
    for version in 2..=4 {
        for shard in [0, 1] {
            let result = fleet
                .post(
                    &format!("/v1/shards/{shard}/protocol/finalize"),
                    json!({"version":version}),
                )
                .await;
            assert_eq!(result["active_protocol_version"], version, "{result}");
        }
    }
    // The two HTTP handlers live on different physical shard processes and
    // use different Gateway caches. Both may see the same old count.
    let barrier = Arc::new(tokio::sync::Barrier::new(2));
    let (a_reply, b_reply) = tokio::join!(
        create(
            &fleet,
            fleet.addrs(0)[0].1.clone(),
            a.clone(),
            barrier.clone()
        ),
        create(&fleet, fleet.addrs(1)[0].1.clone(), b.clone(), barrier),
    );
    let a_schedules = fleet.get(&format!("/v1/sessions/{a}/schedules")).await;
    let b_schedules = fleet.get(&format!("/v1/sessions/{b}/schedules")).await;
    let active = |value: &Value| {
        value
            .as_array()
            .unwrap()
            .iter()
            .filter(|s| s["enabled"] == true && s["deleted_at"].is_null())
            .count()
    };
    assert_eq!(
        active(&a_schedules) + active(&b_schedules),
        1,
        "a={a_reply:?},b={b_reply:?}"
    );
    assert_eq!(
        [&a_reply, &b_reply]
            .into_iter()
            .filter(|(status, body)| *status == 200 && body["reply"] == "ok")
            .count(),
        1,
        "one committed creation reply; a={a_reply:?},b={b_reply:?}"
    );
    let leader = fleet.leader(0).await;
    let address = fleet
        .addrs(0)
        .into_iter()
        .find(|(node, _)| *node == leader)
        .unwrap()
        .1;
    let source = fleet
        .http
        .post(format!("http://{address}/shard/schedule-quota/directory"))
        .json(&json!({"org":"quota-org"}))
        .send()
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    assert_eq!(source["used"], 1, "{source}");
    assert_eq!(
        source["limit"], 1,
        "a request cannot widen the trusted limit"
    );
    fleet.check();
}
