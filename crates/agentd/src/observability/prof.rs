//! Diagnostic latency accounting (AGENTD_PROF=1), logged/reset on a call after 20 seconds.
use std::collections::HashMap;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

// Zero, powers of two microseconds through 2^63, then an overflow bucket.
const BUCKETS: usize = 66;
const MAX_NAMES: usize = 32;
const OTHER: &str = "<other_names>";

struct Samples {
    calls: u64,
    total_us: u64,
    max_us: u64,
    observations: u64,
    buckets: [u64; BUCKETS],
    saturated: bool,
}

impl Default for Samples {
    fn default() -> Self {
        Self {
            calls: 0,
            total_us: 0,
            max_us: 0,
            observations: 0,
            buckets: [0; BUCKETS],
            saturated: false,
        }
    }
}

impl Samples {
    fn add(&mut self, elapsed: Duration, calls: u64) {
        self.calls = self.calls.saturating_add(calls);
        self.total_us = self
            .total_us
            .saturating_add(elapsed.as_micros().min(u64::MAX as u128) as u64);
        if self.observations == u64::MAX {
            self.saturated = true;
            return;
        }
        // Round up so a sub-microsecond tail cannot exceed its reported bound.
        let us = elapsed.as_nanos().div_ceil(1000).min(u64::MAX as u128) as u64;
        self.max_us = self.max_us.max(us);
        let bucket = if us == 0 {
            0
        } else {
            1 + (u64::BITS - (us - 1).leading_zeros()) as usize
        };
        self.observations += 1;
        self.buckets[bucket] += 1;
    }

    /// Nearest-rank p99 upper bound, not an exact percentile. None means no
    /// samples, a saturated count, or a p99 in the open-ended overflow bucket.
    fn p99_upper_us(&self) -> Option<u64> {
        if self.observations == 0 || self.saturated {
            return None;
        }
        let rank = (self.observations as u128 * 99).div_ceil(100) as u64;
        let mut through = 0u64;
        for (bucket, count) in self.buckets.iter().enumerate() {
            through = through.saturating_add(*count);
            if through >= rank {
                return match bucket {
                    0 => Some(0),
                    index if index == BUCKETS - 1 => None,
                    _ => Some(1 << (bucket - 1)),
                };
            }
        }
        None
    }
}

/// At most 32 named histograms plus one aggregate for additional names.
struct Table {
    logged: Instant,
    entries: HashMap<&'static str, Samples>,
}

impl Table {
    fn add(&mut self, name: &'static str, elapsed: Duration, calls: u64) {
        let name = if self.entries.len() >= MAX_NAMES && !self.entries.contains_key(name) {
            OTHER
        } else {
            name
        };
        self.entries.entry(name).or_default().add(elapsed, calls);
    }
}

static TABLE: LazyLock<parking_lot::Mutex<Table>> = LazyLock::new(|| {
    parking_lot::Mutex::new(Table {
        logged: Instant::now(),
        entries: HashMap::new(),
    })
});
static ON: LazyLock<bool> = LazyLock::new(|| std::env::var_os("AGENTD_PROF").is_some());

pub fn add(name: &'static str, started: Instant, n: u64) {
    if !*ON {
        return;
    }
    let elapsed = started.elapsed();
    let mut t = TABLE.lock();
    t.add(name, elapsed, n);
    if t.logged.elapsed() > Duration::from_secs(20) {
        t.logged = Instant::now();
        let mut v: Vec<_> = t
            .entries
            .drain()
            .map(|(name, e)| {
                let upper = e.p99_upper_us();
                (
                    name,
                    e.calls,
                    e.total_us / 1000,
                    e.total_us.checked_div(e.calls).unwrap_or(0),
                    e.observations,
                    upper,
                    e.max_us,
                )
            })
            .collect();
        v.sort_by_key(|v| std::cmp::Reverse(v.2));
        tracing::info!(target: "everruns_agentd::prof", ?v,
            "latency (name, calls, total ms, avg us, timed observations, p99 upper us, max us rounded up; None is unavailable/open-ended)");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nearest_rank_uses_timed_observations_instead_of_batch_item_count() {
        let mut samples = Samples::default();
        for _ in 0..98 {
            samples.add(Duration::from_micros(3), 1000);
        }
        samples.add(Duration::from_micros(5), 0);
        samples.add(Duration::from_micros(100), 1);
        assert_eq!(samples.observations, 100);
        assert_eq!(samples.calls, 98_001);
        assert_eq!(samples.total_us, 399);
        assert_eq!(samples.max_us, 100);
        assert_eq!(samples.p99_upper_us(), Some(8));
        assert_eq!(samples.buckets.iter().sum::<u64>(), 100);
    }

    #[test]
    fn bounds_cover_zero_submicroseconds_and_power_of_two_edges() {
        for (elapsed, upper) in [
            (Duration::ZERO, Some(0)),
            (Duration::from_nanos(1), Some(1)),
            (Duration::from_nanos(1001), Some(2)),
            (Duration::from_micros(8), Some(8)),
            (Duration::from_micros(1 << 63), Some(1 << 63)),
            (Duration::from_nanos(8001), Some(16)),
        ] {
            let mut samples = Samples::default();
            assert_eq!(samples.p99_upper_us(), None);
            samples.add(elapsed, 1);
            assert_eq!(samples.p99_upper_us(), upper);
            assert!(elapsed.as_nanos() <= upper.unwrap() as u128 * 1000);
        }
    }

    #[test]
    fn clamped_durations_and_saturated_counts_never_claim_a_finite_bound() {
        let mut samples = Samples::default();
        samples.add(Duration::MAX, u64::MAX);
        samples.add(Duration::from_micros(1), 1);
        assert_eq!(samples.calls, u64::MAX);
        assert_eq!(samples.total_us, u64::MAX);
        assert_eq!(samples.observations, 2);
        assert_eq!(samples.p99_upper_us(), None);
        samples.observations = u64::MAX;
        samples.add(Duration::ZERO, 0);
        assert_eq!(samples.observations, u64::MAX);
        assert!(samples.saturated);
        assert_eq!(samples.p99_upper_us(), None);
    }

    #[test]
    fn excess_names_share_one_bounded_histogram() {
        let mut full = Table {
            logged: Instant::now(),
            entries: HashMap::new(),
        };
        const NAMES: [&str; MAX_NAMES] = [
            "0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11", "12", "13", "14", "15",
            "16", "17", "18", "19", "20", "21", "22", "23", "24", "25", "26", "27", "28", "29",
            "30", "31",
        ];
        for name in NAMES {
            full.add(name, Duration::from_micros(1), 1);
        }
        full.add("new-site", Duration::from_micros(5), 1);
        full.add("another-site", Duration::from_micros(9), 1);
        full.add("0", Duration::from_micros(1), 1);
        assert_eq!(full.entries.len(), MAX_NAMES + 1);
        assert_eq!(full.entries[OTHER].observations, 2);
        assert_eq!(full.entries["0"].observations, 2);
        assert_eq!(full.entries[OTHER].p99_upper_us(), Some(16));
    }
}
