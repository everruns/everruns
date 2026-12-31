//! Spend-rate rules on usage policies (`UsagePolicy::rate_rules`).
//!
//! Decisions (2026-12-23):
//! - A rule compares the budget's ledger spend over the last
//!   `window_minutes` with its threshold. It is read where the loop gate
//!   reads budgets (`check_budgets_for_session`), so v1 workers, in-process
//!   runs and data plane spend holds all see the same answer.
//! - `steer` (the default) never stops anything: the session gets one note
//!   for its next model call per rule and window bucket
//!   (`usage_rate_marks` kind `steer`). The Dec 22 outage burned $2.87 in
//!   38 minutes of retries; nothing told the agent how fast it spent, and
//!   automatic "no progress" stops had misfired before.
//! - `ask` stops like a policy's ask step, and an approval lasts for the
//!   rule's current bucket (`usage_rate_marks` kind `approved`), not the
//!   whole policy period. `stop` stops until the window's spend falls back
//!   under the threshold; it never marks the budget exhausted.
//! - A read failure fails open, as the rest of the gate does.

use chrono::{DateTime, Duration, Utc};
use everruns_contracts::error_causes::WithCauses as _;
use everruns_core::budget::{RateAction, RateRule};
use tracing::warn;

use super::BudgetService;
use crate::storage::BudgetRow;

const STEER: &str = "steer";
const APPROVED: &str = "approved";

/// What a budget's rate rules decided for one session.
#[derive(Debug, Default)]
pub(crate) struct RateOutcome {
    /// The most restrictive stopping verdict: (`stop` | `pause`, message).
    pub(crate) stop: Option<(&'static str, String)>,
    /// A note for the session's next model call.
    pub(crate) steer: Option<String>,
}

impl BudgetService {
    /// Evaluate `budget`'s rate rules for `session` at `now`. `asking` is
    /// the session and its delegation root, whose approvals count.
    pub(crate) async fn evaluate_rate_rules(
        &self,
        budget: &BudgetRow,
        session: Option<uuid::Uuid>,
        asking: &[uuid::Uuid],
        now: DateTime<Utc>,
    ) -> RateOutcome {
        let policy = budget.usage_policy();
        let mut outcome = RateOutcome::default();
        for (index, rule) in policy.rate_rules.iter().enumerate() {
            let Some(spent) = self.rate_spent(budget, rule, now).await else {
                continue;
            };
            let threshold = rule.threshold(budget.limit);
            if spent < threshold {
                continue;
            }
            let index = index as i16;
            let bucket = rule.bucket_start(now);
            match rule.action {
                RateAction::Stop => {
                    outcome.stop = Some(("stop", rate_message(budget, rule, spent, threshold)));
                }
                RateAction::Ask => {
                    if outcome.stop.is_some()
                        || self
                            .rate_marked(budget, index, asking, bucket, APPROVED)
                            .await
                    {
                        continue;
                    }
                    outcome.stop = Some(("pause", rate_message(budget, rule, spent, threshold)));
                }
                RateAction::Steer => {
                    let Some(session) = session else { continue };
                    if outcome.steer.is_some() {
                        continue;
                    }
                    match self
                        .db
                        .claim_usage_rate_mark(budget.id, index, session, bucket, STEER)
                        .await
                    {
                        Ok(true) => {
                            outcome.steer = Some(steer_note(budget, rule, spent, threshold));
                        }
                        Ok(false) => {}
                        Err(error) => {
                            warn!(budget_id = %budget.id, error = %error.with_causes(), "Failed to record a rate steer");
                        }
                    }
                }
            }
        }
        outcome
    }

    /// Let `session` past every rate ask `budget` has reached now, for the
    /// rule's current bucket. Returns how many asks it answered.
    pub(crate) async fn approve_rate_asks(
        &self,
        budget: &BudgetRow,
        session: uuid::Uuid,
        now: DateTime<Utc>,
    ) -> anyhow::Result<usize> {
        let mut approved = 0;
        for (index, rule) in budget.usage_policy().rate_rules.iter().enumerate() {
            if rule.action != RateAction::Ask {
                continue;
            }
            let Some(spent) = self.rate_spent(budget, rule, now).await else {
                continue;
            };
            if spent < rule.threshold(budget.limit) {
                continue;
            }
            self.db
                .claim_usage_rate_mark(
                    budget.id,
                    index as i16,
                    session,
                    rule.bucket_start(now),
                    APPROVED,
                )
                .await?;
            approved += 1;
        }
        Ok(approved)
    }

    async fn rate_spent(
        &self,
        budget: &BudgetRow,
        rule: &RateRule,
        now: DateTime<Utc>,
    ) -> Option<f64> {
        let since = now - Duration::minutes(i64::from(rule.window_minutes));
        match self.db.usage_ledger_sum_since(budget.id, since).await {
            Ok(spent) => Some(spent),
            Err(error) => {
                warn!(budget_id = %budget.id, error = %error.with_causes(), "Failed to read rate-rule spend; skipping the rule");
                None
            }
        }
    }

    async fn rate_marked(
        &self,
        budget: &BudgetRow,
        index: i16,
        sessions: &[uuid::Uuid],
        bucket: DateTime<Utc>,
        kind: &str,
    ) -> bool {
        match self
            .db
            .usage_rate_marked(budget.id, index, sessions, bucket, kind)
            .await
        {
            Ok(marked) => marked,
            Err(error) => {
                // Counts as not approved: asks again rather than spending
                // past the rule unasked.
                warn!(budget_id = %budget.id, error = %error.with_causes(), "Failed to read rate-rule approvals");
                false
            }
        }
    }
}

fn amount(value: f64, currency: &str) -> String {
    match currency {
        "usd" => format!("${value:.2}"),
        other => format!("{value:.0} {other}"),
    }
}

fn window(rule: &RateRule) -> String {
    match rule.window_minutes {
        60 => "hour".to_string(),
        1440 => "24 hours".to_string(),
        m if m % 60 == 0 => format!("{} hours", m / 60),
        1 => "minute".to_string(),
        m => format!("{m} minutes"),
    }
}

/// Copy for a stopping rate rule; also the turn's `budget_*` message.
fn rate_message(budget: &BudgetRow, rule: &RateRule, spent: f64, threshold: f64) -> String {
    format!(
        "Spending fast: {} in the last {}, over the usage policy's {} per {}.",
        amount(spent, &budget.currency),
        window(rule),
        amount(threshold, &budget.currency),
        window(rule),
    )
}

/// The note the agent reads in its next model call.
pub(crate) fn steer_note(
    budget: &BudgetRow,
    rule: &RateRule,
    spent: f64,
    threshold: f64,
) -> String {
    format!(
        "Usage check: this work spent {} in the last {} (the usage policy flags {} per {}). \
         If you are retrying something that keeps failing, or working around a service \
         that is down, stop: tell the person what is blocked and end your turn. \
         Otherwise keep going, and keep the remaining steps lean.",
        amount(spent, &budget.currency),
        window(rule),
        amount(threshold, &budget.currency),
        window(rule),
    )
}
