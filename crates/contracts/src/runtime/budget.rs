// Budget domain types
//
// Extensible budgeting system for controlling resource consumption.
// Supports multiple currencies (USD, tokens, credits), pluggable meters,
// pluggable rules, and soft enforcement (pause/warn/stop).
//
// See knowledge/security/budgeting.md for the full specification.

use serde::{Deserialize, Serialize};

use crate::runtime::typed_id::BudgetId;
use crate::runtime::user_facing_error::UserFacingErrorFields;

#[cfg(feature = "openapi")]
use utoipa::ToSchema;

/// Budget status.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "openapi", derive(ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum BudgetStatus {
    Active,
    Paused,
    Exhausted,
    Disabled,
}

impl std::fmt::Display for BudgetStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BudgetStatus::Active => write!(f, "active"),
            BudgetStatus::Paused => write!(f, "paused"),
            BudgetStatus::Exhausted => write!(f, "exhausted"),
            BudgetStatus::Disabled => write!(f, "disabled"),
        }
    }
}

impl From<&str> for BudgetStatus {
    fn from(s: &str) -> Self {
        match s {
            "active" => BudgetStatus::Active,
            "paused" => BudgetStatus::Paused,
            "exhausted" => BudgetStatus::Exhausted,
            "disabled" => BudgetStatus::Disabled,
            _ => BudgetStatus::Active,
        }
    }
}

/// Subject type: what entity this budget constrains.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "openapi", derive(ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum BudgetSubjectType {
    Session,
    Agent,
    User,
    Organization,
    /// Bound to a single agent trigger: the ingress that started a session.
    AgentTrigger,
    /// Bound to a single agent channel: the exposure a session arrived through.
    #[serde(alias = "agent_endpoint")]
    AgentChannel,
    /// Bound to one session schedule (`sched_` id): the turns its fires
    /// start. Created with every schedule an agent makes (2026-11-01).
    SessionSchedule,
    /// An org's daily cap on unattended turns: schedule fires and sessions an
    /// agent trigger started. Keyed by the org's public id; one per org.
    OrgUnattended,
}

impl BudgetSubjectType {
    /// Wire string used in storage and the API.
    pub fn as_wire(&self) -> &'static str {
        match self {
            BudgetSubjectType::Session => "session",
            BudgetSubjectType::Agent => "agent",
            BudgetSubjectType::User => "user",
            BudgetSubjectType::Organization => "org",
            BudgetSubjectType::AgentTrigger => "agent_trigger",
            BudgetSubjectType::AgentChannel => "agent_channel",
            BudgetSubjectType::SessionSchedule => "session_schedule",
            BudgetSubjectType::OrgUnattended => "org_unattended",
        }
    }
}

impl std::fmt::Display for BudgetSubjectType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_wire())
    }
}

impl From<&str> for BudgetSubjectType {
    fn from(s: &str) -> Self {
        match s {
            "session" => BudgetSubjectType::Session,
            "agent" => BudgetSubjectType::Agent,
            "user" => BudgetSubjectType::User,
            "org" | "organization" => BudgetSubjectType::Organization,
            "agent_trigger" => BudgetSubjectType::AgentTrigger,
            "agent_channel" | "agent_endpoint" => BudgetSubjectType::AgentChannel,
            "session_schedule" => BudgetSubjectType::SessionSchedule,
            "org_unattended" => BudgetSubjectType::OrgUnattended,
            // Unknown wire strings, including the retired "app" and
            // "app_channel", fall back to the narrowest subject rather than the
            // widest. Migrations 151 and 153 left no such rows, so this is
            // unreachable for stored data, and mislabelling one as a session
            // budget would still bind it more tightly than mislabelling it as
            // an org budget.
            _ => BudgetSubjectType::Session,
        }
    }
}

/// Budget period configuration for recurring budgets.
///
/// Periods drive automatic balance reset:
/// - `Duration` is a fixed-length sliding window (e.g. last 5 hours, last 30 days)
///   measured from `Budget::period_started_at`. When the window elapses the
///   balance is reset to `limit` and the window restarts.
/// - `Calendar` aligns to a calendar boundary (`hour | day | week | month | year`)
///   in UTC. The balance resets when the next boundary is crossed.
/// - `Rolling` is preserved for backwards compatibility and parses common
///   shorthand (`24h`, `5h`, `7d`, `30d`) into a `Duration`-equivalent reset
///   policy.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(ToSchema))]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum BudgetPeriod {
    /// Sliding window of a configurable number of seconds.
    Duration { seconds: u64 },
    /// Rolling window described as a humanized string ("5h", "24h", "30d").
    Rolling { window: String },
    /// Calendar-aligned (`hour`, `day`, `week`, `month`, `year`).
    Calendar { unit: String },
}

impl BudgetPeriod {
    /// Length of the period in seconds, if it can be expressed as a fixed
    /// duration. Calendar periods return `None` (handled separately).
    pub fn duration_seconds(&self) -> Option<u64> {
        match self {
            BudgetPeriod::Duration { seconds } => Some(*seconds),
            BudgetPeriod::Rolling { window } => parse_rolling_window(window),
            BudgetPeriod::Calendar { .. } => None,
        }
    }
}

/// Parse a rolling window shorthand like "5h", "30m", "7d" into seconds.
fn parse_rolling_window(window: &str) -> Option<u64> {
    let trimmed = window.trim();
    if trimmed.is_empty() {
        return None;
    }
    let (digits, suffix) = trimmed.split_at(
        trimmed
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(trimmed.len()),
    );
    let value: u64 = digits.parse().ok()?;
    let multiplier: u64 = match suffix.trim().to_ascii_lowercase().as_str() {
        "" | "s" | "sec" | "secs" | "second" | "seconds" => 1,
        "m" | "min" | "mins" | "minute" | "minutes" => 60,
        "h" | "hr" | "hrs" | "hour" | "hours" => 3_600,
        "d" | "day" | "days" => 86_400,
        "w" | "wk" | "wks" | "week" | "weeks" => 604_800,
        _ => return None,
    };
    value.checked_mul(multiplier)
}

// ============================================================================
// Usage policy (what a budget row enforces)
// ============================================================================

/// What a usage policy does when its spend crosses a step.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[cfg_attr(feature = "openapi", derive(ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum PolicyStepAction {
    /// Tell org owners and admins, once per window. The turn keeps going.
    Notify,
    /// Stop before the next model call until the person using the agent
    /// approves going further in this session. Unattended work has no one
    /// to ask and stops.
    Ask,
    /// Stop before the next model call.
    Stop,
}

/// One step of a usage policy, at a percent of the limit.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "openapi", derive(ToSchema))]
pub struct PolicyStep {
    /// Percent of the limit at which the step applies (1 to 100).
    pub at_percent: f64,
    /// What happens when usage reaches the step.
    pub action: PolicyStepAction,
}

/// Which usage a policy counts. Absent counts everything.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[cfg_attr(feature = "openapi", derive(ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum PolicySource {
    #[default]
    All,
    /// Only models the host manages and bills (built-in models).
    Managed,
    /// Only the org's own provider keys.
    OwnKeys,
}

/// What a rate rule does when spend over its window crosses its threshold.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, Default)]
#[cfg_attr(feature = "openapi", derive(ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum RateAction {
    /// Add a note to the agent's next model call saying how fast it is
    /// spending, at most once per window and session. The turn keeps going.
    #[default]
    Steer,
    /// Stop before the next model call until the person using the agent
    /// approves going further in this window.
    Ask,
    /// Stop before the next model call until spend over the window falls
    /// back under the threshold.
    Stop,
}

/// A spend-rate rule: spend over the last `window_minutes` compared with a
/// threshold, in the policy's currency or as a percent of its limit.
///
/// Decision (2026-12-23): rate rules default to `steer`, which only tells
/// the agent. Automatic stops of "stuck" turns misfired before, and an
/// outage on Dec 22 burned $2.87 in 38 minutes of retries: the agent was
/// never told how fast it spent. Ask and stop stay available for owners who
/// want them.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "openapi", derive(ToSchema))]
pub struct RateRule {
    /// Length of the sliding window, in minutes (1 to 1440).
    #[cfg_attr(feature = "openapi", schema(example = 60))]
    pub window_minutes: u32,
    /// Threshold in the policy's currency. Exactly one of `at_amount` and
    /// `at_percent` is set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(example = 1.5))]
    pub at_amount: Option<f64>,
    /// Threshold as a percent of the policy's limit (above 0, at most 100).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(example = 25.0))]
    pub at_percent: Option<f64>,
    /// What happens when the threshold is reached. Default `steer`.
    #[serde(default)]
    pub action: RateAction,
}

impl RateRule {
    /// The threshold in the policy's currency.
    pub fn threshold(&self, limit: f64) -> f64 {
        match (self.at_amount, self.at_percent) {
            (Some(amount), _) => amount,
            (None, Some(percent)) => limit * percent / 100.0,
            (None, None) => f64::INFINITY,
        }
    }

    /// Start of the window bucket that `now` falls in: a steer note is given
    /// once per bucket, and an approval of an ask lasts for one.
    pub fn bucket_start(
        &self,
        now: chrono::DateTime<chrono::Utc>,
    ) -> chrono::DateTime<chrono::Utc> {
        let width = i64::from(self.window_minutes.max(1)) * 60;
        let secs = now.timestamp();
        chrono::DateTime::from_timestamp(secs - secs.rem_euclid(width), 0).unwrap_or(now)
    }

    fn validate(&self) -> Result<(), String> {
        if !(1..=1440).contains(&self.window_minutes) {
            return Err("A rate rule's window_minutes must be 1 to 1440".into());
        }
        match (self.at_amount, self.at_percent) {
            (Some(amount), None) if amount > 0.0 && amount.is_finite() => Ok(()),
            (None, Some(percent)) if percent > 0.0 && percent <= 100.0 => Ok(()),
            (Some(_), Some(_)) | (None, None) => {
                Err("A rate rule sets exactly one of at_amount and at_percent".into())
            }
            _ => Err("A rate rule's threshold must be above 0 (at_percent at most 100)".into()),
        }
    }
}

/// Name, steps and filter of a usage policy, stored on `budgets.policy`.
///
/// Decision: steps are data on the existing budget row rather than a new
/// table, so the hierarchy lookup, period rollover and gate keep working
/// unchanged. Empty steps mean the legacy shape (see [`UsagePolicy::effective_steps`]).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[cfg_attr(feature = "openapi", derive(ToSchema))]
pub struct UsagePolicy {
    /// Display name of the policy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Steps by percent of the limit. Empty: notify at 80%, ask at the soft
    /// limit, stop at the limit.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<PolicyStep>,
    /// Which usage the policy counts.
    #[serde(default, skip_serializing_if = "is_all_sources")]
    pub source: PolicySource,
    /// Spend-rate rules over short windows, on top of the steps.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rate_rules: Vec<RateRule>,
}

fn is_all_sources(source: &PolicySource) -> bool {
    *source == PolicySource::All
}

impl UsagePolicy {
    /// Steps in force, sorted by threshold. A policy without explicit steps
    /// keeps the behavior budgets always had: notify when 20% remains, ask
    /// at the soft limit when one is set, stop at the limit.
    pub fn effective_steps(&self, limit: f64, soft_limit: Option<f64>) -> Vec<PolicyStep> {
        let mut steps = if self.steps.is_empty() {
            let mut legacy = vec![PolicyStep {
                at_percent: 80.0,
                action: PolicyStepAction::Notify,
            }];
            if let Some(soft) = soft_limit.filter(|_| limit > 0.0) {
                legacy.push(PolicyStep {
                    at_percent: (soft / limit * 100.0).clamp(0.0, 100.0),
                    action: PolicyStepAction::Ask,
                });
            }
            legacy.push(PolicyStep {
                at_percent: 100.0,
                action: PolicyStepAction::Stop,
            });
            legacy
        } else {
            self.steps.clone()
        };
        steps.sort_by(|a, b| {
            a.at_percent
                .partial_cmp(&b.at_percent)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        steps
    }

    /// Reject steps a person could not have meant.
    pub fn validate(&self) -> Result<(), String> {
        if let Some(name) = &self.name
            && name.chars().count() > 120
        {
            return Err("Policy name must be at most 120 characters".into());
        }
        if self.steps.len() > 8 {
            return Err("A usage policy has at most 8 steps".into());
        }
        for step in &self.steps {
            if !(step.at_percent > 0.0 && step.at_percent <= 100.0) {
                return Err("Each step's at_percent must be above 0 and at most 100".into());
            }
        }
        if self.rate_rules.len() > 4 {
            return Err("A usage policy has at most 4 rate rules".into());
        }
        self.rate_rules.iter().try_for_each(RateRule::validate)
    }

    /// The most restrictive step reached at `spent` of `limit`.
    pub fn reached(&self, limit: f64, soft_limit: Option<f64>, spent: f64) -> Option<PolicyStep> {
        if limit <= 0.0 {
            return Some(PolicyStep {
                at_percent: 100.0,
                action: PolicyStepAction::Stop,
            });
        }
        self.effective_steps(limit, soft_limit)
            .into_iter()
            .filter(|step| spent >= limit * step.at_percent / 100.0)
            .max_by(|a, b| a.action.cmp(&b.action))
    }
}

// ============================================================================
// Budget Rule Actions
// ============================================================================

/// Action returned by a budget rule after evaluation.
#[derive(Debug, Clone, PartialEq)]
pub enum BudgetAction {
    /// No action needed, continue execution.
    Continue,
    /// Emit a warning event but keep running.
    Warn { message: String },
    /// Pause the session — requires user input to resume.
    Pause { message: String },
    /// Hard stop — terminate the current turn.
    Stop { message: String },
}

// ============================================================================
// Budget check result (used by worker to decide what to do)
// ============================================================================

/// Result of checking all budgets for a session.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(ToSchema))]
pub struct BudgetCheckResult {
    /// Most restrictive action across all budgets.
    pub action: String, // "continue", "warn", "pause", "stop"
    /// Human-readable message (set when action != "continue").
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// Budget that triggered the action.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(value_type = Option<String>))]
    pub budget_id: Option<BudgetId>,
    /// Remaining balance on the most restrictive budget.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub balance: Option<f64>,
    /// Currency of the most restrictive budget.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub currency: Option<String>,
    /// Stable error code for user-facing budget failures.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
    /// Structured interpolation fields for localized error rendering.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(value_type = Option<Object>))]
    pub error_fields: Option<UserFacingErrorFields>,
    /// A note for the agent's next model call from a `steer` rate rule.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steer: Option<String>,
}

impl BudgetCheckResult {
    pub fn ok() -> Self {
        Self {
            action: "continue".into(),
            message: None,
            budget_id: None,
            balance: None,
            currency: None,
            error_code: None,
            error_fields: None,
            steer: None,
        }
    }

    pub fn should_stop(&self) -> bool {
        self.action == "stop"
    }

    pub fn should_pause(&self) -> bool {
        self.action == "pause"
    }
}

// ============================================================================
// Budget tool response (returned by check_budget tool)
// ============================================================================

/// Summary of a single budget for the check_budget tool response.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BudgetSummary {
    /// Public budget id (`bdgt_...`), when the checker knows it. Budget
    /// events and the budget error fields carry it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget_id: Option<String>,
    pub currency: String,
    pub limit: f64,
    pub balance: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub soft_limit: Option<f64>,
    pub percent_remaining: f64,
    pub status: String,
}

/// Full response from the check_budget tool.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BudgetToolResponse {
    /// Overall status: "active", "warning", "paused", "exhausted", "no_budgets"
    pub status: String,
    /// Per-budget summaries
    pub budgets: Vec<BudgetSummary>,
    /// Human-readable hint for the agent
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
    /// A note for the agent's next model call: a rate rule saw it spending
    /// fast. Given once per rule window and session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steer: Option<String>,
}

#[cfg(test)]
mod rate_rule_tests {
    use super::*;

    fn rule(at_amount: Option<f64>, at_percent: Option<f64>) -> RateRule {
        RateRule {
            window_minutes: 60,
            at_amount,
            at_percent,
            action: RateAction::default(),
        }
    }

    #[test]
    fn rate_rules_default_to_steer_and_parse_from_policy_json() {
        let policy: UsagePolicy = serde_json::from_value(serde_json::json!({
            "rate_rules": [{ "window_minutes": 60, "at_amount": 1.0 }]
        }))
        .unwrap();
        assert_eq!(policy.rate_rules[0].action, RateAction::Steer);
        assert!(policy.validate().is_ok());
        // Policies saved before rate rules still read, and write back the same.
        let old: UsagePolicy = serde_json::from_value(serde_json::json!({ "name": "x" })).unwrap();
        assert!(old.rate_rules.is_empty());
        assert_eq!(
            serde_json::to_value(&old).unwrap(),
            serde_json::json!({ "name": "x" })
        );
    }

    #[test]
    fn a_rate_rule_needs_one_threshold_and_a_sane_window() {
        let check = |rule: RateRule| {
            UsagePolicy {
                rate_rules: vec![rule],
                ..Default::default()
            }
            .validate()
        };
        assert!(check(rule(Some(1.0), None)).is_ok());
        assert!(check(rule(None, Some(20.0))).is_ok());
        assert!(check(rule(None, None)).is_err());
        assert!(check(rule(Some(1.0), Some(20.0))).is_err());
        assert!(check(rule(Some(0.0), None)).is_err());
        assert!(check(rule(None, Some(150.0))).is_err());
        let mut long = rule(Some(1.0), None);
        long.window_minutes = 1441;
        assert!(check(long).is_err());
        let five = UsagePolicy {
            rate_rules: vec![rule(Some(1.0), None); 5],
            ..Default::default()
        };
        assert!(five.validate().is_err());
    }

    #[test]
    fn thresholds_and_buckets() {
        assert_eq!(rule(Some(1.5), None).threshold(5.0), 1.5);
        assert_eq!(rule(None, Some(20.0)).threshold(5.0), 1.0);
        let at = chrono::DateTime::parse_from_rfc3339("2026-12-23T00:37:12Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        assert_eq!(
            rule(Some(1.0), None).bucket_start(at).to_rfc3339(),
            "2026-12-23T00:00:00+00:00"
        );
    }
}
