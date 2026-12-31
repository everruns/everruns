// Sandbox idle sweep: the durable backstop for idle pause.
//
// Decision: idle pause is armed as an in-process timer when a session goes
// idle (`SessionSandboxService::schedule_idle_pause`). That timer lives in one
// server's memory, so a restart, a replica change, or a failed pause leaves the
// sandbox running with nothing to retry it, and a paid provider sandbox keeps
// running until someone notices. This cluster-once job pauses every managed
// sandbox that is still running past its idle limit while its session is not
// running a turn. It waits one sweep period past the limit so the timer, when
// it survives, still acts first.
//
// Decision: a sandbox unused for `STALE_TURN` is paused even while its session
// claims to run a turn. A turn whose worker died can leave the session
// `active` for days (yolop#858 ran its Daytona sandbox for nine). Pausing a
// live turn's sandbox is not harmless: a command that is running dies with it.
// So nothing shorter than `STALE_TURN` pauses one. For a session on a data
// plane only its shard knows about a running turn, so the sweep asks it
// (`plane.rs`).
//
// Decision: the same job deletes paused sandboxes past their template's
// `lifecycle.delete_after_seconds` (default one day), and right away when the
// idle action is `delete`. Nothing else deletes a paused sandbox until its
// session is deleted, and trigger sessions never are, so every webhook run
// left one behind. Only the provider sandbox goes: the record stays forever.
//
// Decision (2026-12-05): every sandbox in a run gets `ITEM_TIMEOUT` and is
// isolated from panics, and each pass gets `PASS_TIMEOUT`. The schedule runs
// at most one execution at a time (`max_concurrent = 1`) and the job pool
// gives a run no deadline, so one provider or shard call that never returned
// (or a panic that never completed the task) held the only execution slot:
// production recorded no idle-sweep or retention event for weeks, v2
// sandboxes ran until the provider's own idle stop, and paused ones were
// never deleted. A pause that times out is recorded as failed and retried
// after the cooldown, so it cannot take the head of the batch every run.
//
// Decision: the v1 passes skip sessions on a data plane. Their sandbox's
// state is on their shard, so the v1 path finds nothing to act on, while
// their never-mirrored activity sorted them first in every v1 batch.

use everruns_contracts::error_causes::WithCauses as _;
use std::future::Future;
use std::panic::AssertUnwindSafe;
use std::sync::Arc;
use std::time::Duration;

use futures::{FutureExt, StreamExt, stream};
use sqlx::PgPool;
use tracing::{info, warn};
use uuid::Uuid;

use crate::background::cluster_jobs::ClusterJob;
use crate::domains::sandbox_templates::record::DEFAULT_DELETE_AFTER_SECONDS;
use crate::domains::session_sandbox::SessionSandboxService;

/// Durable schedule name of the Sandbox idle sweep.
pub const SANDBOX_IDLE_SWEEP_SCHEDULE: &str = "sandbox-idle-sweep";
/// Activity type the Sandbox idle sweep schedule enqueues.
pub const SANDBOX_IDLE_SWEEP_ACTIVITY: &str = "sandbox_idle_sweep";

pub const SWEEP_PERIOD: Duration = Duration::from_secs(60);
/// How long a sandbox of an `active` session may go unused before it counts
/// as idle.
pub const STALE_TURN: Duration = Duration::from_secs(6 * 3600);
/// Most sandboxes paused per run; the next run picks up the rest.
const SWEEP_BATCH: i64 = 50;
/// Longest one sandbox's pause or delete may take before it counts as failed.
pub const ITEM_TIMEOUT: Duration = Duration::from_secs(45);
/// Longest one pass (v1 pause, v2 pause, retention) may take in a run.
const PASS_TIMEOUT: Duration = Duration::from_secs(240);
/// Sandboxes handled at once within a pass.
const CONCURRENCY: usize = 4;
/// How long a failed v1 idle pause waits before the sweep tries it again.
const FAILED_RETRY_COOLDOWN_SECS: f64 = 300.0;

/// Why a bounded step did not finish.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unfinished {
    TimedOut,
    Panicked,
}

impl std::fmt::Display for Unfinished {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TimedOut => write!(f, "timed out after {}s", ITEM_TIMEOUT.as_secs()),
            Self::Panicked => write!(f, "panicked"),
        }
    }
}

/// Run `step` for at most `limit`, turning a panic into an error, so one
/// sandbox can never hold the sweep's only execution.
pub async fn bounded<T>(limit: Duration, step: impl Future<Output = T>) -> Result<T, Unfinished> {
    match tokio::time::timeout(limit, AssertUnwindSafe(step).catch_unwind()).await {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(_)) => Err(Unfinished::Panicked),
        Err(_) => Err(Unfinished::TimedOut),
    }
}

/// The sweep as a cluster-once job. Disabled without managed Sandbox lifecycle
/// (no encryption configured), since then nothing can talk to providers.
pub fn idle_sweep_job(pool: PgPool, service: Option<Arc<SessionSandboxService>>) -> ClusterJob {
    let Some(service) = service else {
        return ClusterJob::disabled(SANDBOX_IDLE_SWEEP_SCHEDULE, SANDBOX_IDLE_SWEEP_ACTIVITY);
    };
    ClusterJob::every(
        SANDBOX_IDLE_SWEEP_SCHEDULE,
        SANDBOX_IDLE_SWEEP_ACTIVITY,
        "Pauses managed Sandboxes still running past their idle limit and deletes paused ones past their retention.",
        SWEEP_PERIOD,
        move || {
            let pool = pool.clone();
            let service = service.clone();
            Box::pin(async move { sweep(&pool, &service).await })
        },
    )
}

async fn sweep(pool: &PgPool, service: &SessionSandboxService) {
    pass("v1 idle pause", pause_overdue(pool, service)).await;
    pass(
        "data plane idle pause",
        pause_idle_on_data_planes(pool, service),
    )
    .await;
    pass("retention", delete_expired(pool, service)).await;
}

/// One pass, bounded so the next one still runs.
async fn pass(name: &'static str, run: impl Future<Output = ()>) {
    if let Err(why) = bounded(PASS_TIMEOUT, run).await {
        warn!(pass = name, %why, "Sandbox idle sweep pass did not finish");
    }
}

async fn delete_expired(pool: &PgPool, service: &SessionSandboxService) {
    let sessions = match expired_paused_sandbox_sessions(pool, SWEEP_BATCH).await {
        Ok(sessions) => sessions,
        Err(e) => {
            warn!(error = %e.with_causes(), "Sandbox retention sweep query failed");
            return;
        }
    };
    stream::iter(sessions)
        .for_each_concurrent(CONCURRENCY, |session_id| async move {
            let session_id = everruns_contracts::typed_id::SessionId::from_uuid(session_id);
            match bounded(ITEM_TIMEOUT, service.delete_expired(session_id)).await {
                Ok(Ok(true)) => {
                    info!(session_id = %session_id, "Deleted paused Sandbox past its retention")
                }
                Ok(Ok(false)) => {}
                Ok(Err(e)) => {
                    warn!(session_id = %session_id, error = %e.with_causes(), "Sandbox retention delete failed")
                }
                Err(why) => {
                    warn!(session_id = %session_id, %why, "Sandbox retention delete did not finish")
                }
            }
        })
        .await;
}

/// Sessions on a data plane: their sandbox's state is on their shard
/// (`domains/session_sandbox/plane.rs`).
async fn pause_idle_on_data_planes(pool: &PgPool, service: &SessionSandboxService) {
    use crate::domains::session_sandbox::plane;
    let idle = match plane::idle_on_data_planes(pool, SWEEP_PERIOD, SWEEP_BATCH).await {
        Ok(idle) => idle,
        Err(e) => {
            warn!(error = %e.with_causes(), "Data plane sandbox idle sweep query failed");
            return;
        }
    };
    stream::iter(idle)
        .for_each_concurrent(CONCURRENCY, |(session, org_id, activity)| async move {
            let session_id = everruns_contracts::typed_id::SessionId::from_uuid(session);
            // `pause_idle` bounds the provider and shard calls itself and
            // records a timeout as a failed attempt, so it cools down.
            match plane::pause_idle(service, org_id, session_id, activity).await {
                Ok(paused) => {
                    if paused {
                        info!(session_id = %session_id, "Paused idle Sandbox on a data plane");
                    }
                    if let Err(e) = plane::idle_handled(pool, session, activity).await {
                        warn!(session_id = %session_id, error = %e.with_causes(), "Sandbox idle mark failed");
                    }
                }
                Err(e) => {
                    warn!(session_id = %session_id, error = %e.with_causes(), "Data plane Sandbox idle pause failed")
                }
            }
        })
        .await;
}

async fn pause_overdue(pool: &PgPool, service: &SessionSandboxService) {
    let sessions = match overdue_idle_sandbox_sessions(pool, SWEEP_PERIOD, SWEEP_BATCH).await {
        Ok(sessions) => sessions,
        Err(e) => {
            warn!(error = %e.with_causes(), "Sandbox idle sweep query failed");
            return;
        }
    };
    stream::iter(sessions)
        .for_each_concurrent(CONCURRENCY, |session_id| async move {
            let session_id = everruns_contracts::typed_id::SessionId::from_uuid(session_id);
            match bounded(ITEM_TIMEOUT, service.pause_if_idle_pause_enabled(session_id)).await {
                Ok(Ok(true)) => {
                    info!(session_id = %session_id, "Paused idle Sandbox missed by its timer")
                }
                Ok(Ok(false)) => {}
                Ok(Err(e)) => {
                    warn!(session_id = %session_id, error = %e.with_causes(), "Sandbox idle sweep pause failed")
                }
                Err(why) => {
                    warn!(session_id = %session_id, %why, "Sandbox idle sweep pause did not finish");
                    service
                        .record(
                        session_id,
                        crate::domains::sandboxes::events::event(
                            crate::domains::sandboxes::events::actor::IDLE_SWEEP,
                            crate::domains::sandboxes::events::outcome::FAILED,
                            crate::domains::sandboxes::events::reason::PROVIDER_ERROR,
                            format!("Idle pause {why}. The sweep will retry after the cooldown."),
                        ),
                    )
                    .await;
                }
            }
        })
        .await;
}

/// Sessions whose managed sandbox is running, has had no activity for longer
/// than its idle limit plus `grace`, and whose session is not running a turn
/// (or has not used the sandbox for `STALE_TURN`).
/// Sandboxes whose lifecycle says `keep_running` are left alone, as are
/// sessions on a data plane (`plane::idle_on_data_planes` covers them) and a
/// sandbox whose last sweep pause failed within the cooldown.
pub async fn overdue_idle_sandbox_sessions(
    pool: &PgPool,
    grace: Duration,
    limit: i64,
) -> Result<Vec<Uuid>, sqlx::Error> {
    sqlx::query_scalar(
        r#"
        SELECT s.session_id
        FROM sandboxes s
        JOIN sessions sess ON sess.id = s.session_id
        WHERE s.deleted_at IS NULL
          AND NOT EXISTS (
              SELECT 1 FROM dp_session_summaries dp
              WHERE dp.session_id = 'session_' || replace(s.session_id::text, '-', ''))
          AND NOT EXISTS (
              SELECT 1 FROM sandbox_events e
              WHERE e.sandbox_id = s.id AND e.generation = s.generation
                AND e.actor = 'idle_sweep' AND e.action = 'pause' AND e.outcome = 'failed'
                AND e.at > now() - make_interval(secs => $4))
          AND s.observed_state = 'ready'
          AND s.desired_state = 'ready'
          AND COALESCE(s.profile_snapshot->'target'->>'kind', '') NOT IN ('vfs', 'host')
          AND COALESCE(s.profile_snapshot->'lifecycle'->>'idle_action', '') <> 'keep_running'
          AND (sess.status IN ('idle', 'started', 'paused')
               OR (sess.status = 'active'
                   AND COALESCE(s.last_activity_at, s.updated_at)
                       < now() - make_interval(secs => $3)))
          AND COALESCE(s.last_activity_at, s.updated_at)
              < now() - make_interval(secs => COALESCE(
                    (s.profile_snapshot->'lifecycle'->>'idle_after_seconds')::double precision,
                    180) + $1)
        ORDER BY s.last_activity_at NULLS FIRST
        LIMIT $2
        "#,
    )
    .bind(grace.as_secs_f64())
    .bind(limit)
    .bind(STALE_TURN.as_secs_f64())
    .bind(FAILED_RETRY_COOLDOWN_SECS)
    .fetch_all(pool)
    .await
}

/// Sessions whose managed sandbox is paused and has had no activity for
/// longer than its lifecycle's `delete_after_seconds`, or at once when its
/// idle action is `delete`. A snapshot without the field gets the default; an
/// explicit `null` keeps the sandbox.
pub async fn expired_paused_sandbox_sessions(
    pool: &PgPool,
    limit: i64,
) -> Result<Vec<Uuid>, sqlx::Error> {
    sqlx::query_scalar(
        r#"
        SELECT s.session_id
        FROM sandboxes s
        JOIN sessions sess ON sess.id = s.session_id
        WHERE s.deleted_at IS NULL
          -- A data plane session's sandbox state is on its shard.
          AND NOT EXISTS (
              SELECT 1 FROM dp_session_summaries dp
              WHERE dp.session_id = 'session_' || replace(s.session_id::text, '-', ''))
          AND s.observed_state = 'paused'
          -- Only profiled Sandboxes: deleting their state keeps the row as
          -- `deleted` with its instances retired, so fleet history and stats
          -- survive. An unprofiled row would be removed outright.
          AND s.profile_snapshot IS NOT NULL
          AND s.profile_snapshot->'target'->>'kind' NOT IN ('vfs', 'host')
          AND sess.status <> 'active'
          AND (s.profile_snapshot->'lifecycle'->>'idle_action' = 'delete'
               OR (COALESCE(jsonb_typeof(s.profile_snapshot->'lifecycle'->'delete_after_seconds'), '')
                       <> 'null'
                   AND COALESCE(s.last_activity_at, s.updated_at)
                       < now() - make_interval(secs => COALESCE(
                             (s.profile_snapshot->'lifecycle'->>'delete_after_seconds')::double precision,
                             $1))))
        ORDER BY s.last_activity_at NULLS FIRST
        LIMIT $2
        "#,
    )
    .bind(DEFAULT_DELETE_AFTER_SECONDS as f64)
    .bind(limit)
    .fetch_all(pool)
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn bounded_returns_a_finished_step() {
        assert_eq!(bounded(Duration::from_secs(1), async { 7 }).await, Ok(7));
    }

    /// A step that never returns no longer holds the sweep's execution.
    #[tokio::test(start_paused = true)]
    async fn bounded_gives_up_on_a_step_that_never_returns() {
        let step = std::future::pending::<()>();
        assert_eq!(
            bounded(Duration::from_secs(45), step).await,
            Err(Unfinished::TimedOut)
        );
    }

    #[tokio::test]
    async fn bounded_contains_a_panicking_step() {
        let step = async {
            if true {
                panic!("provider client bug");
            }
        };
        assert_eq!(
            bounded(Duration::from_secs(1), step).await,
            Err(Unfinished::Panicked)
        );
    }

    /// One stuck sandbox in a pass leaves the others handled and the pass
    /// finished well inside the next trigger.
    #[tokio::test(start_paused = true)]
    async fn a_stuck_sandbox_does_not_hold_the_pass() {
        let done = std::sync::atomic::AtomicUsize::new(0);
        let started = tokio::time::Instant::now();
        pass(
            "test",
            stream::iter(0..8).for_each_concurrent(CONCURRENCY, |i| {
                let done = &done;
                async move {
                    let step = async move {
                        if i == 0 {
                            std::future::pending::<()>().await;
                        }
                    };
                    if bounded(ITEM_TIMEOUT, step).await.is_ok() {
                        done.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    }
                }
            }),
        )
        .await;
        assert_eq!(done.load(std::sync::atomic::Ordering::SeqCst), 7);
        assert!(started.elapsed() <= ITEM_TIMEOUT + Duration::from_secs(1));
    }
}
