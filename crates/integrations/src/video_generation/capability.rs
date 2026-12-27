//! The `video_generation` capability: settings, schema, localization and
//! the bundled skill.
//!
//! Decisions (design approved 2026-12-18):
//! - Opt-in per agent. A clip costs 8 cents a second, so nothing renders
//!   video unless someone added the capability.
//! - The model is a name setting, Muse Video 2 by default. There is no
//!   catalog entry or org default for video models yet: one model exists.
//! - Long films are clips the agent joins with ffmpeg in its sandbox,
//!   guided by the skill. The platform does not edit video.

use super::tools::GenerateVideoTool;
use everruns_contracts::runtime::capabilities::{
    Capability, CapabilityLocalization, CapabilityStatus, IntegrationPlugin, SkillContribution,
};
use everruns_contracts::runtime::connection_services::ProviderCredentialStore;
use everruns_contracts::runtime::tools::{Tool, ToolExecutionResult};
use everruns_contracts::tool_types::{DeferrablePolicy, ToolDefinition};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;

pub(crate) const VIDEO_GENERATION_CAPABILITY_ID: &str = "video_generation";
/// Used when the capability names no model.
pub const DEFAULT_VIDEO_MODEL: &str = "muse-video-2.0";
pub(crate) const DEFAULT_OUTPUT_DIR: &str = "/workspace/.outputs/videos";
pub(crate) const RATIOS: &[&str] = &["16:9", "9:16", "4:3", "3:4", "1:1", "21:9"];
pub(crate) const MIN_DURATION: u8 = 4;
pub(crate) const MAX_DURATION: u8 = 30;

/// Capability plugins this crate contributes to a hosted catalog.
pub const CAPABILITY_PLUGINS: &[IntegrationPlugin] = &[IntegrationPlugin {
    feature_flag: None,
    factory: || Box::new(VideoGenerationCapability::new()),
}];

// Budget: 600 bytes (tests). Every agent with the capability pays for it on
// every turn; the depth lives in the skill.
const SYSTEM_PROMPT: &str = "Call generate_video for video requests; each call renders one clip of 4 to 30 seconds and saves it as a session MP4. Clips cost money per second: confirm long or many clips with the person first. For anything longer than one clip, or with recurring characters, read the video-generation skill before the first call.";

const SKILL_NAME: &str = "video-generation";
const SKILL_DESCRIPTION: &str = "Plan, prompt and render video with generate_video: shot lists, characters that stay the same across clips, continuing a clip, and joining clips into one film with ffmpeg.";
const SKILL_BODY: &str = include_str!("SKILL.md");

/// Render video clips with Muse Video 2.
///
/// Hosted deployments resolve provider accounts through the host's
/// credential store. An embedding application without one hands the
/// capability its own with [`VideoGenerationCapability::with_credentials`].
#[derive(Clone, Default)]
pub struct VideoGenerationCapability {
    credentials: Option<Arc<dyn ProviderCredentialStore>>,
}

impl VideoGenerationCapability {
    /// Uses the host's provider accounts.
    pub fn new() -> Self {
        Self::default()
    }

    /// Uses `credentials` when the host provides no credential store, as in
    /// an application embedding the Framework.
    pub fn with_credentials(credentials: Arc<dyn ProviderCredentialStore>) -> Self {
        Self {
            credentials: Some(credentials),
        }
    }
}

impl Capability for VideoGenerationCapability {
    fn id(&self) -> &str {
        VIDEO_GENERATION_CAPABILITY_ID
    }

    fn name(&self) -> &str {
        "Video Generation"
    }

    fn description(&self) -> &str {
        "Render video clips with sound from text, images and earlier clips with Muse Video 2, and continue them shot by shot."
    }

    fn status(&self) -> CapabilityStatus {
        CapabilityStatus::Available
    }

    fn icon(&self) -> Option<&str> {
        Some("video")
    }

    fn category(&self) -> Option<&str> {
        Some("Media")
    }

    fn system_prompt_addition(&self) -> Option<&str> {
        Some(SYSTEM_PROMPT)
    }

    fn dependencies(&self) -> Vec<&'static str> {
        vec!["skills"]
    }

    fn contribute_skills(&self) -> Vec<SkillContribution> {
        vec![SkillContribution::new(
            SKILL_NAME,
            SKILL_DESCRIPTION,
            SKILL_BODY,
        )]
    }

    fn tools(&self) -> Vec<Box<dyn Tool>> {
        self.tools_with_config(&json!({}))
    }

    fn tools_with_config(&self, config: &Value) -> Vec<Box<dyn Tool>> {
        vec![Box::new(
            GenerateVideoTool::new(config.clone()).with_credentials(self.credentials.clone()),
        )]
    }

    fn tool_definitions(&self) -> Vec<ToolDefinition> {
        self.tools()
            .into_iter()
            .map(|tool| {
                let mut definition = tool.to_definition();
                if let ToolDefinition::Builtin(builtin) = &mut definition {
                    builtin.deferrable = DeferrablePolicy::Never;
                }
                definition
            })
            .collect()
    }

    fn config_schema(&self) -> Option<Value> {
        let ratios: Vec<Value> = RATIOS
            .iter()
            .map(|ratio| json!({ "const": ratio, "title": ratio }))
            .collect();
        Some(json!({
            "type": "object",
            "title": "Video Generation Settings",
            "properties": {
                "model": {
                    "type": "string",
                    "title": "Video Model",
                    "description": "Video model name. Defaults to muse-video-2.0 (Muse Video 2), served by a Meta or OpenRouter provider. Clips cost $0.08 per second of video in and out."
                },
                "default_ratio": {
                    "type": "string",
                    "title": "Default Aspect Ratio",
                    "description": "Shape of a clip when a call does not choose one.",
                    "default": "16:9",
                    "oneOf": ratios
                },
                "default_duration": {
                    "type": "integer",
                    "title": "Default Length (seconds)",
                    "description": "Clip length when a call does not choose one. Unset keeps the model default (10 seconds).",
                    "minimum": MIN_DURATION,
                    "maximum": MAX_DURATION
                },
                "output_dir": {
                    "type": "string",
                    "title": "Output Folder",
                    "description": "Session folder for saved clips when a call names none. Defaults to /workspace/.outputs/videos."
                }
            }
        }))
    }

    fn config_ui_schema(&self) -> Option<Value> {
        Some(json!({
            "ui:submitButtonOptions": { "norender": true },
            "ui:order": ["model", "default_ratio", "default_duration", "output_dir"],
            "model": { "ui:placeholder": DEFAULT_VIDEO_MODEL },
            "default_ratio": { "ui:widget": "select" },
            "default_duration": { "ui:placeholder": "10" },
            "output_dir": { "ui:placeholder": DEFAULT_OUTPUT_DIR }
        }))
    }

    fn validate_config(&self, config: &Value) -> Result<(), String> {
        parse_config(config)
            .map(|_| ())
            .map_err(|error| match error {
                ToolExecutionResult::ToolError(message) => message,
                other => format!("{other:?}"),
            })
    }

    fn localizations(&self) -> Vec<CapabilityLocalization> {
        vec![
            CapabilityLocalization {
                locale: "en",
                name: None,
                description: None,
                config_description: Some(
                    "Choose the video model, the default shape and length of a clip, and where clips are saved.",
                ),
                config_overlay: None,
            },
            CapabilityLocalization {
                locale: "uk",
                name: Some("Генерація відео"),
                description: Some(
                    "Створюйте відеокліпи зі звуком із тексту, зображень і попередніх кліпів моделлю Muse Video 2 та продовжуйте їх кадр за кадром.",
                ),
                config_description: Some(
                    "Визначає відеомодель, типові пропорції й тривалість кліпу та папку для збереження.",
                ),
                config_overlay: Some(json!({
                    "properties": {
                        "model": {
                            "title": "Відеомодель",
                            "description": "Назва відеомоделі. Типово muse-video-2.0 (Muse Video 2) через провайдера Meta або OpenRouter. Кліп коштує $0.08 за секунду відео на вході й виході."
                        },
                        "default_ratio": {
                            "title": "Типові пропорції",
                            "description": "Форма кліпу, коли виклик її не вказує."
                        },
                        "default_duration": {
                            "title": "Типова тривалість (секунди)",
                            "description": "Тривалість кліпу, коли виклик її не вказує. Порожнє значення залишає типову для моделі (10 секунд)."
                        },
                        "output_dir": {
                            "title": "Папка для відео",
                            "description": "Папка сесії для збережених кліпів, коли виклик її не вказує."
                        }
                    }
                })),
            },
        ]
    }
}

/// Capability settings. Unknown fields are ignored so older configs load.
#[derive(Debug, Clone, Default, Deserialize)]
pub(crate) struct VideoGenerationConfig {
    #[serde(default, deserialize_with = "empty_as_none")]
    pub model: Option<String>,
    #[serde(default, deserialize_with = "empty_as_none")]
    pub default_ratio: Option<String>,
    #[serde(default)]
    pub default_duration: Option<u8>,
    #[serde(default, deserialize_with = "empty_as_none")]
    pub output_dir: Option<String>,
}

impl VideoGenerationConfig {
    pub(crate) fn model(&self) -> &str {
        self.model.as_deref().unwrap_or(DEFAULT_VIDEO_MODEL)
    }
}

fn empty_as_none<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<String>, D::Error> {
    let value = Option::<String>::deserialize(deserializer)?;
    Ok(value
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty()))
}

pub(crate) fn parse_config(config: &Value) -> Result<VideoGenerationConfig, ToolExecutionResult> {
    if config.is_null() {
        return Ok(VideoGenerationConfig::default());
    }
    let invalid = |message: String| {
        ToolExecutionResult::tool_error(format!("Invalid video_generation config: {message}"))
    };
    let parsed = serde_json::from_value::<VideoGenerationConfig>(config.clone())
        .map_err(|error| invalid(error.to_string()))?;
    if let Some(ratio) = parsed.default_ratio.as_deref()
        && !RATIOS.contains(&ratio)
    {
        return Err(invalid(format!(
            "default_ratio must be one of {}",
            RATIOS.join(", ")
        )));
    }
    if let Some(duration) = parsed.default_duration {
        check_duration(duration).map_err(invalid)?;
    }
    Ok(parsed)
}

pub(crate) fn check_duration(duration: u8) -> Result<(), String> {
    if (MIN_DURATION..=MAX_DURATION).contains(&duration) {
        Ok(())
    } else {
        Err(format!(
            "duration must be between {MIN_DURATION} and {MAX_DURATION} seconds"
        ))
    }
}
