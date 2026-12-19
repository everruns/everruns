//! Floo cloud sandboxes for Everruns agents.
//!
//! `everruns-integrations` is part of the [Everruns](https://everruns.com)
//! ecosystem. It gives agents cloud sandboxes backed by
//! [Floo](https://getfloo.com), so they can run processes and read or write
//! files without touching the host. Sandboxes are managed per session with
//! leased-resource cleanup, and authenticate with a user-supplied Floo API
//! key (the `FLOO_KEY` value from the Floo dashboard).
//!
//! The client speaks the same wire protocol as the `floo-sandbox` Python
//! SDK (PyPI): one HTTPS POST per call to `/v1/sandbox/<call>` on
//! `https://api.getfloo.com`, a line of JSON arguments followed by any
//! payload bytes, answered in the same shape, with the
//! `Floo-Sandbox-Wire: 1` header. A Floo sandbox's files live in a
//! workspace that needs no machine; a micro-VM attaches when a command
//! runs and lets go when the sandbox goes idle, so pause/resume map to
//! Floo's persistent-sandbox pause and resume calls.
//!
//! # Example
//!
//! ```
//! use everruns_contracts::runtime::capabilities::Capability;
//! use everruns_integrations::floo::FlooCapability;
//!
//! let capability = FlooCapability;
//! assert_eq!(capability.id(), "floo");
//! ```
//!
//! # Configuration
//!
//! The Floo API key is resolved from the user's `floo` connection only;
//! there is no platform-owned or environment-variable fallback. Session
//! sandbox `provider_config` may set `app_name` (default `everruns`),
//! `dockerfile` (default a Debian slim image), `workspace_path`
//! (default `/workspace`), `timeout_seconds` (default 86400, the
//! persistent-sandbox lifetime), and `org_id` (sent as `X-Floo-Org-Id`
//! when the key belongs to a person rather than one org).
//!
//! # Design notes
//!
//! - External integration crate, auto-registered via the inventory plugin
//!   system, mirroring the E2B and Daytona sandbox providers.
//! - Bring-your-own API-key connection model: credentials resolve from
//!   the user connection only and fail with `ConnectionRequired` if not
//!   configured.
//! - This module provides the managed Session Sandbox provider and the
//!   connector; agent-facing sandbox tools are the host's managed
//!   session-sandbox tools, so the capability itself registers no tools.

use std::collections::BTreeMap;
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine as _;
use everruns_contracts::connector::{
    Connector, ConnectorFormSchema, ConnectorPlugin, ConnectorType, ConnectorValidation,
    FormField,
};
use everruns_contracts::runtime::LEASED_RESOURCES_FEATURE;
use everruns_contracts::runtime::capabilities::{
    Capability, CapabilityStatus, IntegrationPlugin, RiskLevel,
};
use everruns_contracts::runtime::tools::Tool;
use everruns_contracts::session_sandbox::{
    OwnedSandbox, ProviderSandboxView, SandboxAdminError, SessionSandboxConfig,
    SessionSandboxContext, SessionSandboxExecRequest, SessionSandboxExecResponse,
    SessionSandboxInstance, SessionSandboxLease, SessionSandboxProvider,
    SessionSandboxReadFileResponse, SessionSandboxState, SessionSandboxStatus,
    SessionSandboxStatusResponse, SessionSandboxWriteFileResponse,
};
use everruns_contracts::tools::ToolExecutionResult;
use serde_json::{Value, json};

pub const FLOO_API_BASE: &str = "https://api.getfloo.com";
pub const FLOO_DEFAULT_APP_NAME: &str = "everruns";
pub const FLOO_DEFAULT_DOCKERFILE: &str = "FROM debian:bookworm-slim\n";
pub const FLOO_DEFAULT_TIMEOUT_SECS: u64 = 24 * 60 * 60;
pub const FLOO_DEFAULT_WORKSPACE_PATH: &str = "/workspace";
const FLOO_SANDBOX_LEASE_DURATION_SECONDS: u32 = 20 * 60;
const WIRE_VERSION: &str = "1";
/// How long one `output` call waits for more command output, matching the
/// Python SDK's wait.
const OUTPUT_WAIT_SECONDS: u64 = 20;

/// Feature flags this module's plugins name: none.
pub const FEATURE_FLAGS: &[everruns_contracts::runtime::FeatureFlagDefinition] = &[];

/// Capability plugins this crate contributes to a hosted catalog.
pub const CAPABILITY_PLUGINS: &[IntegrationPlugin] = &[IntegrationPlugin {
    feature_flag: None,
    factory: || Box::new(FlooCapability),
}];

/// Connector plugins this crate contributes to a hosted catalog.
pub const CONNECTOR_PLUGINS: &[ConnectorPlugin] = &[ConnectorPlugin {
    feature_flag: None,
    factory: || Box::new(FlooConnector),
}];

inventory::submit! {
    everruns_contracts::session_sandbox::SessionSandboxProviderPlugin {
        factory: || Box::new(FlooSessionSandboxProvider),
    }
}

pub struct FlooCapability;

impl Capability for FlooCapability {
    fn id(&self) -> &str {
        "floo"
    }

    fn name(&self) -> &str {
        "Floo"
    }

    fn description(&self) -> &str {
        "Run code in cloud sandboxes powered by Floo. Create isolated Linux environments, execute commands, and manage sandbox files."
    }

    fn status(&self) -> CapabilityStatus {
        CapabilityStatus::Available
    }

    fn risk_level(&self) -> RiskLevel {
        RiskLevel::High
    }

    fn icon(&self) -> Option<&str> {
        Some("cloud")
    }

    fn category(&self) -> Option<&str> {
        Some("Sandboxes")
    }

    fn system_prompt_addition(&self) -> Option<&str> {
        Some(
            "Floo sandboxes are isolated networked Linux environments. Prefer `/workspace` as the workspace root, and pause or delete sandboxes when done.",
        )
    }

    fn tools(&self) -> Vec<Box<dyn Tool>> {
        Vec::new()
    }

    fn dependencies(&self) -> Vec<&'static str> {
        vec!["session_storage"]
    }

    fn features(&self) -> Vec<&'static str> {
        vec![LEASED_RESOURCES_FEATURE]
    }
}

pub struct FlooConnector;

#[async_trait]
impl Connector for FlooConnector {
    fn capabilities(&self) -> &'static [&'static str] {
        &["sandbox_provisioning"]
    }

    fn provider_id(&self) -> &str {
        "floo"
    }

    fn display_name(&self) -> &str {
        "Floo"
    }

    fn description(&self) -> &str {
        "Cloud sandbox environments powered by Floo"
    }

    fn icon(&self) -> &str {
        "cloud"
    }

    fn connection_type(&self) -> ConnectorType {
        ConnectorType::ApiKey
    }

    fn form_schema(&self) -> Option<ConnectorFormSchema> {
        Some(ConnectorFormSchema {
            fields: vec![
                FormField::password("api_key", "API Key")
                    .required()
                    .with_placeholder("your-floo-api-key"),
            ],
            instructions_markdown: "\
1. Go to [Floo](https://getfloo.com) and sign in\n\
2. Create an API key for your org\n\
3. Copy the key (your `FLOO_KEY`) and paste it below"
                .to_string(),
        })
    }

    async fn validate(&self, credential: &str) -> Result<ConnectorValidation, String> {
        // `list` only asks, so it is safe to make for validation: a key
        // Floo accepts answers with the account's sandboxes.
        let client = FlooClient::new(credential.to_string(), None);
        match client.call("list", json!({ "tags": {} }), &[]).await {
            Ok(_) => Ok(ConnectorValidation {
                provider_username: None,
                provider_metadata: None,
            }),
            Err(error) if error.is_auth() => {
                Err("Invalid API key. Check that the key is correct and active.".to_string())
            }
            Err(error) => Err(format!("Unexpected response from Floo API: {error}")),
        }
    }
}

/// One failed Floo call. `raised` is the wire error name Floo answered
/// with (for example `NotFoundError`), when it answered at all.
#[derive(Debug)]
struct FlooError {
    message: String,
    raised: Option<String>,
    status: Option<u16>,
}

impl FlooError {
    fn is_not_found(&self) -> bool {
        self.raised.as_deref() == Some("NotFoundError") || self.status == Some(404)
    }

    fn is_auth(&self) -> bool {
        matches!(self.status, Some(401 | 403))
    }
}

impl std::fmt::Display for FlooError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

struct FlooClient {
    api_key: String,
    org_id: Option<String>,
    http: reqwest::Client,
}

impl FlooClient {
    fn new(api_key: String, org_id: Option<String>) -> Self {
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            // Longer than one call waits on the service (image builds and
            // `output` waits are polled, never held open past this).
            .read_timeout(Duration::from_secs(120))
            .build()
            .unwrap_or_default();
        Self {
            api_key,
            org_id,
            http,
        }
    }

    /// Make one wire call: POST the JSON arguments as one line, then the
    /// payload bytes; the answer is the same shape.
    async fn call(
        &self,
        name: &str,
        args: Value,
        payload: &[u8],
    ) -> Result<(Value, Vec<u8>), FlooError> {
        let mut body = serde_json::to_vec(&args).map_err(|error| FlooError {
            message: format!("could not encode Floo {name} call: {error}"),
            raised: None,
            status: None,
        })?;
        body.push(b'\n');
        body.extend_from_slice(payload);

        let mut request = self
            .http
            .post(format!("{FLOO_API_BASE}/v1/sandbox/{name}"))
            .bearer_auth(&self.api_key)
            .header("Content-Type", "application/octet-stream")
            .header("Floo-Sandbox-Wire", WIRE_VERSION)
            .body(body);
        if let Some(org_id) = &self.org_id {
            request = request.header("X-Floo-Org-Id", org_id);
        }
        let response = request.send().await.map_err(|error| FlooError {
            message: format!("Failed to reach Floo API: {error}"),
            raised: None,
            status: None,
        })?;
        let status = response.status().as_u16();
        let bytes = response.bytes().await.map_err(|error| FlooError {
            message: format!("Failed to read Floo API answer: {error}"),
            raised: None,
            status: Some(status),
        })?;
        let (line, answer_payload) = match bytes.iter().position(|byte| *byte == b'\n') {
            Some(split) => (&bytes[..split], bytes[split + 1..].to_vec()),
            None => (&bytes[..], Vec::new()),
        };
        let answer: Value = serde_json::from_slice(line).unwrap_or(Value::Null);
        if let Some(error) = answer.get("error") {
            let raised = error
                .get("raised")
                .and_then(Value::as_str)
                .map(str::to_string);
            let message = error
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("Floo refused the call")
                .to_string();
            return Err(FlooError {
                message,
                raised,
                status: Some(status),
            });
        }
        if !(200..300).contains(&status) {
            return Err(FlooError {
                message: format!(
                    "Floo API answered HTTP {status}: {}",
                    String::from_utf8_lossy(line)
                ),
                raised: None,
                status: Some(status),
            });
        }
        Ok((answer, answer_payload))
    }
}

fn provider_config_string<'a>(config: &'a SessionSandboxConfig, key: &str) -> Option<&'a str> {
    config
        .provider_config
        .get(key)
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
}

fn timeout_seconds(config: &SessionSandboxConfig) -> Result<u64, ToolExecutionResult> {
    let timeout = config
        .provider_config
        .get("timeout_seconds")
        .and_then(Value::as_u64)
        .unwrap_or(FLOO_DEFAULT_TIMEOUT_SECS);
    if (1..=86_400).contains(&timeout) {
        Ok(timeout)
    } else {
        Err(ToolExecutionResult::tool_error(
            "session_sandbox Floo timeout_seconds must be between 1 and 86400",
        ))
    }
}

async fn client(
    context: &dyn SessionSandboxContext,
    config: &SessionSandboxConfig,
) -> Result<FlooClient, ToolExecutionResult> {
    let key = context
        .sandbox_connection_token("floo", &config.credential)
        .await?
        .filter(|key| !key.trim().is_empty())
        .ok_or_else(|| ToolExecutionResult::connection_required("floo"))?;
    Ok(FlooClient::new(
        key,
        provider_config_string(config, "org_id").map(str::to_string),
    ))
}

async fn refresh_lease(
    context: &dyn SessionSandboxContext,
    config: &SessionSandboxConfig,
    instance: &SessionSandboxInstance,
) -> Result<(), ToolExecutionResult> {
    context
        .refresh_lease(SessionSandboxLease {
            provider: "floo".to_string(),
            external_id: instance.external_id.clone(),
            display_name: instance.display_name.clone(),
            duration_seconds: FLOO_SANDBOX_LEASE_DURATION_SECONDS,
            credential: config.credential.clone(),
            metadata: json!({
                "workspace_path": instance.workspace_path,
                "managed": true,
            }),
        })
        .await
}

fn tool_error(error: FlooError) -> ToolExecutionResult {
    ToolExecutionResult::tool_error(format!("Floo sandbox call failed: {error}"))
}

fn admin_error(error: FlooError) -> SandboxAdminError {
    SandboxAdminError::Provider(error.message)
}

fn instance(
    external_id: String,
    display_name: Option<String>,
    workspace_path: String,
) -> SessionSandboxInstance {
    SessionSandboxInstance {
        external_id,
        display_name,
        workspace_path: Some(workspace_path),
        provider_state: json!({}),
        metadata: json!({}),
    }
}

pub struct FlooSessionSandboxProvider;

#[async_trait]
impl SessionSandboxProvider for FlooSessionSandboxProvider {
    fn id(&self) -> &str {
        "floo"
    }

    async fn list_owned(
        &self,
        token: &str,
        labels: &BTreeMap<String, String>,
    ) -> Result<Vec<OwnedSandbox>, SandboxAdminError> {
        let client = FlooClient::new(token.to_string(), None);
        let (answer, _) = client
            .call("list", json!({ "tags": labels }), &[])
            .await
            .map_err(admin_error)?;
        let mut owned = Vec::new();
        for sandbox_id in answer
            .get("sandboxes")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
        {
            let Some(external_id) = sandbox_id.as_str() else {
                continue;
            };
            let (tags, _) = client
                .call("get_tags", json!({ "sandbox_id": external_id }), &[])
                .await
                .map_err(admin_error)?;
            let labels = tags
                .get("tags")
                .and_then(Value::as_object)
                .map(|tags| {
                    tags.iter()
                        .filter_map(|(key, value)| {
                            value.as_str().map(|value| (key.clone(), value.to_string()))
                        })
                        .collect()
                })
                .unwrap_or_default();
            owned.push(OwnedSandbox {
                external_id: external_id.to_string(),
                labels,
                // `list` answers with sandboxes that have not finished.
                state: "running".to_string(),
                active: true,
                created_at: None,
            });
        }
        Ok(owned)
    }

    async fn stop_by_id(&self, token: &str, external_id: &str) -> Result<(), SandboxAdminError> {
        let client = FlooClient::new(token.to_string(), None);
        match client
            .call("pause", json!({ "sandbox_id": external_id }), &[])
            .await
        {
            Ok(_) => Ok(()),
            Err(error) if error.is_not_found() => Ok(()),
            Err(error) => Err(admin_error(error)),
        }
    }

    async fn delete_by_id(&self, token: &str, external_id: &str) -> Result<(), SandboxAdminError> {
        let client = FlooClient::new(token.to_string(), None);
        match client
            .call("terminate", json!({ "sandbox_id": external_id }), &[])
            .await
        {
            Ok(_) => Ok(()),
            Err(error) if error.is_not_found() => Ok(()),
            Err(error) => Err(admin_error(error)),
        }
    }

    async fn describe_by_id(
        &self,
        token: &str,
        external_id: &str,
    ) -> Result<ProviderSandboxView, SandboxAdminError> {
        let client = FlooClient::new(token.to_string(), None);
        let (tags, _) = match client
            .call("get_tags", json!({ "sandbox_id": external_id }), &[])
            .await
        {
            Ok(answer) => answer,
            Err(error) if error.is_not_found() => {
                return Ok(ProviderSandboxView::missing(external_id));
            }
            Err(error) => return Err(admin_error(error)),
        };
        let (wait, _) = client
            .call(
                "wait",
                json!({ "sandbox_id": external_id, "seconds": 0 }),
                &[],
            )
            .await
            .map_err(admin_error)?;
        let finished = wait.get("exit_code").is_some_and(|code| !code.is_null());
        Ok(ProviderSandboxView {
            external_id: external_id.to_string(),
            exists: true,
            state: if finished { "stopped" } else { "running" }.to_string(),
            active: Some(!finished),
            labels: ProviderSandboxView::everruns_labels(
                tags.get("tags")
                    .and_then(Value::as_object)
                    .map(|tags| {
                        tags.iter()
                            .filter_map(|(key, value)| {
                                value.as_str().map(|value| (key.clone(), value.to_string()))
                            })
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default(),
            ),
            ..ProviderSandboxView::default()
        })
    }

    async fn create(
        &self,
        context: &dyn SessionSandboxContext,
        config: &SessionSandboxConfig,
    ) -> Result<SessionSandboxInstance, ToolExecutionResult> {
        let client = client(context, config).await?;
        let timeout = timeout_seconds(config)?;
        let app_name = provider_config_string(config, "app_name").unwrap_or(FLOO_DEFAULT_APP_NAME);
        let dockerfile =
            provider_config_string(config, "dockerfile").unwrap_or(FLOO_DEFAULT_DOCKERFILE);
        let workspace_path = provider_config_string(config, "workspace_path")
            .unwrap_or(FLOO_DEFAULT_WORKSPACE_PATH)
            .to_string();
        let display_name = provider_config_string(config, "title")
            .map(str::to_string)
            .or_else(|| Some(format!("Session Sandbox {}", context.session_id())));

        let (app, _) = client
            .call(
                "app",
                json!({ "name": app_name, "create_if_missing": true }),
                &[],
            )
            .await
            .map_err(tool_error)?;
        let app_id = app
            .get("app_id")
            .and_then(Value::as_str)
            .ok_or_else(|| ToolExecutionResult::tool_error("Floo app answer had no app_id"))?;

        // The image is built once, however often it is asked for; the
        // first build takes minutes, so poll as the Python SDK does.
        for _ in 0..30 {
            let (image, _) = client
                .call(
                    "image",
                    json!({ "dockerfile": dockerfile, "seconds": OUTPUT_WAIT_SECONDS }),
                    &[],
                )
                .await
                .map_err(tool_error)?;
            if image.get("built").and_then(Value::as_bool) == Some(true) {
                break;
            }
        }
        // A build still unbuilt after the polls above is reported by the
        // create call below, which names the same Dockerfile.

        // Persistent, so the sandbox can be paused and resumed; its files
        // keep between machines either way.
        let (created, _) = client
            .call(
                "create",
                json!({
                    "app_id": app_id,
                    "timeout": timeout,
                    "dockerfile": dockerfile,
                    "persistent": true,
                }),
                &[],
            )
            .await
            .map_err(tool_error)?;
        let external_id = created
            .get("sandbox_id")
            .and_then(Value::as_str)
            .ok_or_else(|| ToolExecutionResult::tool_error("Floo create answer had no sandbox_id"))?
            .to_string();

        let mut labels = context.managed_resource_labels().await;
        if let Some(name) = &display_name {
            labels.insert("everruns.title".to_string(), json!(name));
        }
        let tags: BTreeMap<String, String> = labels
            .iter()
            .map(|(key, value)| {
                let value = value
                    .as_str()
                    .map(str::to_string)
                    .unwrap_or_else(|| value.to_string());
                (key.clone(), value)
            })
            .collect();
        client
            .call(
                "set_tags",
                json!({ "sandbox_id": external_id, "tags": tags }),
                &[],
            )
            .await
            .map_err(tool_error)?;
        client
            .call(
                "mkdir",
                json!({
                    "sandbox_id": external_id,
                    "path": workspace_path,
                    "parents": true,
                }),
                &[],
            )
            .await
            .map_err(tool_error)?;

        let instance = instance(external_id, display_name, workspace_path);
        refresh_lease(context, config, &instance).await?;
        Ok(instance)
    }

    async fn resume(
        &self,
        context: &dyn SessionSandboxContext,
        config: &SessionSandboxConfig,
        instance: &SessionSandboxInstance,
    ) -> Result<SessionSandboxInstance, ToolExecutionResult> {
        let client = client(context, config).await?;
        client
            .call("resume", json!({ "sandbox_id": instance.external_id }), &[])
            .await
            .map_err(tool_error)?;
        refresh_lease(context, config, instance).await?;
        Ok(instance.clone())
    }

    async fn pause(
        &self,
        context: &dyn SessionSandboxContext,
        config: &SessionSandboxConfig,
        instance: &SessionSandboxInstance,
    ) -> Result<SessionSandboxInstance, ToolExecutionResult> {
        let client = client(context, config).await?;
        client
            .call("pause", json!({ "sandbox_id": instance.external_id }), &[])
            .await
            .map_err(tool_error)?;
        Ok(instance.clone())
    }

    async fn delete(
        &self,
        context: &dyn SessionSandboxContext,
        config: &SessionSandboxConfig,
        instance: &SessionSandboxInstance,
    ) -> Result<(), ToolExecutionResult> {
        let client = client(context, config).await?;
        match client
            .call(
                "terminate",
                json!({ "sandbox_id": instance.external_id }),
                &[],
            )
            .await
        {
            Ok(_) => {}
            Err(error) if error.is_not_found() => {}
            Err(error) => return Err(tool_error(error)),
        }
        context.release_lease("floo", &instance.external_id).await
    }

    async fn exec(
        &self,
        context: &dyn SessionSandboxContext,
        config: &SessionSandboxConfig,
        instance: &SessionSandboxInstance,
        request: &SessionSandboxExecRequest,
    ) -> Result<SessionSandboxExecResponse, ToolExecutionResult> {
        let client = client(context, config).await?;
        let workdir = request
            .cwd
            .clone()
            .or_else(|| instance.workspace_path.clone());
        let timeout = request.timeout_ms.map(|ms| ms as f64 / 1000.0);
        let (started, payload) = client
            .call(
                "run",
                json!({
                    "sandbox_id": instance.external_id,
                    "args": ["sh", "-lc", request.command],
                    "workdir": workdir,
                    "env": {},
                    "timeout": timeout,
                }),
                &[],
            )
            .await
            .map_err(tool_error)?;
        let process_id = started
            .get("process_id")
            .and_then(Value::as_str)
            .ok_or_else(|| ToolExecutionResult::tool_error("Floo run answer had no process_id"))?
            .to_string();

        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let mut taken = answer_after(&started, 0)
            + collect_chunks(&started, &payload, &mut stdout, &mut stderr)?;
        let mut answer = started;
        while answer.get("ended").and_then(Value::as_bool) != Some(true) {
            let (next, payload) = client
                .call(
                    "output",
                    json!({
                        "sandbox_id": instance.external_id,
                        "process_id": process_id,
                        "after": taken,
                        "seconds": OUTPUT_WAIT_SECONDS,
                    }),
                    &[],
                )
                .await
                .map_err(tool_error)?;
            taken = answer_after(&next, taken)
                + collect_chunks(&next, &payload, &mut stdout, &mut stderr)?;
            answer = next;
        }
        // The service drops an ended command itself in time; forgetting
        // it now is best effort, as in the Python SDK.
        let _ = client
            .call(
                "forget",
                json!({
                    "sandbox_id": instance.external_id,
                    "process_id": process_id,
                }),
                &[],
            )
            .await;
        refresh_lease(context, config, instance).await?;

        let exit_code = answer
            .get("returncode")
            .and_then(Value::as_i64)
            .unwrap_or(-1) as i32;
        let stdout = String::from_utf8_lossy(&stdout).into_owned();
        let stderr = String::from_utf8_lossy(&stderr).into_owned();
        let total_lines = stdout.lines().count() + stderr.lines().count();
        Ok(SessionSandboxExecResponse {
            exit_code,
            success: exit_code == 0,
            raw_output: Some(format!("{stdout}{stderr}")),
            stdout,
            stderr,
            truncated: false,
            total_lines,
            hint: answer
                .get("restarted")
                .and_then(Value::as_str)
                .map(str::to_string),
        })
    }

    async fn read_file(
        &self,
        context: &dyn SessionSandboxContext,
        config: &SessionSandboxConfig,
        instance: &SessionSandboxInstance,
        path: &str,
    ) -> Result<SessionSandboxReadFileResponse, ToolExecutionResult> {
        let client = client(context, config).await?;
        let (_, payload) = client
            .call(
                "read",
                json!({ "sandbox_id": instance.external_id, "path": path }),
                &[],
            )
            .await
            .map_err(tool_error)?;
        refresh_lease(context, config, instance).await?;
        Ok(match String::from_utf8(payload.clone()) {
            Ok(content) => SessionSandboxReadFileResponse {
                path: path.to_string(),
                content,
                encoding: "utf-8".to_string(),
            },
            Err(_) => SessionSandboxReadFileResponse {
                path: path.to_string(),
                content: base64::engine::general_purpose::STANDARD.encode(payload),
                encoding: "base64".to_string(),
            },
        })
    }

    async fn write_file(
        &self,
        context: &dyn SessionSandboxContext,
        config: &SessionSandboxConfig,
        instance: &SessionSandboxInstance,
        path: &str,
        content: &[u8],
    ) -> Result<SessionSandboxWriteFileResponse, ToolExecutionResult> {
        let client = client(context, config).await?;
        client
            .call(
                "write",
                json!({
                    "sandbox_id": instance.external_id,
                    "path": path,
                    "mode": Value::Null,
                }),
                content,
            )
            .await
            .map_err(tool_error)?;
        refresh_lease(context, config, instance).await?;
        Ok(SessionSandboxWriteFileResponse {
            path: path.to_string(),
            bytes_written: content.len(),
        })
    }

    async fn status(
        &self,
        context: &dyn SessionSandboxContext,
        config: &SessionSandboxConfig,
        state: &SessionSandboxState,
    ) -> Result<SessionSandboxStatusResponse, ToolExecutionResult> {
        let client = client(context, config).await?;
        let session_status = match client
            .call(
                "wait",
                json!({
                    "sandbox_id": state.instance.external_id,
                    "seconds": 0,
                }),
                &[],
            )
            .await
        {
            Ok((answer, _)) => {
                if answer.get("exit_code").is_some_and(|code| !code.is_null()) {
                    SessionSandboxStatus::Lost
                } else {
                    state.status
                }
            }
            Err(error) if error.is_not_found() => SessionSandboxStatus::Lost,
            Err(error) => return Err(tool_error(error)),
        };
        Ok(SessionSandboxStatusResponse {
            provider: "floo".to_string(),
            session_status,
            external_id: state.instance.external_id.clone(),
            display_name: state.instance.display_name.clone(),
            workspace_path: state.instance.workspace_path.clone(),
            metadata: json!({}),
        })
    }
}

/// The chunk count an output answer starts at, as the Python SDK reads it.
fn answer_after(answer: &Value, asked_after: usize) -> usize {
    answer
        .get("after")
        .and_then(Value::as_u64)
        .map(|after| after as usize)
        .filter(|after| *after >= asked_after)
        .unwrap_or(asked_after)
}

/// Append one answer's output chunks to stdout/stderr. Each chunk is
/// `[descriptor, size]` and the payload holds the chunk bytes in order.
/// Returns how many chunks the answer held.
fn collect_chunks(
    answer: &Value,
    payload: &[u8],
    stdout: &mut Vec<u8>,
    stderr: &mut Vec<u8>,
) -> Result<usize, ToolExecutionResult> {
    let chunks = answer
        .get("chunks")
        .and_then(Value::as_array)
        .ok_or_else(|| ToolExecutionResult::tool_error("Floo output answer had no chunks"))?;
    let mut start = 0usize;
    for chunk in chunks {
        let descriptor = chunk.get(0).and_then(Value::as_u64);
        let size = chunk.get(1).and_then(Value::as_u64).unwrap_or(0) as usize;
        let end = start.saturating_add(size);
        let bytes = payload.get(start..end).ok_or_else(|| {
            ToolExecutionResult::tool_error("Floo output chunks did not match their payload")
        })?;
        match descriptor {
            Some(1) => stdout.extend_from_slice(bytes),
            Some(2) => stderr.extend_from_slice(bytes),
            _ => {
                return Err(ToolExecutionResult::tool_error(
                    "Floo output chunk had an unknown descriptor",
                ));
            }
        }
        start = end;
    }
    if start != payload.len() {
        return Err(ToolExecutionResult::tool_error(
            "Floo output chunks did not match their payload",
        ));
    }
    Ok(chunks.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capability_id_is_floo() {
        assert_eq!(FlooCapability.id(), "floo");
        assert_eq!(FlooCapability.name(), "Floo");
        assert_eq!(FlooSessionSandboxProvider.id(), "floo");
        assert_eq!(FlooConnector.provider_id(), "floo");
    }

    #[test]
    fn chunks_split_stdout_and_stderr() {
        let answer = json!({ "chunks": [[1, 3], [2, 2], [1, 1]] });
        let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
        let taken = collect_chunks(&answer, b"outerr!", &mut stdout, &mut stderr).unwrap();
        assert_eq!(taken, 3);
        assert_eq!(stdout, b"out!");
        assert_eq!(stderr, b"er");
    }

    #[test]
    fn chunks_reject_a_short_payload() {
        let answer = json!({ "chunks": [[1, 9]] });
        let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
        assert!(collect_chunks(&answer, b"out", &mut stdout, &mut stderr).is_err());
    }
}
