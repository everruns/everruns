use super::*;
use crate::engine::typed_id::{PrincipalId, ScheduleId, SessionId};
use async_trait::async_trait;
use everruns_contracts::dependency_outage::unreachable_message;
use std::sync::Mutex as StdMutex;

fn at(minute: i64, second: i64) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339("2026-12-23T00:00:00Z")
        .unwrap()
        .with_timezone(&Utc)
        + Duration::minutes(minute)
        + Duration::seconds(second)
}

fn org(name: &str) -> String {
    // The global breakers are shared by parallel tests: one org per test.
    format!("{name}-{}", uuid::Uuid::now_v7())
}

#[test]
fn three_outage_failures_within_two_minutes_open_the_breaker() {
    let breakers = Breakers::default();
    breakers.failure("o", "github", at(0, 0));
    breakers.failure("o", "github", at(0, 30));
    assert_eq!(breakers.gate("o", "github", at(0, 40)), Gate::Allow);
    breakers.failure("o", "github", at(1, 0));
    let Gate::Refuse(outage) = breakers.gate("o", "github", at(1, 5)) else {
        panic!("breaker should be open");
    };
    assert_eq!(outage.since, at(0, 0));
    assert_eq!(outage.failed_calls, 3);
    assert_eq!(outage.retry_at, at(2, 0));
}

#[test]
fn failures_spread_out_never_open_it() {
    let breakers = Breakers::default();
    for minute in [0, 3, 6, 9] {
        breakers.failure("o", "github", at(minute, 0));
    }
    assert_eq!(breakers.gate("o", "github", at(9, 1)), Gate::Allow);
}

#[test]
fn one_probe_at_a_time_then_close_on_success() {
    let breakers = Breakers::default();
    for second in [0, 10, 20] {
        breakers.failure("o", "github", at(0, second));
    }
    // Cooldown not over: refused.
    assert!(matches!(
        breakers.gate("o", "github", at(0, 50)),
        Gate::Refuse(_)
    ));
    // Cooldown over: exactly one probe.
    assert_eq!(breakers.gate("o", "github", at(1, 30)), Gate::Probe);
    assert!(matches!(
        breakers.gate("o", "github", at(1, 31)),
        Gate::Refuse(_)
    ));
    breakers.success("o", "github");
    assert_eq!(breakers.gate("o", "github", at(1, 32)), Gate::Allow);
    assert_eq!(breakers.outage("o", "github"), None);
}

#[test]
fn a_failed_probe_doubles_the_cooldown_up_to_the_cap() {
    let breakers = Breakers::default();
    for second in [0, 10, 20] {
        breakers.failure("o", "github", at(0, second));
    }
    let mut now = at(1, 20);
    let mut cooldowns = Vec::new();
    for _ in 0..6 {
        assert_eq!(breakers.gate("o", "github", now), Gate::Probe);
        breakers.failure("o", "github", now);
        let outage = breakers.outage("o", "github").unwrap();
        cooldowns.push((outage.retry_at - now).num_minutes());
        now = outage.retry_at;
    }
    assert_eq!(cooldowns, vec![2, 4, 8, 15, 15, 15]);
}

#[test]
fn a_lost_probe_is_replaced() {
    let breakers = Breakers::default();
    for second in [0, 10, 20] {
        breakers.failure("o", "github", at(0, second));
    }
    assert_eq!(breakers.gate("o", "github", at(1, 30)), Gate::Probe);
    // The probe never reports (its executor died).
    assert!(matches!(
        breakers.gate("o", "github", at(3, 0)),
        Gate::Refuse(_)
    ));
    assert_eq!(breakers.gate("o", "github", at(3, 31)), Gate::Probe);
}

#[test]
fn breakers_are_per_org_and_per_dependency() {
    let breakers = Breakers::default();
    for second in [0, 10, 20] {
        breakers.failure("o", "github", at(0, second));
    }
    assert_eq!(breakers.gate("o", "slack", at(0, 30)), Gate::Allow);
    assert_eq!(breakers.gate("other", "github", at(0, 30)), Gate::Allow);
}

#[test]
fn only_platform_outages_count() {
    assert!(counts_as_failure(&unreachable_message("GitHub")));
    assert!(counts_as_failure(
        "Tool execution error: Message store error: the credential service could not be \
         reached for this lookup (platform outage)"
    ));
    // Errors of the Dec 22 incident that are not outages.
    assert!(!counts_as_failure(
        "Request timed out waiting for the server"
    ));
    assert!(!counts_as_failure("URL is blocked by policy"));
    assert!(!counts_as_failure(
        "You already sent this assignment 20 messages. Stop relaying and ask the person how to proceed."
    ));
    // A refusal is the breaker's own answer, not a new failure.
    let outage = Outage {
        since: at(0, 0),
        failed_calls: 3,
        retry_at: at(1, 0),
    };
    let refusal = refusal_message("GitHub", outage, true);
    assert!(!counts_as_failure(&refusal));
    assert!(refusal.contains("since 00:00 UTC"), "{refusal}");
    assert!(
        refusal.contains("continues this session when it is back"),
        "{refusal}"
    );
    assert!(!refusal_message("GitHub", outage, false).contains("continues this session"));
}

#[test]
fn check_prompts_carry_the_dependency_and_the_deadline() {
    let deadline = at(780, 0);
    let prompt = check_prompt("mcp:4a90e421", deadline);
    assert_eq!(
        parse_check(&prompt),
        Some(("mcp:4a90e421".to_string(), deadline))
    );
    assert_eq!(parse_check(OUTAGE_WAIT_PROMPT), None);
    assert_eq!(parse_check("Daily report"), None);
}

#[test]
fn checks_thin_out_then_run_hourly_until_the_deadline() {
    let started = at(0, 0);
    let deadline = started + Duration::seconds(WAIT_WINDOW_SECS);
    let mut now = started;
    let mut gaps = Vec::new();
    while now < deadline {
        let next = next_check_at(deadline, now);
        gaps.push((next - now).num_minutes());
        now = next;
    }
    let mut expected = vec![5, 10, 20, 40];
    expected.extend([60; 12]);
    assert_eq!(gaps, expected);
}

#[derive(Default)]
struct Store {
    schedules: StdMutex<Vec<SessionSchedule>>,
}

fn schedule(
    session_id: SessionId,
    description: String,
    at: Option<DateTime<Utc>>,
) -> SessionSchedule {
    SessionSchedule {
        id: ScheduleId::new(),
        session_id,
        owner_principal_id: PrincipalId::new(),
        resolved_owner_user_id: None,
        owner: None,
        effective_owner: None,
        description,
        cron_expression: None,
        scheduled_at: at,
        timezone: "UTC".to_string(),
        enabled: true,
        schedule_type: SessionSchedule::derive_type(&None),
        next_trigger_at: at,
        last_triggered_at: None,
        trigger_count: 0,
        created_at: Utc::now(),
        updated_at: Utc::now(),
        deleted_at: None,
        ends_at: None,
        max_runs: None,
        stop_when: None,
        stop_reason: None,
        budget: None,
        check: None,
    }
}

#[async_trait]
impl SessionScheduleStore for Store {
    async fn create_schedule(
        &self,
        session_id: SessionId,
        description: String,
        _cron_expression: Option<String>,
        scheduled_at: Option<DateTime<Utc>>,
        _timezone: String,
    ) -> everruns_contracts::error::Result<SessionSchedule> {
        let created = schedule(session_id, description, scheduled_at);
        self.schedules.lock().unwrap().push(created.clone());
        Ok(created)
    }

    async fn cancel_schedule(
        &self,
        _session_id: SessionId,
        schedule_id: ScheduleId,
    ) -> everruns_contracts::error::Result<SessionSchedule> {
        let mut schedules = self.schedules.lock().unwrap();
        let index = schedules.iter().position(|s| s.id == schedule_id).unwrap();
        Ok(schedules.remove(index))
    }

    async fn list_schedules(
        &self,
        _session_id: SessionId,
    ) -> everruns_contracts::error::Result<Vec<SessionSchedule>> {
        Ok(self.schedules.lock().unwrap().clone())
    }

    async fn count_active_schedules(
        &self,
        _session_id: SessionId,
    ) -> everruns_contracts::error::Result<u32> {
        Ok(0)
    }

    async fn count_active_org_schedules(&self) -> everruns_contracts::error::Result<u32> {
        Ok(0)
    }
}

impl Store {
    fn queued(&self) -> Vec<(String, Option<DateTime<Utc>>)> {
        self.schedules
            .lock()
            .unwrap()
            .iter()
            .map(|s| (s.description.clone(), s.scheduled_at))
            .collect()
    }
}

#[tokio::test]
async fn a_parked_session_queues_one_check_per_dependency() {
    let store = Store::default();
    let session = SessionId::new();
    let now = Utc::now();
    let first = schedule_check(&store, session, "github", None, now).await;
    assert!(matches!(first, Wait::Scheduled { .. }), "{first:?}");
    // More refused calls in the same outage do not queue more checks.
    assert_eq!(
        schedule_check(&store, session, "github", None, now).await,
        Wait::Queued
    );
    // Another dependency gets its own.
    assert!(matches!(
        schedule_check(&store, session, "slack", None, now).await,
        Wait::Scheduled { .. }
    ));
    let queued = store.queued();
    assert_eq!(queued.len(), 2);
    assert!(queued[0].0.contains("Service: github."), "{}", queued[0].0);
    assert_eq!(
        queued[0].1,
        Some(now.trunc_subsecs(0) + Duration::minutes(5))
    );
}

#[tokio::test]
async fn a_check_keeps_waiting_quietly_while_the_breaker_is_open() {
    let store = Store::default();
    let session = SessionId::new();
    let org = org("waiting");
    let now = Utc::now();
    for _ in 0..OPEN_AFTER {
        breakers().failure(&org, "github", now);
    }
    let fired = schedule(
        session,
        check_prompt("github", now + Duration::hours(13)),
        None,
    );
    let check = OutageCheck {
        key: "github".to_string(),
        deadline: now + Duration::hours(13),
        schedule_id: Some(fired.id),
    };
    store.schedules.lock().unwrap().push(fired);
    assert_eq!(
        decide_check(&store, session, &org, &check, now + Duration::seconds(10)).await,
        CheckDecision::KeepWaiting
    );
    // The next check is queued beside the one that fired.
    assert_eq!(store.queued().len(), 2);
}

#[tokio::test]
async fn a_check_continues_the_work_once_the_dependency_is_back() {
    let store = Store::default();
    let session = SessionId::new();
    let org = org("back");
    let now = Utc::now();
    for _ in 0..OPEN_AFTER {
        breakers().failure(&org, "github", now);
    }
    schedule_check(&store, session, "github", None, now).await;
    // A probe from another session reached GitHub.
    assert_eq!(
        breakers().gate(&org, "github", now + Duration::minutes(2)),
        Gate::Probe
    );
    breakers().success(&org, "github");
    let check = OutageCheck {
        key: "github".to_string(),
        deadline: now + Duration::hours(13),
        schedule_id: None,
    };
    assert_eq!(
        decide_check(&store, session, &org, &check, now + Duration::minutes(5)).await,
        CheckDecision::Continue
    );
    // Queued checks for that dependency are gone: the work resumes once.
    assert!(store.queued().is_empty());
}

#[tokio::test]
async fn a_check_after_a_restart_continues_the_work() {
    // A restarted process has no breaker: the model continues, and its first
    // failures open the breaker again.
    let store = Store::default();
    let check = OutageCheck {
        key: "github".to_string(),
        deadline: Utc::now() + Duration::hours(13),
        schedule_id: None,
    };
    assert_eq!(
        decide_check(
            &store,
            SessionId::new(),
            &org("restart"),
            &check,
            Utc::now()
        )
        .await,
        CheckDecision::Continue
    );
}
