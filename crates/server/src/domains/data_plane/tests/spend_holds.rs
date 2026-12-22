//! A v2 session's own budgets (`spend_holds.rs`), on a real database: the
//! usage its shard reports counts against the session's budget, the control
//! plane holds the session on its shard once that budget stops it, and
//! releases it when the budget is topped up.

use super::*;
use crate::domains::data_plane::spend_holds;

/// A v2 session of `ORG`, created on the stub data plane.
async fn v2_session(cp: &ControlPlane) -> everruns_contracts::typed_id::SessionId {
    let harness = harness(&cp.db, ORG).await;
    let mut row = crate::storage::test_database::test_session_row(ORG);
    row.harness_id = Some(harness);
    let id = cp.db.create_session(row).await.unwrap().id;
    sessions::created(cp, ORG, id, harness, None, &[], None)
        .await
        .unwrap();
    id
}

fn usage_of(session: &str, attempt: &str, cost: i64) -> Record {
    let mut record = usage(attempt, cost);
    if let Record::Usage { session_id, .. } = &mut record {
        *session_id = session.to_owned();
    }
    record
}

fn holds(seen: &Stub, session: &str) -> Vec<Value> {
    seen.lock()
        .commands
        .iter()
        .filter(|(s, c, _)| s == session && c == "spend-hold")
        .map(|(_, _, body)| body["hold"].clone())
        .collect()
}

#[tokio::test]
async fn allowance_answer_does_not_wait_for_a_held_session_refresh() {
    let (cp, seen, _) = control_plane().await;
    let session = v2_session(&cp).await.to_string();
    cp.db
        .dp_set_spend_hold(ORG, &session, Some(&json!({ "status": "exhausted" })))
        .await
        .unwrap();
    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    seen.lock().command_gate = Some(gate.clone());

    let grant = tokio::time::timeout(
        Duration::from_secs(3),
        allowances::answer(&cp, ORG, &ask("held-refresh", 100, vec![])),
    )
    .await
    .expect("allowance waited for the held session's shard")
    .unwrap();
    assert_eq!(grant.granted_micros, 100);
    assert!(cp.db.dp_spend_hold(&session).await.unwrap().is_some());

    gate.add_permits(1);
    tokio::time::timeout(Duration::from_secs(10), async {
        while cp.db.dp_spend_hold(&session).await.unwrap().is_some() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("background refresh did not release the hold");
    assert_eq!(holds(&seen, &session), [Value::Null]);
}

#[tokio::test]
async fn a_sessions_own_budget_holds_it_on_its_shard_until_topped_up() {
    let (cp, seen, _) = control_plane().await;
    let budgets = BudgetService::new(cp.db.clone());
    let id = v2_session(&cp).await;
    let session = id.to_string();
    let batch = |records: Vec<FeedRecord>| FeedBatch {
        data_plane: "dp-1".into(),
        source: "shard-0".into(),
        incarnation: 1,
        records,
    };

    // No budget of its own: the org's money is the shard's allowance, and
    // nothing is pushed.
    ingest_and_process(
        &cp,
        &budgets,
        &[],
        batch(vec![record(1, usage_of(&session, "a1", 1_000))]),
    )
    .await
    .unwrap();
    assert!(holds(&seen, &session).is_empty());

    // A budget on the session, which the next call overspends.
    let budget = cp
        .db
        .create_budget(crate::storage::CreateBudgetRow {
            org_id: ORG,
            subject_type: "session".into(),
            subject_id: session.clone(),
            currency: "usd".into(),
            limit: 0.002,
            soft_limit: None,
            period: None,
            metadata: None,
        })
        .await
        .unwrap();
    ingest_and_process(
        &cp,
        &budgets,
        &[],
        batch(vec![record(2, usage_of(&session, "a2", 5_000))]),
    )
    .await
    .unwrap();
    let pushed = holds(&seen, &session);
    assert_eq!(pushed.len(), 1, "held once: {pushed:?}");
    assert_eq!(pushed[0]["status"], "exhausted");
    assert!(cp.db.dp_spend_hold(&session).await.unwrap().is_some());
    let spent: f64 = sqlx::query_scalar("SELECT balance FROM budgets WHERE id = $1")
        .bind(budget.id)
        .fetch_one(cp.db.pool())
        .await
        .unwrap();
    assert!(spent <= 0.0, "the session's budget was debited: {spent}");

    // The same answer again pushes nothing.
    spend_holds::refresh_org(&cp, ORG).await;
    assert_eq!(holds(&seen, &session).len(), 1);

    // Topped up: the session runs again.
    let (_, updated) = cp
        .db
        .create_budget_ledger_entry(crate::storage::CreateBudgetLedgerRow {
            budget_id: budget.id,
            amount: -1.0,
            meter_source: "manual".into(),
            ref_type: Some("top_up".into()),
            ref_id: None,
            session_id: None,
            description: None,
        })
        .await
        .unwrap();
    assert!(updated.balance > 0.0);
    cp.db.set_budget_status(budget.id, "active").await.unwrap();
    spend_holds::refresh_org(&cp, ORG).await;
    let pushed = holds(&seen, &session);
    assert_eq!(pushed.len(), 2);
    assert!(pushed[1].is_null(), "released: {pushed:?}");
    assert!(cp.db.dp_spend_hold(&session).await.unwrap().is_none());
    assert!(cp.db.dp_held_sessions(ORG).await.unwrap().is_empty());
}

#[tokio::test]
async fn the_sweep_releases_a_hold_once_a_daily_budget_starts_a_new_day() {
    // Prod 2026-12-21: shards ask the agentd install for money, not this
    // control plane, so nothing re-checked a held session and the Developer
    // agent stayed held three days on a daily budget.
    let (cp, seen, _) = control_plane().await;
    let session = v2_session(&cp).await.to_string();
    let budget = cp
        .db
        .create_budget(crate::storage::CreateBudgetRow {
            org_id: ORG,
            subject_type: "session".into(),
            subject_id: session.clone(),
            currency: "usd".into(),
            limit: 5.0,
            soft_limit: None,
            period: Some(json!({"type": "calendar", "unit": "day"})),
            metadata: None,
        })
        .await
        .unwrap();
    // Spent out two days ago, and held for it.
    sqlx::query(
        "UPDATE budgets SET balance = 0, status = 'exhausted',
                period_started_at = NOW() - INTERVAL '2 days' WHERE id = $1",
    )
    .bind(budget.id)
    .execute(cp.db.pool())
    .await
    .unwrap();
    cp.db
        .dp_set_spend_hold(ORG, &session, Some(&json!({ "status": "exhausted" })))
        .await
        .unwrap();

    spend_holds::sweep(&cp).await;

    assert!(
        cp.db.dp_spend_hold(&session).await.unwrap().is_none(),
        "a new day releases the hold"
    );
    assert_eq!(holds(&seen, &session), [Value::Null]);
}
