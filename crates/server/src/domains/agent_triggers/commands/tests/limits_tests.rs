//! Limits on event triggers (`agent_triggers::limits`), end to end through
//! webhook ingress: the hourly ceiling, turning off a looping trigger, and the
//! trigger's own daily budget.

use super::*;
use crate::domains::agent_triggers::limits::{PAUSE_FACTOR, RUNS_PER_HOUR};
use crate::domains::health_issues::background_work::{TRIGGER_BUDGET, TRIGGER_RUNAWAY};

fn event(delivery: usize) -> WebhookTriggerInvocationRequest {
    let payload = serde_json::json!({"n": delivery});
    WebhookTriggerInvocationRequest {
        ingress_id: String::new(),
        body: payload.to_string(),
        json_payload: Some(payload),
        headers: [("x-delivery".to_string(), delivery.to_string())]
            .into_iter()
            .collect(),
    }
}

struct Fixture {
    db: Arc<StorageBackend>,
    ctx: Ctx,
    agent_id: String,
    trigger_id: TriggerId,
    ingress_id: String,
    session_service: SessionService,
    message_service: MessageService,
}

impl Fixture {
    async fn new() -> Self {
        let db = Arc::new(StorageBackend::test_database());
        let (agent_id, _) = seed_agent(&db).await;
        let ctx = role_ctx(db.clone(), OrgRole::Owner);
        let trigger = CreateAgentTrigger {
            agent_id: agent_id.clone(),
            req: CreateAgentTriggerRequest {
                event_id_template: Some("{{webhook.headers.x-delivery}}".to_string()),
                // Every event its own subject: nothing is coalesced here.
                subject_template: Some("{{payload.n}}".to_string()),
                session_mode: SessionBinding::Ephemeral,
                ..webhook_req(true)
            },
        }
        .run(&ctx)
        .await
        .expect("create webhook trigger");
        let runner = Arc::new(RecordingRunner::default());
        Self {
            session_service: SessionService::new(db.clone()),
            message_service: MessageService::new(db.clone(), runner, EventDelivery::in_memory()),
            ingress_id: trigger.ingress_id.expect("webhook ingress").to_string(),
            trigger_id: trigger.id,
            agent_id,
            ctx,
            db,
        }
    }

    async fn fire(&self, delivery: usize) -> &'static str {
        let outcome = invoke_webhook_agent_trigger(
            &self.db,
            self.ctx.encryption.as_ref(),
            &self.session_service,
            &self.message_service,
            WebhookTriggerInvocationRequest {
                ingress_id: self.ingress_id.clone(),
                ..event(delivery)
            },
            None,
        )
        .await
        .expect("event handled");
        match outcome {
            events::TriggerEventOutcome::Dispatched(_) => "dispatched",
            events::TriggerEventOutcome::Filtered { .. } => "filtered",
            events::TriggerEventOutcome::Duplicate => "duplicate",
            events::TriggerEventOutcome::Skipped { .. } => "skipped",
            events::TriggerEventOutcome::Coalesced { .. } => "coalesced",
        }
    }

    async fn open_issue(&self, code: &str) -> Option<serde_json::Value> {
        self.db
            .list_health_issues(DEFAULT_ORG_ID, 0, 100, None)
            .await
            .expect("health issues")
            .into_iter()
            .find(|issue| {
                issue.code == code
                    && issue.subject_id.as_deref() == Some(&self.trigger_id.to_string())
            })
            .and_then(|issue| issue.evidence)
    }

    async fn enabled(&self) -> bool {
        self.db
            .get_agent_trigger(DEFAULT_ORG_ID, self.trigger_id)
            .await
            .expect("read trigger")
            .expect("trigger exists")
            .enabled
    }
}

#[tokio::test]
async fn hourly_ceiling_skips_then_a_looping_trigger_turns_off() {
    let f = Fixture::new().await;
    let ceiling = RUNS_PER_HOUR as usize;
    for n in 0..ceiling {
        assert_eq!(f.fire(n).await, "dispatched", "event {n}");
    }
    assert_eq!(f.fire(ceiling).await, "skipped");
    let evidence = f.open_issue(TRIGGER_RUNAWAY).await.expect("runaway issue");
    assert_eq!(evidence["paused"], serde_json::json!(false));
    assert!(f.enabled().await, "over the ceiling only skips");

    // Keep sending: at PAUSE_FACTOR times the ceiling the trigger turns off.
    let pause_at = (RUNS_PER_HOUR * PAUSE_FACTOR) as usize;
    for n in ceiling + 1..pause_at - 1 {
        assert_eq!(f.fire(n).await, "skipped", "event {n}");
    }
    assert!(f.enabled().await);
    assert_eq!(f.fire(pause_at - 1).await, "skipped");
    assert!(!f.enabled().await, "a looping trigger is turned off");
    let evidence = f.open_issue(TRIGGER_RUNAWAY).await.expect("runaway issue");
    assert_eq!(evidence["paused"], serde_json::json!(true));

    // Every held event says why in the delivery history.
    let deliveries = ListAgentTriggerDeliveries {
        from: None,
        to: None,
        before: None,
        agent_id: f.agent_id.clone(),
        trigger_id: f.trigger_id.to_string(),
        limit: Some(100),
    }
    .run(&f.ctx)
    .await
    .expect("list deliveries");
    let skipped: Vec<_> = deliveries
        .iter()
        .filter(|d| d.status.as_str() == "skipped")
        .collect();
    assert_eq!(skipped.len(), pause_at - ceiling);
    assert!(skipped.iter().all(|d| d.reason.is_some()));
}

#[tokio::test]
async fn trigger_budget_is_created_on_the_first_event_and_holds_runs_when_spent() {
    let f = Fixture::new().await;
    assert_eq!(f.fire(0).await, "dispatched");

    let budgets =
        f.db.event_trigger_budgets(DEFAULT_ORG_ID, &f.trigger_id.to_string())
            .await
            .expect("trigger budgets");
    let [budget] = budgets.as_slice() else {
        panic!("one automatic budget, got {budgets:?}");
    };
    assert_eq!(
        budget.limit,
        crate::domains::agent_triggers::limits::DAILY_BUDGET_USD
    );

    // Spend it, as metering would.
    sqlx::query("UPDATE budgets SET balance = 0 WHERE id = $1")
        .bind(budget.id)
        .execute(f.db.pool())
        .await
        .expect("spend budget");
    assert_eq!(f.fire(1).await, "skipped");
    assert!(f.open_issue(TRIGGER_BUDGET).await.is_some());
    assert!(
        f.enabled().await,
        "a spent budget skips, it does not turn off"
    );

    // A second event does not create another automatic budget.
    let again =
        f.db.event_trigger_budgets(DEFAULT_ORG_ID, &f.trigger_id.to_string())
            .await
            .expect("trigger budgets");
    assert_eq!(again.len(), 1);
}
