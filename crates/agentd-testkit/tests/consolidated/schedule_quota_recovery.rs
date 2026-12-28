//! A historical session shard must reacquire capacity from the surviving
//! directory, including when another physical shard already reused its slot.
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]
use crate::support;
use everruns_agentd::dp::{ConfigChange, ConfigUpdate, TenantPolicy};
use everruns_agentd::platform::{Op, ScheduleChange};
use everruns_agentd::state::Command;
use everruns_contracts::typed_id::{ScheduleId, SessionId};
use serde_json::{Value, json};
use support::{Fleet, now_ms};

async fn setup() -> (Fleet, String, String) {
    let fleet = Fleet::start().await;
    let a = fleet.create_in("worker", 1).await;
    let b = fleet.create_in("worker", 0).await;
    let policy = TenantPolicy {
        limits: json!({"max_session_schedules_per_org":1}),
        ..TenantPolicy::default()
    };
    assert_eq!(
        fleet
            .propose(
                0,
                json!(Command::Config {
                    org: "quota-recovery".into(),
                    update: ConfigUpdate {
                        epoch: 1,
                        version: 1,
                        base_version: 0,
                        changes: vec![ConfigChange::Policy(policy).to_value()]
                    },
                    now_ms: now_ms()
                })
            )
            .await["result"],
        "value"
    );
    for (shard, session) in [(1, &a), (0, &b)] {
        assert_eq!(
            fleet
                .propose(
                    shard,
                    json!({"op":"assign","session":session,"tenant":"quota-recovery","labels":{}})
                )
                .await["result"],
            "ok"
        );
    }
    fleet
        .until("both shards registered", || async {
            let r = fleet.get("/shard/registry").await;
            r["shards"].get("0").is_some() && r["shards"].get("1").is_some()
        })
        .await;
    for version in 2..=4 {
        for shard in [0, 1] {
            let r = fleet
                .post(
                    &format!("/v1/shards/{shard}/protocol/finalize"),
                    json!({"version":version}),
                )
                .await;
            assert_eq!(r["active_protocol_version"], version, "{r}");
        }
    }
    (fleet, a, b)
}
async fn create(fleet: &Fleet, session: &str) -> ScheduleId {
    let id: SessionId = session.parse().unwrap();
    let now = chrono::Utc::now();
    let schedule = everruns_agentd::platform_store::build(
        id,
        "pending".into(),
        None,
        Some(now + chrono::Duration::days(1)),
        "UTC".into(),
        now,
    )
    .unwrap();
    let schedule_id = schedule.id;
    // This helper creates on shard zero, the first Fleet node's shard.
    let reply = fleet
        .post(
            &format!("/shard/sessions/{session}/schedules"),
            json!({"action":Op::CreateSchedule {schedule:Box::new(schedule)}}),
        )
        .await;
    assert_eq!(reply["reply"], "ok", "{reply}");
    schedule_id
}
async fn row(fleet: &Fleet, session: &str, id: ScheduleId) -> Value {
    let rows = fleet
        .get(&format!("/v1/sessions/{session}/schedules"))
        .await;
    rows.as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == id.to_string())
        .unwrap()
        .clone()
}
async fn enabled_shipped(fleet: &Fleet, session: &str, id: ScheduleId) {
    let store = fleet.store();
    let session: SessionId = session.parse().unwrap();
    fleet
        .until("active schedule shipped", || async {
            everruns_agentd::restore::state_at(&store, 1, None)
                .await
                .is_ok_and(|r| {
                    r.state
                        .sessions
                        .get(&session)
                        .and_then(|s| s.platform.schedules.get(&id.to_string()))
                        .is_some_and(|s| s.enabled)
                })
        })
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn rebuilt_schedule_automatically_reauthorizes_without_losing_its_trigger() {
    let (mut fleet, a, _b) = setup().await;
    // Route directly through a shard-one node; the source API itself is local.
    let a_id: SessionId = a.parse().unwrap();
    let now = chrono::Utc::now();
    let schedule = everruns_agentd::platform_store::build(
        a_id,
        "pending".into(),
        None,
        Some(now + chrono::Duration::days(1)),
        "UTC".into(),
        now,
    )
    .unwrap();
    let id = schedule.id;
    let due = schedule.next_trigger_at;
    let address = fleet.addrs(1)[0].1.clone();
    let response = fleet
        .http
        .post(format!("http://{address}/shard/sessions/{a}/schedules"))
        .json(&json!({"action":Op::CreateSchedule {schedule:Box::new(schedule)}}))
        .send()
        .await
        .unwrap();
    assert!(
        response.status().is_success(),
        "{}",
        response.text().await.unwrap()
    );
    enabled_shipped(&fleet, &a, id).await;
    fleet.rebuild(1, None).await;
    fleet
        .until("restored schedule reauthorized", || async {
            let schedule = row(&fleet, &a, id).await;
            schedule["enabled"] == true && schedule["stop_reason"].is_null()
        })
        .await;
    assert_eq!(row(&fleet, &a, id).await["next_trigger_at"], json!(due));
    let leader = fleet.leader(0).await;
    let address = fleet
        .addrs(0)
        .into_iter()
        .find(|(node, _)| *node == leader)
        .unwrap()
        .1;
    let view: Value = fleet
        .http
        .post(format!("http://{address}/shard/schedule-quota/directory"))
        .json(&json!({"org":"quota-recovery"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(view["used"], 1, "{view}");
    assert_eq!(view["permits"][0]["context"]["incarnation"], 2, "{view}");
    fleet.check();
}

#[tokio::test(flavor = "multi_thread")]
async fn historical_rebuild_cannot_revive_a_slot_now_held_on_the_other_shard() {
    let (mut fleet, a, b) = setup().await;
    let a_id: SessionId = a.parse().unwrap();
    let now = chrono::Utc::now();
    let planned = everruns_agentd::platform_store::build(
        a_id,
        "historical".into(),
        None,
        Some(now + chrono::Duration::days(1)),
        "UTC".into(),
        now,
    )
    .unwrap();
    let id = planned.id;
    let address = fleet.addrs(1)[0].1.clone();
    let response = fleet
        .http
        .post(format!("http://{address}/shard/sessions/{a}/schedules"))
        .json(&json!({"action":Op::CreateSchedule {schedule:Box::new(planned)}}))
        .send()
        .await
        .unwrap();
    assert!(
        response.status().is_success(),
        "{}",
        response.text().await.unwrap()
    );
    enabled_shipped(&fleet, &a, id).await;
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let point = now_ms();
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    // Cancel using the normal private operation on the owning session shard.
    let response=fleet.http.post(format!("http://{address}/shard/sessions/{a}/schedules"))
        .json(&json!({"action":Op::UpdateSchedule {id,change:ScheduleChange {enabled:Some(false),..Default::default()}}}))
        .send().await.unwrap();
    assert!(
        response.status().is_success(),
        "{}",
        response.text().await.unwrap()
    );
    let other = create(&fleet, &b).await;
    assert_eq!(row(&fleet, &b, other).await["enabled"], true);
    let store = fleet.store();
    fleet
        .until("cancellation shipped past historical point", || async {
            everruns_agentd::restore::state_at(&store, 1, None)
                .await
                .is_ok_and(|r| {
                    r.state.clock_ms > point
                        && r.state
                            .sessions
                            .get(&a_id)
                            .and_then(|s| s.platform.schedules.get(&id.to_string()))
                            .is_some_and(|s| !s.enabled)
                })
        })
        .await;
    fleet.rebuild(1, Some(point)).await;
    // Several bounded recovery ticks must refuse the already reused slot.
    tokio::time::sleep(std::time::Duration::from_secs(7)).await;
    let restored = row(&fleet, &a, id).await;
    assert_eq!(restored["enabled"], false, "{restored}");
    assert_eq!(restored["stop_reason"], "quota_reauthorization_required");
    assert_eq!(row(&fleet, &b, other).await["enabled"], true);
    fleet.check();
}
