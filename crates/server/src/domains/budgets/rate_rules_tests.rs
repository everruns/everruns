// Spend-rate rules: a steer note is given once per window and session and
// never stops a turn; an ask stops until a person approves for the window;
// a stop stops without marking the policy exhausted.

use super::tests::{create_session_with_owner, make_db};
use crate::domains::budgets::BudgetService;
use crate::storage::{CreateBudgetRow, StorageBackend, UpdateBudgetRow};
use everruns_core::EventListener;
use everruns_core::budget::{RateAction, RateRule, UsagePolicy};
use everruns_core::events::{Event, EventContext, LlmGenerationData, TokenUsage};
use std::sync::Arc;

async fn rated_policy(
    db: &Arc<StorageBackend>,
    org_id: i64,
    session_id: &str,
    action: RateAction,
) -> crate::storage::BudgetRow {
    let budget = db
        .create_budget(CreateBudgetRow {
            org_id,
            subject_type: "session".into(),
            subject_id: session_id.into(),
            currency: "usd".into(),
            limit: 5.0,
            soft_limit: None,
            period: None,
            metadata: None,
        })
        .await
        .unwrap();
    let policy = UsagePolicy {
        rate_rules: vec![RateRule {
            window_minutes: 60,
            at_amount: Some(0.5),
            at_percent: None,
            action,
        }],
        ..Default::default()
    };
    db.update_budget(
        org_id,
        budget.id,
        UpdateBudgetRow {
            policy: Some(serde_json::to_value(policy).unwrap()),
            ..Default::default()
        },
    )
    .await
    .unwrap()
    .unwrap()
}

/// One model call that cost `usd`, as the provider reported it.
async fn spend(svc: &BudgetService, session: everruns_contracts::typed_id::SessionId, usd: f64) {
    let mut usage = TokenUsage::new(1000, 500);
    usage.actual_cost_usd = Some(usd);
    let data = LlmGenerationData::success(
        vec![],
        vec![],
        None,
        vec![],
        "gpt-6.1-sol".into(),
        Some("openai".into()),
        Some(usage),
        None,
        None,
    );
    svc.on_event(&Event::new(session, EventContext::empty(), data))
        .await;
}

#[tokio::test]
async fn steer_gives_one_note_per_window_and_never_stops() {
    let db = make_db();
    let svc = BudgetService::new(db.clone());
    let session = create_session_with_owner(&db, 1, None, None).await;
    let sid = session.id.to_string();
    rated_policy(&db, session.org_id, &sid, RateAction::Steer).await;

    spend(&svc, session.id, 0.3).await;
    let under = svc
        .check_budgets_for_session(session.org_id, &sid, None)
        .await;
    assert_eq!(under.action, "continue");
    assert!(under.steer.is_none(), "under the rate: no note");

    spend(&svc, session.id, 0.3).await;
    let over = svc
        .check_budgets_for_session(session.org_id, &sid, None)
        .await;
    assert_eq!(over.action, "continue", "a steer rule never stops");
    let note = over.steer.expect("over the rate: a note");
    assert!(note.contains("$0.60 in the last hour"), "{note}");

    let again = svc
        .check_budgets_for_session(session.org_id, &sid, None)
        .await;
    assert!(again.steer.is_none(), "once per window and session");
}

#[tokio::test]
async fn ask_pauses_until_approved_for_the_window() {
    let db = make_db();
    let svc = BudgetService::new(db.clone());
    let session = create_session_with_owner(&db, 1, None, None).await;
    let sid = session.id.to_string();
    let budget = rated_policy(&db, session.org_id, &sid, RateAction::Ask).await;

    spend(&svc, session.id, 0.6).await;
    let asked = svc
        .check_budgets_for_session(session.org_id, &sid, None)
        .await;
    assert_eq!(asked.action, "pause");
    assert!(asked.message.unwrap().starts_with("Spending fast"));

    let approved = svc
        .approve_session(session.org_id, session.id, None)
        .await
        .unwrap();
    assert_eq!(approved, 1);
    let after = svc
        .check_budgets_for_session(session.org_id, &sid, None)
        .await;
    assert_eq!(after.action, "continue");
    let row = db
        .get_budget(session.org_id, budget.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.status, "active");
}

#[tokio::test]
async fn stop_stops_without_exhausting_the_policy() {
    let db = make_db();
    let svc = BudgetService::new(db.clone());
    let session = create_session_with_owner(&db, 1, None, None).await;
    let sid = session.id.to_string();
    let budget = rated_policy(&db, session.org_id, &sid, RateAction::Stop).await;

    spend(&svc, session.id, 0.6).await;
    let stopped = svc
        .check_budgets_for_session(session.org_id, &sid, None)
        .await;
    assert_eq!(stopped.action, "stop");
    assert!(stopped.steer.is_none());
    let row = db
        .get_budget(session.org_id, budget.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.status, "active", "the window passing ends the stop");
    // Approving answers asks only: a stop is never passed.
    assert_eq!(
        svc.approve_session(session.org_id, session.id, None)
            .await
            .unwrap(),
        0
    );
}
