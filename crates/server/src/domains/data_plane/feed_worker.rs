//! Recovery of acknowledged feed records, independently for every organization.
//!
//! A receipt for a core projection commits with its journal, policy debits and
//! monitoring counters. External callbacks run outside that transaction and
//! have their own receipt: a failed warehouse export cannot replay listeners.
//! Remote effects retain an at-least-once crash window; their own idempotency
//! keys/durable queues remain necessary, as for the previous feed handler.

use everruns_contracts::error_causes::WithCauses as _;
use std::sync::Arc;
use std::time::Duration;

use everruns_contracts::dataplane::{FeedBatch, FeedRecord, Record};
use everruns_core::EventListener;

use super::{ControlPlane, feed};
use crate::domains::budgets::BudgetService;
use crate::storage::{DpFeedInboxClaim, transaction};

const CORE_WORKERS: usize = 8;
const EFFECT_WORKERS: usize = 4;

// Decision: the feed and Health workers share one gate sized to half the
// background pool they run on (`FeedGate::for_pool`). Twelve feed and four
// Health workers on an 8-connection pool, each polling every 100 ms and
// holding a transaction per attempt, kept prod's background pool at 8 of 8
// in bursts from the day protocol four shipped (2026-12-10): sweeps,
// schedules, the config dispatcher and the event listener feed share that
// pool and waited behind them. The other half stays theirs.
//
// Decision: an idle worker backs off from 100 ms to 1 s and wakes early
// when this server stores feed or Health records (`wake_workers`). Records
// another server stores wait at most the backoff. Idle polling used to run
// 160 claim transactions a second per server with nothing to claim.
const IDLE_MIN: Duration = Duration::from_millis(100);
const IDLE_MAX: Duration = Duration::from_secs(1);

static ARRIVED: tokio::sync::Notify = tokio::sync::Notify::const_new();

/// Wake this server's idle feed and Health workers: records were just stored.
pub fn wake_workers() {
    ARRIVED.notify_waiters();
}

/// How many feed and Health attempts may run at once on one server.
#[derive(Clone)]
pub struct FeedGate(Arc<tokio::sync::Semaphore>);

impl FeedGate {
    pub fn new(permits: usize) -> Self {
        Self(Arc::new(tokio::sync::Semaphore::new(permits.max(1))))
    }

    /// Half of `pool`'s connections, at least one.
    pub fn for_pool(pool: &sqlx::PgPool) -> Self {
        Self::new(pool.options().get_max_connections() as usize / 2)
    }

    pub fn permits(&self) -> usize {
        self.0.available_permits()
    }

    pub(super) async fn enter(&self) -> tokio::sync::SemaphorePermit<'_> {
        self.0
            .acquire()
            .await
            .expect("the feed gate is never closed")
    }
}

/// The wait after a pass that found nothing; doubles up to `IDLE_MAX`.
pub(super) struct Idle(Duration);

impl Idle {
    pub(super) fn new() -> Self {
        Self(IDLE_MIN)
    }

    pub(super) fn reset(&mut self) {
        self.0 = IDLE_MIN;
    }

    pub(super) async fn wait(&mut self) {
        let _ = tokio::time::timeout(self.0, ARRIVED.notified()).await;
        self.0 = (self.0 * 2).min(IDLE_MAX);
    }
}

/// Owned by the server task supervisor in every startup mode. Each worker
/// holds at most one bounded record, never a whole source's backlog in RAM.
pub async fn run(cp: ControlPlane, listeners: Vec<Arc<dyn EventListener>>, gate: FeedGate) {
    let mut workers = tokio::task::JoinSet::new();
    for post in
        std::iter::repeat_n(false, CORE_WORKERS).chain(std::iter::repeat_n(true, EFFECT_WORKERS))
    {
        let cp = cp.clone();
        let listeners = listeners.clone();
        let gate = gate.clone();
        workers.spawn(async move {
            let mut idle = Idle::new();
            loop {
                let worked = {
                    let _permit = gate.enter().await;
                    process_one(&cp, &listeners, post).await
                };
                match worked {
                    Ok(true) => idle.reset(),
                    Ok(false) => idle.wait().await,
                    Err(error) => {
                        tracing::warn!(post, error = %error.with_causes(), "durable data plane feed retry failed");
                        tokio::time::sleep(Duration::from_secs(1)).await;
                    }
                }
            }
        });
    }
    // Returning drops JoinSet and aborts its children. The supervisor restarts
    // this group; abandoned claims become eligible when their leases expire.
    if let Some(result) = workers.join_next().await {
        tracing::error!(?result, "data plane feed worker stopped unexpectedly");
    }
}

/// One durable attempt. Public so contract tests can drive the actual worker
/// deterministically without racing a process-local queue.
// THREAT[TM-DOS-060]: bounded, fenced work cannot monopolize ingest or other orgs.
pub async fn process_one(
    cp: &ControlPlane,
    listeners: &[Arc<dyn EventListener>],
    post: bool,
) -> anyhow::Result<bool> {
    let Some(claim) = cp.db.dp_claim_feed(post).await? else {
        return Ok(false);
    };
    if let Err(error) = attempt_until(claim.deadline, process(cp, listeners, &claim)).await {
        tracing::warn!(source = %claim.record.source.with_causes(), id = claim.record.id, post, error = %error.with_causes(), "acknowledged feed record retained for retry");
        transaction::scope(
            &cp.db,
            async {
                if cp.db.dp_lock_feed_claim(&claim).await? {
                    cp.db
                        .dp_fail_feed_claim(&claim, &format!("{error:#}"))
                        .await?;
                }
                Ok(())
            },
            |error| error,
        )
        .await?;
    }
    cp.db.dp_refresh_feed_wakes(&claim.record.scope).await?;
    Ok(true)
}

fn has_effects(record: &Record) -> bool {
    matches!(
        record,
        Record::Usage { .. }
            | Record::Event { .. }
            | Record::Events { .. }
            | Record::TaskTransition { .. }
    )
}

pub(super) async fn process(
    cp: &ControlPlane,
    listeners: &[Arc<dyn EventListener>],
    claim: &DpFeedInboxClaim,
) -> anyhow::Result<()> {
    anyhow::ensure!(
        tokio::time::Instant::now() < claim.deadline,
        "feed claim deadline already expired"
    );
    let record: FeedRecord = serde_json::from_value(claim.record.body.clone())?;
    let batch = FeedBatch {
        data_plane: claim.record.data_plane.clone(),
        source: claim.record.shard.clone(),
        incarnation: u64::try_from(claim.record.incarnation)?,
        records: vec![record.clone()],
    };
    if !claim.record.core_done
        && let Some(org) = claim.record.org_id
    {
        super::mutable_recovery::preflight(cp, org, &record.record).await?;
    }
    if !claim.record.core_done {
        let budgets = BudgetService::new(cp.db.clone());
        return transaction::scope(
            &cp.db,
            async {
                // Match ingest's org -> lane lock order. The row also fences
                // old to-v1 CLIs protected by the database custody trigger.
                if let Some(org) = claim.record.org_id {
                    anyhow::ensure!(
                        cp.db
                            .dp_lock_feed_org(org, &claim.record.data_plane)
                            .await?,
                        "feed org no longer belongs to the accepted data plane"
                    );
                }
                if !cp.db.dp_lock_feed_claim(claim).await? {
                    return Ok(());
                }
                // A delayed subagent's real session scope must arrive before
                // charging scoped policies. Other orgs/records remain free to
                // advance, and an org with no scoped policies needs no wait.
                if let Record::Usage { session_id, .. } = &record.record
                    && let Ok(session) =
                        session_id.parse::<everruns_contracts::typed_id::SessionId>()
                    && let Some(org) = claim.record.org_id
                    && cp.db.get_session_unscoped(session).await?.is_none()
                    && cp.db.dp_has_own_budgets(org).await?
                {
                    anyhow::bail!("usage session {session_id} has no control plane projection yet");
                }
                let mut state = feed::BatchState::default();
                state.known_orgs.extend(claim.record.org_id);
                feed::store_core(
                    cp,
                    &budgets,
                    &batch,
                    &record,
                    &mut state,
                    &claim.record.source,
                )
                .await?;
                cp.db
                    .monitoring_add_shard_counters(
                        &claim.record.source,
                        &batch.data_plane,
                        &state.counters,
                    )
                    .await?;
                cp.db
                    .dp_finish_feed_claim(claim, !has_effects(&record.record), 0, None)
                    .await?;
                Ok(())
            },
            |error| error,
        )
        .await;
    }

    let current = transaction::scope(
        &cp.db,
        async {
            if !cp.db.dp_lock_feed_claim(claim).await? {
                return Ok(false);
            }
            if cp.db.dp_feed_claim_matches(claim).await? {
                return Ok(true);
            }
            cp.db.dp_release_feed_claim(claim).await?;
            Ok(false)
        },
        |error| error,
    )
    .await?;
    if !current {
        return Ok(());
    }
    anyhow::ensure!(
        tokio::time::Instant::now() < claim.deadline,
        "feed claim deadline expired before external effects"
    );
    // A child may reach this lane before its delayed Subagent projection.
    // Never turn that dependency into a successful, silently empty delivery.
    if let Record::Event { session_id, .. } | Record::Events { session_id, .. } = &record.record
        && let Ok(session) = session_id.parse::<everruns_contracts::typed_id::SessionId>()
        && cp.db.session_org_id(session).await?.is_none()
    {
        anyhow::bail!("tapped session {session_id} has no control plane projection yet");
    }
    // No database transaction is held during HTTP/listener/object-store work.
    // Its deadline is shorter than the durable lease, and completion rechecks
    // the lease under a row lock before recording any receipt.
    let mut complete = true;
    let mut post_step = 1;
    let mut event_after = None;
    let org_id = claim.record.org_id;
    match (&record.record, org_id, claim.record.post_step) {
        (Record::Usage { session_id, .. }, Some(org), _) => {
            let mut refresh = true;
            if let Ok(session) = session_id.parse::<everruns_contracts::typed_id::SessionId>()
                && let Some(row) = cp.db.get_session_unscoped(session).await?
            {
                if row.org_id != org {
                    refresh = false;
                } else if cp.db.get_session(org, session).await?.is_none() {
                    // Deleted sessions keep metering their historical usage,
                    // but no future turn can use a spend hold on their shard.
                    cp.db.dp_set_spend_hold(org, session_id, None).await?;
                    refresh = false;
                }
            }
            if refresh {
                super::spend_holds::refresh(cp, org, session_id).await?;
            }
        }
        (Record::Event { session_id, event }, Some(org), 0) => {
            super::event_tap::deliver(cp, listeners, org, session_id, event).await?;
            complete = false;
        }
        (
            Record::Events {
                session_id, from, ..
            },
            Some(org),
            0,
        ) => {
            let from = claim.record.event_after.unwrap_or(*from);
            let page = super::event_tap::read_record_page(cp, &batch, &record, from).await?;
            for event in &page.events {
                super::event_tap::deliver(cp, listeners, org, session_id, event).await?;
            }
            complete = false;
            if let Some(next) = page.next {
                post_step = 0;
                event_after = Some(next);
            }
        }
        (Record::Events { from, .. }, Some(org), _) => {
            if super::warehouse::enabled(&super::event_tap::policy(&cp.db, org).await?) {
                let from = claim.record.event_after.unwrap_or(*from);
                let page = super::event_tap::read_record_page(cp, &batch, &record, from).await?;
                let mut warehouse = feed::WarehouseEvents::default();
                warehouse
                    .fetched
                    .insert((record.index, record.ordinal), page.events);
                let mut batch = batch;
                batch.source = format!("{}-page-{from}", claim.record.source);
                let before = before(&record);
                super::warehouse::export(
                    cp,
                    &batch,
                    before,
                    (record.index, record.ordinal),
                    &mut warehouse,
                )
                .await?;
                complete = page.next.is_none();
                event_after = page.next;
            }
        }
        (Record::Event { .. }, Some(_), _) => {
            let mut warehouse = feed::WarehouseEvents::default();
            let mut batch = batch;
            batch.source = claim.record.source.clone();
            super::warehouse::export(
                cp,
                &batch,
                before(&record),
                (record.index, record.ordinal),
                &mut warehouse,
            )
            .await?;
        }
        (
            Record::TaskTransition {
                session_id,
                transition,
                task,
                targets,
            },
            Some(org),
            _,
        ) => {
            super::task_webhooks::deliver(cp, org, session_id, transition, task, targets).await?;
        }
        _ => {}
    }
    transaction::scope(
        &cp.db,
        async {
            if cp.db.dp_lock_feed_claim(claim).await? {
                cp.db
                    .dp_finish_feed_claim(claim, complete, post_step, event_after)
                    .await?;
            }
            Ok(())
        },
        |error| error,
    )
    .await
}

fn before(record: &FeedRecord) -> (u64, u32) {
    if record.ordinal > 0 {
        (record.index, record.ordinal - 1)
    } else {
        (record.index.saturating_sub(1), u32::MAX)
    }
}

/// Poll the deadline before the body on every resumption. Tokio timeout polls
/// its inner future first; that can execute a ready effect after a long pause.
async fn attempt_until(
    deadline: tokio::time::Instant,
    body: impl std::future::Future<Output = anyhow::Result<()>>,
) -> anyhow::Result<()> {
    use std::future::Future;
    let timeout = tokio::time::sleep_until(deadline);
    tokio::pin!(timeout);
    tokio::pin!(body);
    std::future::poll_fn(|cx| {
        if timeout.as_mut().poll(cx).is_ready() {
            return std::task::Poll::Ready(Err(anyhow::anyhow!(
                "feed processing exceeded its absolute deadline"
            )));
        }
        body.as_mut().poll(cx)
    })
    .await
}

#[cfg(test)]
mod deadline_tests {
    use super::attempt_until;
    #[tokio::test]
    async fn an_expired_deadline_wins_before_a_ready_effect_body_is_polled() {
        let ran = std::sync::atomic::AtomicBool::new(false);
        let result = attempt_until(
            tokio::time::Instant::now() - std::time::Duration::from_secs(1),
            async {
                ran.store(true, std::sync::atomic::Ordering::SeqCst);
                Ok(())
            },
        )
        .await;
        assert!(result.is_err());
        assert!(!ran.load(std::sync::atomic::Ordering::SeqCst));
    }
}

#[cfg(test)]
mod gate_tests {
    use super::{FeedGate, IDLE_MAX, IDLE_MIN, Idle, wake_workers};

    fn pool(max: u32) -> sqlx::PgPool {
        sqlx::postgres::PgPoolOptions::new()
            .max_connections(max)
            .connect_lazy("postgres://localhost/unused")
            .expect("lazy pool")
    }

    #[tokio::test]
    async fn the_gate_leaves_half_the_background_pool_to_other_jobs() {
        assert_eq!(FeedGate::for_pool(&pool(8)).permits(), 4);
        assert_eq!(FeedGate::for_pool(&pool(9)).permits(), 4);
        assert_eq!(FeedGate::for_pool(&pool(1)).permits(), 1);
    }

    #[tokio::test]
    async fn sixteen_workers_never_hold_more_than_the_gate_allows() {
        let gate = FeedGate::new(4);
        let inside = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let most = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mut workers = tokio::task::JoinSet::new();
        for _ in 0..16 {
            let (gate, inside, most) = (gate.clone(), inside.clone(), most.clone());
            workers.spawn(async move {
                for _ in 0..5 {
                    let _permit = gate.enter().await;
                    let now = inside.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
                    most.fetch_max(now, std::sync::atomic::Ordering::SeqCst);
                    tokio::task::yield_now().await;
                    inside.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
                }
            });
        }
        while workers.join_next().await.is_some() {}
        assert_eq!(most.load(std::sync::atomic::Ordering::SeqCst), 4);
    }

    #[tokio::test(start_paused = true)]
    async fn an_idle_worker_backs_off_to_a_second_and_resets_after_work() {
        let mut idle = Idle::new();
        let started = tokio::time::Instant::now();
        idle.wait().await;
        assert_eq!(started.elapsed(), IDLE_MIN);
        for _ in 0..10 {
            idle.wait().await;
        }
        assert_eq!(idle.0, IDLE_MAX);
        idle.reset();
        assert_eq!(idle.0, IDLE_MIN);
    }

    #[tokio::test(start_paused = true)]
    async fn stored_records_wake_an_idle_worker_before_its_backoff_ends() {
        let mut idle = Idle::new();
        idle.0 = IDLE_MAX;
        let waiter = tokio::spawn(async move {
            let started = tokio::time::Instant::now();
            idle.wait().await;
            started.elapsed()
        });
        for _ in 0..3 {
            tokio::task::yield_now().await;
        }
        wake_workers();
        assert!(waiter.await.expect("waiter") < IDLE_MAX);
    }
}
