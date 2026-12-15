//! Provider-neutral managed session sandbox contracts.

use crate::tools::ToolExecutionResult;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
#[cfg(feature = "openapi")]
use utoipa::ToSchema;
use uuid::Uuid;

/// Capability id for the managed session sandbox capability.
pub const SESSION_SANDBOX_CAPABILITY_ID: &str = "session_sandbox";
/// Secret name used to persist the managed sandbox record for a session.
pub const SESSION_SANDBOX_SECRET_NAME: &str = "session_sandbox";
/// Default idle timeout for auto-pausing the managed sandbox.
pub const DEFAULT_SESSION_SANDBOX_IDLE_TIMEOUT_SECS: u64 = 180;

/// Provider-side label every Everruns-created resource carries, tool-created
/// sandboxes included.
pub const LABEL_EVERRUNS: &str = "everruns";
/// Provider-side label only managed Session Sandboxes carry. The orphan scan
/// requires it, so sandboxes an agent created with a provider tool are never
/// touched by it.
pub const LABEL_MANAGED: &str = "everruns.managed";
/// Provider-side label naming the owning organization (public `org_…` id).
pub const LABEL_ORG_ID: &str = "everruns.org_id";
/// Provider-side label naming the owning Session. A Session owns exactly one
/// logical managed Sandbox per provider, so this also identifies the logical
/// Sandbox: its row id is assigned when the state is first saved, after the
/// provider create returns, and so cannot be stamped on the resource.
pub const LABEL_SESSION_ID: &str = "everruns.session_id";

/// Session sandbox configuration.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SessionSandboxConfig {
    /// Concrete provider id (e.g. `daytona`).
    pub provider: String,
    /// Start the sandbox proactively when the session is created.
    #[serde(default = "default_true")]
    pub auto_start: bool,
    /// Pause the sandbox after this much session inactivity.
    #[serde(default = "default_idle_timeout")]
    pub idle_pause_after_seconds: u64,
    /// Whether the control plane should pause this sandbox when the timeout elapses.
    #[serde(default = "default_true")]
    pub idle_pause_enabled: bool,
    /// Credential owner pinned when the Session is created. This contains only
    /// stable identifiers; credential material remains in the host store.
    #[serde(default)]
    pub credential: SessionSandboxCredential,
    /// Provider-specific extra configuration.
    #[serde(default = "default_provider_config")]
    pub provider_config: Value,
    /// Optional one-time initialization commands executed after create.
    #[serde(default)]
    pub init: SessionSandboxInitConfig,
}

impl SessionSandboxConfig {
    /// Whether the sandbox is created with a desktop: `provider_config.desktop`
    /// is `true` or an object of computer-use settings (display size and
    /// action limits).
    ///
    /// The `record` key is not a computer-use setting and is left out; read it
    /// with [`Self::desktop_recording`].
    pub fn desktop(&self) -> Option<Value> {
        match self.provider_config.get("desktop") {
            Some(Value::Bool(true)) => Some(Value::Object(Default::default())),
            Some(Value::Object(settings)) => {
                let mut settings = settings.clone();
                settings.remove(DESKTOP_RECORD_KEY);
                Some(Value::Object(settings))
            }
            _ => None,
        }
    }

    /// Whether the desktop is recorded as video: on for every desktop unless
    /// `provider_config.desktop.record` is `false`.
    pub fn desktop_recording(&self) -> bool {
        self.desktop().is_some()
            && self
                .provider_config
                .get("desktop")
                .and_then(|desktop| desktop.get(DESKTOP_RECORD_KEY))
                .and_then(Value::as_bool)
                .unwrap_or(true)
    }
}

/// Key of `provider_config.desktop` that turns desktop recording off.
pub const DESKTOP_RECORD_KEY: &str = "record";

/// The bytes of a [`DesktopRecording`], streamed from the sandbox in chunks.
pub type RecordingBody = futures::stream::BoxStream<'static, Result<Vec<u8>, String>>;

/// A finished recording of a sandbox desktop, collected from the provider.
///
/// Decision: the video is a stream, never a buffer, so a long recording costs
/// the collector a chunk of memory rather than its whole size. Because the
/// stream reads from the sandbox, the recording stays there until the caller
/// has stored it and awaits [`DesktopRecording::remove`]; a failed store
/// leaves it for the next collection.
pub struct DesktopRecording {
    /// File name to store it under, e.g. `2026-10-26T19-50-00Z.mp4`.
    pub file_name: String,
    /// Length in seconds, when the provider reports it.
    pub duration_seconds: Option<f64>,
    /// Size of the video file in bytes, as the provider reports it.
    pub size_bytes: u64,
    /// The video, or `None` when it was larger than the provider's limit.
    pub body: Option<RecordingBody>,
    /// Deletes the recording from the sandbox.
    pub remove: futures::future::BoxFuture<'static, Result<(), String>>,
}

impl std::fmt::Debug for DesktopRecording {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DesktopRecording")
            .field("file_name", &self.file_name)
            .field("duration_seconds", &self.duration_seconds)
            .field("size_bytes", &self.size_bytes)
            .field("has_body", &self.body.is_some())
            .finish_non_exhaustive()
    }
}

impl Default for SessionSandboxConfig {
    fn default() -> Self {
        Self {
            provider: String::new(),
            auto_start: true,
            idle_pause_after_seconds: DEFAULT_SESSION_SANDBOX_IDLE_TIMEOUT_SECS,
            idle_pause_enabled: true,
            credential: SessionSandboxCredential::default(),
            provider_config: default_provider_config(),
            init: SessionSandboxInitConfig::default(),
        }
    }
}

/// Where a managed Sandbox obtains its provider credential.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "openapi", derive(ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum SessionSandboxCredentialSource {
    #[default]
    None,
    SessionUser,
    Agent,
    Organization,
    /// The deployment's own access (for example its Kubernetes cluster for
    /// isolated sandboxes): no user connection, no token from a store.
    Platform,
}

/// Non-secret, session-pinned credential binding.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "openapi", derive(ToSchema))]
pub struct SessionSandboxCredential {
    /// Identity scope from which the provider credential is resolved.
    #[cfg_attr(feature = "openapi", schema(example = "session_user"))]
    pub source: SessionSandboxCredentialSource,
    /// Exact actor owner for user, Agent, and organization grants. Stored
    /// templates and leases written before the actor rename say `virtual_user_id`.
    #[serde(
        default,
        alias = "virtual_user_id",
        skip_serializing_if = "Option::is_none"
    )]
    #[cfg_attr(
        feature = "openapi",
        schema(example = "00000000-0000-0000-0000-000000000001")
    )]
    pub actor_id: Option<Uuid>,
    /// Exact connection for organization grants, which may have several
    /// accounts for one provider.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(
        feature = "openapi",
        schema(example = "00000000-0000-0000-0000-000000000002")
    )]
    pub connection_id: Option<Uuid>,
}

/// One-time sandbox initialization.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct SessionSandboxInitConfig {
    #[serde(default)]
    pub commands: Vec<String>,
}

/// Runtime lifecycle status of the managed sandbox.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SessionSandboxStatus {
    Running,
    Paused,
    /// The provider resource disappeared and must be replaced before use.
    Lost,
}

/// Provider-owned physical environment instance record.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct SessionSandboxInstance {
    /// Provider-specific stable identifier (e.g. Daytona sandbox id).
    pub external_id: String,
    /// Optional human-readable name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    /// Optional default workspace path inside the sandbox.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workspace_path: Option<String>,
    /// Provider-specific non-secret payload needed for resume/ops.
    #[serde(default)]
    pub provider_state: Value,
    /// Provider-specific non-secret metadata for UI/debugging.
    #[serde(default)]
    pub metadata: Value,
}

/// Persisted managed environment state.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SessionSandboxState {
    /// Hosted logical-sandbox identity and incarnation fence. Legacy secret
    /// records omit it and acquire one when they are adopted into durable
    /// control-plane state.
    #[serde(skip)]
    pub sandbox: Option<crate::sandbox_checkpoint::SandboxRef>,
    pub provider: String,
    pub status: SessionSandboxStatus,
    pub instance: SessionSandboxInstance,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub init_completed_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_init_error: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// Provider-neutral exec request.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SessionSandboxExecRequest {
    pub command: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
    #[serde(default = "default_output_mode")]
    pub output_mode: String,
}

/// Provider-neutral exec result.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SessionSandboxExecResponse {
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
    pub success: bool,
    pub truncated: bool,
    pub total_lines: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub raw_output: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
}

/// Provider-neutral file read result.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SessionSandboxReadFileResponse {
    pub path: String,
    pub content: String,
    pub encoding: String,
}

/// Provider-neutral file write result.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SessionSandboxWriteFileResponse {
    pub path: String,
    pub bytes_written: usize,
}

/// Provider-neutral status view.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SessionSandboxStatusResponse {
    pub provider: String,
    pub session_status: SessionSandboxStatus,
    pub external_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workspace_path: Option<String>,
    #[serde(default)]
    pub metadata: Value,
}

/// Session-scoped services used by a sandbox provider. Hosts supply the adapter;
/// provider implementations never need a runtime or control-plane context type.
#[async_trait::async_trait]
pub trait SessionSandboxContext: Send + Sync {
    fn session_id(&self) -> crate::typed_id::SessionId;

    /// Clone the service handle for long-running lease heartbeats.
    fn clone_context(&self) -> std::sync::Arc<dyn SessionSandboxContext>;

    async fn connection_token(&self, provider: &str)
    -> Result<Option<String>, ToolExecutionResult>;

    /// Resolve the provider credential selected by the Session sandbox policy.
    /// Unlike ordinary tool connections, this never falls back to another
    /// identity or account.
    async fn sandbox_connection_token(
        &self,
        provider: &str,
        credential: &SessionSandboxCredential,
    ) -> Result<Option<String>, ToolExecutionResult>;

    /// Non-secret labels for resources created on behalf of this session.
    async fn resource_labels(&self) -> serde_json::Map<String, Value>;

    /// The session's merged network access list (harness, Agent, Session),
    /// which a provider enforces on the sandbox's own outbound traffic where
    /// it can (`runtime::sandbox_egress`).
    #[cfg(feature = "runtime")]
    fn network_access(&self) -> Option<crate::runtime::network_access::NetworkAccessList> {
        None
    }

    /// A credential for tunnelling the sandbox's own traffic through the
    /// host's tenant egress proxy, valid for `valid_for`; `None` when the host
    /// does not route sandboxes. An error means routing is configured but
    /// unusable, and the sandbox must not start with direct egress instead.
    #[cfg(feature = "runtime")]
    fn sandbox_proxy_credential(
        &self,
        _valid_for: std::time::Duration,
    ) -> Result<Option<crate::runtime::SandboxProxyCredential>, ToolExecutionResult> {
        Ok(None)
    }

    /// Labels for the managed Session Sandbox itself: [`Self::resource_labels`]
    /// plus [`LABEL_MANAGED`], which the orphan scan keys on.
    async fn managed_resource_labels(&self) -> serde_json::Map<String, Value> {
        let mut labels = self.resource_labels().await;
        labels.insert(LABEL_MANAGED.to_string(), json!("true"));
        labels
    }

    /// Encrypted session-secret storage for provider bootstrap credentials that
    /// must survive pause/resume but must never enter the non-secret Sandbox
    /// snapshot.
    async fn get_provider_secret(
        &self,
        _name: &str,
    ) -> Result<Option<String>, ToolExecutionResult> {
        Ok(None)
    }

    async fn set_provider_secret(
        &self,
        _name: &str,
        _value: &str,
    ) -> Result<(), ToolExecutionResult> {
        Err(ToolExecutionResult::internal_error_msg(
            "Sandbox provider secret storage is unavailable",
        ))
    }

    async fn delete_provider_secret(&self, _name: &str) -> Result<(), ToolExecutionResult> {
        Ok(())
    }

    /// Refresh the cleanup lease, when the host supports leased resources.
    async fn refresh_lease(&self, lease: SessionSandboxLease) -> Result<(), ToolExecutionResult>;

    async fn release_lease(
        &self,
        provider: &str,
        external_id: &str,
    ) -> Result<(), ToolExecutionResult>;
}

/// Non-secret resource metadata for a sandbox cleanup lease. The context resolves
/// the owner from its bound connection rather than accepting ownership input.
#[derive(Debug, Clone)]
pub struct SessionSandboxLease {
    pub provider: String,
    pub external_id: String,
    pub display_name: Option<String>,
    pub duration_seconds: u32,
    pub credential: SessionSandboxCredential,
    pub metadata: Value,
}

/// A provider-side sandbox found by label, independent of any Session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnedSandbox {
    pub external_id: String,
    /// Labels/tags/metadata as the provider reports them.
    pub labels: std::collections::BTreeMap<String, String>,
    /// Provider-native state, for logs.
    pub state: String,
    /// Whether the sandbox still holds compute (and so is worth stopping).
    pub active: bool,
    pub created_at: Option<chrono::DateTime<chrono::Utc>>,
}

/// Failure of a credential-only provider operation (orphan scan).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SandboxAdminError {
    /// The provider cannot list or act on sandboxes without a Session.
    Unsupported,
    Provider(String),
}

impl std::fmt::Display for SandboxAdminError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unsupported => f.write_str("operation unsupported by this provider"),
            Self::Provider(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for SandboxAdminError {}

/// What a provider reports about one of its sandboxes, for diagnostics.
///
/// Decision: providers build this field by field from an allowlist and never
/// pass their raw object through. Provider objects carry secrets next to
/// state: Daytona's sandbox has the agent's `env` and an `outboundProxyUrl`
/// holding the egress proxy credential, E2B's has `envdAccessToken`. Free text
/// (`error`) is scrubbed by the caller before it is stored or returned.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ProviderSandboxView {
    pub external_id: String,
    /// Whether the provider still knows the sandbox. `false` when it answered
    /// "not found"; every other field is then empty.
    pub exists: bool,
    /// Provider-native state, lowercase (`started`, `stopped`, `paused`, ...).
    pub state: String,
    /// Whether the sandbox holds compute (and so bills for it), when known.
    pub active: Option<bool>,
    /// The state the provider itself is moving toward, when it reports one.
    pub desired_state: Option<String>,
    /// The provider's own error or exit reason.
    pub error: Option<String>,
    /// Whether the provider says it can recover from `error`.
    pub recoverable: Option<bool>,
    pub created_at: Option<chrono::DateTime<chrono::Utc>>,
    pub updated_at: Option<chrono::DateTime<chrono::Utc>>,
    /// Last activity the provider recorded.
    pub last_activity_at: Option<chrono::DateTime<chrono::Utc>>,
    /// The provider's own idle stop, in minutes; `Some(0)` is off. It acts
    /// independently of Everruns' idle pause.
    pub auto_stop_minutes: Option<i64>,
    pub auto_archive_minutes: Option<i64>,
    pub auto_delete_minutes: Option<i64>,
    /// When the provider will end the sandbox on its own (E2B timeout).
    pub ends_at: Option<chrono::DateTime<chrono::Utc>>,
    /// Labels Everruns set (`everruns*` keys only).
    pub labels: std::collections::BTreeMap<String, String>,
    /// Allowlisted, non-secret provider details: size, region, image.
    pub details: std::collections::BTreeMap<String, String>,
}

impl ProviderSandboxView {
    /// The provider answered "not found".
    pub fn missing(external_id: &str) -> Self {
        Self {
            external_id: external_id.to_string(),
            exists: false,
            state: "not_found".to_string(),
            ..Self::default()
        }
    }

    /// Keep only the labels Everruns sets.
    pub fn everruns_labels<I, K, V>(labels: I) -> std::collections::BTreeMap<String, String>
    where
        I: IntoIterator<Item = (K, V)>,
        K: Into<String>,
        V: Into<String>,
    {
        labels
            .into_iter()
            .map(|(k, v)| (k.into(), v.into()))
            .filter(|(k, _)| k == LABEL_EVERRUNS || k.starts_with("everruns."))
            .collect()
    }
}

/// Provider trait implemented by integration crates.
#[async_trait::async_trait]
pub trait SessionSandboxProvider: Send + Sync {
    fn id(&self) -> &str;

    /// List the account's sandboxes carrying every label in `labels`.
    /// Takes the provider credential directly: the orphan scan runs with no
    /// Session. Callers must still re-check labels on the result.
    async fn list_owned(
        &self,
        _token: &str,
        _labels: &std::collections::BTreeMap<String, String>,
    ) -> Result<Vec<OwnedSandbox>, SandboxAdminError> {
        Err(SandboxAdminError::Unsupported)
    }

    /// Stop (pause) one sandbox by provider id, keeping its data. A sandbox
    /// that is already gone counts as stopped.
    async fn stop_by_id(&self, _token: &str, _external_id: &str) -> Result<(), SandboxAdminError> {
        Err(SandboxAdminError::Unsupported)
    }

    /// Delete one sandbox by provider id. A sandbox that is already gone
    /// counts as deleted.
    async fn delete_by_id(
        &self,
        _token: &str,
        _external_id: &str,
    ) -> Result<(), SandboxAdminError> {
        Err(SandboxAdminError::Unsupported)
    }

    /// Read-only: what the provider reports about one sandbox right now.
    /// A sandbox that is gone answers `Ok(ProviderSandboxView::missing)`.
    /// Takes the provider credential directly, like the orphan-scan calls.
    async fn describe_by_id(
        &self,
        _token: &str,
        _external_id: &str,
    ) -> Result<ProviderSandboxView, SandboxAdminError> {
        Err(SandboxAdminError::Unsupported)
    }

    async fn create(
        &self,
        context: &dyn SessionSandboxContext,
        config: &SessionSandboxConfig,
    ) -> Result<SessionSandboxInstance, ToolExecutionResult>;

    /// Create this session's sandbox as a copy of `source`, the live sandbox
    /// of the session it was forked or spawned from, on the same account.
    ///
    /// `Ok(None)` means this provider, or this particular sandbox, cannot be
    /// copied; the caller then creates a fresh sandbox and seeds it from the
    /// workspace as usual. An `Err` is treated the same way after it is
    /// logged: a copy is an optimization, never a reason for a turn to fail.
    ///
    /// The copy belongs to this session from the start: its own name, labels,
    /// lease, egress credential and recovery state. Providers keep the default
    /// when they have no copy primitive.
    async fn fork(
        &self,
        _context: &dyn SessionSandboxContext,
        _config: &SessionSandboxConfig,
        _source: &SessionSandboxInstance,
    ) -> Result<Option<SessionSandboxInstance>, ToolExecutionResult> {
        Ok(None)
    }

    async fn resume(
        &self,
        context: &dyn SessionSandboxContext,
        config: &SessionSandboxConfig,
        instance: &SessionSandboxInstance,
    ) -> Result<SessionSandboxInstance, ToolExecutionResult>;

    async fn pause(
        &self,
        context: &dyn SessionSandboxContext,
        config: &SessionSandboxConfig,
        instance: &SessionSandboxInstance,
    ) -> Result<SessionSandboxInstance, ToolExecutionResult>;

    async fn delete(
        &self,
        context: &dyn SessionSandboxContext,
        config: &SessionSandboxConfig,
        instance: &SessionSandboxInstance,
    ) -> Result<(), ToolExecutionResult>;

    async fn exec(
        &self,
        context: &dyn SessionSandboxContext,
        config: &SessionSandboxConfig,
        instance: &SessionSandboxInstance,
        request: &SessionSandboxExecRequest,
    ) -> Result<SessionSandboxExecResponse, ToolExecutionResult>;

    async fn read_file(
        &self,
        context: &dyn SessionSandboxContext,
        config: &SessionSandboxConfig,
        instance: &SessionSandboxInstance,
        path: &str,
    ) -> Result<SessionSandboxReadFileResponse, ToolExecutionResult>;

    async fn write_file(
        &self,
        context: &dyn SessionSandboxContext,
        config: &SessionSandboxConfig,
        instance: &SessionSandboxInstance,
        path: &str,
        content: &[u8],
    ) -> Result<SessionSandboxWriteFileResponse, ToolExecutionResult>;

    /// Persist the current workspace after a completed mutating operation.
    /// Providers without disposable local filesystems may keep the default.
    async fn checkpoint(
        &self,
        _context: &dyn SessionSandboxContext,
        _config: &SessionSandboxConfig,
        instance: &SessionSandboxInstance,
    ) -> Result<SessionSandboxInstance, ToolExecutionResult> {
        Ok(instance.clone())
    }

    /// Point the provider's recovery state at `revision`, or clear it when
    /// `None`, without touching the running workspace.
    ///
    /// Reconciliation decides which revision a session may recover to from the
    /// checkpoint records; this is how that decision reaches the provider state
    /// the restore actually reads. Providers with no recovery state keep the
    /// default: there is nothing to rewind, and reconciliation is a no-op for
    /// them.
    async fn rewind_checkpoint(
        &self,
        _context: &dyn SessionSandboxContext,
        _config: &SessionSandboxConfig,
        instance: &SessionSandboxInstance,
        _revision: Option<&str>,
    ) -> Result<SessionSandboxInstance, ToolExecutionResult> {
        Ok(instance.clone())
    }

    /// Open the desktop of a sandbox created with a desktop
    /// (`provider_config.desktop`), started at `display` size. Providers
    /// without desktops keep the default refusal.
    #[cfg(feature = "runtime")]
    async fn open_desktop(
        &self,
        _context: &dyn SessionSandboxContext,
        _config: &SessionSandboxConfig,
        _instance: &SessionSandboxInstance,
        _display: crate::runtime::computer_use::DisplaySize,
    ) -> Result<Box<dyn crate::runtime::computer_use::ComputerSession>, ToolExecutionResult> {
        Err(ToolExecutionResult::tool_error(format!(
            "the {} sandbox has no desktop",
            self.id()
        )))
    }

    /// Stop the desktop's recordings and hand back the finished ones, removing
    /// them from the sandbox. Called when the Session goes idle, so each turn's
    /// desktop work becomes one video. Providers that cannot record keep the
    /// default: nothing to collect.
    async fn collect_desktop_recordings(
        &self,
        _context: &dyn SessionSandboxContext,
        _config: &SessionSandboxConfig,
        _instance: &SessionSandboxInstance,
    ) -> Result<Vec<DesktopRecording>, ToolExecutionResult> {
        Ok(Vec::new())
    }

    async fn status(
        &self,
        context: &dyn SessionSandboxContext,
        config: &SessionSandboxConfig,
        state: &SessionSandboxState,
    ) -> Result<SessionSandboxStatusResponse, ToolExecutionResult>;
}

/// Inventory registration point for concrete session sandbox providers.
#[cfg(feature = "session-sandbox")]
pub struct SessionSandboxProviderPlugin {
    pub factory: fn() -> Box<dyn SessionSandboxProvider>,
}

#[cfg(feature = "session-sandbox")]
inventory::collect!(SessionSandboxProviderPlugin);

/// Look up a registered provider by id.
#[cfg(feature = "session-sandbox")]
pub fn create_session_sandbox_provider(
    provider_id: &str,
) -> Option<Box<dyn SessionSandboxProvider>> {
    inventory::iter::<SessionSandboxProviderPlugin>
        .into_iter()
        .map(|plugin| (plugin.factory)())
        .find(|provider| provider.id() == provider_id)
}

fn default_true() -> bool {
    true
}
fn default_idle_timeout() -> u64 {
    DEFAULT_SESSION_SANDBOX_IDLE_TIMEOUT_SECS
}
fn default_provider_config() -> Value {
    json!({})
}
fn default_output_mode() -> String {
    // EVE-489: persistence-first default for exec-style sandbox tools.
    "auto".to_string()
}

#[cfg(test)]
mod desktop_tests {
    use super::*;

    fn config(provider_config: Value) -> SessionSandboxConfig {
        SessionSandboxConfig {
            provider: "daytona".to_string(),
            provider_config,
            ..Default::default()
        }
    }

    #[test]
    fn desktops_are_recorded_unless_turned_off() {
        assert!(config(json!({"desktop": true})).desktop_recording());
        assert!(config(json!({"desktop": {"display_width": 800}})).desktop_recording());
        assert!(!config(json!({"desktop": {"record": false}})).desktop_recording());
        assert!(!config(json!({})).desktop_recording());
        assert!(!config(json!({"desktop": false, "record": true})).desktop_recording());
    }

    #[test]
    fn the_record_switch_is_not_a_computer_use_setting() {
        let settings = config(json!({"desktop": {"record": false, "display_width": 800}}))
            .desktop()
            .unwrap();
        assert_eq!(settings, json!({"display_width": 800}));
    }
}
