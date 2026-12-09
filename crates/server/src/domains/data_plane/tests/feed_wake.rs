//! Ingress never waits for a long core lease, and old effect intents stay fenced.

use super::*;
use crate::storage::transaction;
use everruns_contracts::typed_id::{MessageId, TurnId};
use everruns_core::{Event, EventContext, TurnCompletedData};

fn batch(records: Vec<FeedRecord>) -> FeedBatch {
    FeedBatch {
        data_plane: "dp-1".into(),
        source: "wake-shard".into(),
        incarnation: 1,
        records,
    }
}

#[tokio::test]
async fn a_paused_core_lease_does_not_block_multi_org_custody_or_sibling_metering() {
    let (cp, _, _) = control_plane().await;
    enable_org(&cp, 3, "dp-1").await.unwrap();
    let budgets = BudgetService::new(cp.db.clone());
    feed::ingest(
        &cp,
        &budgets,
        &[],
        batch(vec![record(1, usage("held-core", 1000))]),
    )
    .await
    .unwrap();
    let claim = cp.db.dp_claim_feed(false).await.unwrap().unwrap();
    let started = Arc::new(tokio::sync::Semaphore::new(0));
    let release = Arc::new(tokio::sync::Semaphore::new(0));
    let worker_cp = cp.clone();
    let worker_started = started.clone();
    let worker_release = release.clone();
    let held = tokio::spawn(async move {
        transaction::scope(
            &worker_cp.db,
            async {
                assert!(worker_cp.db.dp_lock_feed_claim(&claim).await?);
                worker_started.add_permits(1);
                worker_release.acquire().await.unwrap().forget();
                worker_cp.db.dp_release_feed_claim(&claim).await?;
                Ok::<_, anyhow::Error>(())
            },
            |error| error,
        )
        .await
        .unwrap();
    });
    started.acquire().await.unwrap().forget();
    let mut sibling = record(3, usage("sibling-core", 2000));
    sibling.org_id = org_public(3);
    let ack = tokio::time::timeout(
        Duration::from_secs(1),
        feed::ingest(
            &cp,
            &budgets,
            &[],
            batch(vec![record(2, usage("next-own-core", 1000)), sibling]),
        ),
    )
    .await
    .expect("custody waited for a worker's core lease")
    .unwrap();
    assert_eq!(ack.stored_through, (3, 0));
    assert!(feed_worker::process_one(&cp, &[], false).await.unwrap());
    let cost: i64 = sqlx::query_scalar("SELECT feed_cost_micros FROM dp_orgs WHERE org_id = 3")
        .fetch_one(cp.db.pool())
        .await
        .unwrap();
    assert_eq!(
        cost, 2000,
        "sibling metering progressed while the first core lease stayed held"
    );
    release.add_permits(1);
    held.await.unwrap();
}

fn tapped(session: everruns_contracts::typed_id::SessionId) -> FeedRecord {
    let turn = TurnId::new();
    let event = Event::new(
        session,
        EventContext::turn(turn, MessageId::new()),
        serde_json::from_value::<TurnCompletedData>(
            json!({"turn_id":turn,"iterations":1,"duration_ms":1}),
        )
        .unwrap(),
    );
    record(
        1,
        Record::Event {
            session_id: session.to_string(),
            event: serde_json::to_value(event).unwrap(),
        },
    )
}

async fn session(cp: &ControlPlane) -> everruns_contracts::typed_id::SessionId {
    let mut row = crate::storage::test_database::test_session_row(ORG);
    row.harness_id = Some(harness(&cp.db, ORG).await);
    cp.db.create_session(row).await.unwrap().id
}

#[tokio::test]
async fn a_core_commit_without_a_wake_refresh_does_not_orphan_effects() {
    let (cp, _, _) = control_plane().await;
    let id = session(&cp).await;
    let budgets = BudgetService::new(cp.db.clone());
    feed::ingest(&cp, &budgets, &[], batch(vec![tapped(id)]))
        .await
        .unwrap();
    let claim = cp.db.dp_claim_feed(false).await.unwrap().unwrap();
    // Execute only the core transaction, omitting process_one's wake refresh
    // to model a process dying in exactly that committed window.
    feed_worker::process(&cp, &[], &claim).await.unwrap();
    assert!(
        cp.db.dp_claim_feed(true).await.unwrap().is_some(),
        "post wake existed before core completion"
    );
}

#[derive(Default)]
struct Count(std::sync::atomic::AtomicUsize);
#[async_trait::async_trait]
impl everruns_core::EventListener for Count {
    fn name(&self) -> &'static str {
        "CustomerTracing"
    }
    async fn on_event(&self, _: &Event) {
        self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }
}

#[tokio::test]
async fn a_paused_or_expired_effect_claim_cannot_execute_an_old_stage_again() {
    let (cp, _, _) = control_plane().await;
    let id = session(&cp).await;
    let budgets = BudgetService::new(cp.db.clone());
    feed::ingest(&cp, &budgets, &[], batch(vec![tapped(id)]))
        .await
        .unwrap();
    feed_worker::process_one(&cp, &[], false).await.unwrap();
    let old = cp.db.dp_claim_feed(true).await.unwrap().unwrap();
    sqlx::query(
        "UPDATE dp_feed_inbox_lanes SET leased_until = now() - interval '1 second' WHERE post",
    )
    .execute(cp.db.pool())
    .await
    .unwrap();
    let new = cp.db.dp_claim_feed(true).await.unwrap().unwrap();
    let counter = Arc::new(Count::default());
    let listeners: Vec<Arc<dyn everruns_core::EventListener>> = vec![counter.clone()];
    feed_worker::process(&cp, &listeners, &new).await.unwrap();
    assert_eq!(counter.0.load(std::sync::atomic::Ordering::SeqCst), 1);
    feed_worker::process(&cp, &listeners, &old).await.unwrap();
    assert_eq!(
        counter.0.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "superseded stage did not call its listener"
    );
    cp.db
        .dp_refresh_feed_wakes(&new.record.scope)
        .await
        .unwrap();
    let mut expired = cp.db.dp_claim_feed(true).await.unwrap().unwrap();
    expired.deadline = tokio::time::Instant::now() - Duration::from_secs(1);
    assert!(
        feed_worker::process(&cp, &listeners, &expired)
            .await
            .is_err(),
        "a scheduling pause cannot create a fresh attempt budget"
    );
    assert_eq!(counter.0.load(std::sync::atomic::Ordering::SeqCst), 1);
}
