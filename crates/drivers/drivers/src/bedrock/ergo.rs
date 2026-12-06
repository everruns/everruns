//! Ergo uses cross-region inference and always reasons. Keep these wire
//! requirements in one place for Converse and ConverseStream.
use aws_sdk_bedrockruntime::types::{
    InferenceConfiguration, JsonSchemaDefinition, OutputConfig, OutputFormat,
    OutputFormatStructure, OutputFormatType,
};
use everruns_contracts::{
    LlmCallConfig,
    error::{AgentLoopError, Result},
    model::ReasoningEffort,
};

pub(super) fn is_ergo(model: &str) -> bool {
    matches!(
        model.rsplit('/').next().unwrap_or(model),
        "amazon.ergo-1.0" | "global.amazon.ergo-1.0" | "us.amazon.ergo-1.0"
    )
}

pub(super) fn inference(
    config: &LlmCallConfig,
) -> Result<(InferenceConfiguration, Option<OutputConfig>)> {
    let ergo = is_ergo(&config.model);
    if ergo && config.model.rsplit('/').next() == Some("amazon.ergo-1.0") {
        return Err(AgentLoopError::config(
            "Amazon Ergo requires us.amazon.ergo-1.0 or global.amazon.ergo-1.0; in-region inference is not supported",
        ));
    }
    let output = if ergo {
        let effort = match config.reasoning_effort.unwrap_or(ReasoningEffort::Medium) {
            ReasoningEffort::Low => "low",
            ReasoningEffort::Medium => "medium",
            ReasoningEffort::High => "high",
            ReasoningEffort::Xhigh => "xhigh",
            ReasoningEffort::Max => "max",
            _ => {
                return Err(AgentLoopError::config(
                    "Amazon Ergo always reasons; choose low, medium, high, xhigh, or max",
                ));
            }
        };
        let mut output = OutputConfig::builder().effort(effort);
        if let Some(format) = &config.response_format {
            let everruns_contracts::structured_output::ResponseFormat::JsonSchema(format) = format
            else {
                return Err(AgentLoopError::config(
                    "Unsupported Bedrock response format",
                ));
            };
            let schema = JsonSchemaDefinition::builder()
                .name(&format.name)
                .schema(format.schema.to_string())
                .build()
                .map_err(|error| {
                    AgentLoopError::config(format!("Invalid Bedrock output schema: {error}"))
                })?;
            let format = OutputFormat::builder()
                .r#type(OutputFormatType::JsonSchema)
                .structure(OutputFormatStructure::JsonSchema(schema))
                .build()
                .map_err(|error| {
                    AgentLoopError::config(format!("Invalid Bedrock output format: {error}"))
                })?;
            output = output.text_format(format);
        }
        Some(output.build())
    } else {
        None
    };
    let max_tokens = config.max_tokens.or(ergo.then_some(8192));
    let max_tokens = max_tokens.map(i32::try_from).transpose().map_err(|_| {
        AgentLoopError::config("Bedrock max_tokens exceeds the supported integer range")
    })?;
    Ok((
        InferenceConfiguration::builder()
            .set_temperature(if ergo { None } else { config.temperature })
            // Honor explicit budgets. 8192 is a default, never an override of a cap.
            .set_max_tokens(max_tokens)
            .build(),
        output,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ergo_requires_profiles_and_reasoning_but_preserves_output_caps() {
        for model in ["global.amazon.ergo-1.0", "us.amazon.ergo-1.0"] {
            let mut config = LlmCallConfig::new(model);
            config.temperature = Some(0.7);
            let (inference, output) = inference(&config).unwrap();
            assert_eq!(inference.max_tokens(), Some(8192));
            assert_eq!(inference.temperature(), None);
            assert_eq!(output.unwrap().effort(), Some("medium"));
            config.max_tokens = Some(256);
            config.reasoning_effort = Some(ReasoningEffort::Max);
            let (inference, output) = super::inference(&config).unwrap();
            assert_eq!(inference.max_tokens(), Some(256));
            assert_eq!(output.unwrap().effort(), Some("max"));
            config.reasoning_effort = Some(ReasoningEffort::None);
            assert!(super::inference(&config).is_err());
        }
        assert!(inference(&LlmCallConfig::new("amazon.ergo-1.0")).is_err());
        let mut other = LlmCallConfig::new("amazon.nova-pro-v1:0");
        other.temperature = Some(0.5);
        let (inference, output) = inference(&other).unwrap();
        assert_eq!(inference.temperature(), Some(0.5));
        assert_eq!(inference.max_tokens(), None);
        assert!(output.is_none());
    }
}
