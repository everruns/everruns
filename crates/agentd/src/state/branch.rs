//! Branch numbers for point-in-time session restore.

pub(super) fn is_zero(n: &u64) -> bool {
    *n == 0
}

/// Time in the high half keeps later restore branches ordered after earlier
/// ones; random bits keep two restores at one second distinct.
pub fn new_branch(now_ms: i64) -> u64 {
    ((now_ms.max(0) / 1000) as u64) << 32 | u64::from(rand::random::<u32>().max(1))
}
