//! Grant decisions share the same org serialization point as delayed billing.
use super::feed_core::{enqueue, input, wait_for_lock};
use super::*;

#[tokio::test]
async fn a_delayed_feed_debit_cannot_leave_an_earlier_cap_read_for_the_next_grant() {
    let (cp, _, _) = control_plane().await;
    org_policy(&cp, 1.0).await;
    let old = allowances::answer(&cp, ORG, &ask("before-delayed-feed", 500_000, vec![]))
        .await
        .unwrap();
    assert_eq!(old.granted_micros, 500_000);
    allowances::answer(
        &cp,
        ORG,
        &ask(
            "close-before-metering",
            0,
            vec![GrantSettlement {
                grant_id: old.grant_id,
                used_micros: 500_000,
                reserved_micros: 0,
                closed: true,
            }],
        ),
    )
    .await
    .unwrap();
    assert_eq!(
        allowances::cap_micros(&cp, ORG).await.unwrap(),
        Some(1_000_000)
    );
    enqueue(
        &cp,
        input(
            "lagged-billing",
            vec![record(1, usage("lagged-attempt", 500_000))],
        ),
    )
    .await;

    // Pause the actual monetary worker after its exclusive org fence but before
    // its journal/debit. An allowance must wait before reading its cap, not
    // cache the old $1 and only wait at the later grant update.
    let mut pause = everruns_durable::begin_transaction(cp.db.pool())
        .await
        .unwrap();
    sqlx::query("LOCK TABLE usage_journal IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *pause)
        .await
        .unwrap();
    let worker_cp = cp.clone();
    let worker =
        tokio::spawn(async move { feed_worker::process_one(&worker_cp, &[], false).await });
    wait_for_lock(&cp, "usage_journal").await;
    let granting_cp = cp.clone();
    let granting = tokio::spawn(async move {
        allowances::answer(
            &granting_cp,
            ORG,
            &ask("after-delayed-feed", 1_000_000, vec![]),
        )
        .await
    });
    wait_for_lock(&cp, "FOR UPDATE").await;
    everruns_durable::commit_transaction(pause).await.unwrap();
    worker.await.unwrap().unwrap();
    let granted = granting.await.unwrap().unwrap();
    assert_eq!(
        granted.granted_micros, 500_000,
        "the cap must include the debit committed before the org lock became available"
    );
    assert_eq!(
        allowances::cap_micros(&cp, ORG).await.unwrap(),
        Some(500_000)
    );
    let feed_cost: i64 =
        sqlx::query_scalar("SELECT feed_cost_micros FROM dp_orgs WHERE org_id = $1")
            .bind(ORG)
            .fetch_one(cp.db.pool())
            .await
            .unwrap();
    assert_eq!(feed_cost, 500_000);
    let replay = allowances::answer(&cp, ORG, &ask("after-delayed-feed", 99_000_000, vec![]))
        .await
        .unwrap();
    assert_eq!(
        replay, granted,
        "the org lock preserves the original idempotent answer"
    );
    let total: i64 =
        sqlx::query_scalar("SELECT sum(granted_micros)::bigint FROM dp_grants WHERE org_id = $1")
            .bind(ORG)
            .fetch_one(cp.db.pool())
            .await
            .unwrap();
    assert_eq!(total, 1_000_000);
}

#[tokio::test]
async fn authenticated_ownership_is_decided_from_the_locked_placement() {
    let (cp, _, _) = control_plane().await;
    cp.db
        .dp_upsert_data_plane("dp-2", "http://127.0.0.1:1", "http://127.0.0.1:1")
        .await
        .unwrap();
    let mut changing = everruns_durable::begin_transaction(cp.db.pool())
        .await
        .unwrap();
    sqlx::query("SELECT org_id FROM dp_orgs WHERE org_id = $1 FOR UPDATE")
        .bind(ORG)
        .execute(&mut *changing)
        .await
        .unwrap();
    let request_cp = cp.clone();
    let request = tokio::spawn(async move {
        allowances::answer_authenticated(
            &request_cp,
            ORG,
            &ask("placement-moved-before-cap", 1000, vec![]),
            "dp-1",
        )
        .await
    });
    wait_for_lock(&cp, "returned_at IS NULL FOR UPDATE").await;
    sqlx::query("UPDATE dp_orgs SET data_plane_id = 'dp-2' WHERE org_id = $1")
        .bind(ORG)
        .execute(&mut *changing)
        .await
        .unwrap();
    everruns_durable::commit_transaction(changing)
        .await
        .unwrap();
    assert!(request.await.unwrap().unwrap().is_none());
    let grants: i64 = sqlx::query_scalar("SELECT count(*) FROM dp_grants WHERE org_id = $1")
        .bind(ORG)
        .fetch_one(cp.db.pool())
        .await
        .unwrap();
    assert_eq!(
        grants, 0,
        "the formerly owning plane receives no grant after locked placement moved"
    );
}

#[tokio::test]
async fn an_exhausted_org_policy_remains_a_zero_cap_after_feed_posting() {
    let (cp, _, _) = control_plane().await;
    org_policy(&cp, 1.0).await;
    let grant = allowances::answer(&cp, ORG, &ask("exhaustion-grant", 1_000_000, vec![]))
        .await
        .unwrap();
    assert_eq!(grant.granted_micros, 1_000_000);
    allowances::answer(
        &cp,
        ORG,
        &ask(
            "close-exhausted-grant",
            0,
            vec![GrantSettlement {
                grant_id: grant.grant_id,
                used_micros: 1_000_000,
                reserved_micros: 0,
                closed: true,
            }],
        ),
    )
    .await
    .unwrap();
    enqueue(
        &cp,
        input(
            "exhaustion-feed",
            vec![record(1, usage("all-money-used", 1_000_000))],
        ),
    )
    .await;
    super::feed_core::drain(&cp).await;
    let status: String =
        sqlx::query_scalar("SELECT status FROM budgets WHERE org_id = $1 AND subject_type = 'org'")
            .bind(ORG)
            .fetch_one(cp.db.pool())
            .await
            .unwrap();
    assert_eq!(status, "exhausted");
    assert_eq!(allowances::cap_micros(&cp, ORG).await.unwrap(), Some(0));
    let next = allowances::answer(&cp, ORG, &ask("after-exhaustion", 1_000_000, vec![]))
        .await
        .unwrap();
    assert_eq!(
        next.granted_micros, 0,
        "an exhausted budget must not disappear into the uncapped path"
    );
}
