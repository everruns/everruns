//! Deployment-level capability registration decisions. Org policy is enforced
//! by the server before a capability list reaches the worker.

use crate::runtime::{DeploymentGrade, FeatureFlagDefinition, FeatureFlagGrade};

/// Resolve a declared plugin flag. Undeclared flags default to off unless explicitly enabled.
pub fn feature_flag_available<'a>(
    flag: &str,
    definitions: impl IntoIterator<Item = &'a FeatureFlagDefinition>,
    deployment: DeploymentGrade,
) -> bool {
    match definitions
        .into_iter()
        .find(|definition| definition.name == flag)
    {
        Some(definition) => definition.grade_from_env().available(deployment),
        None => FeatureFlagGrade::from_env(
            &format!("FEATURE_{}", flag.to_ascii_uppercase()),
            FeatureFlagGrade::Off,
        )
        .available(deployment),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registration_respects_grades_and_defaults_unknown_flags_to_off() {
        let flag = FeatureFlagDefinition {
            name: "registration_test",
            label: "Test",
            description: "Test",
            grade: FeatureFlagGrade::Dev,
        };
        assert!(feature_flag_available(
            flag.name,
            [&flag],
            DeploymentGrade::Dev
        ));
        assert!(!feature_flag_available(
            flag.name,
            [&flag],
            DeploymentGrade::Prod
        ));
        assert!(!feature_flag_available(
            "unknown",
            [&flag],
            DeploymentGrade::Dev
        ));
    }
}
