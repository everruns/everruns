//! Limits on event triggers (knowledge/operations/background-limits.md,
//! "Event triggers"): what keeps a GitHub, webhook or MCP event trigger from
//! starting runs faster, or spending more, than anyone meant it to.
//!
//! Design decisions (2026-12-07, after a CI-failure trigger started 29 runs in
//! two hours and drained the org's provider key):
//! - Only events from outside count. Schedules have their own gate in the
//!   scheduler, and a person firing a trigger by hand is never held back.
//! - **Coalesce CI results per subject.** A CI result (`workflow_run`,
//!   `check_suite`, `check_run`, `status`) whose subject (repository, branch
//!   and workflow) already started a run within the cooldown is recorded as
//!   `coalesced` and starts nothing: reruns and one check finishing after
//!   another become one run, which already looks at the branch's current
//!   state. Other events carry new content a person sent (a push, a comment),
//!   so they are never coalesced; the ceiling and budgets still bound them.
//! - **Hourly ceiling.** Past [`RUNS_PER_HOUR`] dispatched runs in the last
//!   hour, events are `skipped` and a `trigger.runaway` health issue opens. At
//!   [`PAUSE_FACTOR`] times the ceiling in events, the trigger is turned off:
//!   something upstream is looping, and only a person should decide to resume.
//! - **Budgets before the run.** The trigger's own daily budget (created on
//!   its first event), the agent's budgets and the org's daily unattended cap
//!   are checked before a run starts, the way the scheduler checks a
//!   schedule's. A spent budget skips the event; nothing is queued for later.
//! - Every hold is a delivery row with the reason, so the trigger's history
//!   says why an event started nothing.
//! - The knobs are code constants, like the other background-limit defaults;
//!   a person changes one trigger's money limit on its budget.

use crate::domains::agent_triggers::events::TriggerEvent;
use crate::domains::budgets::{BudgetService, EventTriggerGate};
use crate::domains::health_issues::background_work;
use crate::storage::{AgentRow, AgentTriggerRow, StorageBackend};
use chrono::{DateTime, Duration, Utc};
use everruns_contracts::error_causes::WithCauses as _;
use std::sync::Arc;

/// Daily budget each event trigger gets on its first event, in USD. It covers
/// the sessions the trigger starts and everything they delegate.
pub const DAILY_BUDGET_USD: f64 = 2.0;
/// Most runs one event trigger may start in an hour.
pub const RUNS_PER_HOUR: i64 = 12;
/// Events in an hour, as a multiple of [`RUNS_PER_HOUR`], at which the
/// trigger is turned off.
pub const PAUSE_FACTOR: i64 = 3;
/// Quiet period after a run for one subject.
pub const COOLDOWN: Duration = Duration::minutes(10);

/// Sources the limits apply to.
const EVENT_SOURCES: &[&str] = &["github", "webhook", "mcp_event"];

/// What the limits say about one event.
#[derive(Debug, Clone, PartialEq)]
pub enum Gate {
    Pass,
    /// Same subject ran within the cooldown.
    Coalesce(String),
    /// A ceiling or a budget holds the event.
    Skip(String),
}

/// What the hourly counts say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rate {
    Allow,
    /// Over the ceiling: skip this event.
    Skip,
    /// Far over the ceiling: skip it and turn the trigger off.
    Pause,
}

/// Judge the trigger's last hour: `dispatched` runs it started and `events`
/// it received (this one included).
pub fn rate(dispatched: i64, events: i64) -> Rate {
    if events >= RUNS_PER_HOUR * PAUSE_FACTOR {
        Rate::Pause
    } else if dispatched >= RUNS_PER_HOUR {
        Rate::Skip
    } else {
        Rate::Allow
    }
}

/// Time left of the cooldown after a run at `last`, if any is left.
pub fn cooldown_left(last: Option<DateTime<Utc>>, now: DateTime<Utc>) -> Option<Duration> {
    let left = last? + COOLDOWN - now;
    (left > Duration::zero()).then_some(left)
}

/// Whether the limits apply to events from `source`.
pub fn applies_to(source: &str) -> bool {
    EVENT_SOURCES.contains(&source)
}

/// GitHub events that report a CI result rather than new content.
const CI_RESULT_EVENTS: &[&str] = &["workflow_run", "check_suite", "check_run", "status"];

/// Whether an event of `event_type` from `source` is a CI result, the kind of
/// event that comes in bursts and is coalesced per subject.
pub fn coalesces(source: &str, event_type: Option<&str>) -> bool {
    source == "github"
        && event_type.is_some_and(|kind| {
            let name = kind.split('.').next().unwrap_or(kind);
            CI_RESULT_EVENTS.contains(&name)
        })
}

/// Check one event against the trigger's limits, recording health issues and
/// pausing the trigger as a side effect. Lookups that fail let the event
/// through, like the budget gates elsewhere.
pub async fn check(
    db: &Arc<StorageBackend>,
    trigger: &AgentTriggerRow,
    agent: &AgentRow,
    event: &TriggerEvent,
) -> Gate {
    if !applies_to(event.source) {
        return Gate::Pass;
    }
    let now = Utc::now();

    if let Some(subject) = event
        .subject
        .as_deref()
        .filter(|_| coalesces(event.source, event.event_type.as_deref()))
    {
        match db
            .last_agent_trigger_dispatch_for_subject(trigger.id, subject)
            .await
        {
            Ok(last) => {
                if let Some(left) = cooldown_left(last, now) {
                    return Gate::Coalesce(format!(
                        "{subject} started a run under {} minutes ago; quiet for {} more",
                        COOLDOWN.num_minutes(),
                        minutes(left)
                    ));
                }
            }
            Err(error) => {
                tracing::warn!(error = %error.with_causes(), trigger_id = %trigger.id, "could not read the subject's last run")
            }
        }
    }

    let hour_ago = now - Duration::hours(1);
    let dispatched = db
        .count_agent_trigger_deliveries_since(trigger.id, &["dispatched"], hour_ago)
        .await;
    let received = db
        .count_agent_trigger_deliveries_since(
            trigger.id,
            &["dispatched", "skipped", "coalesced"],
            hour_ago,
        )
        .await;
    if let (Ok(dispatched), Ok(received)) = (dispatched, received) {
        let events = received + 1;
        match rate(dispatched, events) {
            Rate::Allow => {}
            Rate::Skip => {
                background_work::observe_trigger_runaway(
                    db, trigger, agent, dispatched, events, false,
                )
                .await;
                return Gate::Skip(format!(
                    "{dispatched} runs in the last hour, the limit is {RUNS_PER_HOUR}"
                ));
            }
            Rate::Pause => {
                pause(db, trigger).await;
                background_work::observe_trigger_runaway(
                    db, trigger, agent, dispatched, events, true,
                )
                .await;
                return Gate::Skip(format!(
                    "{events} events in the last hour; the trigger was turned off"
                ));
            }
        }
    }

    let budgets = BudgetService::new(Arc::clone(db));
    match budgets
        .event_trigger_gate(
            trigger.org_id,
            &trigger.id.to_string(),
            Some(agent.public_id.as_str()),
            Some(DAILY_BUDGET_USD),
        )
        .await
    {
        EventTriggerGate::Pass => Gate::Pass,
        EventTriggerGate::TriggerBudgetSpent { limit_usd } => {
            background_work::observe_trigger_budget_spent(db, trigger, agent, limit_usd).await;
            Gate::Skip(format!("the trigger spent today's ${limit_usd:.2} budget"))
        }
        EventTriggerGate::AgentBudgetSpent { limit_usd } => {
            Gate::Skip(format!("the agent spent its ${limit_usd:.2} budget"))
        }
        EventTriggerGate::OrgUnattendedSpent { limit_usd } => {
            background_work::observe_org_unattended_spent(db, trigger.org_id, limit_usd).await;
            Gate::Skip(format!(
                "the organization spent today's ${limit_usd:.2} limit on unattended work"
            ))
        }
    }
}

async fn pause(db: &StorageBackend, trigger: &AgentTriggerRow) {
    let update = crate::storage::UpdateAgentTrigger {
        enabled: Some(false),
        ..Default::default()
    };
    if let Err(error) = db
        .update_agent_trigger(trigger.org_id, trigger.id, update)
        .await
    {
        tracing::warn!(error = %error.with_causes(), trigger_id = %trigger.id, "could not turn off a runaway trigger");
    }
}

fn minutes(left: Duration) -> i64 {
    (left.num_seconds() + 59) / 60
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rate_allows_under_the_ceiling_skips_over_it_and_pauses_far_over() {
        assert_eq!(rate(0, 1), Rate::Allow);
        assert_eq!(rate(RUNS_PER_HOUR - 1, 20), Rate::Allow);
        assert_eq!(rate(RUNS_PER_HOUR, RUNS_PER_HOUR + 1), Rate::Skip);
        assert_eq!(
            rate(RUNS_PER_HOUR, RUNS_PER_HOUR * PAUSE_FACTOR - 1),
            Rate::Skip
        );
        assert_eq!(rate(3, RUNS_PER_HOUR * PAUSE_FACTOR), Rate::Pause);
    }

    #[test]
    fn only_github_ci_results_coalesce() {
        assert!(coalesces("github", Some("check_suite.completed")));
        assert!(coalesces("github", Some("workflow_run.completed")));
        assert!(coalesces("github", Some("status")));
        assert!(!coalesces("github", Some("pull_request.synchronize")));
        assert!(!coalesces("github", Some("issue_comment.created")));
        assert!(!coalesces("github", None));
        assert!(!coalesces("webhook", Some("check_suite.completed")));
    }

    #[test]
    fn cooldown_holds_only_within_the_quiet_period() {
        let now = Utc::now();
        assert_eq!(cooldown_left(None, now), None);
        assert_eq!(cooldown_left(Some(now - COOLDOWN), now), None);
        assert_eq!(
            cooldown_left(Some(now - Duration::minutes(4)), now),
            Some(COOLDOWN - Duration::minutes(4))
        );
    }

    #[test]
    fn only_outside_events_are_limited() {
        assert!(applies_to("github"));
        assert!(applies_to("webhook"));
        assert!(applies_to("mcp_event"));
        assert!(!applies_to("schedule"));
        assert!(!applies_to("manual"));
    }

    #[test]
    fn minutes_round_up() {
        assert_eq!(minutes(Duration::seconds(1)), 1);
        assert_eq!(minutes(Duration::seconds(60)), 1);
        assert_eq!(minutes(Duration::seconds(61)), 2);
    }
}
