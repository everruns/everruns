//! Durable custody, cross-org progress and transactional retry on real PostgreSQL.

use super::*;
use crate::domains::data_plane::event_tap as production_event_tap;
use crate::storage::transaction;
use everruns_contracts::dataplane::SubagentOrigin;

async fn second_org(cp: &ControlPlane) {
    sqlx::query("INSERT INTO organizations (org_id, public_id, name) VALUES (3, $1, 'Feed sibling') ON CONFLICT DO NOTHING")
        .bind(org_public(3)).execute(cp.db.pool()).await.unwrap();
    enable_org(cp, 3, "dp-1").await.unwrap();
}

fn batch(source: &str, records: Vec<FeedRecord>) -> FeedBatch {
    FeedBatch {
        data_plane: "dp-1".into(),
        source: source.into(),
        incarnation: 1,
        records,
    }
}

async fn core(cp: &ControlPlane) {
    // Empty lane retirement can return false before another due lane, so do
    // not interpret a single empty claim as completion of the whole inbox.
    for _ in 0..32 {
        feed_worker::process_one(cp, &[], false).await.unwrap();
    }
}

#[tokio::test]
async fn an_unstorable_org_does_not_hold_ack_or_its_siblings_metering() {
    let (cp, _, _) = control_plane().await;
    second_org(&cp).await;
    let budgets = BudgetService::new(cp.db.clone());
    let bad = record(
        1,
        Record::Subagent {
            session_id: everruns_contracts::typed_id::SessionId::new().to_string(),
            origin: SubagentOrigin {
                parent_session_id: everruns_contracts::typed_id::SessionId::new().to_string(),
                detached: false,
                harness_id: "not-a-harness".into(),
                agent_id: None,
                title: None,
                locale: None,
            },
        },
    );
    let mut sibling = record(2, usage("sibling", 2000));
    sibling.org_id = org_public(3);
    let input = batch(
        "async-failure",
        vec![bad, sibling, record(3, usage("same-org-after-child", 1000))],
    );
    for _ in 0..2 {
        let ack = tokio::time::timeout(
            Duration::from_secs(1),
            feed::ingest(&cp, &budgets, &[], input.clone()),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(ack.stored_through, (3, 0));
    }
    let before: i64 =
        sqlx::query_scalar("SELECT count(*) FROM usage_journal WHERE source_type = 'data_plane'")
            .fetch_one(cp.db.pool())
            .await
            .unwrap();
    assert_eq!(before, 0, "Ack only persisted custody; no worker ran");
    let pending: i64 = sqlx::query_scalar("SELECT count(*) FROM dp_feed_inbox")
        .fetch_one(cp.db.pool())
        .await
        .unwrap();
    assert_eq!(pending, 3, "lost Ack cannot enqueue another copy");
    core(&cp).await;
    for (org, expected) in [(ORG, 1000_i64), (3, 2000)] {
        let actual: i64 =
            sqlx::query_scalar("SELECT feed_cost_micros FROM dp_orgs WHERE org_id = $1")
                .bind(org)
                .fetch_one(cp.db.pool())
                .await
                .unwrap();
        assert_eq!(actual, expected);
    }
    let failure: (bool, i32, String) = sqlx::query_as(
        "SELECT core_done, attempts, last_error FROM dp_feed_inbox WHERE record_index = 1",
    )
    .fetch_one(cp.db.pool())
    .await
    .unwrap();
    assert!(!failure.0);
    assert!(
        failure.1 > 0 && !failure.2.is_empty(),
        "failed record retained with bounded diagnostics"
    );
}

#[tokio::test]
async fn ledger_failure_rolls_back_journal_cost_counters_and_the_core_receipt() {
    let (cp, _, _) = control_plane().await;
    let budgets = BudgetService::new(cp.db.clone());
    feed::ingest(
        &cp,
        &budgets,
        &[],
        batch(
            "atomic-billing",
            vec![record(1, usage("ledger-fault", 1000))],
        ),
    )
    .await
    .unwrap();
    sqlx::raw_sql("CREATE FUNCTION reject_feed_cost() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'injected cost posting failure'; END $$; CREATE TRIGGER reject_feed_cost BEFORE INSERT ON usage_ledger FOR EACH ROW EXECUTE FUNCTION reject_feed_cost()")
        .execute(cp.db.pool()).await.unwrap();
    core(&cp).await;
    let journaled: i64 =
        sqlx::query_scalar("SELECT count(*) FROM usage_journal WHERE source_type = 'data_plane'")
            .fetch_one(cp.db.pool())
            .await
            .unwrap();
    let cost: i64 = sqlx::query_scalar("SELECT feed_cost_micros FROM dp_orgs WHERE org_id = $1")
        .bind(ORG)
        .fetch_one(cp.db.pool())
        .await
        .unwrap();
    let counters: i64 = sqlx::query_scalar(
        "SELECT COALESCE(sum(dp_model_calls),0)::bigint FROM monitoring_minutes WHERE org_id = $1",
    )
    .bind(ORG)
    .fetch_one(cp.db.pool())
    .await
    .unwrap();
    assert_eq!((journaled, cost, counters), (0, 0, 0));
    let done: bool = sqlx::query_scalar("SELECT core_done FROM dp_feed_inbox")
        .fetch_one(cp.db.pool())
        .await
        .unwrap();
    assert!(!done);
    sqlx::raw_sql("DROP TRIGGER reject_feed_cost ON usage_ledger; DROP FUNCTION reject_feed_cost(); UPDATE dp_feed_inbox SET available_at = now(); UPDATE dp_feed_inbox_wakes SET ready_at = now()")
        .execute(cp.db.pool()).await.unwrap();
    core(&cp).await;
    core(&cp).await;
    let journaled: i64 =
        sqlx::query_scalar("SELECT count(*) FROM usage_journal WHERE source_type = 'data_plane'")
            .fetch_one(cp.db.pool())
            .await
            .unwrap();
    let cost: i64 = sqlx::query_scalar("SELECT feed_cost_micros FROM dp_orgs WHERE org_id = $1")
        .bind(ORG)
        .fetch_one(cp.db.pool())
        .await
        .unwrap();
    let counters: i64 = sqlx::query_scalar(
        "SELECT COALESCE(sum(dp_model_calls),0)::bigint FROM monitoring_minutes WHERE org_id = $1",
    )
    .bind(ORG)
    .fetch_one(cp.db.pool())
    .await
    .unwrap();
    assert_eq!((journaled, cost, counters), (1, 1000, 1));
}

#[tokio::test]
async fn an_expired_worker_cannot_complete_a_reclaimed_record() {
    let (cp, _, _) = control_plane().await;
    let budgets = BudgetService::new(cp.db.clone());
    feed::ingest(
        &cp,
        &budgets,
        &[],
        batch("lease-fence", vec![record(1, usage("fenced", 1000))]),
    )
    .await
    .unwrap();
    let old = cp.db.dp_claim_feed(false).await.unwrap().unwrap();
    sqlx::query("UPDATE dp_feed_inbox_lanes SET leased_until = now() - interval '1 second'")
        .execute(cp.db.pool())
        .await
        .unwrap();
    let new = cp.db.dp_claim_feed(false).await.unwrap().unwrap();
    assert_eq!(old.record.id, new.record.id);
    assert_ne!(old.lease, new.lease);
    transaction::scope(
        &cp.db,
        async {
            assert!(!cp.db.dp_lock_feed_claim(&old).await?);
            assert!(cp.db.dp_lock_feed_claim(&new).await?);
            Ok::<_, anyhow::Error>(())
        },
        |error| error,
    )
    .await
    .unwrap();
    let pending: i64 = sqlx::query_scalar("SELECT count(*) FROM dp_feed_inbox")
        .fetch_one(cp.db.pool())
        .await
        .unwrap();
    assert_eq!(pending, 1, "lease loss never drops billable work");
}

#[tokio::test]
async fn inbox_capacity_refuses_custody_without_advancing_the_source_cursor() {
    let (cp, _, _) = control_plane().await;
    let budgets = BudgetService::new(cp.db.clone());
    sqlx::query("UPDATE dp_feed_inbox_capacity SET pending_records = 262144")
        .execute(cp.db.pool())
        .await
        .unwrap();
    let result = feed::ingest(
        &cp,
        &budgets,
        &[],
        batch("full-inbox", vec![record(1, usage("held-at-source", 1000))]),
    )
    .await;
    assert!(result.is_err());
    assert_eq!(cp.db.dp_feed_position("full-inbox", 1).await.unwrap(), None);
    let pending: i64 = sqlx::query_scalar("SELECT count(*) FROM dp_feed_inbox")
        .fetch_one(cp.db.pool())
        .await
        .unwrap();
    assert_eq!(pending, 0, "inbox and cursor rolled back together");
}

struct BlockListener {
    started: tokio::sync::Semaphore,
    release: tokio::sync::Semaphore,
}

#[async_trait::async_trait]
impl everruns_core::EventListener for BlockListener {
    fn name(&self) -> &'static str {
        "CustomerTracing"
    }
    async fn on_event(&self, _: &everruns_core::Event) {
        self.started.add_permits(1);
        self.release.acquire().await.unwrap().forget();
    }
}

#[tokio::test]
async fn a_blocked_listener_does_not_hold_ack_or_a_different_orgs_core_lane() {
    use everruns_contracts::typed_id::{MessageId, TurnId};
    use everruns_core::{Event, EventContext, TurnCompletedData};
    let (cp, _, _) = control_plane().await;
    second_org(&cp).await;
    let harness = harness(&cp.db, ORG).await;
    let mut row = crate::storage::test_database::test_session_row(ORG);
    row.harness_id = Some(harness);
    let session = cp.db.create_session(row).await.unwrap().id;
    let turn = TurnId::new();
    let event = Event::new(
        session,
        EventContext::turn(turn, MessageId::new()),
        serde_json::from_value::<TurnCompletedData>(
            json!({"turn_id":turn,"iterations":1,"duration_ms":100}),
        )
        .unwrap(),
    );
    let budgets = BudgetService::new(cp.db.clone());
    feed::ingest(
        &cp,
        &budgets,
        &[],
        batch(
            "blocked-listener",
            vec![record(
                1,
                Record::Event {
                    session_id: session.to_string(),
                    event: serde_json::to_value(event).unwrap(),
                },
            )],
        ),
    )
    .await
    .unwrap();
    core(&cp).await;
    let blocked = Arc::new(BlockListener {
        started: tokio::sync::Semaphore::new(0),
        release: tokio::sync::Semaphore::new(0),
    });
    let worker_cp = cp.clone();
    let listener = blocked.clone();
    let worker = tokio::spawn(async move {
        let listeners: Vec<Arc<dyn everruns_core::EventListener>> = vec![listener];
        feed_worker::process_one(&worker_cp, &listeners, true)
            .await
            .unwrap();
    });
    tokio::time::timeout(Duration::from_secs(2), blocked.started.acquire())
        .await
        .unwrap()
        .unwrap()
        .forget();
    let mut sibling = record(2, usage("while-listener-blocked", 2000));
    sibling.org_id = org_public(3);
    let ack = tokio::time::timeout(
        Duration::from_secs(1),
        feed::ingest(&cp, &budgets, &[], batch("blocked-listener", vec![sibling])),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(ack.stored_through, (2, 0));
    core(&cp).await;
    let cost: i64 = sqlx::query_scalar("SELECT feed_cost_micros FROM dp_orgs WHERE org_id = 3")
        .fetch_one(cp.db.pool())
        .await
        .unwrap();
    assert_eq!(cost, 2000);
    blocked.release.add_permits(1);
    worker.await.unwrap();
}

#[tokio::test]
async fn pointer_pages_checkpoint_listener_and_warehouse_progress_independently() {
    use everruns_contracts::typed_id::{MessageId, TurnId};
    use everruns_core::{Event, EventContext, TurnCompletedData};
    let (cp, seen, _) = control_plane().await;
    let harness = harness(&cp.db, ORG).await;
    let mut row = crate::storage::test_database::test_session_row(ORG);
    row.harness_id = Some(harness);
    let session = cp.db.create_session(row).await.unwrap().id;
    sessions::created(&cp, ORG, session, harness, None, &[], None)
        .await
        .unwrap();
    let shard_row = |sequence| {
        let turn = TurnId::new();
        let event = Event::new(
            session,
            EventContext::turn(turn, MessageId::new()),
            serde_json::from_value::<TurnCompletedData>(
                json!({"turn_id": turn, "iterations": 1, "duration_ms": 10}),
            )
            .unwrap(),
        );
        let event = serde_json::to_value(event).unwrap();
        json!({"id": event["id"], "sequence": sequence, "event_type": event["type"], "ts": event["ts"], "context": event["context"], "data": event["data"]})
    };
    seen.lock().reads.insert(
        "events".into(),
        json!({"events": [shard_row(1)], "more": true}),
    );
    let budgets = BudgetService::new(cp.db.clone());
    feed::ingest(
        &cp,
        &budgets,
        &[],
        batch(
            "paged-pointer",
            vec![record(
                1,
                Record::Events {
                    session_id: session.to_string(),
                    from: 1,
                    to: 1000000,
                    types: vec!["*".into()],
                    history_branch: None,
                    custody: None,
                },
            )],
        ),
    )
    .await
    .unwrap();
    core(&cp).await;
    assert!(feed_worker::process_one(&cp, &[], true).await.unwrap());
    let progress: (i16, Option<i32>) =
        sqlx::query_as("SELECT post_step, event_after FROM dp_feed_inbox")
            .fetch_one(cp.db.pool())
            .await
            .unwrap();
    assert_eq!(
        progress,
        (0, Some(2)),
        "one attempt reads one bounded page, not the whole pointer"
    );
    seen.lock().reads.insert(
        "events".into(),
        json!({"events": [shard_row(2)], "more": false}),
    );
    assert!(feed_worker::process_one(&cp, &[], true).await.unwrap());
    let progress: (i16, Option<i32>) =
        sqlx::query_as("SELECT post_step, event_after FROM dp_feed_inbox")
            .fetch_one(cp.db.pool())
            .await
            .unwrap();
    assert_eq!(
        progress,
        (1, None),
        "warehouse starts independently after listeners finish"
    );
    // Warehouse is disabled here. Its stage completes without another shard
    // read or retaining any of the listener pages in process-local memory.
    seen.lock().reads.clear();
    assert!(feed_worker::process_one(&cp, &[], true).await.unwrap());
    let capacity: (i64, i64) =
        sqlx::query_as("SELECT pending_bytes, pending_records FROM dp_feed_inbox_capacity")
            .fetch_one(cp.db.pool())
            .await
            .unwrap();
    assert_eq!(
        capacity.1, 1,
        "old pointer receipt remains until source Ack advances"
    );
    let body: Value = sqlx::query_scalar("SELECT body FROM dp_feed_inbox")
        .fetch_one(cp.db.pool())
        .await
        .unwrap();
    let retry = batch("paged-pointer", vec![serde_json::from_value(body).unwrap()]);
    assert_eq!(
        feed::ingest(&cp, &budgets, &[], retry)
            .await
            .unwrap()
            .stored_through,
        (1, 0)
    );
    let capacity: (i64, i64) =
        sqlx::query_as("SELECT pending_bytes,pending_records FROM dp_feed_inbox_capacity")
            .fetch_one(cp.db.pool())
            .await
            .unwrap();
    assert_eq!(capacity, (0, 0));
}

#[tokio::test]
async fn restored_incarnation_replay_does_not_meter_usage_or_summary_counters_twice() {
    let (cp, _, _) = control_plane().await;
    let budgets = BudgetService::new(cp.db.clone());
    let first = batch(
        "restore-replay",
        vec![
            record(1, usage("one-attempt", 1000)),
            record(2, summary(1, 1)),
        ],
    );
    feed::ingest(&cp, &budgets, &[], first.clone())
        .await
        .unwrap();
    core(&cp).await;
    let mut replay = first;
    replay.incarnation = 2;
    feed::ingest(&cp, &budgets, &[], replay).await.unwrap();
    core(&cp).await;
    let counters: (i64, i64) = sqlx::query_as("SELECT COALESCE(sum(dp_model_calls),0)::bigint, COALESCE(sum(dp_turns_completed),0)::bigint FROM monitoring_minutes WHERE org_id = $1")
        .bind(ORG).fetch_one(cp.db.pool()).await.unwrap();
    assert_eq!(counters, (1, 1));
    let cost: i64 = sqlx::query_scalar("SELECT feed_cost_micros FROM dp_orgs WHERE org_id = $1")
        .bind(ORG)
        .fetch_one(cp.db.pool())
        .await
        .unwrap();
    assert_eq!(cost, 1000);
}

#[tokio::test]
async fn effects_cannot_overtake_an_earlier_core_transaction_retry() {
    let (cp, _, _) = control_plane().await;
    let budgets = BudgetService::new(cp.db.clone());
    let event = |index| {
        record(
            index,
            Record::Event {
                session_id: "invalid-session".into(),
                event: json!({}),
            },
        )
    };
    feed::ingest(
        &cp,
        &budgets,
        &[],
        batch("fifo-retry", vec![event(1), event(2)]),
    )
    .await
    .unwrap();
    sqlx::raw_sql("CREATE FUNCTION reject_first_core_receipt() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF NEW.record_index = 1 AND NEW.core_done AND NOT OLD.core_done THEN RAISE EXCEPTION 'injected core receipt failure'; END IF; RETURN NEW; END $$; CREATE TRIGGER reject_first_core_receipt BEFORE UPDATE ON dp_feed_inbox FOR EACH ROW EXECUTE FUNCTION reject_first_core_receipt()")
        .execute(cp.db.pool()).await.unwrap();
    core(&cp).await;
    let states: Vec<(i64, bool)> =
        sqlx::query_as("SELECT record_index, core_done FROM dp_feed_inbox ORDER BY record_index")
            .fetch_all(cp.db.pool())
            .await
            .unwrap();
    assert_eq!(states, vec![(1, false), (2, true)]);
    assert!(
        !feed_worker::process_one(&cp, &[], true).await.unwrap(),
        "later effects wait for the earlier core receipt"
    );
    sqlx::raw_sql("DROP TRIGGER reject_first_core_receipt ON dp_feed_inbox; DROP FUNCTION reject_first_core_receipt(); UPDATE dp_feed_inbox SET available_at = now(); UPDATE dp_feed_inbox_wakes SET ready_at = now() WHERE NOT post")
        .execute(cp.db.pool()).await.unwrap();
    core(&cp).await;
    assert!(feed_worker::process_one(&cp, &[], true).await.unwrap());
    let steps: Vec<(i64, i16)> =
        sqlx::query_as("SELECT record_index, post_step FROM dp_feed_inbox ORDER BY record_index")
            .fetch_all(cp.db.pool())
            .await
            .unwrap();
    assert_eq!(steps, vec![(1, 1), (2, 0)]);
}

#[tokio::test]
async fn an_org_cannot_leave_its_plane_while_the_cp_owns_delayed_feed_work() {
    let (cp, _, _) = control_plane().await;
    let budgets = BudgetService::new(cp.db.clone());
    feed::ingest(
        &cp,
        &budgets,
        &[],
        batch("return-custody", vec![record(1, usage("return", 1000))]),
    )
    .await
    .unwrap();
    assert_eq!(
        cp.db.dp_return_org_to_v1(ORG).await.unwrap(),
        crate::storage::ReturnToV1::HasPendingFeed(1)
    );
    core(&cp).await;
    for _ in 0..32 {
        feed_worker::process_one(&cp, &[], true).await.unwrap();
    }
    assert_eq!(
        cp.db.dp_return_org_to_v1(ORG).await.unwrap(),
        crate::storage::ReturnToV1::Returned("dp-1".into())
    );
}

#[tokio::test]
async fn historical_pointer_reads_negotiate_privately_and_never_downgrade_auth_failures() {
    let (cp, seen, _) = control_plane().await;
    let harness = harness(&cp.db, ORG).await;
    let mut row = crate::storage::test_database::test_session_row(ORG);
    row.harness_id = Some(harness);
    let session = cp.db.create_session(row).await.unwrap().id;
    sessions::created(&cp, ORG, session, harness, None, &[], None)
        .await
        .unwrap();
    {
        let mut seen = seen.lock();
        seen.capabilities = Some(dp::LinkCapabilities {
            features: ["feed.events".to_owned()].into_iter().collect(),
        });
        seen.reads
            .insert("feed-events".into(), json!({"events":[], "more":false}));
        seen.reads.insert(
            "events".into(),
            json!({"wrong":"public route must not be used"}),
        );
    }
    let page = production_event_tap::read_page(&cp, ORG, &session.to_string(), 1, 10, &[])
        .await
        .unwrap();
    assert!(page.events.is_empty() && page.next.is_none());
    {
        let mut seen = seen.lock();
        seen.capabilities_refused = true;
        seen.reads
            .insert("events".into(), json!({"events":[], "more":false}));
    }
    assert!(
        production_event_tap::read_page(&cp, ORG, &session.to_string(), 1, 10, &[])
            .await
            .is_err(),
        "401 discovery is an error even when the old public route would answer"
    );
}

#[tokio::test]
async fn an_event_before_its_child_projection_is_retained_until_the_child_arrives() {
    use everruns_contracts::typed_id::{MessageId, SessionId, TurnId};
    use everruns_core::{Event, EventContext, TurnCompletedData};
    let (cp, _, _) = control_plane().await;
    let child = SessionId::new();
    let turn = TurnId::new();
    let event = Event::new(
        child,
        EventContext::turn(turn, MessageId::new()),
        serde_json::from_value::<TurnCompletedData>(
            json!({"turn_id":turn,"iterations":1,"duration_ms":1}),
        )
        .unwrap(),
    );
    let budgets = BudgetService::new(cp.db.clone());
    feed::ingest(
        &cp,
        &budgets,
        &[],
        batch(
            "child-before-projection",
            vec![record(
                1,
                Record::Event {
                    session_id: child.to_string(),
                    event: serde_json::to_value(event).unwrap(),
                },
            )],
        ),
    )
    .await
    .unwrap();
    core(&cp).await;
    assert!(feed_worker::process_one(&cp, &[], true).await.unwrap());
    let waiting: (i16, i32) = sqlx::query_as("SELECT post_step, attempts FROM dp_feed_inbox")
        .fetch_one(cp.db.pool())
        .await
        .unwrap();
    assert_eq!(
        waiting,
        (0, 1),
        "missing child is a retry, never an empty successful delivery"
    );
    let mut row = crate::storage::test_database::test_session_row(ORG);
    row.harness_id = Some(harness(&cp.db, ORG).await);
    cp.db
        .create_session_with_id(child.uuid(), row)
        .await
        .unwrap();
    sqlx::raw_sql("UPDATE dp_feed_inbox SET available_at = now(); UPDATE dp_feed_inbox_wakes SET ready_at = now() WHERE post")
        .execute(cp.db.pool()).await.unwrap();
    assert!(feed_worker::process_one(&cp, &[], true).await.unwrap());
    let step: i16 = sqlx::query_scalar("SELECT post_step FROM dp_feed_inbox")
        .fetch_one(cp.db.pool())
        .await
        .unwrap();
    assert_eq!(step, 1);
}
