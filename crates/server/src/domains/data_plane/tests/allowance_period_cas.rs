//! A cached expiry decision must never overwrite a newer policy window/edit.
use super::*;

async fn expired(cp: &ControlPlane) -> crate::storage::BudgetRow {
    org_policy(cp, 1.0).await;
    sqlx::query("UPDATE budgets SET period = '{\"type\":\"duration\",\"seconds\":3600}', period_started_at = now() - interval '2 hours', balance = 0, status = 'exhausted' WHERE org_id = $1")
        .bind(ORG).execute(cp.db.pool()).await.unwrap();
    let id: uuid::Uuid =
        sqlx::query_scalar("SELECT id FROM budgets WHERE org_id = $1 AND subject_type = 'org'")
            .bind(ORG)
            .fetch_one(cp.db.pool())
            .await
            .unwrap();
    cp.db.get_budget(ORG, id).await.unwrap().unwrap()
}

#[tokio::test]
async fn a_stale_period_check_cannot_erase_usage_from_the_new_window() {
    let (cp, _, _) = control_plane().await;
    let stale = expired(&cp).await;
    let service = BudgetService::new(cp.db.clone());
    let reset = service.maybe_reset_period(stale.clone()).await;
    assert_eq!((reset.status.as_str(), reset.balance), ("active", 1.0));
    assert_ne!(reset.period_started_at, stale.period_started_at);
    assert!(
        service
            .meter_data_plane_usage(crate::domains::budgets::DataPlaneUsage {
                org_id: ORG,
                attempt_id: "new-window-debit",
                session_id: "s1",
                agent_id: "ak_1",
                provider: "test",
                model: "test",
                kind: "llm",
                input_tokens: 1,
                output_tokens: 1,
                cached_tokens: 0,
                cost_micros: 500_000,
            })
            .await
            .unwrap()
    );
    let checked = service.maybe_reset_period(stale).await;
    assert_eq!(
        checked.balance, 0.5,
        "another reset must not erase the new window's debit"
    );
    assert_eq!(checked.period_started_at, reset.period_started_at);
    assert_eq!(
        cp.db
            .get_budget(ORG, checked.id)
            .await
            .unwrap()
            .unwrap()
            .balance,
        0.5
    );
}

#[tokio::test]
async fn a_stale_period_check_reloads_operator_edits_without_reactivating_them() {
    for edit in [
        "UPDATE budgets SET status = 'paused', balance = 0.25 WHERE org_id = $1",
        "UPDATE budgets SET status = 'disabled' WHERE org_id = $1",
        "UPDATE budgets SET \"limit\" = 2, balance = 0.25 WHERE org_id = $1",
        "UPDATE budgets SET period = '{\"type\":\"duration\",\"seconds\":86400}' WHERE org_id = $1",
        "UPDATE budgets SET policy = '{\"steps\":[{\"at_percent\":25,\"action\":\"stop\"}]}' WHERE org_id = $1",
        "UPDATE budgets SET soft_limit = 0.2 WHERE org_id = $1",
    ] {
        let (cp, _, _) = control_plane().await;
        let stale = expired(&cp).await;
        sqlx::query(edit)
            .bind(ORG)
            .execute(cp.db.pool())
            .await
            .unwrap();
        let edited = cp.db.get_budget(ORG, stale.id).await.unwrap().unwrap();
        let checked = BudgetService::new(cp.db.clone())
            .maybe_reset_period(stale)
            .await;
        assert_eq!(checked.status, edited.status, "{edit}");
        assert_eq!(checked.balance, edited.balance, "{edit}");
        assert_eq!(checked.limit, edited.limit, "{edit}");
        assert_eq!(checked.soft_limit, edited.soft_limit, "{edit}");
        assert_eq!(checked.period, edited.period, "{edit}");
        assert_eq!(checked.policy, edited.policy, "{edit}");
        assert_eq!(
            checked.period_started_at, edited.period_started_at,
            "{edit}"
        );
    }
}

#[tokio::test]
async fn a_legacy_null_window_start_resets_once_using_its_created_time() {
    let (cp, _, _) = control_plane().await;
    let row = expired(&cp).await;
    sqlx::query("UPDATE budgets SET period_started_at = NULL, created_at = now() - interval '2 hours' WHERE id = $1")
        .bind(row.id).execute(cp.db.pool()).await.unwrap();
    let stale = cp.db.get_budget(ORG, row.id).await.unwrap().unwrap();
    let reset = BudgetService::new(cp.db.clone())
        .maybe_reset_period(stale.clone())
        .await;
    assert!(reset.period_started_at.is_some());
    assert_eq!(reset.balance, 1.0);
    assert!(
        cp.db
            .reset_budget_period(&stale, chrono::Utc::now())
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn a_changed_legacy_window_creation_time_invalidates_the_expiry_snapshot() {
    let (cp, _, _) = control_plane().await;
    let row = expired(&cp).await;
    sqlx::query("UPDATE budgets SET period_started_at = NULL, created_at = now() - interval '2 hours' WHERE id = $1")
        .bind(row.id).execute(cp.db.pool()).await.unwrap();
    let stale = cp.db.get_budget(ORG, row.id).await.unwrap().unwrap();
    sqlx::query("UPDATE budgets SET created_at = now() WHERE id = $1")
        .bind(row.id)
        .execute(cp.db.pool())
        .await
        .unwrap();
    let checked = BudgetService::new(cp.db.clone())
        .maybe_reset_period(stale)
        .await;
    assert!(checked.period_started_at.is_none());
    assert_eq!(checked.balance, 0.0);
    assert_eq!(checked.status, "exhausted");
}
