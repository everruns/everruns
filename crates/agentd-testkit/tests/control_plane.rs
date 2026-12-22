//! The shards against a fake control plane over `/dp/v1` (data plane v2
//! step 6, "the CP protocol exercised early"): agents arrive as config,
//! turns are paid from allowances the control plane grants, and usage and
//! session summaries flow back on the feed. Then the protocol's failure
//! cases: lost acknowledgements, a control plane that is down, one rolled
//! back to an older epoch, expired grants, and a feed delayed across a
//! leader change.

#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

mod support;

use std::time::{Duration, Instant};

use everruns_agentd::dp::{ConfigAck, ConfigUpdate};
use everruns_agentd_testkit::fake_cp::FakeCp;
use serde_json::{Value, json};
use support::{Fleet, types};

const ORG: &str = "org-a";

#[tokio::test(flavor = "multi_thread")]
async fn storage_imports_are_batched_retry_safe_and_bound_to_the_target_session() {
    use everruns_contracts::dataplane_seal as seal;
    use reqwest::{Method, StatusCode};
    use support::org::{DATA_KEY, DATA_KEY_ID, command, org_fleet, session};

    let (fleet, cp) = org_fleet(&[]).await;
    let parent = session(&fleet, &cp).await;
    let child = session(&fleet, &cp).await;
    let sealed = seal::seal_session_secret(
        &DATA_KEY,
        DATA_KEY_ID,
        ORG,
        &child,
        "TOKEN",
        "private-token",
    )
    .unwrap();
    let body = json!({ "operations": [
        { "kind": "set_value", "key": "plan", "value": "copied" },
        { "kind": "set_secret", "name": "TOKEN", "sealed": sealed },
    ] });
    for _ in 0..2 {
        let (status, reply) =
            command(&fleet, &cp, ORG, &child, "storage-batch", body.clone()).await;
        assert_eq!(status, StatusCode::OK, "{reply}");
        assert_eq!(reply, true);
    }
    let (status, _) = command(
        &fleet,
        &cp,
        "another-org",
        &child,
        "storage-batch",
        body.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let parent_sealed = seal::seal_session_secret(
        &DATA_KEY,
        DATA_KEY_ID,
        ORG,
        &parent,
        "TOKEN",
        "wrong-session",
    )
    .unwrap();
    let invalid = json!({ "operations": [
        { "kind": "set_value", "key": "must-not-apply", "value": "v" },
        { "kind": "set_secret", "name": "TOKEN", "sealed": parent_sealed },
    ] });
    let (status, _) = command(&fleet, &cp, ORG, &child, "storage-batch", invalid).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let (status, listed) = cp
            .call(
                &fleet.base(),
                Method::GET,
                &format!("/dp/v1/orgs/{ORG}/sessions/{child}/storage"),
                &json!({}),
            )
            .await
            .unwrap();
        assert_eq!(status, StatusCode::OK, "{listed}");
        assert!(listed["values"]["must-not-apply"].is_null());
        assert!(!listed.to_string().contains("private-token"));
        if listed["values"]["plan"] == "copied" && listed["secrets"] == json!(["TOKEN"]) {
            break;
        }
        assert!(Instant::now() < deadline, "storage did not apply: {listed}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let stored = loop {
        let (status, stored) = cp
            .call(
                &fleet.base(),
                Method::GET,
                &format!("/dp/v1/orgs/{ORG}/sessions/{child}/secrets"),
                &json!({}),
            )
            .await
            .unwrap();
        assert_eq!(status, StatusCode::OK, "{stored}");
        if stored["secrets"]["TOKEN"].is_string() {
            break stored;
        }
        assert!(Instant::now() < deadline, "secret replica did not apply");
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    assert_eq!(
        seal::open_session_secret(
            &DATA_KEY,
            DATA_KEY_ID,
            ORG,
            &child,
            "TOKEN",
            stored["secrets"]["TOKEN"].as_str().unwrap()
        )
        .unwrap(),
        "private-token"
    );
    for operations in [
        json!([]),
        json!([{ "kind": "delete_value", "key": "plan" }]),
        json!(vec![
            json!({ "kind": "set_value", "key": "k", "value": "v" });
            129
        ]),
    ] {
        let (status, _) = command(
            &fleet,
            &cp,
            ORG,
            &child,
            "storage-batch",
            json!({ "operations": operations }),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }
    let (status, _) = command(
        &fleet,
        &cp,
        ORG,
        &child,
        "storage-batch",
        json!({ "operations": vec![
            json!({ "kind": "set_value", "key": "k", "value": "v".repeat(256 * 1024) }); 4
        ] }),
    )
    .await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
}

/// Revision `revision` of agent `id`: the test host's `worker`.
fn agent(id: &str, revision: u64) -> Value {
    let mut package = everruns_agentd_testkit::definition("worker").unwrap();
    package["name"] = json!(id);
    package["instructions"] = json!(format!("Revision {revision}: do the work."));
    json!({ "kind": "Agent", "agent_id": id, "revision": revision, "package": package })
}

fn update(epoch: u64, version: u64, base: u64, changes: Vec<Value>) -> ConfigUpdate {
    ConfigUpdate {
        epoch,
        version,
        base_version: base,
        changes,
    }
}

async fn setup(balance: i64) -> (Fleet, FakeCp) {
    let cp = FakeCp::start().await.unwrap();
    cp.set_balance(ORG, balance);
    let mut fleet = Fleet::start_with(Some(cp.url.clone())).await;
    fleet.executor(1);
    let ack = cp
        .push_config(
            &fleet.base(),
            ORG,
            &update(1, 1, 0, vec![agent("helper", 1)]),
        )
        .await
        .unwrap();
    assert_eq!(ack, ConfigAck::Ok { applied_version: 1 });
    (fleet, cp)
}

async fn create(fleet: &Fleet, shard: u32) -> String {
    let created = fleet
        .post(
            "/v1/sessions",
            json!({ "org": ORG, "agent_ref": "helper", "shard": shard }),
        )
        .await;
    created["id"].as_str().unwrap().to_string()
}

fn generations(events: &[Value]) -> usize {
    types(events)
        .iter()
        .filter(|t| **t == "llm.generation")
        .count()
}

async fn feed_drained(fleet: &Fleet) -> bool {
    let mut pending = 0;
    for shard in [0, 1] {
        pending += fleet.stats(shard).await["feed_pending"]
            .as_u64()
            .unwrap_or(0);
    }
    pending == 0
}

/// The session's events, once a read shows `turns` completed turns.
///
/// Decision: wait for it rather than read once. The gateway spreads reads
/// over the shard's members, and the one answering can still be applying the
/// turn the `wait` endpoint (answered by another member) already reported.
async fn committed(fleet: &Fleet, session: &str, turns: usize) -> Vec<Value> {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let events = fleet.events(session).await;
        let done = types(&events)
            .iter()
            .filter(|t| **t == "turn.completed")
            .count();
        if done >= turns {
            return events;
        }
        assert!(
            Instant::now() < deadline,
            "{session}: no read showed {turns} turns: {:?}",
            types(&events)
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// Whether shard 0 archived any of its feed.
async fn archived(fleet: &Fleet) -> bool {
    let page = fleet.store().feed_page("shard-0", 1, None, 1).await;
    !page.unwrap().is_empty()
}

/// Records reach the control plane at once and their archive later, in one
/// object. Nothing is lost in between: a replay covers what only waits for
/// its archive, and a new leader sends it again.
#[tokio::test(flavor = "multi_thread")]
async fn delivered_records_wait_for_their_archive_and_none_is_lost() {
    let cp = FakeCp::start().await.unwrap();
    cp.set_balance(ORG, 10_000_000);
    let mut link = everruns_agentd::node_control::ControlPlane::new(cp.url.clone());
    link.feed_archive = Duration::from_secs(3600);
    let mut fleet = Fleet::start_with_cp(Some(link)).await;
    fleet.executor(1);
    // Config updates are the feed here: an agent's turn also sends event
    // pointers, which are archived at once with all before them.
    let mut version = 0;
    let mut push = async |fleet: &Fleet, count: u64| {
        for _ in 0..count {
            let next = update(1, version + 1, version, vec![agent("helper", version + 1)]);
            cp.push_config(&fleet.base(), ORG, &next).await.unwrap();
            version += 1;
            fleet
                .until("the update is on record", || async {
                    cp.config_applied().contains(&(ORG.to_string(), version))
                })
                .await;
        }
    };
    push(&fleet, 5).await;
    fleet
        .until("the feed is delivered", || feed_drained(&fleet))
        .await;
    assert!(!archived(&fleet).await, "nothing is archived yet");

    // A new leader has nothing held: it sends the records again.
    let leader = fleet.leader(0).await;
    let duplicates = cp.duplicates();
    fleet.kill_node(0, leader);
    fleet
        .until("the next leader sends them again", || async {
            cp.duplicates() >= duplicates + 5
        })
        .await;
    push(&fleet, 2).await;

    let (status, reply) = cp
        .call(
            &fleet.base(),
            reqwest::Method::POST,
            "/dp/v1/feed/replay",
            &json!({ "command_id": "r", "source": "shard-0", "incarnation": 1, "from_index": 0 }),
        )
        .await
        .unwrap();
    assert!(status.is_success(), "{reply}");
    assert!(reply["resent"].as_u64().unwrap() >= 7, "{reply}");
    assert!(archived(&fleet).await);
}

#[tokio::test(flavor = "multi_thread")]
async fn agents_come_from_config_and_turns_bill_the_org() {
    let (fleet, cp) = setup(10_000_000).await;
    let first = create(&fleet, 0).await;
    // A new revision reaches new sessions only.
    let ack = cp
        .push_config(
            &fleet.base(),
            ORG,
            &update(1, 2, 1, vec![agent("helper", 2)]),
        )
        .await
        .unwrap();
    assert_eq!(ack, ConfigAck::Ok { applied_version: 2 });
    let second = create(&fleet, 1).await;
    for session in [&first, &second] {
        fleet.say(session, "go").await;
        fleet.turns(session, 1).await;
    }
    let old = fleet.get(&format!("/v1/sessions/{first}/agent")).await;
    let new = fleet.get(&format!("/v1/sessions/{second}/agent")).await;
    assert!(old.to_string().contains("Revision 1"), "{old}");
    assert!(new.to_string().contains("Revision 2"), "{new}");

    let mut calls = 0;
    for session in [&first, &second] {
        let events = committed(&fleet, session, 1).await;
        calls += generations(&events);
    }
    fleet
        .until("the feed is delivered", || feed_drained(&fleet))
        .await;
    // The step 7 gate's feed lag: from a record's commit to the control
    // plane, within the 2 s budget.
    let p99 = cp.feed_lag(99).expect("feed records arrived");
    println!(
        "feed lag p50 {:?} p99 {p99:?}",
        cp.feed_lag(50).unwrap_or_default()
    );
    assert!(p99 < Duration::from_secs(2), "feed lag p99 {p99:?}");
    let usage = cp.usage();
    assert_eq!(usage.len(), calls, "one usage record per provider call");
    assert!(usage.values().all(|(org, _)| org == ORG));
    let sessions = cp.sessions();
    for session in [&first, &second] {
        assert_eq!(sessions[session.as_str()].turns, 1, "{sessions:?}");
        assert_eq!(sessions[session.as_str()].status, "idle");
    }
    assert!(cp.config_applied().contains(&(ORG.to_string(), 2)));
    // The stream contract: what an install streams (`GET /v1/stream`, the
    // archive) is exactly what the control plane stored from the feed, so
    // a server can later read its feed from the stream instead.
    // Decision: compare until they agree. A shard archives a batch right
    // after the control plane acknowledges it, and late records (a
    // session's summary) can still be in flight.
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let stored = cp.feed_ids();
        let sources: Vec<String> = stored
            .iter()
            .map(|(source, ..)| source.clone())
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        let (streamed, _) = everruns_agentd::install_stream::read(
            &fleet.store(),
            &sources,
            &Default::default(),
            &Default::default(),
            usize::MAX,
        )
        .await
        .unwrap();
        let streamed: std::collections::BTreeSet<_> = streamed
            .iter()
            .map(|r| {
                (
                    r.shard.clone(),
                    r.incarnation,
                    r.record.index,
                    r.record.ordinal,
                )
            })
            .collect();
        assert!(!stored.is_empty());
        if streamed == stored {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the stream is the stored feed: only streamed {:?}, only stored {:?}",
            streamed.difference(&stored).collect::<Vec<_>>(),
            stored.difference(&streamed).collect::<Vec<_>>()
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    // Money only moved into grants: nothing was lost or made up.
    assert_eq!(cp.balance(ORG) + cp.outstanding(ORG), 10_000_000);

    // Removing the agent stops new sessions, not old ones.
    let removal = json!({ "kind": "Removal", "of": "agent", "id": "helper" });
    cp.push_config(&fleet.base(), ORG, &update(1, 3, 2, vec![removal]))
        .await
        .unwrap();
    let refused = fleet
        .http
        .post(format!("{}/v1/sessions", fleet.base()))
        .json(&json!({ "org": ORG, "agent_ref": "helper" }))
        .send()
        .await
        .unwrap();
    assert_eq!(refused.status(), 404);
    fleet.say(&first, "again").await;
    fleet.turns(&first, 2).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn config_keeps_order_through_retries_and_a_control_plane_rollback() {
    let (fleet, cp) = setup(10_000_000).await;
    let base = fleet.base();
    let push = |u: ConfigUpdate| {
        let cp = cp.clone();
        let base = base.clone();
        async move { cp.push_config(&base, ORG, &u).await.unwrap() }
    };
    assert_eq!(
        push(update(1, 2, 1, vec![agent("helper", 2)])).await,
        ConfigAck::Ok { applied_version: 2 }
    );
    assert_eq!(
        push(update(1, 2, 1, vec![agent("helper", 2)])).await,
        ConfigAck::AlreadyApplied { applied_version: 2 },
        "a retried update"
    );
    assert_eq!(
        push(update(1, 4, 3, vec![])).await,
        ConfigAck::NeedFullSnapshot { applied_version: 2 },
        "a gap"
    );
    // The control plane was restored from an older backup: a new epoch,
    // which starts only from a full snapshot.
    assert_eq!(
        push(update(2, 1, 1, vec![])).await,
        ConfigAck::NeedFullSnapshot { applied_version: 2 }
    );
    assert_eq!(
        push(update(2, 1, 0, vec![agent("helper", 1)])).await,
        ConfigAck::Ok { applied_version: 1 }
    );
    // A delayed update from before the restore is refused.
    assert_eq!(
        push(update(1, 3, 2, vec![agent("helper", 3)])).await,
        ConfigAck::StaleEpoch { epoch: 2 }
    );
    let position = fleet.get(&format!("/dp/v1/orgs/{ORG}/config")).await;
    assert_eq!(position, json!({ "epoch": 2, "applied_version": 1 }));
    // The restored control plane's snapshot is the config now (its
    // operator resolved what the data plane held beyond it first).
    let session = create(&fleet, 0).await;
    let definition = fleet.get(&format!("/v1/sessions/{session}/agent")).await;
    assert!(
        definition.to_string().contains("Revision 1"),
        "{definition}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn lost_acknowledgements_grant_and_bill_once() {
    let (fleet, cp) = setup(10_000_000).await;
    // The next replies are lost after the control plane acted on them:
    // the allowance request and the feed batches are each sent again.
    cp.lose_replies(4);
    let sessions = [create(&fleet, 0).await, create(&fleet, 1).await];
    let mut calls = 0;
    for session in &sessions {
        fleet.say(session, "go").await;
        fleet.turns(session, 1).await;
        calls += generations(&fleet.events(session).await);
    }
    fleet
        .until("the feed is delivered", || feed_drained(&fleet))
        .await;
    assert!(cp.requests() > cp.grants().len(), "requests were retried");
    assert_eq!(cp.grants().len(), 2, "one grant per shard, not per retry");
    assert_eq!(cp.usage().len(), calls);
    assert_eq!(cp.usage_repeats(), 0);
    assert_eq!(cp.balance(ORG) + cp.outstanding(ORG), 10_000_000);
}

#[tokio::test(flavor = "multi_thread")]
async fn with_the_control_plane_down_turns_wait_for_money() {
    let (fleet, cp) = setup(10_000_000).await;
    cp.set_down(true);
    let session = create(&fleet, 0).await;
    fleet.say(&session, "go").await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    let view = fleet.get(&format!("/v1/sessions/{session}")).await;
    assert_eq!(view["turns_completed"], 0, "no money, no turn: {view}");
    assert!(
        !types(&fleet.events(&session).await).contains(&"turn.started"),
        "the turn waits, it does not fail"
    );
    cp.set_down(false);
    fleet.turns(&session, 1).await;
    assert!(types(&fleet.events(&session).await).contains(&"turn.completed"));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_exhausted_budget_ends_the_turn() {
    let (fleet, _cp) = setup(0).await;
    let session = create(&fleet, 0).await;
    fleet.say(&session, "go").await;
    fleet.turns(&session, 1).await;
    let events = fleet.events(&session).await;
    let kinds = types(&events);
    assert!(kinds.contains(&"budget.exhausted"), "{kinds:?}");
    assert!(!kinds.contains(&"llm.generation"), "{kinds:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn expired_grants_are_settled_and_replaced() {
    let (fleet, cp) = setup(10_000_000).await;
    cp.set_grant_ttl_ms(1_500);
    let session = create(&fleet, 0).await;
    fleet.say(&session, "go").await;
    fleet.turns(&session, 1).await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    fleet.say(&session, "again").await;
    fleet.turns(&session, 2).await;
    committed(&fleet, &session, 2).await;
    // The expired grant is reported closed and its rest returns.
    fleet
        .until("an expired grant is closed", || async {
            cp.grants().values().any(|g| g.closed)
        })
        .await;
    assert_eq!(cp.balance(ORG) + cp.outstanding(ORG), 10_000_000);
}

/// A grant that expires while a turn runs is replaced before the turn's
/// next provider call gives up, however slowly the control plane answers:
/// the turn waits instead of ending as out of money (2026-12-03: a
/// Housekeeping turn ended with "0.03 usd spent reached the 1.00 usd
/// limit" on an org with no usage policy, while prod's allowance answers
/// took 2 s each).
#[tokio::test(flavor = "multi_thread")]
async fn a_grant_expiring_mid_turn_waits_for_a_slow_replacement() {
    let cp = FakeCp::start().await.unwrap();
    cp.set_balance(ORG, 10_000_000);
    cp.set_grant_ttl_ms(1_500);
    let mut fleet = Fleet::start_with(Some(cp.url.clone())).await;
    fleet.executor(1);
    // Two provider calls (a tool, then the answer), each 3 s.
    let mut slow = everruns_agentd_testkit::definition("slow").unwrap();
    slow["name"] = json!("helper");
    let first = json!({ "kind": "Agent", "agent_id": "helper", "revision": 1, "package": slow });
    let ack = cp
        .push_config(&fleet.base(), ORG, &update(1, 1, 0, vec![first]))
        .await
        .unwrap();
    assert_eq!(ack, ConfigAck::Ok { applied_version: 1 });
    let session = create(&fleet, 0).await;
    fleet.say(&session, "go").await;
    fleet
        .until("the turn is running", || async {
            types(&fleet.events(&session).await).contains(&"turn.started")
        })
        .await;
    // The first grant expires during the first call; its replacement
    // takes 4 s (under the shard's 5 s request timeout), seconds the call
    // on the executor never used to wait.
    cp.set_allowance_delay_ms(4_000);
    fleet.turns(&session, 1).await;
    let events = fleet.events(&session).await;
    let kinds = types(&events);
    assert!(!kinds.contains(&"budget.exhausted"), "{kinds:?}");
    assert!(kinds.contains(&"turn.completed"), "{kinds:?}");
    assert_eq!(generations(&events), 2, "{kinds:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_delayed_feed_arrives_once_across_a_leader_change() {
    let (mut fleet, cp) = setup(10_000_000).await;
    let session = create(&fleet, 0).await;
    fleet.say(&session, "go").await;
    fleet.turns(&session, 1).await;
    // The feed backs up while the control plane is away...
    cp.set_down(true);
    fleet.say(&session, "again").await;
    fleet.turns(&session, 2).await;
    assert!(fleet.stats(0).await["feed_pending"].as_u64().unwrap() > 0);
    // ...and the leader holding it dies before it is delivered.
    let leader = fleet.leader(0).await;
    fleet.kill_node(0, leader);
    cp.set_down(false);
    fleet
        .until("the feed is delivered", || feed_drained(&fleet))
        .await;
    let calls = generations(&fleet.events(&session).await);
    assert_eq!(cp.usage().len(), calls);
    assert_eq!(cp.usage_repeats(), 0);
    assert_eq!(cp.sessions()[session.as_str()].turns, 2);
}

/// Step 8 gate: a config change while a turn runs leaves that turn, and its
/// session, on the revision it started with.
#[tokio::test(flavor = "multi_thread")]
async fn a_config_change_mid_turn_keeps_the_running_turns_revision() {
    let cp = FakeCp::start().await.unwrap();
    cp.set_balance(ORG, 10_000_000);
    let mut fleet = Fleet::start_with(Some(cp.url.clone())).await;
    fleet.executor(1);
    // Revision 1 is slow (`AGENTD_MODEL_DELAY_MS`, 3 s by default).
    let mut slow = everruns_agentd_testkit::definition("slow").unwrap();
    slow["name"] = json!("helper");
    slow["instructions"] = json!("Revision 1: do the work.");
    let first = json!({ "kind": "Agent", "agent_id": "helper", "revision": 1, "package": slow });
    let ack = cp
        .push_config(&fleet.base(), ORG, &update(1, 1, 0, vec![first]))
        .await
        .unwrap();
    assert_eq!(ack, ConfigAck::Ok { applied_version: 1 });
    let session = create(&fleet, 0).await;
    fleet.say(&session, "go").await;
    fleet
        .until("the turn is running", || async {
            types(&fleet.events(&session).await).contains(&"turn.started")
        })
        .await;
    let ack = cp
        .push_config(
            &fleet.base(),
            ORG,
            &update(1, 2, 1, vec![agent("helper", 2)]),
        )
        .await
        .unwrap();
    assert_eq!(ack, ConfigAck::Ok { applied_version: 2 });
    assert!(
        !types(&fleet.events(&session).await).contains(&"turn.completed"),
        "the change landed while the turn ran"
    );
    fleet.turns(&session, 1).await;
    let events = fleet.events(&session).await;
    assert!(
        types(&events).contains(&"turn.completed"),
        "{:?}",
        types(&events)
    );
    let running = fleet.get(&format!("/v1/sessions/{session}/agent")).await;
    assert!(running.to_string().contains("Revision 1"), "{running}");
    // Its next turn too; a new session gets revision 2.
    fleet.say(&session, "again").await;
    fleet.turns(&session, 2).await;
    let running = fleet.get(&format!("/v1/sessions/{session}/agent")).await;
    assert!(running.to_string().contains("Revision 1"), "{running}");
    let fresh = create(&fleet, 1).await;
    let fresh = fleet.get(&format!("/v1/sessions/{fresh}/agent")).await;
    assert!(fresh.to_string().contains("Revision 2"), "{fresh}");
}

/// A session created with its own settings runs the declaration the control
/// plane sent with the create, not its agent's config revision; a
/// declaration the executor could not read is refused at the create
/// (data plane v2 parity gap 4).
#[tokio::test(flavor = "multi_thread")]
async fn a_session_with_its_own_settings_runs_its_own_definition() {
    let (fleet, cp) = setup(10_000_000).await;
    let mut own = everruns_agentd_testkit::definition("worker").unwrap();
    own["name"] = json!("helper");
    own["instructions"] = json!("Revision 1: do the work.\n\nSession's own: grade it.");
    own["max_iterations"] = json!(4);
    let id = everruns_contracts::typed_id::SessionId::new();
    let (status, created) = cp
        .call(
            &fleet.base(),
            reqwest::Method::POST,
            &format!("/dp/v1/orgs/{ORG}/sessions"),
            &json!({ "id": id, "agent_ref": "helper", "definition": own }),
        )
        .await
        .unwrap();
    assert_eq!(status, reqwest::StatusCode::CREATED, "{created}");
    let session = id.to_string();
    fleet.say(&session, "go").await;
    fleet.turns(&session, 1).await;
    let running = fleet.get(&format!("/v1/sessions/{session}/agent")).await;
    assert!(
        running.to_string().contains("Session's own: grade it."),
        "{running}"
    );
    // Its agent's other sessions keep the agent's revision.
    let plain = create(&fleet, 0).await;
    let agent = fleet.get(&format!("/v1/sessions/{plain}/agent")).await;
    assert!(!agent.to_string().contains("Session's own"), "{agent}");

    let (status, refused) = cp
        .call(
            &fleet.base(),
            reqwest::Method::POST,
            &format!("/dp/v1/orgs/{ORG}/sessions"),
            &json!({
                "id": everruns_contracts::typed_id::SessionId::new(),
                "agent_ref": "helper",
                "definition": "not a declaration",
            }),
        )
        .await
        .unwrap();
    assert_eq!(status, reqwest::StatusCode::BAD_REQUEST, "{refused}");
}

/// Every node's answer to `path` that is not an error (the directory
/// shard's leader answers the org's catalog; other shards' leaders answer
/// null, followers refuse).
async fn node_answers(fleet: &Fleet, path: &str) -> Vec<Value> {
    let http = reqwest::Client::builder().no_proxy().build().unwrap();
    let mut answers = Vec::new();
    for shard in [0u32, 1] {
        for (_, addr) in fleet.addrs(shard) {
            if let Ok(reply) = http.get(format!("http://{addr}{path}")).send().await
                && reply.status().is_success()
                && let Ok(value) = reply.json::<Value>().await
            {
                answers.push(value);
            }
        }
    }
    answers
}

/// The org's agent catalog (parity gap 9): an agent's card can arrive at
/// the revision the shards already hold, and the directory finds the agent
/// and its harness by the host's ids.
#[tokio::test(flavor = "multi_thread")]
async fn the_catalog_finds_an_agent_by_the_hosts_id() {
    let (fleet, cp) = setup(10_000_000).await;
    let mut carded = agent("helper", 1);
    carded["card"] = json!({
        "agent_id": "agent_reviewer",
        "harness_id": "harness_generic",
        "agent": { "name": "reviewer" },
        "harness": { "name": "generic" },
    });
    let ack = cp
        .push_config(&fleet.base(), ORG, &update(1, 2, 1, vec![carded]))
        .await
        .unwrap();
    assert_eq!(ack, ConfigAck::Ok { applied_version: 2 });
    let found = node_answers(
        &fleet,
        &format!("/shard/orgs/{ORG}/catalog/agents/agent_reviewer"),
    )
    .await;
    let found = found
        .iter()
        .find(|answer| !answer.is_null())
        .unwrap_or_else(|| panic!("no node found the agent: {found:?}"));
    assert_eq!(found["agent_id"], "helper");
    assert_eq!(found["revision"], 1);
    let harness = node_answers(
        &fleet,
        &format!("/shard/orgs/{ORG}/catalog/harnesses/harness_generic"),
    )
    .await;
    assert!(
        harness.iter().any(|h| h["name"] == "generic"),
        "{harness:?}"
    );
    let missing = node_answers(
        &fleet,
        &format!("/shard/orgs/{ORG}/catalog/agents/agent_other"),
    )
    .await;
    assert!(
        !missing.is_empty() && missing.iter().all(Value::is_null),
        "{missing:?}"
    );
}

/// A subagent of a session with its own settings runs the session's agent
/// at its current revision, not the session's own definition (parity gaps
/// 4 and 9).
#[tokio::test(flavor = "multi_thread")]
async fn a_subagent_runs_its_agent_without_the_parents_own_settings() {
    let cp = FakeCp::start().await.unwrap();
    cp.set_balance(ORG, 10_000_000);
    let mut fleet = Fleet::start_with(Some(cp.url.clone())).await;
    fleet.executor(1);
    fleet.executor(2);
    let mut team = everruns_agentd_testkit::definition("team").unwrap();
    team["name"] = json!("helper");
    let published =
        json!({ "kind": "Agent", "agent_id": "helper", "revision": 1, "package": team.clone() });
    let ack = cp
        .push_config(&fleet.base(), ORG, &update(1, 1, 0, vec![published]))
        .await
        .unwrap();
    assert_eq!(ack, ConfigAck::Ok { applied_version: 1 });
    let mut own = team;
    own["instructions"] = json!("Ask a helper.\n\nSession's own: be brief.");
    let id = everruns_contracts::typed_id::SessionId::new();
    let (status, created) = cp
        .call(
            &fleet.base(),
            reqwest::Method::POST,
            &format!("/dp/v1/orgs/{ORG}/sessions"),
            &json!({ "id": id, "agent_ref": "helper", "definition": own }),
        )
        .await
        .unwrap();
    assert_eq!(status, reqwest::StatusCode::CREATED, "{created}");
    let parent = id.to_string();
    fleet.say(&parent, "ask answer 42").await;
    fleet.turns(&parent, 1).await;
    let events = fleet.events(&parent).await;
    let child = events
        .iter()
        .filter(|e| e["type"] == "tool.completed")
        .find_map(|e| {
            let text = serde_json::to_string(&e["data"]).ok()?;
            let at = text.find("session_")?;
            Some(text[at..at + 40].to_owned())
        })
        .unwrap_or_else(|| panic!("no child in {:?}", types(&events)));
    let parent_agent = fleet.get(&format!("/v1/sessions/{parent}/agent")).await;
    assert!(
        parent_agent.to_string().contains("Session's own"),
        "{parent_agent}"
    );
    let child_agent = fleet.get(&format!("/v1/sessions/{child}/agent")).await;
    assert!(
        !child_agent.to_string().contains("Session's own"),
        "{child_agent}"
    );
}

/// Review fix: a moved v1 session is created closed to messages, so one
/// the edge routes straight to its shard (as it routes every plain message)
/// is refused until the control plane has imported it and opens it; its
/// SQL databases come in whole before that.
#[tokio::test(flavor = "multi_thread")]
async fn a_moved_session_takes_no_message_until_its_import_is_done() {
    use base64::Engine as _;
    let (fleet, cp) = setup(10_000_000).await;
    let id = everruns_contracts::typed_id::SessionId::new();
    let session = id.to_string();
    let call = |path: String, body: Value| {
        let (cp, base) = (&cp, fleet.base());
        async move {
            cp.call(&base, reqwest::Method::POST, &path, &body)
                .await
                .unwrap()
        }
    };
    let (status, created) = call(
        format!("/dp/v1/orgs/{ORG}/sessions"),
        json!({ "id": id, "agent_ref": "helper", "importing": true }),
    )
    .await;
    assert_eq!(status, reqwest::StatusCode::CREATED, "{created}");

    // Straight to the shard, as the edge sends a plain message: refused.
    let (status, _, refused) = fleet
        .post_once(
            &format!("/v1/sessions/{session}/messages"),
            json!({ "text": "too early" }),
        )
        .await;
    assert_eq!(status, 409, "{refused}");
    assert!(refused.to_string().contains("moving"), "{refused}");

    // Its database, whole; a file that is no database is refused.
    let empty = base64::engine::general_purpose::STANDARD.encode(b"");
    let (_, imported) = call(
        format!("/dp/v1/orgs/{ORG}/sessions/{session}/sqldb"),
        json!({ "op": "import", "name": "notes", "file": empty }),
    )
    .await;
    assert_eq!(imported["result"], "done", "{imported}");
    let (_, again) = call(
        format!("/dp/v1/orgs/{ORG}/sessions/{session}/sqldb"),
        json!({ "op": "import", "name": "notes", "file": empty }),
    )
    .await;
    assert_eq!(again["result"], "done", "the same file again: {again}");
    let junk = base64::engine::general_purpose::STANDARD.encode(b"not a database");
    let (_, junk) = call(
        format!("/dp/v1/orgs/{ORG}/sessions/{session}/sqldb"),
        json!({ "op": "import", "name": "junk", "file": junk }),
    )
    .await;
    assert_eq!(junk["result"], "failed", "{junk}");

    // Opened: it takes messages now, and has its database.
    let (status, opened) = call(
        format!("/dp/v1/orgs/{ORG}/sessions/{session}/activate"),
        json!({}),
    )
    .await;
    assert_eq!(status, reqwest::StatusCode::OK, "{opened}");
    fleet.say(&session, "go").await;
    fleet.turns(&session, 1).await;
    let listed = fleet
        .get(&format!("/v1/sessions/{session}/databases"))
        .await;
    assert_eq!(listed["data"][0]["name"], "notes", "{listed}");
}

/// Decision: a fleet whose control plane drives it stands each node up
/// with an install, as production does (`AGENTD_INSTALL`, `node --install`).
/// The control plane reaches a node only through the public namespace API,
/// its first call being `PUT /v1/namespaces/{org}`; a fleet started without
/// one answers 404 and every session create ends as `data_plane_unavailable`.
#[tokio::test(flavor = "multi_thread")]
async fn a_fleet_started_with_an_install_serves_the_namespace_api() {
    use base64::Engine as _;
    use everruns_agentd::node_control::{ControlPlane, DpKey};
    use everruns_contracts::dataplane_seal as seal;
    use reqwest::Method;

    let key = seal::random_key();
    let mut cp = ControlPlane::new("http://127.0.0.1:9");
    cp.data_plane = "install-e2e".into();
    cp.token = Some(uuid::Uuid::new_v4().simple().to_string());
    cp.dp_key = Some(DpKey(key));
    cp.jwks_url = None;
    let fleet = Fleet::start_with_install(Some(cp)).await;
    fleet.check();

    let encoded = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(key);
    for base in fleet.bases() {
        let made = fleet
            .http
            .request(
                Method::PUT,
                format!("{base}/v1/namespaces/install-e2e-check"),
            )
            .json(&json!({ "key": encoded }))
            .send()
            .await
            .unwrap();
        let status = made.status();
        let body = made.text().await.unwrap();
        assert_eq!(status, 200, "{base}: {body}");
    }
    fleet.check();
}
