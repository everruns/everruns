//! Data plane v2 is the only data plane an install runs. `--data-plane`
//! stays only to refuse `v1` with a pointer, not an unknown-flag error.

use anyhow::{Result, bail};

/// Where the upgrade notes for organizations still on v1 live.
pub(crate) const MOVE_NOTES: &str =
    "https://everruns.com/docs/sre/agentd/#move-organizations-from-v1";

/// Refuse a `--data-plane` value other than `v2`.
///
/// Decision: data plane v1 (the workers' runtime) is deprecated and new
/// organizations can no longer be put there. Organizations an older install
/// already ran on v1 keep running on the workers until they are moved.
pub(crate) fn check_data_plane_flag(flag: Option<&str>) -> Result<()> {
    match flag.map(|v| v.trim().to_ascii_lowercase()) {
        None => Ok(()),
        Some(v) if v == "v2" => Ok(()),
        Some(v) if v == "v1" => bail!(
            "data plane v1 is deprecated and can no longer be selected: installs run data plane v2. \
             Organizations already on v1 keep running; to move them see {MOVE_NOTES}"
        ),
        Some(v) => bail!("unknown data plane {v:?}: installs run data plane v2"),
    }
}

/// Whether a saved choice from an older CLI put new organizations on v1.
pub(crate) fn saved_v1(saved: Option<&str>) -> bool {
    saved.is_some_and(|v| v.trim().eq_ignore_ascii_case("v1"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_v2_is_accepted() {
        assert!(check_data_plane_flag(None).is_ok());
        assert!(check_data_plane_flag(Some("v2")).is_ok());
        assert!(check_data_plane_flag(Some(" V2 ")).is_ok());
        let err = check_data_plane_flag(Some("v1")).unwrap_err().to_string();
        assert!(
            err.contains("deprecated") && err.contains(MOVE_NOTES),
            "{err}"
        );
        assert!(check_data_plane_flag(Some("v3")).is_err());
    }

    #[test]
    fn a_saved_v1_choice_is_recognised() {
        assert!(saved_v1(Some("v1")));
        assert!(saved_v1(Some("V1")));
        assert!(!saved_v1(Some("v2")));
        assert!(!saved_v1(None));
    }
}
