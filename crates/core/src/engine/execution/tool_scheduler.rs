//! Tool execution scheduler for ActAtom.
//!
//! ActAtom receives a batch of tool calls that the model emitted in a single
//! turn. Historically every server-side call in that batch was run with a flat
//! `join_all`, i.e. unconditionally concurrent. That has two problems:
//!
//! 1. **Mutation conflicts.** Two calls that write the same shared session
//!    resource (two file edits, two SQL mutations) could interleave and race.
//! 2. **No concurrency bound.** A batch of N calls fans out to N in-flight
//!    executions with no cap, which can overwhelm providers, pools, or the box.
//!
//! This module decides *how* the batch runs, based on per-tool metadata
//! (`ToolHints`), while leaving *what each call does* to the caller:
//!
//! - Calls that share a non-empty
//!   [`ToolHints::concurrency_class`](everruns_contracts::tool_types::ToolHints::concurrency_class)
//!   are
//!   serialized in arrival order; calls in different classes (or with no class)
//!   run concurrently. Read-only tools declare no class and always parallelize.
//! - A global concurrency cap bounds the number of simultaneously executing
//!   calls (configurable via `EVERRUNS_ACT_MAX_TOOL_CONCURRENCY`).
//! - The model/runtime can force fully sequential execution via
//!   `serialize_all` (wired to the request's
//!   `parallel_tool_calls = false`).
//!
//! CPU-offload of individual heavy tools is intentionally *not* handled here:
//! it belongs to the per-call execution future (see ActAtom's
//! `execute_single_tool`, which spawns `cpu_bound` tools onto their own task).
//! Keeping that concern out of the scheduler lets the scheduler operate on
//! borrowed, non-`'static` futures.

use std::future::Future;
use std::sync::Arc;

use futures::future::join_all;
use tokio::sync::{Semaphore, watch};

use super::act::ToolCallResult;
use crate::engine::tool_types::{ToolCall, ToolResult};

/// Default cap on simultaneously executing tool calls within a single act.
///
/// Chosen to comfortably cover normal fan-out (handfuls of parallel reads or
/// subagent spawns) while protecting shared resources from pathological
/// batches. Override per-process with `EVERRUNS_ACT_MAX_TOOL_CONCURRENCY`.
pub const DEFAULT_MAX_TOOL_CONCURRENCY: usize = 32;

/// Resolve the effective tool concurrency cap, honoring the
/// `EVERRUNS_ACT_MAX_TOOL_CONCURRENCY` env override (clamped to >= 1).
pub fn configured_max_tool_concurrency() -> usize {
    std::env::var("EVERRUNS_ACT_MAX_TOOL_CONCURRENCY")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .map(|v| v.max(1))
        .unwrap_or(DEFAULT_MAX_TOOL_CONCURRENCY)
}

/// Default cap on server tool calls executed from a single model response.
///
/// THREAT[TM-AGENT-007]: the concurrency cap above only bounds how many calls
/// run at once, so one response with thousands of calls still ran all of them.
/// Calls past this cap get an error result and never run, which tells the
/// model to split the work across turns. Override per-process with
/// `EVERRUNS_ACT_MAX_TOOL_CALLS`.
pub const DEFAULT_MAX_TOOL_CALLS_PER_ACT: usize = 64;

/// Resolve the effective per-act tool call cap, honoring the
/// `EVERRUNS_ACT_MAX_TOOL_CALLS` env override (clamped to >= 1).
pub fn configured_max_tool_calls_per_act() -> usize {
    std::env::var("EVERRUNS_ACT_MAX_TOOL_CALLS")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .map(|v| v.max(1))
        .unwrap_or(DEFAULT_MAX_TOOL_CALLS_PER_ACT)
}

/// Split a batch at the configured per-act cap: the calls to execute, and an
/// error result for every call past the cap. Rejected calls emit no events,
/// like rate-limited ones, so no started/completed pair is left unmatched.
pub(super) fn split_at_call_cap(tool_calls: Vec<ToolCall>) -> (Vec<ToolCall>, Vec<ToolCallResult>) {
    split_at_cap(tool_calls, configured_max_tool_calls_per_act())
}

fn split_at_cap(mut tool_calls: Vec<ToolCall>, cap: usize) -> (Vec<ToolCall>, Vec<ToolCallResult>) {
    if tool_calls.len() <= cap {
        return (tool_calls, Vec::new());
    }
    let total = tool_calls.len();
    let rejected = tool_calls
        .split_off(cap)
        .into_iter()
        .map(|tool_call| {
            let error = format!(
                "Not executed: this response requested {total} tool calls and at most {cap} run per response. Request the remaining calls in a later turn."
            );
            ToolCallResult {
                result: ToolResult {
                    tool_call_id: tool_call.id.clone(),
                    error: Some(error),
                    ..ToolResult::error("")
                },
                tool_call,
                success: false,
                status: "error".to_string(),
                connection_required: None,
                determinism_fatal: None,
            }
        })
        .collect();
    (tool_calls, rejected)
}

// Every reservation participates, including unclassified jobs. The single
// receiver lives in the admission future and then its guard. Dropping either
// closes this slot, even if the job was cancelled before it was first polled.
struct Reservation {
    class: Option<String>,
    serial: bool,
    done: watch::Sender<()>,
}

impl Reservation {
    fn conflicts(&self, earlier: &Self) -> bool {
        self.serial || earlier.serial || (self.class.is_some() && self.class == earlier.class)
    }
}

/// A turn that has outstanding provider jobs shares their permits and
/// concurrency classes with subsequent Act batches. The protocol still owns
/// delivery, deadlines and its private journal.
pub(crate) struct ToolScheduler {
    permits: Arc<Semaphore>,
    queue: Arc<std::sync::Mutex<Vec<Arc<Reservation>>>>,
}

impl Default for ToolScheduler {
    fn default() -> Self {
        Self::new(configured_max_tool_concurrency())
    }
}

impl ToolScheduler {
    pub(crate) fn new(limit: usize) -> Self {
        Self {
            permits: Arc::new(Semaphore::new(limit.max(1))),
            queue: Default::default(),
        }
    }

    /// Reserve class order before spawning. Dropping even an unpolled
    /// reservation releases its slot without bypassing earlier calls.
    pub(crate) fn reserve(
        &self,
        class: Option<&str>,
        serial: bool,
    ) -> impl Future<Output = Admission> + Send + use<> {
        let (done, alive) = watch::channel(());
        let slot = Arc::new(Reservation {
            class: class.filter(|name| !name.is_empty()).map(str::to_owned),
            serial,
            done,
        });
        let queue = self.queue.clone();
        {
            let mut pending = queue.lock().unwrap_or_else(|e| e.into_inner());
            pending.retain(|job| !job.done.is_closed());
            pending.push(slot.clone());
        }
        let permits = self.permits.clone();
        async move {
            // Wait on one predecessor at a time. This keeps the queue linear
            // in the batch size and does not hold a lock while waiting.
            loop {
                let prior = queue
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .iter()
                    .take_while(|job| !Arc::ptr_eq(job, &slot))
                    .find(|job| slot.conflicts(job) && !job.done.is_closed())
                    .cloned();
                let Some(prior) = prior else { break };
                prior.done.closed().await;
            }
            // THREAT[TM-DOS-015]: wait for the class before taking capacity.
            #[expect(
                clippy::expect_used,
                reason = "the private scheduler semaphore is never closed"
            )]
            let permit = permits.acquire_owned().await.expect("scheduler closed");
            Admission {
                _permit: permit,
                _alive: alive,
            }
        }
    }

    pub(super) async fn schedule<R, F: Future<Output = R>>(
        &self,
        n: usize,
        classes: &[Option<String>],
        serial: bool,
        run: impl Fn(usize) -> F,
    ) -> Vec<R> {
        // join_all preserves the original call order, including missing classes.
        let run = &run;
        join_all((0..n).map(|index| {
            let admission = self.reserve(classes.get(index).and_then(Option::as_deref), serial);
            async move {
                let _permit = admission.await;
                run(index).await
            }
        }))
        .await
    }
}

pub(crate) struct Admission {
    _permit: tokio::sync::OwnedSemaphorePermit,
    _alive: watch::Receiver<()>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[tokio::test]
    async fn cancelled_reservation_keeps_class_order_across_batches() {
        let scheduler = ToolScheduler::new(2);
        let first = scheduler.reserve(Some("fs"), false).await;
        let middle = scheduler.reserve(Some("fs"), false);
        drop(middle);
        let classes = [Some("fs".to_string())];
        let batch = scheduler.schedule(1, &classes, false, |_| async {});
        futures::pin_mut!(batch);
        assert!(futures::poll!(&mut batch).is_pending());
        drop(first);
        batch.await;
    }

    #[tokio::test]
    async fn serial_mode_is_a_barrier_across_batches_and_native_jobs() {
        let scheduler = ToolScheduler::new(8);
        let named = scheduler.reserve(Some("fs"), false).await;
        let unclassified = scheduler.reserve(None, false).await;
        let barrier = scheduler.reserve(Some("sql"), true);
        let later_named = scheduler.reserve(Some("net"), false);
        let later_unclassified = scheduler.reserve(None, false);
        futures::pin_mut!(barrier, later_named, later_unclassified);
        // A later job may be polled before the serial job even starts.
        assert!(futures::poll!(&mut later_named).is_pending());
        assert!(futures::poll!(&mut barrier).is_pending());
        drop(named);
        assert!(futures::poll!(&mut barrier).is_pending());
        drop(unclassified);
        let exclusive = barrier.await;
        assert!(futures::poll!(&mut later_unclassified).is_pending());
        assert!(futures::poll!(&mut later_named).is_pending());
        drop(exclusive);
        let _both = futures::join!(later_named, later_unclassified);
    }

    fn calls(n: usize) -> Vec<ToolCall> {
        (0..n)
            .map(|i| ToolCall {
                id: format!("c{i}"),
                name: "t".to_string(),
                arguments: serde_json::json!({}),
            })
            .collect()
    }

    #[test]
    fn batch_within_the_cap_runs_whole() {
        let (kept, rejected) = split_at_cap(calls(3), 3);
        assert_eq!(kept.len(), 3);
        assert!(rejected.is_empty());
    }

    #[test]
    fn calls_past_the_cap_get_an_error_result_each() {
        let (kept, rejected) = split_at_cap(calls(5), 3);
        assert_eq!(
            kept.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(),
            ["c0", "c1", "c2"]
        );
        assert_eq!(rejected.len(), 2);
        for (result, id) in rejected.iter().zip(["c3", "c4"]) {
            assert_eq!(result.tool_call.id, id);
            assert_eq!(result.result.tool_call_id, id);
            assert!(!result.success);
            assert_eq!(result.status, "error");
            let error = result.result.error.as_deref().unwrap_or_default();
            assert!(error.contains("requested 5 tool calls"), "{error}");
            assert!(error.contains("at most 3"), "{error}");
        }
    }

    /// Records start/finish ordering so tests can assert on concurrency.
    #[derive(Default)]
    struct Tracker {
        in_flight: AtomicUsize,
        max_in_flight: AtomicUsize,
        events: Mutex<Vec<String>>,
    }

    impl Tracker {
        fn enter(&self, label: &str) {
            let now = self.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
            self.max_in_flight.fetch_max(now, Ordering::SeqCst);
            self.events.lock().unwrap().push(format!("start:{label}"));
        }
        fn exit(&self, label: &str) {
            self.in_flight.fetch_sub(1, Ordering::SeqCst);
            self.events.lock().unwrap().push(format!("end:{label}"));
        }
    }

    #[tokio::test]
    async fn preserves_input_order() {
        let classes = vec![None, None, None];
        let results = ToolScheduler::default()
            .schedule(3, &classes, false, |i| async move { i * 10 })
            .await;
        assert_eq!(results, vec![0, 10, 20]);
    }

    #[tokio::test]
    async fn distinct_classes_run_concurrently() {
        let tracker = Arc::new(Tracker::default());
        // Three class-less calls => three singleton groups => full parallelism.
        let classes = vec![None, None, None];
        let t = tracker.clone();
        ToolScheduler::default()
            .schedule(3, &classes, false, |i| {
                let t = t.clone();
                async move {
                    t.enter(&i.to_string());
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                    t.exit(&i.to_string());
                }
            })
            .await;
        assert_eq!(tracker.max_in_flight.load(Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn same_class_serializes_in_arrival_order() {
        let tracker = Arc::new(Tracker::default());
        // All three share a class => must run one at a time, in order 0,1,2.
        let classes = vec![
            Some("fs".to_string()),
            Some("fs".to_string()),
            Some("fs".to_string()),
        ];
        let t = tracker.clone();
        ToolScheduler::default()
            .schedule(3, &classes, false, |i| {
                let t = t.clone();
                async move {
                    t.enter(&i.to_string());
                    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                    t.exit(&i.to_string());
                }
            })
            .await;
        assert_eq!(tracker.max_in_flight.load(Ordering::SeqCst), 1);
        let events = tracker.events.lock().unwrap().clone();
        assert_eq!(
            events,
            vec!["start:0", "end:0", "start:1", "end:1", "start:2", "end:2"]
        );
    }

    #[tokio::test]
    async fn mixed_classes_serialize_within_parallelize_across() {
        let tracker = Arc::new(Tracker::default());
        // Two "fs" calls (serialized) + two class-less calls (parallel).
        // Peak concurrency should be 3: one fs + two free.
        let classes = vec![Some("fs".to_string()), None, Some("fs".to_string()), None];
        let t = tracker.clone();
        ToolScheduler::default()
            .schedule(4, &classes, false, |i| {
                let t = t.clone();
                async move {
                    t.enter(&i.to_string());
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                    t.exit(&i.to_string());
                }
            })
            .await;
        assert_eq!(tracker.max_in_flight.load(Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn global_cap_bounds_concurrency() {
        let tracker = Arc::new(Tracker::default());
        let classes = vec![None; 10];
        let t = tracker.clone();
        ToolScheduler::new(2)
            .schedule(10, &classes, false, |i| {
                let t = t.clone();
                async move {
                    t.enter(&i.to_string());
                    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                    t.exit(&i.to_string());
                }
            })
            .await;
        assert!(tracker.max_in_flight.load(Ordering::SeqCst) <= 2);
    }

    #[tokio::test]
    async fn shorter_classes_slice_schedules_all_calls() {
        // A `classes` slice shorter than `n` must not drop calls: missing
        // entries are treated as "no class" and every index still runs.
        let classes = vec![Some("ws".to_string())]; // len 1, but n = 3
        let results = ToolScheduler::default()
            .schedule(3, &classes, false, |i| async move { i })
            .await;
        assert_eq!(results, vec![0, 1, 2]);
    }

    #[tokio::test]
    async fn serialize_all_ignores_classes() {
        let tracker = Arc::new(Tracker::default());
        let classes = vec![None, None, None];
        let t = tracker.clone();
        let results = ToolScheduler::new(8)
            .schedule(3, &classes, true, |i| {
                let t = t.clone();
                async move {
                    t.enter(&i.to_string());
                    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                    t.exit(&i.to_string());
                    i
                }
            })
            .await;
        assert_eq!(results, vec![0, 1, 2]);
        assert_eq!(tracker.max_in_flight.load(Ordering::SeqCst), 1);
    }
}

#[cfg(test)]
#[path = "act_call_cap_tests.rs"]
mod act_call_cap_tests;

#[cfg(test)]
#[path = "act_connection_required_tests.rs"]
mod act_connection_required_tests;
