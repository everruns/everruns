//! The control plane's background jobs (agent triggers, scheduled channels,
//! the lease sweep), which run from the durable queue on the server's own
//! cluster job pool. Decision (2026-12-10, data plane v1 retired): there are
//! no separate workers to check any more, so this area reports only what
//! the queue says about those jobs.

use super::{Findings, plural};
use crate::domains::system::doctor::{CheckArea, DoctorCheck, SystemDoctor};
use everruns_durable::CircuitState;

const AREA: CheckArea = CheckArea::Workers;

pub(super) async fn run(doctor: &SystemDoctor) -> Findings {
    let mut found = Findings::default();
    let Some(store) = doctor.workflow_store.as_ref() else {
        return found;
    };
    if let Ok(health) = store.get_system_health().await {
        found.check(dead_letter_check(health.dlq_size));
    }
    if let Ok(breakers) = store.list_circuit_breakers().await {
        let open: Vec<String> = breakers
            .into_iter()
            .filter(|breaker| breaker.state == CircuitState::Open)
            .map(|breaker| breaker.key)
            .collect();
        found.check(circuit_check(&open));
    }
    found
}

fn dead_letter_check(size: usize) -> DoctorCheck {
    let check = DoctorCheck::new(AREA, "workers.dead_letters", "Failed tasks");
    if size == 0 {
        check.ok("No task has failed permanently.")
    } else {
        check
            .warning(format!(
                "{} failed permanently and wait in the dead-letter queue.",
                plural(size, "task has", "tasks have")
            ))
            .why("Whatever those tasks were doing did not happen.")
            .fix("Review them on the Queues page, then retry or discard them.")
    }
}

fn circuit_check(open: &[String]) -> DoctorCheck {
    let check = DoctorCheck::new(AREA, "workers.circuit_breakers", "Circuit breakers");
    if open.is_empty() {
        check.ok("No circuit breaker is open.")
    } else {
        check
            .warning(format!(
                "{} open: {}.",
                plural(open.len(), "circuit breaker is", "circuit breakers are"),
                open.join(", ")
            ))
            .why("Calls behind an open breaker fail fast until it closes.")
            .fix("Find why the protected calls fail; the breaker closes once they succeed.")
    }
}
