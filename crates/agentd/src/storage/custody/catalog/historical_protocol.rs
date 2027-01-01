//! Recovery conversion, not a running-fleet ratchet. The independently
//! witnessed newest prefix has already committed the destination version.
//! Only the data-neutral 5 -> 6 conversion is qualified here. Earlier formats
//! remain refused, as do backwards/unknown versions.
use crate::state::{Command, Response, ShardState};
pub(super) fn retain_committed(state: &mut ShardState, committed: u32) -> anyhow::Result<()> {
    let previous = state.active_protocol_version();
    if previous == committed {
        return Ok(());
    }
    anyhow::ensure!(
        (previous, committed) == (5, 6),
        "historical native point crosses a committed protocol change; separately qualified conversion required"
    );
    let members = state.membership.nodes().map(|(id, _)| *id).collect();
    let mut changes = Vec::new();
    let response = state.apply(
        Command::BumpProtocol {
            version: 6,
            members,
        },
        &mut changes,
    );
    anyhow::ensure!(
        matches!(response, Response::Ok)
            && changes.is_empty()
            && state.active_protocol_version() == 6,
        "historical protocol conversion refused"
    );
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn five_to_committed_six_changes_only_protocol_and_never_ratchets_other_formats() {
        let mut state = ShardState {
            active_protocol_version: 5,
            clock_ms: 123,
            ..Default::default()
        };
        state.sessions.insert(
            everruns_contracts::typed_id::SessionId::new(),
            Default::default(),
        );
        let mut expected = serde_json::to_value(&state).unwrap();
        expected["active_protocol_version"] = 6.into();
        retain_committed(&mut state, 6).unwrap();
        assert_eq!(serde_json::to_value(&state).unwrap(), expected);
        retain_committed(&mut state, 6).unwrap();
        for (old, new) in [(4, 6), (4, 5), (6, 5), (5, 7)] {
            state.active_protocol_version = old;
            let before = serde_json::to_value(&state).unwrap();
            assert!(retain_committed(&mut state, new).is_err());
            assert_eq!(serde_json::to_value(&state).unwrap(), before);
        }
    }
}
