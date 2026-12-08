//! Shard protocol versions. A release must decode a version before it may
//! advertise support for writing it; the replicated active version is a
//! separate decision made after every voter has upgraded.

use std::io;

use crate::state::ShardState;

pub const MIN_PROTOCOL_VERSION: u32 = 1;
pub const MAX_PROTOCOL_VERSION: u32 = 4;

/// Raft peers advertise their readable range on requests and responses.
/// The active write version is separately committed in `ShardState`.
pub const HEADER: &str = "x-agentd-protocol";

pub fn supported_range() -> String {
    format!("{MIN_PROTOCOL_VERSION}-{MAX_PROTOCOL_VERSION}")
}

/// A missing or malformed advertisement cannot authorize a format ratchet.
pub fn supports(header: Option<&str>, version: u32) -> bool {
    let Some((min, max)) = header.and_then(|value| value.split_once('-')) else {
        return false;
    };
    match (min.parse::<u32>(), max.parse::<u32>()) {
        (Ok(min), Ok(max)) => min > 0 && min <= version && version <= max,
        _ => false,
    }
}

pub const fn version_one() -> u32 {
    1
}

pub fn is_zero(version: &u32) -> bool {
    *version == 0
}

impl ShardState {
    pub fn active_protocol_version(&self) -> u32 {
        self.active_protocol_version.max(version_one())
    }
}

pub fn ensure_supported(active: u32) -> io::Result<()> {
    // Older snapshots have no version field. Zero is their in-memory default.
    let active = active.max(version_one());
    if !(MIN_PROTOCOL_VERSION..=MAX_PROTOCOL_VERSION).contains(&active) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "shard protocol version {active} is outside this binary's supported range {MIN_PROTOCOL_VERSION}..={MAX_PROTOCOL_VERSION}"
            ),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn malformed_or_missing_peer_range_cannot_ratchet() {
        for range in [
            None,
            Some(""),
            Some("1"),
            Some("2-1"),
            Some("1-x"),
            Some("0-2"),
        ] {
            assert!(!super::supports(range, 2));
        }
        assert!(!super::supports(Some("1-1"), 2));
        assert!(super::supports(Some("1-2"), 2));
    }
}
