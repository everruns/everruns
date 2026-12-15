use crate::engine::message::{RuntimeMessage, RuntimeMessageRole};
use crate::engine::tool_context::ReasoningEffortHandle;
use everruns_contracts::DriverId;

impl super::ReasonAtom {
    pub(super) fn stream_stall_timeout(
        &self,
        driver: &dyn everruns_contracts::ChatDriver,
        config: &everruns_contracts::LlmCallConfig,
    ) -> std::time::Duration {
        self.provider_stall_timeout
            .or_else(|| driver.stream_stall_timeout(config))
            .unwrap_or(std::time::Duration::from_secs(120))
    }
}

/// Whether the turn streams incremental output: the triggering input's
/// `output_streaming` hint, else the session's, else on for direct agents
/// only. Resolved from host/session defaults and the triggering input, never
/// inferred from whether an SSE socket is open.
pub(super) fn output_streaming(
    assembled: &crate::runtime_context::AssembledTurnContext,
    input_message_id: crate::engine::typed_id::MessageId,
) -> bool {
    assembled
        .messages
        .iter()
        .find(|message| message.id == input_message_id)
        .and_then(|message| message.controls.as_ref())
        .and_then(|controls| controls.hints.as_ref())
        .and_then(|hints| hints.get("output_streaming"))
        .and_then(serde_json::Value::as_bool)
        .or(assembled.snapshot.output_streaming)
        .unwrap_or(!assembled.turn_agent.communication.is_explicit())
}

pub(super) struct RequestControls {
    pub(super) reasoning_effort: Option<everruns_contracts::ReasoningEffort>,
    pub(super) speed: Option<String>,
    pub(super) verbosity: Option<String>,
}

pub(super) fn controls_for_model(
    messages: &[RuntimeMessage],
    live: Option<&ReasoningEffortHandle>,
    model: &crate::runtime_context::ResolvedModelExecution,
) -> RequestControls {
    resolve_request_controls(
        messages,
        live,
        &model.provider_type,
        &model.model,
        model.request_defaults,
    )
}

pub(super) fn resolve_request_controls(
    messages: &[RuntimeMessage],
    live_reasoning_effort: Option<&ReasoningEffortHandle>,
    provider_type: &DriverId,
    model: &str,
    defaults: everruns_contracts::ModelRequestDefaults,
) -> RequestControls {
    let latest_user_controls = || {
        messages
            .iter()
            .rev()
            .find(|message| message.role == RuntimeMessageRole::User)
            .and_then(|message| message.controls.as_ref())
    };

    let default_effort = defaults.reasoning_effort.filter(|effort| {
        let Some(profile) = crate::engine::model_profiles::get_model_profile(provider_type, model)
        else {
            // Custom Framework providers own models outside the platform catalog.
            return true;
        };
        profile.reasoning
            && profile
                .reasoning_effort
                .as_ref()
                .is_some_and(|config| config.values.iter().any(|value| value.value == *effort))
    });
    let reasoning_effort = live_reasoning_effort
        .and_then(ReasoningEffortHandle::get)
        .map(Some)
        .or_else(|| {
            latest_user_controls()
                .and_then(|controls| controls.reasoning.as_ref())
                .map(|reasoning| reasoning.effort)
        })
        // Some(None) is an explicit provider-default choice. An absent
        // reasoning control inherits the bound model's request defaults.
        .unwrap_or(default_effort)
        .filter(|effort| {
            if !effort.requests_reasoning() {
                // An unknown Framework driver owns validation of its own model.
                // Preserve explicit Off, including for catalogs that list it.
                // Native configuration updates also retain invalid selections
                // so the provider validator can report them instead of changing intent.
                return crate::engine::model_profiles::get_model_profile(provider_type, model)
                    .is_none_or(|profile| {
                        profile.reasoning_effort.as_ref().is_some_and(|config| {
                            config.values.iter().any(|value| value.value == *effort)
                        }) || everruns_contracts::reasoning_updates::supports_configuration_updates(
                            &profile.family,
                        )
                    });
            }
            match crate::engine::model_profiles::get_model_profile(provider_type, model) {
                Some(profile) if !profile.reasoning => {
                    tracing::warn!(
                        model,
                        effort = effort.as_str(),
                        "Stripping reasoning_effort: model does not support reasoning"
                    );
                    false
                }
                _ => true,
            }
        });

    let speed = latest_user_controls()
        .and_then(|controls| controls.speed.clone())
        .filter(|speed| {
            let Some(profile) =
                crate::engine::model_profiles::get_model_profile(provider_type, model)
            else {
                return true;
            };
            let Some(speed_config) = profile.speed else {
                tracing::warn!(
                    model,
                    speed,
                    "Stripping speed: model does not support service tiers"
                );
                return false;
            };
            let supported = speed_config
                .values
                .iter()
                .any(|value| value.value.matches_tier(speed));
            if !supported {
                tracing::warn!(
                    model,
                    speed,
                    "Stripping speed: model does not support requested service tier"
                );
            }
            supported
        });

    let verbosity = latest_user_controls()
        .and_then(|controls| controls.verbosity.clone())
        .filter(|verbosity| {
            match crate::engine::model_profiles::get_model_profile(provider_type, model) {
                Some(profile) if profile.verbosity.is_none() => {
                    tracing::warn!(
                        model,
                        verbosity,
                        "Stripping verbosity: model does not support verbosity control"
                    );
                    false
                }
                _ => true,
            }
        });

    RequestControls {
        reasoning_effort,
        speed,
        verbosity,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use everruns_contracts::{ModelRequestDefaults, ReasoningEffort};

    #[test]
    fn custom_provider_defaults_are_lower_precedence_than_message_and_live_controls() {
        let defaults = ModelRequestDefaults::default().with_reasoning_effort(ReasoningEffort::Low);
        let provider = DriverId::external("framework-gateway");
        let mut message = RuntimeMessage::user("hello");
        assert_eq!(
            resolve_request_controls(
                std::slice::from_ref(&message),
                None,
                &provider,
                "custom-model",
                defaults
            )
            .reasoning_effort,
            Some(ReasoningEffort::Low)
        );
        message.controls = Some(crate::engine::message::Controls {
            reasoning: Some(crate::engine::message::ReasoningConfig {
                effort: Some(ReasoningEffort::High),
            }),
            ..Default::default()
        });
        assert_eq!(
            resolve_request_controls(
                std::slice::from_ref(&message),
                None,
                &provider,
                "custom-model",
                defaults
            )
            .reasoning_effort,
            Some(ReasoningEffort::High)
        );
        let live = ReasoningEffortHandle::with_effort(ReasoningEffort::Medium);
        assert_eq!(
            resolve_request_controls(&[message], Some(&live), &provider, "custom-model", defaults)
                .reasoning_effort,
            Some(ReasoningEffort::Medium)
        );
    }

    #[test]
    fn explicit_provider_default_does_not_reapply_the_bound_effort() {
        let mut message = RuntimeMessage::user("hello");
        message.controls = Some(crate::engine::message::Controls {
            reasoning: Some(crate::engine::message::ReasoningConfig { effort: None }),
            ..Default::default()
        });
        let controls = resolve_request_controls(
            &[message],
            None,
            &DriverId::external("custom"),
            "custom-model",
            ModelRequestDefaults::default().with_reasoning_effort(ReasoningEffort::High),
        );
        assert_eq!(controls.reasoning_effort, None);
    }

    #[test]
    fn changed_profiles_cannot_send_an_unsupported_saved_default() {
        let profile =
            crate::engine::model_profiles::get_model_profile(&DriverId::OpenAI, "gpt-6.2-astra")
                .unwrap();
        assert!(
            !profile
                .reasoning_effort
                .as_ref()
                .unwrap()
                .values
                .iter()
                .any(|value| value.value == ReasoningEffort::None)
        );
        let controls = resolve_request_controls(
            &[RuntimeMessage::user("hello")],
            None,
            &DriverId::OpenAI,
            "gpt-6.2-astra",
            ModelRequestDefaults::default().with_reasoning_effort(ReasoningEffort::None),
        );
        assert_eq!(controls.reasoning_effort, None);
    }

    #[test]
    fn astra_and_gpt_62_none_reach_provider_validation() {
        let mut message = RuntimeMessage::user("hello");
        message.controls = Some(crate::engine::message::Controls {
            reasoning: Some(crate::engine::message::ReasoningConfig {
                effort: Some(everruns_contracts::ReasoningEffort::None),
            }),
            ..Default::default()
        });
        for model in ["gpt-6-astra", "gpt-6.2-astra", "gpt-6.2-sol"] {
            let controls = resolve_request_controls(
                std::slice::from_ref(&message),
                None,
                &DriverId::OpenAI,
                model,
                everruns_contracts::ModelRequestDefaults::default(),
            );
            assert_eq!(
                controls.reasoning_effort,
                Some(everruns_contracts::ReasoningEffort::None),
                "{model}",
            );
        }
    }

    #[test]
    fn custom_provider_receives_explicit_reasoning_off() {
        let mut message = RuntimeMessage::user("hello");
        message.controls = Some(crate::engine::message::Controls {
            reasoning: Some(crate::engine::message::ReasoningConfig {
                effort: Some(everruns_contracts::ReasoningEffort::None),
            }),
            ..Default::default()
        });

        let controls = resolve_request_controls(
            &[message],
            None,
            &DriverId::external("unknown"),
            "unknown-model",
            everruns_contracts::ModelRequestDefaults::default(),
        );
        assert_eq!(controls.reasoning_effort, Some(ReasoningEffort::None));
    }
}
