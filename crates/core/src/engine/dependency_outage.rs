// Dependency outage breaker: what the engine does when a service tools need
// (GitHub, Slack, the credential service) is unreachable from Everruns.
//
// Decisions (user, 2026-12-23, after the Dec 22 egress outage cost $2.87 in
// 38 minutes: four sessions, 199 failed calls, each rediscovering the same
// outage and working around it):
// - Count only platform outages. A failure counts when its error carries
//   `everruns_contracts::dependency_outage::OUTAGE_MARKER`, which only
//   transport failures and failed credential lookups produce. A slow site in
//   `web_fetch` or a policy-blocked URL never trips a breaker.
// - One breaker per organization and dependency, keyed by the tool's
//   capability (`github`, an MCP server's capability, ...) or, without one,
//   the tool name. Every session of the org shares it, so one session's
//   failures spare the others the rediscovery.
// - Open after `OPEN_AFTER` failures within `WINDOW`. While open, the
//   dependency's tools answer at once, without running, with one stable
//   message: platform outage, do not retry or work around, end the turn.
// - Half-open: once the cooldown passes, one call goes through as a probe.
//   Success closes the breaker; failure reopens it with the cooldown doubled,
//   up to `MAX_COOLDOWN`. A probe that never reports is replaced after
//   `PROBE_TIMEOUT`.
// - Wake once it is back, without polling the model. A session whose call was
//   refused by an open breaker gets a one-shot session schedule (the durable
//   timer the credit wait uses). A check turn reads the breaker before any
//   model call: still open, it queues the next check and ends quietly; probe
//   due or closed, the model continues the parked work. Checks thin out (5,
//   15, 35, 75 minutes, then hourly) and stop after `WAIT_WINDOW_SECS`.
// - In memory, per process. A restart forgets the breaker: the next check
//   continues the work and the first failures open it again. Nothing here may
//   stop a turn by itself; the model decides to end it (user: automatic turn
//   stops misfired before).

use everruns_contracts::error_causes::WithCauses as _;
use std::collections::{HashMap, VecDeque};
use std::sync::{LazyLock, Mutex};

use chrono::{DateTime, Duration, SecondsFormat, SubsecRound, Utc};

use crate::engine::message::{RuntimeMessage, RuntimeMessageRole};
use crate::engine::session_services::SessionScheduleStore;
use crate::engine::typed_id::{MessageId, ScheduleId, SessionId};
use everruns_contracts::dependency_outage::is_outage_error;
use everruns_contracts::message_origin::MessageOriginKind;
use everruns_contracts::runtime::session_schedule::SessionSchedule;

/// Outage failures within [`WINDOW`] that open a breaker.
pub const OPEN_AFTER: usize = 3;
/// Window the opening failures must fall in.
pub const WINDOW: Duration = Duration::minutes(2);
/// First wait before a probe.
pub const FIRST_COOLDOWN: Duration = Duration::minutes(1);
/// Longest wait between probes.
pub const MAX_COOLDOWN: Duration = Duration::minutes(15);
/// A probe that has not reported by then is presumed lost.
pub const PROBE_TIMEOUT: Duration = Duration::minutes(2);

/// Marker of a call an open breaker refused (not a new failure).
pub const REFUSED_MARKER: &str = "(platform outage, parked)";

#[derive(Debug, Clone)]
struct Open {
    since: DateTime<Utc>,
    failed_calls: u32,
    retry_at: DateTime<Utc>,
    cooldown: Duration,
    probe_started: Option<DateTime<Utc>>,
}

#[derive(Debug, Default)]
struct State {
    failures: VecDeque<DateTime<Utc>>,
    open: Option<Open>,
}

/// What an open breaker reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Outage {
    pub since: DateTime<Utc>,
    pub failed_calls: u32,
    pub retry_at: DateTime<Utc>,
}

/// Whether a call to a dependency may run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gate {
    /// Closed: run it.
    Allow,
    /// Open, and this call is the probe: run it.
    Probe,
    /// Open: answer without running.
    Refuse(Outage),
}

/// Breakers by (organization, dependency).
#[derive(Debug, Default)]
pub struct Breakers {
    states: Mutex<HashMap<(String, String), State>>,
}

/// The process's breakers.
pub fn breakers() -> &'static Breakers {
    static BREAKERS: LazyLock<Breakers> = LazyLock::new(Breakers::default);
    &BREAKERS
}

impl Breakers {
    fn with<T>(&self, org: &str, key: &str, f: impl FnOnce(&mut State) -> T) -> T {
        let mut states = self.states.lock().unwrap_or_else(|e| e.into_inner());
        let state = states
            .entry((org.to_string(), key.to_string()))
            .or_default();
        let out = f(state);
        if state.open.is_none() && state.failures.is_empty() {
            states.remove(&(org.to_string(), key.to_string()));
        }
        out
    }

    /// May a call to `key` run now? Hands out at most one probe at a time.
    pub fn gate(&self, org: &str, key: &str, now: DateTime<Utc>) -> Gate {
        self.with(org, key, |state| {
            let Some(open) = state.open.as_mut() else {
                return Gate::Allow;
            };
            let probe_free = open
                .probe_started
                .is_none_or(|started| now >= started + PROBE_TIMEOUT);
            if now >= open.retry_at && probe_free {
                open.probe_started = Some(now);
                return Gate::Probe;
            }
            Gate::Refuse(outage(open))
        })
    }

    /// The open outage of `key`, if any, without handing out a probe.
    pub fn outage(&self, org: &str, key: &str) -> Option<Outage> {
        self.with(org, key, |state| state.open.as_ref().map(outage))
    }

    /// A call to `key` failed with a platform outage.
    pub fn failure(&self, org: &str, key: &str, now: DateTime<Utc>) {
        self.with(org, key, |state| {
            if let Some(open) = state.open.as_mut() {
                open.failed_calls = open.failed_calls.saturating_add(1);
                if open.probe_started.take().is_some() {
                    open.cooldown = (open.cooldown * 2).min(MAX_COOLDOWN);
                    open.retry_at = now + open.cooldown;
                }
                return;
            }
            state.failures.push_back(now);
            while state.failures.front().is_some_and(|at| *at < now - WINDOW) {
                state.failures.pop_front();
            }
            if state.failures.len() >= OPEN_AFTER {
                let since = state.failures.front().copied().unwrap_or(now);
                state.open = Some(Open {
                    since,
                    failed_calls: state.failures.len() as u32,
                    retry_at: now + FIRST_COOLDOWN,
                    cooldown: FIRST_COOLDOWN,
                    probe_started: None,
                });
                state.failures.clear();
                tracing::warn!(org, dependency = key, "dependency outage: breaker opened");
            }
        });
    }

    /// A call to `key` reached it: the outage, if any, is over.
    pub fn success(&self, org: &str, key: &str) {
        self.with(org, key, |state| {
            if state.open.take().is_some() {
                tracing::info!(org, dependency = key, "dependency outage: breaker closed");
            }
            state.failures.clear();
        });
    }
}

fn outage(open: &Open) -> Outage {
    Outage {
        since: open.since,
        failed_calls: open.failed_calls,
        retry_at: open.retry_at,
    }
}

/// Breaker key of a tool: its capability, else its name.
pub fn dependency_key(capability_id: Option<&str>, tool_name: &str) -> String {
    capability_id.unwrap_or(tool_name).to_string()
}

/// Whether a tool error is a platform outage the breaker counts. A refusal of
/// an open breaker is not a new failure.
pub fn counts_as_failure(error: &str) -> bool {
    is_outage_error(error) && !error.contains(REFUSED_MARKER)
}

/// The answer of a call an open breaker refused. `wakes`: a check is
/// scheduled that continues the session once the dependency is back.
pub fn refusal_message(label: &str, outage: Outage, wakes: bool) -> String {
    let since = outage.since.format("%H:%M UTC");
    let then = if wakes {
        format!(
            "Note what is blocked and end your turn. Do not report it again: \
             Everruns checks {label} and continues this session when it is back."
        )
    } else {
        "Note what is blocked and end your turn; continue when it is back.".to_string()
    };
    format!(
        "This tool did not run: {label} has been unreachable from Everruns since {since} \
         {REFUSED_MARKER}; {} calls failed in this organization. This is a problem on \
         Everruns' side, not this agent's setup. Retrying or working around it will not \
         help. {then}",
        outage.failed_calls
    )
}

// ---------------------------------------------------------------------------
// Wake checks
// ---------------------------------------------------------------------------

/// Minutes, counted from the wait's start, of the first checks.
const EARLY_CHECK_MINUTES: [i64; 4] = [5, 15, 35, 75];
/// Hourly checks after the early ones.
const HOURLY_CHECKS: i64 = 12;
/// How long a session waits for a dependency before it stands down.
pub const WAIT_WINDOW_SECS: i64 = (75 + HOURLY_CHECKS * 60) * 60;

/// Prompt of a wake check; the dependency key and the deadline follow it.
pub const OUTAGE_WAIT_PROMPT: &str =
    "Continue the parked work (automatic check: a service was unreachable from Everruns).";
const SERVICE: &str = " Service: ";
const UNTIL: &str = ". Waiting until ";

fn next_check_at(deadline: DateTime<Utc>, now: DateTime<Utc>) -> DateTime<Utc> {
    let started = deadline - Duration::seconds(WAIT_WINDOW_SECS);
    let hourly = (1..=HOURLY_CHECKS).map(|hour| 75 + hour * 60);
    EARLY_CHECK_MINUTES
        .into_iter()
        .chain(hourly)
        .map(|minutes| started + Duration::minutes(minutes))
        .find(|at| *at > now + Duration::seconds(30))
        .unwrap_or(deadline + Duration::seconds(1))
}

/// The prompt of a check for `key` in a wait that ends at `deadline`.
pub fn check_prompt(key: &str, deadline: DateTime<Utc>) -> String {
    format!(
        "{OUTAGE_WAIT_PROMPT}{SERVICE}{key}{UNTIL}{}.",
        deadline.to_rfc3339_opts(SecondsFormat::Secs, true)
    )
}

fn parse_check(text: &str) -> Option<(String, DateTime<Utc>)> {
    let rest = text
        .strip_prefix(OUTAGE_WAIT_PROMPT)?
        .strip_prefix(SERVICE)?;
    let (key, rest) = rest.split_once(UNTIL)?;
    let deadline = DateTime::parse_from_rfc3339(rest.strip_suffix('.')?).ok()?;
    (!key.is_empty()).then(|| (key.to_string(), deadline.with_timezone(&Utc)))
}

/// A turn started by a wake check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutageCheck {
    pub key: String,
    pub deadline: DateTime<Utc>,
    pub schedule_id: Option<ScheduleId>,
}

/// The wake check this turn runs, when its input is one the model has not
/// answered yet (same rule as the credit check: keyed on the transcript).
pub fn outage_check(
    messages: &[RuntimeMessage],
    input_message_id: MessageId,
) -> Option<OutageCheck> {
    let position = messages
        .iter()
        .position(|message| message.id == input_message_id)?;
    let input = &messages[position];
    if messages[position + 1..]
        .iter()
        .any(|message| message.role == RuntimeMessageRole::Agent)
    {
        return None;
    }
    let origin = input.origin()?;
    if origin.kind != MessageOriginKind::Schedule {
        return None;
    }
    let schedule_id = origin.source_id.as_deref().and_then(|id| id.parse().ok());
    parse_check(input.text()?.trim()).map(|(key, deadline)| OutageCheck {
        key,
        deadline,
        schedule_id,
    })
}

fn queued_check(schedule: &SessionSchedule, running: Option<ScheduleId>) -> Option<String> {
    (schedule.enabled
        && schedule.trigger_count == 0
        && schedule.cron_expression.is_none()
        && Some(schedule.id) != running)
        .then(|| parse_check(&schedule.description).map(|(key, _)| key))
        .flatten()
}

/// What scheduling a check came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wait {
    Scheduled {
        next: DateTime<Utc>,
    },
    /// A check for this dependency is already queued.
    Queued,
    /// The next check would land past the deadline.
    Expired,
    /// No schedule could be made.
    Unavailable,
}

/// Schedule the next check for `key`: continue the wait `check` belongs to,
/// or start one.
pub async fn schedule_check(
    store: &dyn SessionScheduleStore,
    session_id: SessionId,
    key: &str,
    check: Option<&OutageCheck>,
    now: DateTime<Utc>,
) -> Wait {
    let deadline = check.map_or(
        (now + Duration::seconds(WAIT_WINDOW_SECS)).trunc_subsecs(0),
        |check| check.deadline,
    );
    let schedules = match store.list_schedules(session_id).await {
        Ok(schedules) => schedules,
        Err(error) => {
            tracing::warn!(%session_id, error = %error.with_causes(), "outage wait: could not list schedules");
            return Wait::Unavailable;
        }
    };
    let running = check.and_then(|check| check.schedule_id);
    if schedules
        .iter()
        .filter_map(|s| queued_check(s, running))
        .any(|queued| queued == key)
    {
        return Wait::Queued;
    }
    let next = next_check_at(deadline, now);
    if next > deadline {
        return Wait::Expired;
    }
    match store
        .create_schedule_enforcing_limits(
            session_id,
            check_prompt(key, deadline),
            None,
            Some(next),
            "UTC".to_string(),
            Default::default(),
        )
        .await
    {
        Ok(_) => Wait::Scheduled { next },
        Err(_) => {
            tracing::warn!(%session_id, "outage wait: schedule limits refused the check");
            Wait::Unavailable
        }
    }
}

/// Cancel checks for `key` still queued, once the work continued.
pub async fn cancel_queued_checks(
    store: &dyn SessionScheduleStore,
    session_id: SessionId,
    key: &str,
    running: Option<ScheduleId>,
) {
    let Ok(schedules) = store.list_schedules(session_id).await else {
        return;
    };
    for schedule in schedules
        .iter()
        .filter(|s| queued_check(s, running).is_some_and(|queued| queued == key))
    {
        if let Err(error) = store.cancel_schedule(session_id, schedule.id).await {
            tracing::warn!(%session_id, error = %error.with_causes(), "outage wait: could not cancel a queued check");
        }
    }
}

/// What a wake check does before the model call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckDecision {
    /// The dependency may be back: call the model.
    Continue,
    /// Still out and the next check is queued: end quietly.
    KeepWaiting,
}

/// Decide a wake check: read the breaker, queue the next check or let the
/// work continue. No model call either way.
pub async fn decide_check(
    store: &dyn SessionScheduleStore,
    session_id: SessionId,
    org: &str,
    check: &OutageCheck,
    now: DateTime<Utc>,
) -> CheckDecision {
    let still_out = breakers()
        .outage(org, &check.key)
        .is_some_and(|outage| now < outage.retry_at);
    if still_out {
        match schedule_check(store, session_id, &check.key, Some(check), now).await {
            Wait::Scheduled { .. } | Wait::Queued => return CheckDecision::KeepWaiting,
            // Out of time or no schedule: let the model see where things are.
            Wait::Expired | Wait::Unavailable => {}
        }
    }
    cancel_queued_checks(store, session_id, &check.key, check.schedule_id).await;
    CheckDecision::Continue
}

#[cfg(test)]
#[path = "dependency_outage_tests.rs"]
mod tests;
