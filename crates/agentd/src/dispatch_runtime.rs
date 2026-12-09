//! Fresh executor capability observations belong to this shard leader term.
//! Credits describe immediate availability; declared capacity also counts busy
//! executors, provided their heartbeat/poll keeps the observation fresh.
use super::*;
const MAX_OBSERVED: usize = 4096;
pub(crate) const RUNTIME_EXECUTOR_FRESH: Duration = Duration::from_secs(60);
#[derive(Default)]
pub(super) struct RuntimeExecutors {
    term: Option<u64>,
    rows: HashMap<ExecutorId, Observation>,
}
struct Observation {
    at: Instant,
    supported: bool,
    capacity: usize,
    quarantine: bool,
}
impl Dispatch {
    pub(crate) fn observe_runtime_executor(
        &self,
        term: u64,
        executor: ExecutorId,
        supported: bool,
        capacity: usize,
        quarantine: bool,
    ) {
        self.observe_runtime_executor_at(
            term,
            executor,
            supported,
            capacity,
            quarantine,
            Instant::now(),
        );
    }
    fn observe_runtime_executor_at(
        &self,
        term: u64,
        executor: ExecutorId,
        supported: bool,
        capacity: usize,
        quarantine: bool,
        now: Instant,
    ) {
        let mut observed = self.runtime_executors.lock();
        if observed.term != Some(term) {
            observed.term = Some(term);
            observed.rows.clear();
        }
        observed
            .rows
            .retain(|_, row| now.saturating_duration_since(row.at) < RUNTIME_EXECUTOR_FRESH);
        if !observed.rows.contains_key(&executor) && observed.rows.len() >= MAX_OBSERVED {
            if let Some(oldest) = observed
                .rows
                .iter()
                .min_by_key(|(_, row)| row.at)
                .map(|(id, _)| *id)
            {
                observed.rows.remove(&oldest);
            }
        }
        observed.rows.insert(
            executor,
            Observation {
                at: now,
                supported,
                capacity,
                quarantine,
            },
        );
    }
    pub(crate) fn runtime_executor_ready(&self, term: u64) -> bool {
        self.runtime_executor_ready_at(term, Instant::now())
    }
    fn runtime_executor_ready_at(&self, term: u64, now: Instant) -> bool {
        let observed = self.runtime_executors.lock();
        observed.term == Some(term)
            && observed.rows.values().any(|row| {
                row.supported
                    && row.capacity > 0
                    && !row.quarantine
                    && now.saturating_duration_since(row.at) < RUNTIME_EXECUTOR_FRESH
            })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn old_only_new_busy_and_expired_executors_are_distinguished() {
        let dispatch = Dispatch::default();
        let now = Instant::now();
        assert!(!dispatch.runtime_executor_ready_at(7, now));
        dispatch.observe_runtime_executor_at(7, 1, false, 64, false, now);
        assert!(!dispatch.runtime_executor_ready_at(7, now));
        // Capacity comes from registration; no free credit/pull is required.
        dispatch.observe_runtime_executor_at(7, 2, true, 32, false, now);
        assert_eq!(dispatch.free_credits(), 0);
        assert!(dispatch.runtime_executor_ready_at(7, now));
        assert!(!dispatch.runtime_executor_ready_at(7, now + RUNTIME_EXECUTOR_FRESH));
        dispatch.observe_runtime_executor_at(7, 2, true, 0, false, now);
        assert!(!dispatch.runtime_executor_ready_at(7, now));
        dispatch.observe_runtime_executor_at(7, 2, true, 1, true, now);
        assert!(
            !dispatch.runtime_executor_ready_at(7, now),
            "quarantine cannot serve ordinary definitions"
        );
    }
    #[test]
    fn same_node_re_election_needs_a_new_term_receipt_and_downgrade_closes_support() {
        let dispatch = Dispatch::default();
        let now = Instant::now();
        dispatch.observe_runtime_executor_at(7, 1, true, 32, false, now);
        assert!(dispatch.runtime_executor_ready_at(7, now));
        assert!(!dispatch.runtime_executor_ready_at(8, now));
        dispatch.observe_runtime_executor_at(8, 2, false, 32, false, now);
        assert!(!dispatch.runtime_executor_ready_at(8, now));
        dispatch.observe_runtime_executor_at(8, 1, true, 32, false, now);
        assert!(dispatch.runtime_executor_ready_at(8, now));
        dispatch.observe_runtime_executor_at(8, 1, false, 32, false, now);
        assert!(!dispatch.runtime_executor_ready_at(8, now));
    }
    #[test]
    fn observation_storage_is_bounded_and_expired_entries_are_removed() {
        let dispatch = Dispatch::default();
        let now = Instant::now();
        for id in 0..MAX_OBSERVED as u64 + 10 {
            dispatch.observe_runtime_executor_at(1, id, false, 1, false, now);
        }
        assert_eq!(dispatch.runtime_executors.lock().rows.len(), MAX_OBSERVED);
        dispatch.observe_runtime_executor_at(1, 9000, true, 1, false, now + RUNTIME_EXECUTOR_FRESH);
        assert_eq!(dispatch.runtime_executors.lock().rows.len(), 1);
        assert!(dispatch.runtime_executor_ready_at(1, now + RUNTIME_EXECUTOR_FRESH));
    }
}
