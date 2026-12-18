//! Host-owned checkpoints for provider recovery. A parked retry is control
//! flow, never a failed turn or a suspended language-runtime stack.
use crate::error::{AgentLoopError, LlmErrorKind, Result};
use crate::llm_error::LlmError;
use crate::llm_retry::{LlmRetryConfig, RetryMetadata};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::{future::Future, sync::Arc, time::Duration};

/// Secret-free, versioned continuation of one turn's reasoning iteration.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RetryCheckpoint {
    pub version: u32,
    pub attempts: u32,
    pub started_at_ms: i64,
    pub expires_at_ms: i64,
    pub wake_at_ms: i64,
    pub total_wait_ms: u64,
    pub policy: LlmRetryConfig,
    /// Sanitized summary of the provider failure the latest retry answers
    /// ([`crate::retry_failure::retained`]), so a window that expires after
    /// executor loss still names its cause (EVE-1318). Absent from
    /// checkpoints written before it existed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_failure: Option<String>,
    /// Time added to `expires_at_ms` for resumes that ran late through no
    /// fault of the provider (a late wake, a queue, a move or a kill), at
    /// most one window in all. Zero in checkpoints written before it.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub stall_credit_ms: u64,
}

fn is_zero(value: &u64) -> bool {
    *value == 0
}

/// The session authority supplies time, fenced persistence and a durable wake.
#[async_trait]
pub trait RetryHost: Send + Sync {
    async fn now_ms(&self) -> Result<i64>;
    async fn load(&self, operation: &str) -> Result<Option<RetryCheckpoint>>;
    /// Persist before arming. A lost owner between these steps must still have
    /// its ordinary lease-expiry recovery obligation.
    async fn save(&self, operation: &str, checkpoint: &RetryCheckpoint) -> Result<()>;
    async fn schedule(&self, at_ms: i64) -> Result<()>;
}

tokio::task_local! {
    static HOST: Arc<dyn RetryHost>;
    static ATTEMPT: bool;
    static ATTEMPT_INDEX: u32;
}

pub async fn scope<F: Future>(host: Arc<dyn RetryHost>, future: F) -> F::Output {
    HOST.scope(host, future).await
}

/// Only the shared Reason boundary opts into single-attempt driver behavior;
/// installing a host must not change arbitrary lifecycle or tool calls.
pub async fn attempt<F: Future>(future: F) -> F::Output {
    ATTEMPT
        .scope(HOST.try_with(|_| true).unwrap_or(false), future)
        .await
}

/// [`attempt`], numbered: `index` is the 0-based provider attempt this call
/// makes for its operation, from the checkpoint's retry count. Only under a
/// retry host, where that count is durable.
pub async fn attempt_numbered<F: Future>(index: u32, future: F) -> F::Output {
    if HOST.try_with(|_| ()).is_ok() {
        ATTEMPT_INDEX.scope(index, attempt(future)).await
    } else {
        attempt(future).await
    }
}

/// The 0-based provider attempt of the call in scope, counted across
/// processes: a parked retry may resume on another executor, so anything
/// that varies by attempt (the simulated provider's `fail_first`) must not
/// count in its own memory. `None` outside a retry host.
pub fn attempt_index() -> Option<u32> {
    ATTEMPT_INDEX.try_with(|index| *index).ok()
}

pub fn single_attempt() -> bool {
    ATTEMPT.try_with(|enabled| *enabled).unwrap_or(false)
}

#[derive(Debug, thiserror::Error)]
#[error("execution parked until a durable wakeup")]
struct Parked;

pub fn is_parked(error: &AgentLoopError) -> bool {
    matches!(error, AgentLoopError::Internal(inner) if inner.is::<Parked>())
}

/// The error a step returns when it parked its turn until a durable wakeup.
pub fn parked() -> AgentLoopError {
    AgentLoopError::Internal(Parked.into())
}

#[derive(Debug, thiserror::Error)]
#[error("failed to retain a provider retry: {0}")]
struct ParkingError(AgentLoopError);

/// Extract a failed boundary/checkpoint write so Reason returns it to its host
/// instead of recording a model failure. Retain the original error category.
pub fn take_parking_error(
    error: AgentLoopError,
) -> std::result::Result<AgentLoopError, AgentLoopError> {
    match error {
        AgentLoopError::Internal(inner) => inner
            .downcast::<ParkingError>()
            .map(|error| error.0)
            .map_err(AgentLoopError::Internal),
        error => Err(error),
    }
}

#[derive(Debug, thiserror::Error)]
#[error("provider request can be retried at a replay-safe boundary")]
struct RetryableStart(AgentLoopError, Option<LlmRetryConfig>);

/// Whether this failure already carries authorization for a safe retry.
pub fn is_retryable_start(error: &AgentLoopError) -> bool {
    matches!(error, AgentLoopError::Internal(inner) if inner.is::<RetryableStart>())
}

/// Call only at a replay-safe boundary: before streaming, or after persisting
/// a same-message text restart. Requests with provider-executed side effects
/// must never be converted to this marker.
pub fn retryable_start(error: AgentLoopError) -> AgentLoopError {
    if single_attempt() && error.is_transient_llm_error() {
        AgentLoopError::Internal(RetryableStart(error, None).into())
    } else {
        error
    }
}

/// Preserve an explicitly configured driver policy when Engine owns waits.
pub fn retryable_start_with_policy(
    error: AgentLoopError,
    policy: &LlmRetryConfig,
) -> AgentLoopError {
    if single_attempt() && error.is_transient_llm_error() && policy.max_retries > 0 {
        AgentLoopError::Internal(RetryableStart(error, Some(policy.clone())).into())
    } else {
        error
    }
}

pub fn take_retryable_start(
    error: AgentLoopError,
) -> std::result::Result<(AgentLoopError, Option<LlmRetryConfig>), AgentLoopError> {
    match error {
        AgentLoopError::Internal(inner) => match inner.downcast::<RetryableStart>() {
            Ok(start) => Ok((start.0, start.1)),
            Err(inner) => Err(AgentLoopError::Internal(inner)),
        },
        error => Err(error),
    }
}

/// Remove retry authorization at a request boundary with provider-side effects.
pub fn without_retry(error: AgentLoopError) -> AgentLoopError {
    match take_retryable_start(error) {
        Ok((error, _)) | Err(error) => error,
    }
}

fn metadata(checkpoint: &RetryCheckpoint) -> RetryMetadata {
    RetryMetadata {
        attempts: checkpoint.attempts,
        total_retry_wait: Duration::from_millis(checkpoint.total_wait_ms),
        ..Default::default()
    }
}

/// The terminal error once the recovery window closes. It names the budget
/// and keeps the last classified provider failure (kind, status and safe
/// identifiers, never provider text), so a shared-pool 429, an outage and a
/// network timeout stay distinguishable after an attempt that never answered.
///
/// Elapsed time is the restored recovery time plus this instance's clock
/// since `started`; `cause` is a [`crate::retry_failure::retained`] summary.
pub fn budget_exhausted(
    retry: &RetryMetadata,
    started: Option<crate::rt::Instant>,
    cause: Option<&str>,
) -> AgentLoopError {
    let elapsed = retry
        .total_retry_elapsed
        .saturating_add(started.map_or(Duration::ZERO, |started| started.elapsed()));
    let mut message = format!(
        "provider retry time budget exhausted after {} retries over {:.1}s",
        retry.attempts,
        elapsed.as_secs_f64()
    );
    let mut error = LlmError::new(LlmErrorKind::Unavailable, String::new());
    if let Some(failure) = cause {
        message.push_str("; last provider failure: ");
        message.push_str(failure);
        error.kind = crate::retry_failure::exhausted_kind(failure);
    }
    message.push_str("; the turn is safe to resume");
    error.message = message;
    AgentLoopError::Llm(error).with_retry_metadata(retry)
}

/// What [`restore`] hands the streaming loop: policy, metadata, this
/// instance's clock origin and the retained cause. The cause travels beside
/// [`RetryMetadata`] rather than in it: a field there grows every future that
/// holds metadata, which the size-budgeted Engine Worker Wasm cannot afford.
pub type Restored = (
    LlmRetryConfig,
    RetryMetadata,
    Option<crate::rt::Instant>,
    Option<String>,
);

/// Restore the generation's count and wall time into the existing bounded
/// streaming loop. In-flight attempts remain bounded after process loss too.
pub async fn restore(operation: &str, fallback: &LlmRetryConfig) -> Result<Restored> {
    restore_budget(operation, fallback, false).await
}

/// Called once at the dispatch boundary, after assembling context and
/// fencing reason.started. Inner stream restores never credit provider time.
pub async fn restore_for_dispatch(operation: &str, fallback: &LlmRetryConfig) -> Result<Restored> {
    restore_budget(operation, fallback, true).await
}

async fn restore_budget(
    operation: &str,
    fallback: &LlmRetryConfig,
    dispatch: bool,
) -> Result<Restored> {
    let Ok(host) = HOST.try_with(Arc::clone) else {
        return Ok((fallback.clone(), RetryMetadata::default(), None, None));
    };
    let Some(checkpoint) = host.load(operation).await? else {
        return Ok((fallback.clone(), RetryMetadata::default(), None, None));
    };
    let now = host.now_ms().await?;
    // Saving the credit can itself block. Start the local deadline before
    // that write so it cannot extend the authority's remaining window.
    let started = crate::rt::Instant::now();
    let mut checkpoint = checkpoint;
    if dispatch {
        credit_stall(&*host, operation, &mut checkpoint, now).await?;
    }
    let mut policy = checkpoint.policy.clone();
    // A new isolate's monotonic clock may start at zero. Reconstruct a
    // remaining window instead of subtracting persisted time from that origin.
    policy.max_retry_elapsed =
        Duration::from_millis(checkpoint.expires_at_ms.saturating_sub(now).max(0) as u64);
    let mut restored = metadata(&checkpoint);
    restored.total_retry_elapsed =
        Duration::from_millis(now.saturating_sub(checkpoint.started_at_ms).max(0) as u64);
    Ok((policy, restored, Some(started), checkpoint.last_failure))
}

async fn credit_stall(
    host: &dyn RetryHost,
    operation: &str,
    checkpoint: &mut RetryCheckpoint,
    now: i64,
) -> Result<(u64, u64)> {
    // Decision: the window bounds the provider's recovery, not ours. Time a
    // parked retry spent past its wake waiting on us (a late wake, a queue,
    // a move, a kill) extends the window, up to one more window in all, so an
    // overloaded or recovering shard does not turn a recoverable 429 into a
    // failed turn, and a shard that stays stalled still ends it.
    let late_ms = now.saturating_sub(checkpoint.wake_at_ms).max(0) as u64;
    let cap_ms = u64::try_from(checkpoint.policy.max_retry_elapsed.as_millis()).unwrap_or(u64::MAX);
    let credit_ms = late_ms.min(cap_ms.saturating_sub(checkpoint.stall_credit_ms));
    if credit_ms > 0 {
        checkpoint.stall_credit_ms += credit_ms;
        checkpoint.expires_at_ms = checkpoint
            .expires_at_ms
            .saturating_add(i64::try_from(credit_ms).unwrap_or(i64::MAX));
        // Credited once: a later prepare counts lateness from here.
        checkpoint.wake_at_ms = now;
        host.save(operation, checkpoint).await?;
    }
    Ok((late_ms, credit_ms))
}

/// Before any provider I/O, re-arm early wakes or surface an exhausted budget
/// through the normal Reason failure path. Time comes from the authority.
pub async fn prepare(operation: &str) -> Result<Option<AgentLoopError>> {
    let Ok(host) = HOST.try_with(Arc::clone) else {
        return Ok(None);
    };
    let Some(checkpoint) = host.load(operation).await? else {
        return Ok(None);
    };
    if checkpoint.version != 1 {
        return Err(AgentLoopError::config(
            "unsupported provider retry checkpoint",
        ));
    }
    let now = host.now_ms().await?;
    let mut checkpoint = checkpoint;
    let (late_ms, credit_ms) = credit_stall(&*host, operation, &mut checkpoint, now).await?;
    tracing::debug!(
        target: "everruns_contracts::durable_retry",
        operation,
        attempts = checkpoint.attempts,
        now_ms = now,
        wake_at_ms = checkpoint.wake_at_ms,
        late_ms,
        credit_ms,
        stall_credit_ms = checkpoint.stall_credit_ms,
        expires_at_ms = checkpoint.expires_at_ms,
        started_at_ms = checkpoint.started_at_ms,
        "provider retry resume"
    );
    if now >= checkpoint.expires_at_ms {
        let mut retry = metadata(&checkpoint);
        retry.total_retry_elapsed =
            Duration::from_millis(now.saturating_sub(checkpoint.started_at_ms).max(0) as u64);
        let cause = checkpoint.last_failure.as_deref();
        return Ok(Some(budget_exhausted(&retry, None, cause)));
    }
    if now < checkpoint.wake_at_ms {
        host.schedule(checkpoint.wake_at_ms).await?;
        return Err(parked());
    }
    Ok(None)
}

/// One budget spans driver sends, replay-safe reconnects and Reason-level
/// retries. Persisting the selected deadline also preserves jitter on restart.
pub async fn retry(
    operation: &str,
    config: &LlmRetryConfig,
    error: AgentLoopError,
) -> AgentLoopError {
    match retain_retry(operation, config, error, std::future::ready(Ok(()))).await {
        Ok(error) | Err(error) => error,
    }
}

/// Prepare a replay boundary only when another attempt fits, before retaining
/// the retry checkpoint. An exhausted budget must not discard partial output.
pub async fn retry_with_boundary(
    operation: &str,
    config: &LlmRetryConfig,
    error: AgentLoopError,
    boundary: impl Future<Output = Result<()>>,
) -> AgentLoopError {
    match retain_retry(operation, config, error, boundary).await {
        Ok(error) => error,
        Err(error) => AgentLoopError::Internal(ParkingError(error).into()),
    }
}

async fn retain_retry(
    operation: &str,
    config: &LlmRetryConfig,
    error: AgentLoopError,
    boundary: impl Future<Output = Result<()>>,
) -> Result<AgentLoopError> {
    let Ok(host) = HOST.try_with(Arc::clone) else {
        return Ok(error);
    };
    let now = host.now_ms().await?;
    let mut state = host.load(operation).await?.unwrap_or(RetryCheckpoint {
        version: 1,
        attempts: 0,
        started_at_ms: now,
        expires_at_ms: now.saturating_add(
            i64::try_from(config.max_retry_elapsed.as_millis()).unwrap_or(i64::MAX),
        ),
        wake_at_ms: now,
        total_wait_ms: 0,
        policy: config.clone(),
        last_failure: None,
        stall_credit_ms: 0,
    });
    if state.version != 1 {
        return Err(AgentLoopError::config(
            "unsupported provider retry checkpoint",
        ));
    }
    let remaining = state.expires_at_ms.saturating_sub(now).max(0) as u64;
    let config = &state.policy;
    if state.attempts >= config.max_retries || remaining == 0 {
        tracing::info!(
            target: "everruns_contracts::durable_retry",
            operation,
            attempts = state.attempts,
            max_retries = config.max_retries,
            now_ms = now,
            started_at_ms = state.started_at_ms,
            expires_at_ms = state.expires_at_ms,
            remaining_ms = remaining,
            "provider retry not taken: retries or window used up"
        );
        return Ok(error.with_retry_metadata(&metadata(&state)));
    }
    let backoff = config.calculate_backoff(state.attempts);
    let wait = error
        .retry_after_secs()
        .filter(|secs| *secs > 0 && *secs <= 60)
        .map(Duration::from_secs)
        .filter(|wait| wait.as_millis() < u128::from(remaining))
        .unwrap_or(backoff);
    let wait_ms = u64::try_from(wait.as_millis()).unwrap_or(u64::MAX).max(1);
    if wait_ms >= remaining {
        tracing::info!(
            target: "everruns_contracts::durable_retry",
            operation,
            attempts = state.attempts,
            max_retries = config.max_retries,
            now_ms = now,
            expires_at_ms = state.expires_at_ms,
            remaining_ms = remaining,
            wait_ms,
            "provider retry not taken: the wait does not fit the window"
        );
        return Ok(error.with_retry_metadata(&metadata(&state)));
    }
    state.attempts += 1;
    if let Some(failure) = crate::retry_failure::retained(&error) {
        state.last_failure = Some(failure);
    }
    state.total_wait_ms = state.total_wait_ms.saturating_add(wait_ms);
    state.wake_at_ms = now.saturating_add(i64::try_from(wait_ms).unwrap_or(i64::MAX));
    tracing::debug!(
        target: "everruns_contracts::durable_retry",
        operation,
        attempts = state.attempts,
        now_ms = now,
        wake_at_ms = state.wake_at_ms,
        wait_ms,
        expires_at_ms = state.expires_at_ms,
        "provider retry parked"
    );
    boundary.await?;
    host.save(operation, &state).await?;
    host.schedule(state.wake_at_ms).await?;
    Ok(parked())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        Mutex,
        atomic::{AtomicBool, AtomicI64, Ordering},
    };

    #[derive(Default)]
    struct Host {
        now: AtomicI64,
        saved: Mutex<Option<RetryCheckpoint>>,
        alarm: AtomicI64,
        fail_alarm: AtomicBool,
    }
    #[async_trait]
    impl RetryHost for Host {
        async fn now_ms(&self) -> Result<i64> {
            Ok(self.now.load(Ordering::SeqCst))
        }
        async fn load(&self, _: &str) -> Result<Option<RetryCheckpoint>> {
            Ok(self.saved.lock().unwrap().clone())
        }
        async fn save(&self, _: &str, checkpoint: &RetryCheckpoint) -> Result<()> {
            *self.saved.lock().unwrap() = Some(checkpoint.clone());
            Ok(())
        }
        async fn schedule(&self, at: i64) -> Result<()> {
            if self.fail_alarm.load(Ordering::SeqCst) {
                return Err(AgentLoopError::store("alarm unavailable"));
            }
            self.alarm.store(at, Ordering::SeqCst);
            Ok(())
        }
    }
    fn failure() -> AgentLoopError {
        AgentLoopError::llm_kind(LlmErrorKind::Unavailable, "temporary")
    }
    fn policy() -> LlmRetryConfig {
        LlmRetryConfig {
            jitter_factor: 0.0,
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn a_retry_that_cannot_fit_preserves_the_replay_boundary() {
        let host = Arc::new(Host::default());
        let mut config = policy();
        config.max_retry_elapsed = Duration::from_millis(1);
        scope(host.clone(), async {
            let error = retry_with_boundary("turn/1", &config, failure(), async {
                panic!("must retain partial output when the wait does not fit")
            })
            .await;
            assert!(matches!(error, AgentLoopError::Llm(_)));
        })
        .await;
        assert!(host.saved.lock().unwrap().is_none());
        assert_eq!(host.alarm.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn replay_boundary_must_commit_before_retaining_a_retry() {
        let host = Arc::new(Host::default());
        scope(host.clone(), async {
            let error = retry_with_boundary("turn/1", &policy(), failure(), async {
                assert!(host.saved.lock().unwrap().is_none());
                Err(AgentLoopError::store("replacement boundary failed"))
            })
            .await;
            assert!(matches!(
                take_parking_error(error).unwrap(),
                AgentLoopError::MessageStore(_)
            ));
        })
        .await;
        assert!(host.saved.lock().unwrap().is_none());
        assert_eq!(host.alarm.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn reopening_preserves_deadline_and_exhausts_budget_without_a_timer() {
        let host = Arc::new(Host::default());
        let config = policy();
        for attempt in 1..=2 {
            scope(host.clone(), async {
                assert!(prepare("turn/1").await.unwrap().is_none());
                assert!(is_parked(&retry("turn/1", &config, failure()).await));
            })
            .await;
            let saved = host.saved.lock().unwrap().clone().unwrap();
            assert_eq!(saved.attempts, attempt);
            assert_eq!(host.alarm.load(Ordering::SeqCst), saved.wake_at_ms);
            scope(host.clone(), async {
                assert!(is_parked(&prepare("turn/1").await.unwrap_err()));
            })
            .await;
            host.now.store(saved.wake_at_ms, Ordering::SeqCst);
        }
        scope(host.clone(), async {
            let exhausted = retry("turn/1", &config, failure()).await;
            assert!(!is_parked(&exhausted));
            assert_eq!(exhausted.llm_retry_attempts(), 2);
        })
        .await;
    }

    #[tokio::test]
    async fn preparing_context_does_not_consume_the_provider_window() {
        let host = Arc::new(Host::default());
        scope(host.clone(), async {
            assert!(is_parked(&retry("turn/1", &policy(), failure()).await));
            host.now.store(2_000, Ordering::SeqCst);
            assert!(prepare("turn/1").await.unwrap().is_none());
            // Loading context and fencing reason.started held the executor
            // for another 30 s. The original 30 s credit cap still applies.
            host.now.store(32_000, Ordering::SeqCst);
            let (config, _, _, _) = restore_for_dispatch("turn/1", &policy()).await.unwrap();
            assert_eq!(config.max_retry_elapsed, Duration::from_secs(28));
            host.now.store(60_001, Ordering::SeqCst);
            let (expired, _, _, _) = restore_for_dispatch("turn/1", &policy()).await.unwrap();
            assert!(expired.max_retry_elapsed.is_zero());
        })
        .await;
    }

    /// A resume that only waited on us (wake at 1 s, resumed at 30 s) still
    /// gets its retry: the lateness extends the window.
    #[tokio::test]
    async fn a_late_resume_within_one_window_still_retries() {
        let host = Arc::new(Host::default());
        scope(host.clone(), async {
            assert!(is_parked(&retry("turn/1", &policy(), failure()).await));
        })
        .await;
        host.now.store(30_001, Ordering::SeqCst);
        scope(host.clone(), async {
            assert!(prepare("turn/1").await.unwrap().is_none());
        })
        .await;
        let saved = host.saved.lock().unwrap().clone().unwrap();
        assert_eq!(saved.stall_credit_ms, 29_001);
        assert_eq!(saved.expires_at_ms, 59_001);
    }

    /// The credit is one window at most: a shard stalled longer than that
    /// still ends the turn, so retries are never unbounded.
    #[tokio::test]
    async fn a_stall_longer_than_the_credit_still_fails_the_turn() {
        let host = Arc::new(Host::default());
        scope(host.clone(), async {
            assert!(is_parked(&retry("turn/1", &policy(), failure()).await));
        })
        .await;
        // Wake at 1 s; the window (30 s) plus one window of credit ends at 60 s.
        host.now.store(60_001, Ordering::SeqCst);
        scope(host, async {
            let exhausted = prepare("turn/1").await.unwrap().unwrap();
            assert!(exhausted.llm_retry_handled());
            assert_eq!(exhausted.llm_retry_attempts(), 1);
        })
        .await;
    }

    /// A provider that stays down for the whole window fails the turn even
    /// when every resume is on time: the credit never stretches the
    /// provider's own recovery.
    #[tokio::test]
    async fn a_provider_down_for_the_whole_window_still_fails() {
        let host = Arc::new(Host::default());
        let config = LlmRetryConfig {
            max_retries: 100,
            ..policy()
        };
        let mut sends = 0;
        loop {
            let error = scope(host.clone(), async {
                match prepare("turn/1").await {
                    Ok(Some(exhausted)) => Some(exhausted),
                    Ok(None) => {
                        let error = retry("turn/1", &config, failure()).await;
                        (!is_parked(&error)).then_some(error)
                    }
                    Err(parked) => panic!("resumed early: {parked}"),
                }
            })
            .await;
            sends += 1;
            if let Some(error) = error {
                assert!(error.llm_retry_handled() || error.llm_retry_attempts() > 0);
                break;
            }
            let saved = host.saved.lock().unwrap().clone().unwrap();
            assert_eq!(saved.stall_credit_ms, 0, "on-time resumes earn no credit");
            host.now.store(saved.wake_at_ms, Ordering::SeqCst);
            assert!(sends < 100, "the window never closed");
        }
        assert!(host.now.load(Ordering::SeqCst) <= 30_000);
    }

    #[tokio::test]
    async fn an_expired_window_names_the_classified_failure_it_retained() {
        let host = Arc::new(Host::default());
        let refused =
            AgentLoopError::llm_http(429, r#"{"error":{"code":"rate_limit_exceeded"}}"#, "429");
        scope(host.clone(), async {
            assert!(is_parked(&retry("turn/1", &policy(), refused).await));
        })
        .await;
        // Past the window and its one window of stall credit.
        host.now.store(60_001, Ordering::SeqCst);
        scope(host, async {
            let exhausted = prepare("turn/1").await.unwrap().unwrap();
            assert_eq!(exhausted.llm_error_kind(), Some(LlmErrorKind::RateLimited));
            assert_eq!(
                exhausted.to_string(),
                "LLM error: provider retry time budget exhausted after 1 retries over 60.0s; \
                 last provider failure: rate_limited (HTTP 429, code rate_limit_exceeded); \
                 the turn is safe to resume"
            );
        })
        .await;
    }

    #[test]
    fn checkpoints_written_before_the_retained_failure_still_load() {
        let stored = serde_json::to_value(RetryCheckpoint {
            version: 1,
            attempts: 1,
            started_at_ms: 0,
            expires_at_ms: 1,
            wake_at_ms: 1,
            total_wait_ms: 1,
            policy: policy(),
            last_failure: None,
            stall_credit_ms: 0,
        })
        .unwrap();
        assert!(stored.get("last_failure").is_none());
        let old: RetryCheckpoint = serde_json::from_value(stored).unwrap();
        assert!(old.last_failure.is_none());
    }

    #[tokio::test]
    async fn restored_attempts_use_the_authority_remaining_budget_on_a_new_clock() {
        let host = Arc::new(Host::default());
        scope(host.clone(), async {
            assert!(is_parked(&retry("turn/1", &policy(), failure()).await));
        })
        .await;
        host.now.store(12_500, Ordering::SeqCst);
        scope(host, async {
            let (config, metadata, started, _) = restore("turn/1", &policy()).await.unwrap();
            assert_eq!(config.max_retry_elapsed, Duration::from_millis(17_500));
            assert_eq!(metadata.total_retry_elapsed, Duration::from_millis(12_500));
            assert_eq!(metadata.attempts, 1);
            assert!(
                crate::llm_retry::remaining_retry_time(&config, started).unwrap()
                    <= Duration::from_millis(17_500)
            );
        })
        .await;
    }

    #[tokio::test]
    async fn checkpoint_survives_alarm_failure_and_next_owner_repairs_it() {
        let host = Arc::new(Host::default());
        host.fail_alarm.store(true, Ordering::SeqCst);
        scope(host.clone(), async {
            assert!(matches!(
                retry("turn/1", &policy(), failure()).await,
                AgentLoopError::MessageStore(_)
            ));
        })
        .await;
        assert!(host.saved.lock().unwrap().is_some());
        host.fail_alarm.store(false, Ordering::SeqCst);
        scope(host.clone(), async {
            assert!(is_parked(&prepare("turn/1").await.unwrap_err()));
        })
        .await;
        assert_eq!(host.alarm.load(Ordering::SeqCst), 1000);
    }

    #[tokio::test]
    async fn host_scope_only_changes_provider_calls_inside_a_reason_attempt() {
        let host = Arc::new(Host::default());
        assert!(!single_attempt());
        scope(host, async {
            assert!(!single_attempt());
            attempt(async {
                assert!(single_attempt());
            })
            .await;
            assert!(!single_attempt());
        })
        .await;
        attempt(async {
            assert!(!single_attempt());
        })
        .await;
    }
}
