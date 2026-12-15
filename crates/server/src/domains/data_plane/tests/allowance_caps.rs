//! Allowance cap reads and grant exposure use one locked financial snapshot.
use super::*;
use crate::domains::budgets::DataPlaneUsage;
use crate::storage::transaction;

async fn meter(cp: &ControlPlane, attempt: &str, micros: i64) {
    assert!(
        BudgetService::new(cp.db.clone())
            .meter_data_plane_usage(DataPlaneUsage {
                org_id: ORG,
                attempt_id: attempt,
                session_id: "s1",
                agent_id: "ak_1",
                provider: "test",
                model: "test",
                kind: "llm",
                input_tokens: 1,
                output_tokens: 1,
                cached_tokens: 0,
                cost_micros: micros,
            })
            .await
            .unwrap()
    );
    cp.db.dp_add_feed_cost(ORG, micros).await.unwrap();
}
async fn close(
    cp: &ControlPlane,
    grant: &everruns_contracts::dataplane::AllowanceGrant,
    used: i64,
) {
    allowances::answer(
        cp,
        ORG,
        &ask(
            &format!("close-{}", grant.grant_id),
            0,
            vec![GrantSettlement {
                grant_id: grant.grant_id.clone(),
                used_micros: used,
                reserved_micros: 0,
                closed: true,
            }],
        ),
    )
    .await
    .unwrap();
}
async fn wait_for_lock(cp: &ControlPlane, needle: &str) {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let waiting: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM pg_stat_activity WHERE datname = current_database() AND pid <> pg_backend_pid() AND wait_event_type = 'Lock' AND query LIKE $1)")
                .bind(format!("%{needle}%")).fetch_one(cp.db.pool()).await.unwrap();
            if waiting { break; }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }).await.unwrap();
}

async fn feed_cost(cp: &ControlPlane) -> i64 {
    sqlx::query_scalar("SELECT feed_cost_micros FROM dp_orgs WHERE org_id = $1")
        .bind(ORG)
        .fetch_one(cp.db.pool())
        .await
        .unwrap()
}

#[tokio::test]
async fn financial_helpers_read_their_uncommitted_postings_and_roll_back_together() {
    let (cp, _, _) = control_plane().await;
    org_policy(&cp, 1.0).await;
    let source = crate::domains::budgets::service::DATA_PLANE_USAGE_SOURCE;
    let attempt = "rolled-back-billing";
    let scoped = format!("{ORG}:{attempt}");
    let rollback: anyhow::Result<()> = transaction::scope(
        &cp.db,
        async {
            cp.db.dp_lock_allowance_org(ORG).await?.unwrap();
            meter(&cp, attempt, 500_000).await;
            let journal = cp
                .db
                .usage_journal_by_source(ORG, source, &scoped)
                .await?
                .expect("the caller must see its uncommitted journal");
            // The flag records a host-charge report; this usage is provider-rated.
            assert_eq!(cp.db.journal_cost(journal.id).await?, (Some(0.5), false));
            assert_eq!(allowances::cap_micros(&cp, ORG).await?, Some(500_000));
            anyhow::bail!("injected financial rollback");
        },
        |error| error,
    )
    .await;
    assert_eq!(
        rollback.unwrap_err().to_string(),
        "injected financial rollback"
    );
    assert!(
        cp.db
            .usage_journal_by_source(ORG, source, &scoped)
            .await
            .unwrap()
            .is_none()
    );
    let posted: i64 = sqlx::query_scalar("SELECT count(*) FROM usage_ledger WHERE org_id = $1")
        .bind(ORG)
        .fetch_one(cp.db.pool())
        .await
        .unwrap();
    assert_eq!(
        posted, 0,
        "neither cost nor budget postings may escape rollback"
    );
    assert_eq!(feed_cost(&cp).await, 0);
    assert_eq!(
        allowances::cap_micros(&cp, ORG).await.unwrap(),
        Some(1_000_000)
    );
    // A rolled-back attempt must not poison the idempotency key on retry.
    meter(&cp, attempt, 500_000).await;
    assert_eq!(
        allowances::cap_micros(&cp, ORG).await.unwrap(),
        Some(500_000)
    );
    assert_eq!(feed_cost(&cp).await, 500_000);
}

#[tokio::test]
async fn cap_read_waits_for_the_billing_transaction_before_grant_exposure_is_computed() {
    let (cp, _, _) = control_plane().await;
    org_policy(&cp, 1.0).await;
    let old = allowances::answer(&cp, ORG, &ask("before-lagged-billing", 500_000, vec![]))
        .await
        .unwrap();
    assert_eq!(old.granted_micros, 500_000);
    close(&cp, &old, 500_000).await;
    assert_eq!(
        allowances::cap_micros(&cp, ORG).await.unwrap(),
        Some(1_000_000)
    );
    let (locked_tx, locked_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel();
    let billing_cp = cp.clone();
    let billing = tokio::spawn(async move {
        transaction::scope(
            &billing_cp.db,
            async {
                // This is a direct financial transaction, with no inbox/worker.
                // The old allowance implementation read $1 here, then blocked
                // only inside dp_allowance after computing that stale cap.
                billing_cp.db.dp_lock_allowance_org(ORG).await?.unwrap();
                locked_tx.send(()).unwrap();
                release_rx.await.unwrap();
                meter(&billing_cp, "lagged-half-dollar", 500_000).await;
                Ok::<_, anyhow::Error>(())
            },
            |error| error,
        )
        .await
    });
    locked_rx.await.unwrap();
    let granting_cp = cp.clone();
    let granting = tokio::spawn(async move {
        allowances::answer(
            &granting_cp,
            ORG,
            &ask("after-lagged-billing", 1_000_000, vec![]),
        )
        .await
    });
    wait_for_lock(&cp, "FOR UPDATE").await;
    release_tx.send(()).unwrap();
    billing.await.unwrap().unwrap();
    let granted = granting.await.unwrap().unwrap();
    assert_eq!(
        granted.granted_micros, 500_000,
        "a $0.50 debit under a $1 policy leaves only $0.50 for the next grant"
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
    let replay = allowances::answer(&cp, ORG, &ask("after-lagged-billing", 99_000_000, vec![]))
        .await
        .unwrap();
    assert_eq!(
        replay, granted,
        "cap locking does not change the original request receipt"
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
async fn an_exhausted_policy_remains_a_zero_cap_after_all_usage_has_been_posted() {
    let (cp, _, _) = control_plane().await;
    org_policy(&cp, 1.0).await;
    let grant = allowances::answer(&cp, ORG, &ask("consume-policy", 1_000_000, vec![]))
        .await
        .unwrap();
    close(&cp, &grant, 1_000_000).await;
    transaction::scope(
        &cp.db,
        async {
            meter(&cp, "exhausted-policy-usage", 1_000_000).await;
            Ok::<_, anyhow::Error>(())
        },
        |error| error,
    )
    .await
    .unwrap();
    let status: String =
        sqlx::query_scalar("SELECT status FROM budgets WHERE org_id = $1 AND subject_type = 'org'")
            .bind(ORG)
            .fetch_one(cp.db.pool())
            .await
            .unwrap();
    assert_eq!(status, "exhausted");
    assert_eq!(allowances::cap_micros(&cp, ORG).await.unwrap(), Some(0));
    let refused = allowances::answer(&cp, ORG, &ask("after-policy-exhaustion", 1_000_000, vec![]))
        .await
        .unwrap();
    assert_eq!(
        refused.granted_micros, 0,
        "exhaustion must not become an absent/unlimited policy"
    );
}

#[tokio::test]
async fn paused_is_a_zero_cap_and_disabled_is_excluded_by_existing_policy_semantics() {
    let (cp, _, _) = control_plane().await;
    org_policy(&cp, 1.0).await;
    sqlx::query("UPDATE budgets SET status = 'paused' WHERE org_id = $1")
        .bind(ORG)
        .execute(cp.db.pool())
        .await
        .unwrap();
    assert_eq!(allowances::cap_micros(&cp, ORG).await.unwrap(), Some(0));
    assert_eq!(
        allowances::answer(&cp, ORG, &ask("paused-policy", 1000, vec![]))
            .await
            .unwrap()
            .granted_micros,
        0
    );
    sqlx::query("UPDATE budgets SET status = 'disabled' WHERE org_id = $1")
        .bind(ORG)
        .execute(cp.db.pool())
        .await
        .unwrap();
    assert_eq!(allowances::cap_micros(&cp, ORG).await.unwrap(), None);
    assert_eq!(
        allowances::answer(&cp, ORG, &ask("disabled-policy", 1000, vec![]))
            .await
            .unwrap()
            .granted_micros,
        1000
    );
}

#[tokio::test]
async fn a_policy_disabled_while_its_expired_window_waits_is_excluded() {
    let (cp, _, _) = control_plane().await;
    org_policy(&cp, 1.0).await;
    sqlx::query("UPDATE budgets SET period = '{\"type\":\"duration\",\"seconds\":3600}', period_started_at = now() - interval '2 hours', balance = 0, status = 'exhausted' WHERE org_id = $1")
        .bind(ORG).execute(cp.db.pool()).await.unwrap();
    let mut editing = everruns_durable::begin_transaction(cp.db.pool())
        .await
        .unwrap();
    sqlx::query("UPDATE budgets SET status = 'disabled' WHERE org_id = $1")
        .bind(ORG)
        .execute(&mut *editing)
        .await
        .unwrap();
    let grant_cp = cp.clone();
    let granting = tokio::spawn(async move {
        allowances::answer(
            &grant_cp,
            ORG,
            &ask("disabled-during-rollover", 1000, vec![]),
        )
        .await
    });
    wait_for_lock(&cp, "UPDATE budgets").await;
    everruns_durable::commit_transaction(editing).await.unwrap();
    assert_eq!(granting.await.unwrap().unwrap().granted_micros, 1000);
    let status: String = sqlx::query_scalar("SELECT status FROM budgets WHERE org_id = $1")
        .bind(ORG)
        .fetch_one(cp.db.pool())
        .await
        .unwrap();
    assert_eq!(
        status, "disabled",
        "a stale expiry check must not reactivate it"
    );
}

#[tokio::test]
async fn concurrent_policy_edits_cannot_combine_two_incompatible_allowing_snapshots() {
    let (cp, _, _) = control_plane().await;
    org_policy(&cp, 1.0).await;
    let first: uuid::Uuid = sqlx::query_scalar("SELECT id FROM budgets WHERE org_id = $1")
        .bind(ORG)
        .fetch_one(cp.db.pool())
        .await
        .unwrap();
    org_policy(&cp, 1.0).await;
    let second: uuid::Uuid =
        sqlx::query_scalar("SELECT id FROM budgets WHERE org_id = $1 AND id != $2")
            .bind(ORG)
            .bind(first)
            .fetch_one(cp.db.pool())
            .await
            .unwrap();
    sqlx::query("UPDATE budgets SET period = '{\"type\":\"duration\",\"seconds\":3600}', period_started_at = now() - interval '2 hours', status = 'exhausted', balance = 0 WHERE id = $1")
        .bind(second).execute(cp.db.pool()).await.unwrap();
    let mut editing = everruns_durable::begin_transaction(cp.db.pool())
        .await
        .unwrap();
    sqlx::query("UPDATE budgets SET period_started_at = now(), status = 'active', balance = 1 WHERE id = $1")
        .bind(second).execute(&mut *editing).await.unwrap();
    let grant_cp = cp.clone();
    let granting = tokio::spawn(async move {
        allowances::answer(
            &grant_cp,
            ORG,
            &ask("coherent-policy-snapshot", 1_000_000, vec![]),
        )
        .await
    });
    wait_for_lock(&cp, "UPDATE budgets").await;
    sqlx::query("UPDATE budgets SET status = 'exhausted', balance = 0 WHERE id = $1")
        .bind(first)
        .execute(&mut *editing)
        .await
        .unwrap();
    everruns_durable::commit_transaction(editing).await.unwrap();
    assert_eq!(
        granting.await.unwrap().unwrap().granted_micros,
        0,
        "before commit the second policy refuses; after commit the first refuses"
    );
}

#[tokio::test]
async fn an_elapsed_policy_window_uses_the_existing_period_reset_before_granting() {
    let (cp, _, _) = control_plane().await;
    org_policy(&cp, 1.0).await;
    let grant = allowances::answer(&cp, ORG, &ask("prior-policy-window", 1_000_000, vec![]))
        .await
        .unwrap();
    close(&cp, &grant, 1_000_000).await;
    transaction::scope(
        &cp.db,
        async {
            meter(&cp, "prior-window-usage", 1_000_000).await;
            Ok::<_, anyhow::Error>(())
        },
        |error| error,
    )
    .await
    .unwrap();
    sqlx::query("UPDATE budgets SET period = '{\"type\":\"duration\",\"seconds\":3600}', period_started_at = now() - interval '2 hours' WHERE org_id = $1")
        .bind(ORG).execute(cp.db.pool()).await.unwrap();
    let next = allowances::answer(&cp, ORG, &ask("new-policy-window", 1_000_000, vec![]))
        .await
        .unwrap();
    assert_eq!(next.granted_micros, 1_000_000);
    let (status, balance): (String, f64) = sqlx::query_as(
        "SELECT status, balance FROM budgets WHERE org_id = $1 AND subject_type = 'org'",
    )
    .bind(ORG)
    .fetch_one(cp.db.pool())
    .await
    .unwrap();
    assert_eq!(status, "active");
    assert_eq!(balance, 1.0);
    assert_eq!(
        allowances::answer(&cp, ORG, &ask("new-policy-window-again", 1_000_000, vec![]))
            .await
            .unwrap()
            .granted_micros,
        0,
        "period rollover must not release the new window's outstanding grant"
    );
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
        "the old owner receives no money after locked placement changes"
    );
}
