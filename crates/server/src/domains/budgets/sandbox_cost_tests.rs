//! Recorded lifecycle bounds are not proof of a provider's historic uptime.

use super::BudgetService;
use super::tests::{create_session_with_owner, make_db};
use crate::storage::backend::sandbox_events::NewSandboxEvent;
use crate::storage::{CreateBudgetRow, StorageBackend};
use std::sync::Arc;
use uuid::Uuid;

async fn closed_span(
    db: &Arc<StorageBackend>,
    actor: &'static str,
    reason: &'static str,
) -> (crate::storage::SessionRow, i64) {
    let session = create_session_with_owner(db, 1, None, None).await;
    let sandbox = Uuid::now_v7();
    sqlx::query("INSERT INTO sandboxes (id, org_id, session_id, provider, observed_state) VALUES ($1, 1, $2, 'daytona', 'paused')")
        .bind(sandbox)
        .bind(session.id.uuid())
        .execute(db.database().pool()).await.unwrap();
    let transition: i64 = sqlx::query_scalar("INSERT INTO sandbox_state_transitions (sandbox_id, org_id, generation, state, at) VALUES ($1, 1, 1, 'ready', now() - interval '24 days') RETURNING id")
        .bind(sandbox).fetch_one(db.database().pool()).await.unwrap();
    db.record_sandbox_event_for_session(
        session.id.uuid(),
        &NewSandboxEvent::new(actor, "pause", "done", reason, "Fixture closure"),
    )
    .await
    .unwrap();
    // Age the closure and its cause together; fresh closures are deliberately
    // deferred so the actor has time to append its lifecycle event.
    sqlx::query("UPDATE sandbox_state_transitions SET at = now() - interval '10 minutes' WHERE sandbox_id = $1 AND state = 'paused'")
        .bind(sandbox).execute(db.database().pool()).await.unwrap();
    sqlx::query("UPDATE sandbox_events SET at = now() - interval '10 minutes' + interval '1 millisecond' WHERE sandbox_id = $1")
        .bind(sandbox).execute(db.database().pool()).await.unwrap();
    (session, transition)
}

#[tokio::test]
async fn a_provider_or_move_closure_does_not_price_unverified_weeks_as_runtime() {
    for (actor, reason) in [
        ("provider", "provider_missing"),
        ("provider", "provider_stopped"),
        ("move", "moved"),
    ] {
        let db = make_db();
        let (session, transition) = closed_span(&db, actor, reason).await;
        let budget = db
            .create_budget(CreateBudgetRow {
                org_id: 1,
                subject_type: "session".into(),
                subject_id: session.id.to_string(),
                currency: "usd".into(),
                limit: 20.0,
                soft_limit: None,
                period: None,
                metadata: None,
            })
            .await
            .unwrap();
        BudgetService::new(db.clone())
            .meter_sandbox_spans(50)
            .await
            .unwrap();
        let journal = db
            .usage_journal_by_source(1, "sandbox_span", &transition.to_string())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            db.journal_cost(journal.id).await.unwrap(),
            (None, false),
            "{actor}/{reason}: a late observation is not a provider bill"
        );
        let policy = db.get_budget(1, budget.id).await.unwrap().unwrap();
        assert_eq!(policy.balance, 20.0);
        assert_eq!(policy.status, "active");
    }
}

#[tokio::test]
async fn an_ordinary_recorded_pause_keeps_its_runtime_estimate() {
    let db = make_db();
    let (_, transition) = closed_span(&db, "person", "person").await;
    BudgetService::new(db.clone())
        .meter_sandbox_spans(50)
        .await
        .unwrap();
    let journal = db
        .usage_journal_by_source(1, "sandbox_span", &transition.to_string())
        .await
        .unwrap()
        .unwrap();
    assert!(db.journal_cost(journal.id).await.unwrap().0.unwrap() > 0.0);
}

async fn budget(
    db: &StorageBackend,
    session: &crate::storage::SessionRow,
) -> crate::storage::BudgetRow {
    db.create_budget(CreateBudgetRow {
        org_id: 1,
        subject_type: "session".into(),
        subject_id: session.id.to_string(),
        currency: "usd".into(),
        limit: 20.0,
        soft_limit: None,
        period: None,
        metadata: None,
    })
    .await
    .unwrap()
}

async fn late_provider_cause(db: &StorageBackend, transition: i64) {
    sqlx::query("INSERT INTO sandbox_events (sandbox_id, org_id, generation, at, actor, action, outcome, reason, message) SELECT tr.sandbox_id, tr.org_id, tr.generation, closing.at, 'provider', 'pause', 'done', 'provider_missing', 'Late provider observation' FROM sandbox_state_transitions tr CROSS JOIN LATERAL (SELECT n.at FROM sandbox_state_transitions n WHERE n.sandbox_id = tr.sandbox_id AND n.at > tr.at ORDER BY n.at LIMIT 1) closing WHERE tr.id = $1")
        .bind(transition).execute(db.database().pool()).await.unwrap();
}

#[tokio::test]
async fn reconciliation_restores_exhausted_budget_once_and_corrects_the_original_window() {
    let db = make_db();
    let (session, transition) = closed_span(&db, "person", "person").await;
    let policy = budget(&db, &session).await;
    BudgetService::new(db.clone())
        .meter_sandbox_spans(50)
        .await
        .unwrap();
    assert_eq!(
        db.get_budget(1, policy.id).await.unwrap().unwrap().status,
        "exhausted"
    );
    let journal = db
        .usage_journal_by_source(1, "sandbox_span", &transition.to_string())
        .await
        .unwrap()
        .unwrap();
    let cutoff = chrono::Utc::now();
    late_provider_cause(&db, transition).await;
    assert_eq!(
        db.reconcile_sandbox_runtime_estimates(500).await.unwrap(),
        1
    );
    assert_eq!(
        db.reconcile_sandbox_runtime_estimates(500).await.unwrap(),
        0
    );
    assert_eq!(db.journal_cost(journal.id).await.unwrap(), (None, false));
    let policy = db.get_budget(1, policy.id).await.unwrap().unwrap();
    assert!((policy.balance - 20.0).abs() < 1e-9);
    assert_eq!(policy.status, "active");
    let rows = db
        .cost_summary(
            1,
            cutoff - chrono::Duration::days(1),
            cutoff,
            "basis",
            "UTC",
        )
        .await
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].basis.as_deref(), Some("unpriced"));
    assert_eq!(rows[0].unpriced, 1);
    assert_eq!(rows[0].amount_usd, 0.0);
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM usage_ledger WHERE journal_id = $1")
        .bind(journal.id)
        .fetch_one(db.database().pool())
        .await
        .unwrap();
    assert_eq!(
        count, 4,
        "original estimate and debit remain beside their reversals"
    );
}

#[tokio::test]
async fn correction_preserves_manual_pause_and_does_not_credit_an_old_period() {
    for (status, old_window, expected) in [("paused", false, 20.0), ("exhausted", true, 3.0)] {
        let db = make_db();
        let (session, transition) = closed_span(&db, "person", "person").await;
        let policy = budget(&db, &session).await;
        BudgetService::new(db.clone())
            .meter_sandbox_spans(50)
            .await
            .unwrap();
        if old_window {
            sqlx::query("UPDATE budgets SET period_started_at = now(), balance = 3 WHERE id = $1")
                .bind(policy.id)
                .execute(db.database().pool())
                .await
                .unwrap();
        }
        db.set_budget_status(policy.id, status).await.unwrap();
        late_provider_cause(&db, transition).await;
        db.reconcile_sandbox_runtime_estimates(500).await.unwrap();
        let policy = db.get_budget(1, policy.id).await.unwrap().unwrap();
        assert_eq!(policy.status, status);
        assert!((policy.balance - expected).abs() < 1e-9);
    }
}

#[tokio::test]
async fn a_host_invoice_is_not_withdrawn_by_late_runtime_evidence() {
    let db = make_db();
    let (_, transition) = closed_span(&db, "person", "person").await;
    let service = BudgetService::new(db.clone());
    service.meter_sandbox_spans(50).await.unwrap();
    let source = transition.to_string();
    service
        .record_host_charge(super::HostCharge {
            org_id: 1,
            source_type: "sandbox_span",
            source_id: &source,
            amount_usd: 0.75,
            label: "Fixture host",
            service: "sandbox",
        })
        .await
        .unwrap();
    late_provider_cause(&db, transition).await;
    assert_eq!(
        db.reconcile_sandbox_runtime_estimates(500).await.unwrap(),
        0
    );
    let journal = db
        .usage_journal_by_source(1, "sandbox_span", &source)
        .await
        .unwrap()
        .unwrap();
    let (amount, host) = db.journal_cost(journal.id).await.unwrap();
    assert!(host);
    assert!((amount.unwrap() - 0.75).abs() < 1e-9);
}

#[tokio::test]
async fn lifecycle_evidence_cannot_cross_organization_or_generation() {
    let db = make_db();
    let (_, transition) = closed_span(&db, "provider", "provider_missing").await;
    let valid: (bool, bool, bool) = sqlx::query_as("SELECT sandbox_runtime_unverified(tr.org_id, tr.sandbox_id, tr.generation, closing.at), sandbox_runtime_unverified(tr.org_id + 1, tr.sandbox_id, tr.generation, closing.at), sandbox_runtime_unverified(tr.org_id, tr.sandbox_id, tr.generation + 1, closing.at) FROM sandbox_state_transitions tr CROSS JOIN LATERAL (SELECT n.at FROM sandbox_state_transitions n WHERE n.sandbox_id = tr.sandbox_id AND n.at > tr.at ORDER BY n.at LIMIT 1) closing WHERE tr.id = $1")
        .bind(transition).fetch_one(db.database().pool()).await.unwrap();
    assert_eq!(valid, (true, false, false));
}

#[tokio::test]
async fn reversal_does_not_reactivate_a_policy_still_over_its_stop_step() {
    let db = make_db();
    let (session, transition) = closed_span(&db, "person", "person").await;
    let policy = budget(&db, &session).await;
    BudgetService::new(db.clone())
        .meter_sandbox_spans(50)
        .await
        .unwrap();
    sqlx::query("UPDATE budgets SET balance = balance - 17, policy = '{\"steps\":[{\"at_percent\":80,\"action\":\"stop\"}]}' WHERE id = $1")
        .bind(policy.id).execute(db.database().pool()).await.unwrap();
    late_provider_cause(&db, transition).await;
    db.reconcile_sandbox_runtime_estimates(500).await.unwrap();
    let policy = db.get_budget(1, policy.id).await.unwrap().unwrap();
    assert!((policy.balance - 3.0).abs() < 1e-9);
    assert_eq!(policy.status, "exhausted");
}

#[tokio::test]
async fn the_sessions_own_spend_tool_does_not_reprice_an_unverified_interval() {
    let db = make_db();
    let (session, _) = closed_span(&db, "move", "moved").await;
    let ctx = crate::domains::common::Ctx::minimal_for_test(
        everruns_core::Caller::internal(1),
        db.clone(),
        None,
    );
    let spend = crate::domains::session_cost::spend::priced_sandboxes(&ctx, session.id)
        .await
        .unwrap();
    assert_eq!(spend.len(), 1);
    assert!(spend[0].usd.is_none());
    assert_eq!(
        spend[0].basis,
        everruns_contracts::runtime::session_spend::SpendBasis::Unpriced
    );
}
