//! Credential-free model identity paired with resolved request defaults.

use serde::{Deserialize, Serialize};

use crate::{ModelSpec, ReasoningEffort};

/// Low-precedence request values, resolved by the application or host.
///
/// Organization roles, presets and inheritance policy stay outside this value.
/// An absent effort leaves the provider's default untouched; it never means
/// [`ReasoningEffort::None`], which explicitly requests reasoning be disabled.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[non_exhaustive]
#[serde(deny_unknown_fields)]
pub struct ModelRequestDefaults {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<ReasoningEffort>,
}

impl ModelRequestDefaults {
    pub fn with_reasoning_effort(mut self, effort: ReasoningEffort) -> Self {
        self.reasoning_effort = Some(effort);
        self
    }

    pub fn is_empty(&self) -> bool {
        self.reasoning_effort.is_none()
    }
}

/// A model selection and the request defaults that belong to that selection.
///
/// The identity remains a [`ModelSpec`]. Neither value contains credentials,
/// endpoint configuration or provider-specific options. Keeping defaults with
/// their identity prevents a model or provider-account switch from retaining
/// another selection's reasoning preference.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ModelBinding {
    #[serde(flatten)]
    pub spec: ModelSpec,
    #[serde(default, skip_serializing_if = "ModelRequestDefaults::is_empty")]
    pub request_defaults: ModelRequestDefaults,
}

impl From<ModelSpec> for ModelBinding {
    fn from(model: ModelSpec) -> Self {
        Self {
            spec: model,
            request_defaults: ModelRequestDefaults::default(),
        }
    }
}

impl ModelBinding {
    pub fn with_request_defaults(mut self, defaults: ModelRequestDefaults) -> Self {
        self.request_defaults = defaults;
        self
    }

    /// Defaults apply only to the same provider account and wire model.
    pub fn defaults_for(&self, model: &ModelSpec) -> Option<ModelRequestDefaults> {
        (&self.spec == model).then_some(self.request_defaults)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_identity_only_binding_preserves_existing_model_json() {
        let json = r#"{"provider":"custom-gateway","model":"assistant-v2"}"#;
        let binding: ModelBinding = serde_json::from_str(json).unwrap();
        assert_eq!(
            binding.spec,
            ModelSpec::on("custom-gateway", "assistant-v2")
        );
        assert!(binding.request_defaults.is_empty());
        assert_eq!(serde_json::to_string(&binding).unwrap(), json);
    }

    #[test]
    fn request_defaults_round_trip_without_credentials_or_vendor_options() {
        let binding = ModelBinding::from(ModelSpec::on("custom-gateway", "assistant-v2"))
            .with_request_defaults(
                ModelRequestDefaults::default().with_reasoning_effort(ReasoningEffort::Low),
            );
        let json = serde_json::to_string(&binding).unwrap();
        assert_eq!(
            json,
            r#"{"provider":"custom-gateway","model":"assistant-v2","request_defaults":{"reasoning_effort":"low"}}"#
        );
        assert_eq!(
            serde_json::from_str::<ModelBinding>(&json).unwrap(),
            binding
        );
        let untrusted: ModelBinding = serde_json::from_value(serde_json::json!({
            "provider": "custom-gateway", "model": "assistant-v2",
            "api_key": "must-not-survive", "base_url": "https://private.example",
            "request_defaults": {"reasoning_effort": "low"}
        }))
        .unwrap();
        assert_eq!(untrusted, binding);
        assert!(!format!("{untrusted:?}").contains("must-not-survive"));
    }

    #[test]
    fn unknown_request_defaults_are_rejected_instead_of_ignored() {
        for field in ["reasoning_efoort", "driver_options", "api_key"] {
            assert!(
                serde_json::from_value::<ModelRequestDefaults>(serde_json::json!({(field): "low"}))
                    .is_err()
            );
        }
    }

    #[test]
    fn defaults_do_not_cross_model_or_provider_account_boundaries() {
        let defaults = ModelRequestDefaults::default().with_reasoning_effort(ReasoningEffort::High);
        let binding = ModelBinding::from(ModelSpec::on("east", "shared-model"))
            .with_request_defaults(defaults);
        assert_eq!(
            binding.defaults_for(&ModelSpec::on(" EAST ", "shared-model")),
            Some(defaults)
        );
        assert_eq!(
            binding.defaults_for(&ModelSpec::on("west", "shared-model")),
            None
        );
        assert_eq!(
            binding.defaults_for(&ModelSpec::on("east", "different-model")),
            None
        );
    }

    #[test]
    fn provider_default_and_explicit_reasoning_off_are_distinct() {
        assert_eq!(
            serde_json::to_value(ModelRequestDefaults::default()).unwrap(),
            serde_json::json!({})
        );
        let off = ModelRequestDefaults::default().with_reasoning_effort(ReasoningEffort::None);
        assert!(!off.is_empty());
        assert_eq!(
            serde_json::to_value(off).unwrap(),
            serde_json::json!({"reasoning_effort": "none"})
        );
    }
}
