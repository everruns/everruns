//! Failure-only memory context for the standalone install fixtures.

use serde_json::{Value, json};

/// Outside a container a node measures its whole process, and here every test
/// starts installs in the same one: together they reach 280-330 MB. At a
/// 256 MB budget the shard refuses sessions from 314 MB, so whichever test
/// came late in a run could fail with 429.
pub(super) const MEMORY_BUDGET_MB: u64 = 1024;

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
