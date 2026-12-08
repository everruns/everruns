//! Fault injection for the shard's durability promise (design.md, "Disaster
//! recovery"): the object store is slowed and given transient/lost-reply
//! faults (`AGENTD_STORE_THROTTLE_MS`, `AGENTD_STORE_FAULTS`), and
//! a write answered as safe must still be in it: a tool that must not run
//! twice starts only once the bucket has its start, however slow the store
//! is, so a rebuild from the bucket alone knows the call started.

#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

mod support;

use support::{Fleet, types};

/// The work tool's ledger and the faulted store, one for the whole binary:
/// the variables are process-wide.
fn setup() -> &'static std::path::Path {
    static LEDGER: std::sync::OnceLock<tempfile::NamedTempFile> = std::sync::OnceLock::new();
    LEDGER
        .get_or_init(|| {
            let file = tempfile::NamedTempFile::new().unwrap();
            // Set once, before any fleet starts.
            unsafe {
                std::env::set_var("AGENTD_LEDGER", file.path());
                std::env::set_var("AGENTD_WORK_MS", "3000");
                std::env::set_var("AGENTD_STORE_THROTTLE_MS", "400");
                std::env::set_var(
                    "AGENTD_STORE_FAULTS",
                    "put:shards/0/log/:503:1,put:shards/0/log/:429:1,put:shards/0/log/:lost_ack:1",
                );
            }
            file
        })
        .path()
}

fn executions(ledger: &std::path::Path, session: &str) -> usize {
    std::fs::read_to_string(ledger)
        .unwrap_or_default()
        .lines()
        .filter(|line| *line == session)
        .count()
}

/// `agentd_shard_ship_first_total{path}` summed over shard 0's live nodes.
async fn ship_first(fleet: &Fleet, path: &str) -> u64 {
    let mut total = 0;
    for (_, addr) in fleet.addrs(0) {
        let Ok(response) = reqwest::get(format!("http://{addr}/metrics")).await else {
            continue;
        };
        let text = response.text().await.unwrap_or_default();
        total += text
            .lines()
            .filter(|l| {
                l.starts_with("agentd_shard_ship_first_total{")
                    && l.contains(&format!("path=\"{path}\""))
            })
            .filter_map(|l| l.rsplit(' ').next()?.parse::<u64>().ok())
            .sum::<u64>();
    }
    total
}

#[tokio::test(flavor = "multi_thread")]
async fn a_started_call_is_in_the_slowed_bucket_before_it_runs() {
    let ledger = setup();
    let mut fleet = Fleet::start().await;
    fleet.executor(1);
    let session = fleet.create_in("worker", 0).await;
    fleet.say(&session, "go").await;
    fleet
        .until("the tool started", || async {
            executions(ledger, &session) >= 1
        })
        .await;
    // The start waited for the slowed store before the call ran.
    assert!(ship_first(&fleet, "store").await >= 1);
    assert!(
        everruns_agentd::store::injected_faults() >= 3,
        "the shard did not exercise all three object-store faults"
    );
    let store = fleet.store();
    let bucket = everruns_agentd::restore::state_at(&store, 0, None)
        .await
        .unwrap();
    let in_bucket = bucket
        .state
        .sessions
        .iter()
        .find(|(id, _)| id.to_string() == session)
        .is_some_and(|(_, s)| s.events.iter().any(|e| e.event_type == "tool.started"));
    assert!(in_bucket, "the call ran before the bucket had its start");

    // Every disk of the shard goes: the bucket alone brings the start back.
    fleet.rebuild(0, None).await;
    fleet.turns(&session, 1).await;
    let events = fleet.events(&session).await;
    let kinds = types(&events);
    assert!(kinds.contains(&"tool.started"), "{kinds:?}");
    assert_eq!(
        executions(ledger, &session),
        kinds.iter().filter(|t| **t == "tool.started").count(),
        "the call ran again after the rebuild: {kinds:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn faulted_pack_and_snapshot_uploads_restore_original_history_without_repeating_work() {
    use serde_json::json;
    use std::collections::BTreeMap;
    use std::time::Duration;
    let ledger = setup();
    let mut fleet = Fleet::start().await;
    let mut queues = BTreeMap::new();
    for (node, _) in fleet.addrs(0) {
        fleet.restart_with(0, node, |cfg| {
            let (store, queue) = cfg.store.clone().with_test_faults(concat!(
                "put:packs/0/:503:1,put:packs/0/:429:1,put:packs/0/:lost_ack:1,",
                "put:shards/0/snapshots/:503:1,put:shards/0/snapshots/:429:1,put:shards/0/snapshots/:lost_ack:1",
            )).unwrap();
            cfg.store = store;
            // Existing idle-flush configuration, not a lower memory gate or
            // a sleep pretending that an event was durably adopted.
            cfg.unload_idle = Some(Duration::ZERO);
            queues.insert(node, queue);
        });
    }
    let leader = fleet.leader(0).await;
    let queue = queues[&leader].clone();
    assert_eq!(
        queue.remaining(),
        6,
        "the fault schedule must start unconsumed"
    );
    fleet.executor(1);
    let session = fleet.create_in("worker", 0).await;
    fleet.say(&session, "store fault restore").await;
    fleet.turns(&session, 1).await;
    let original = fleet.events(&session).await;
    let original_ids: Vec<_> = original.iter().map(|event| event["id"].clone()).collect();
    let through = original
        .iter()
        .filter_map(|event| event["sequence"].as_i64())
        .max()
        .unwrap();
    let addr = fleet
        .addrs(0)
        .into_iter()
        .find(|(node, _)| *node == leader)
        .unwrap()
        .1;
    fleet
        .until(
            "all original events adopted into real faulted packs",
            || async {
                let response = fleet
                    .http
                    .get(format!(
                        "http://{addr}/shard/sessions/{session}/image?stub=true"
                    ))
                    .send()
                    .await
                    .unwrap();
                let image: serde_json::Value = response.json().await.unwrap();
                image["found"] == "here"
                    && image["value"]["offloaded"]
                        .as_i64()
                        .is_some_and(|n| n >= through)
                    && image["value"]["segments"]
                        .as_array()
                        .is_some_and(|s| !s.is_empty())
                    && queue.remaining() == 3
            },
        )
        .await;
    assert_eq!(
        fleet.leader(0).await,
        leader,
        "the selected queue's archive proof must stay on its writer"
    );
    let inspect: serde_json::Value = fleet
        .http
        .get(format!("http://{addr}/shard/inspect"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let checkpoint = inspect["applied"].as_u64().unwrap();
    assert!(
        fleet
            .http
            .post(format!("http://{addr}/shard/snapshot"))
            .json(&json!({}))
            .send()
            .await
            .unwrap()
            .status()
            .is_success()
    );
    fleet
        .until(
            "actual archived snapshot covers Stored despite all three PUT faults",
            || async {
                queue.remaining() == 0
                    && fleet
                        .store()
                        .snapshot_copies(0)
                        .await
                        .unwrap()
                        .iter()
                        .any(|copy| copy.index >= checkpoint)
            },
        )
        .await;
    assert_eq!(
        executions(ledger, &session),
        1,
        "the original external work ran once"
    );
    // Prove the actual archived snapshot names readable packed events before
    // losing every node disk; a Store-only upload roundtrip cannot prove this.
    let restored = everruns_agentd::restore::state_at(&fleet.store(), 0, None)
        .await
        .unwrap();
    assert!(restored.last >= checkpoint);
    let typed: everruns_contracts::typed_id::SessionId = session.parse().unwrap();
    let copy = &restored.state.sessions[&typed];
    assert!(copy.offloaded >= through as i32 && !copy.segments.is_empty());
    let packed = fleet
        .store()
        .load(typed, &copy.segments, 1, through as i32)
        .await
        .unwrap();
    assert!(original_ids.iter().all(|id| {
        packed
            .iter()
            .any(|event| serde_json::to_value(event.id).unwrap() == *id)
    }));
    fleet.rebuild(0, None).await;
    fleet.turns(&session, 1).await;
    let after = fleet.events(&session).await;
    assert!(
        original_ids
            .iter()
            .all(|id| after.iter().any(|event| event["id"] == *id)),
        "store-only rebuild lost an original event ID"
    );
    assert_eq!(
        types(&after)
            .iter()
            .filter(|kind| **kind == "turn.completed")
            .count(),
        1
    );
    assert_eq!(
        types(&after)
            .iter()
            .filter(|kind| **kind == "tool.started")
            .count(),
        1
    );
    assert_eq!(
        executions(ledger, &session),
        1,
        "bucket-only recovery repeated the external work"
    );
}
