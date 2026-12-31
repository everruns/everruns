//! Configuration and environment resolution for the Braintrust event listener.

use crate::DeploymentGrade;
use everruns_contracts::error_causes::WithCauses as _;
use serde::Deserialize;
use tokio::time::Duration;
use tracing::{error, info};

/// Configuration for Braintrust integration
#[derive(Clone)]
pub struct BraintrustConfig {
    /// API key for authentication
    pub api_key: String,
    /// Project ID (resolved from name if needed)
    pub project_id: String,
    /// API base URL (default: <https://api.braintrust.dev>)
    pub api_url: String,
    /// Delivery pipeline configuration
    pub delivery: BraintrustDeliveryConfig,
    /// Content/privacy controls
    pub content: BraintrustContentConfig,
    /// Deployment grade exported in root metadata
    pub deployment_grade: DeploymentGrade,
}

#[derive(Debug, Clone)]
pub struct BraintrustDeliveryConfig {
    pub queue_capacity: usize,
    pub max_batch_size: usize,
    pub flush_interval: Duration,
    pub request_timeout: Duration,
    pub max_retries: u32,
    pub base_retry_delay: Duration,
    pub max_retry_delay: Duration,
}

impl Default for BraintrustDeliveryConfig {
    fn default() -> Self {
        Self {
            queue_capacity: 1024,
            max_batch_size: 50,
            flush_interval: Duration::from_millis(500),
            request_timeout: Duration::from_secs(10),
            max_retries: 3,
            base_retry_delay: Duration::from_millis(250),
            max_retry_delay: Duration::from_secs(5),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BraintrustThinkingMode {
    None,
    Summary,
    Full,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BraintrustPayloadMode {
    Full,
    Summary,
    Redacted,
    None,
}

#[derive(Debug, Clone)]
pub struct BraintrustContentConfig {
    pub record_content: bool,
    pub record_thinking: BraintrustThinkingMode,
    pub tool_args_mode: BraintrustPayloadMode,
    pub tool_results_mode: BraintrustPayloadMode,
    pub debug_payloads: bool,
}

impl Default for BraintrustContentConfig {
    fn default() -> Self {
        Self {
            record_content: false,
            record_thinking: BraintrustThinkingMode::None,
            tool_args_mode: BraintrustPayloadMode::Redacted,
            tool_results_mode: BraintrustPayloadMode::Summary,
            debug_payloads: false,
        }
    }
}

/// Response from Braintrust list projects API
#[derive(Debug, Deserialize)]
struct ProjectListResponse {
    objects: Vec<Project>,
}

/// Braintrust project
#[derive(Debug, Deserialize)]
struct Project {
    id: String,
    name: String,
}

impl BraintrustConfig {
    /// Load configuration from environment variables
    /// Returns None if BRAINTRUST_API_KEY is not set
    ///
    /// Supports two ways to specify the project:
    /// 1. BRAINTRUST_PROJECT_NAME - Human-readable name (resolved to ID via API)
    /// 2. BRAINTRUST_PROJECT_ID - Direct UUID (no API call needed)
    pub fn from_env() -> Option<Self> {
        if matches!(env_bool_value("BRAINTRUST_ENABLED"), Some(false)) {
            return None;
        }

        let api_key = std::env::var("BRAINTRUST_API_KEY").ok()?;

        let api_url = std::env::var("BRAINTRUST_API_URL")
            .unwrap_or_else(|_| "https://api.braintrust.dev".to_string());
        let delivery = BraintrustDeliveryConfig {
            queue_capacity: env_usize("BRAINTRUST_QUEUE_CAPACITY", 1024),
            max_batch_size: env_usize("BRAINTRUST_MAX_BATCH_SIZE", 50),
            flush_interval: Duration::from_millis(env_u64("BRAINTRUST_FLUSH_INTERVAL_MS", 500)),
            request_timeout: Duration::from_millis(env_u64(
                "BRAINTRUST_REQUEST_TIMEOUT_MS",
                10_000,
            )),
            max_retries: env_u32("BRAINTRUST_MAX_RETRIES", 3),
            base_retry_delay: Duration::from_millis(env_u64("BRAINTRUST_RETRY_BASE_DELAY_MS", 250)),
            max_retry_delay: Duration::from_millis(env_u64("BRAINTRUST_RETRY_MAX_DELAY_MS", 5_000)),
        };
        let content = BraintrustContentConfig {
            record_content: env_bool("BRAINTRUST_RECORD_CONTENT", false),
            record_thinking: env_thinking_mode(
                "BRAINTRUST_RECORD_THINKING",
                BraintrustThinkingMode::None,
            ),
            tool_args_mode: env_payload_mode(
                "BRAINTRUST_TOOL_ARGS_MODE",
                BraintrustPayloadMode::Redacted,
            ),
            tool_results_mode: env_payload_mode(
                "BRAINTRUST_TOOL_RESULTS_MODE",
                BraintrustPayloadMode::Summary,
            ),
            debug_payloads: env_bool("BRAINTRUST_DEBUG_PAYLOADS", false),
        };
        let deployment_grade = DeploymentGrade::from_env();

        // Try project ID first (no API call needed)
        if let Ok(project_id) = std::env::var("BRAINTRUST_PROJECT_ID") {
            return Some(Self {
                api_key,
                project_id,
                api_url,
                delivery,
                content,
                deployment_grade,
            });
        }

        // Try project name (requires API call to resolve)
        // Default to "My Project" if not specified (matches Braintrust onboarding default)
        let project_name =
            std::env::var("BRAINTRUST_PROJECT_NAME").unwrap_or_else(|_| "My Project".to_string());

        match resolve_project_id(&api_url, &api_key, &project_name) {
            Ok(project_id) => {
                info!(
                    project_name = %project_name,
                    project_id = %project_id,
                    "Resolved Braintrust project name to ID"
                );
                Some(Self {
                    api_key,
                    project_id,
                    api_url,
                    delivery,
                    content,
                    deployment_grade,
                })
            }
            Err(e) => {
                error!(
                    project_name = %project_name,
                    error = %e.with_causes(),
                    "Failed to resolve Braintrust project name"
                );
                None
            }
        }
    }
}

pub(super) fn parse_env_bool(value: &str) -> Option<bool> {
    match value.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" | "on" => Some(true),
        "false" | "0" | "no" | "off" => Some(false),
        _ => None,
    }
}

pub(super) fn env_bool_value(name: &str) -> Option<bool> {
    std::env::var(name).ok().as_deref().and_then(parse_env_bool)
}

pub(super) fn env_bool(name: &str, default: bool) -> bool {
    env_bool_value(name).unwrap_or(default)
}

pub(super) fn env_u64(name: &str, default: u64) -> u64 {
    std::env::var(name)
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(default)
}

pub(super) fn env_u32(name: &str, default: u32) -> u32 {
    std::env::var(name)
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(default)
}

pub(super) fn env_usize(name: &str, default: usize) -> usize {
    std::env::var(name)
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(default)
}

pub(super) fn env_payload_mode(
    name: &str,
    default: BraintrustPayloadMode,
) -> BraintrustPayloadMode {
    match std::env::var(name).ok().as_deref() {
        Some("full") => BraintrustPayloadMode::Full,
        Some("summary") => BraintrustPayloadMode::Summary,
        Some("redacted") => BraintrustPayloadMode::Redacted,
        Some("none") => BraintrustPayloadMode::None,
        _ => default,
    }
}

pub(super) fn env_thinking_mode(
    name: &str,
    default: BraintrustThinkingMode,
) -> BraintrustThinkingMode {
    match std::env::var(name).ok().as_deref() {
        Some("none") => BraintrustThinkingMode::None,
        Some("summary") => BraintrustThinkingMode::Summary,
        Some("full") => BraintrustThinkingMode::Full,
        _ => default,
    }
}

/// Resolve a project name to its ID via the Braintrust API
pub(super) fn resolve_project_id(
    api_url: &str,
    api_key: &str,
    project_name: &str,
) -> Result<String, String> {
    // Use block_in_place to run blocking HTTP in async context
    // This is safe during startup before the server starts accepting requests
    tokio::task::block_in_place(|| {
        let client = reqwest::blocking::Client::builder()
            .timeout(std::time::Duration::from_secs(30))
            .build()
            .map_err(|e| format!("Failed to create HTTP client: {}", e))?;

        let url = format!("{}/v1/project?project_name={}", api_url, project_name);

        let response = client
            .get(&url)
            .header("Authorization", format!("Bearer {}", api_key))
            .send()
            .map_err(|e| format!("API request failed: {}", e))?;

        if !response.status().is_success() {
            return Err(format!(
                "API returned error: {} {}",
                response.status(),
                response.text().unwrap_or_default()
            ));
        }

        let data: ProjectListResponse = response
            .json()
            .map_err(|e| format!("Failed to parse response: {}", e))?;

        // Find exact match by name
        data.objects
            .into_iter()
            .find(|p| p.name == project_name)
            .map(|p| p.id)
            .ok_or_else(|| format!("Project '{}' not found", project_name))
    })
}
