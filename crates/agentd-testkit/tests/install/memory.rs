//! Failure-only memory context for the standalone install fixtures.

use serde_json::{Value, json};

pub(super) const MEMORY_BUDGET_MB: u64 = 256;

pub(super) fn memory_context() -> Value {
    let (measured, detected_limit) = everruns_agentd::memwatch::reading(0);
    let (cgroup_working, cgroup_limit) = everruns_agentd::memwatch::working();
    let test_threads = std::env::args().find_map(|argument| {
        argument
            .strip_prefix("--test-threads=")
            .and_then(|value| value.parse::<usize>().ok())
    });
    json!({
        "fixture_budget_bytes": MEMORY_BUDGET_MB << 20,
        "configured_limit_bytes": 0,
        "measured_bytes": measured,
        "detected_limit_bytes": detected_limit,
        "effective_pressure_limit_bytes": everruns_agentd::pressure::limit_bytes(0, MEMORY_BUDGET_MB << 20),
        "cgroup_working_bytes": cgroup_working,
        "cgroup_limit_bytes": cgroup_limit,
        "own_cgroup": std::fs::read_to_string("/proc/self/cgroup").ok(),
        "process_rss": std::fs::read_to_string("/proc/self/status").ok()
            .and_then(|status| status.lines().find(|line| line.starts_with("VmRSS:")).map(str::to_owned)),
        "explicit_harness_threads": test_threads,
        "environment_test_threads": std::env::var("RUST_TEST_THREADS").ok()
            .and_then(|value| value.parse::<usize>().ok()),
        "available_parallelism": std::thread::available_parallelism().ok().map(|count| count.get()),
    })
}
