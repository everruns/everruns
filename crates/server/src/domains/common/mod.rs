pub mod command_schemas;
mod context_services;
pub mod public_error;

// Domain command infrastructure.
//
// The Command trait, CommandError, CommandContext (Ctx), and inventory-based
// dispatch. See knowledge/foundations/domains.md for the full pattern spec.

use crate::kernel_imports::{
    Caller, EgressService, PermissionResolver, Policy, PolicyError,
    contracts::driver_registry::DriverRegistry,
};
use crate::records::FeatureFlags;
use crate::storage::StorageBackend;
use axum::Json;
use axum::http::StatusCode;
use everruns_contracts::error_causes::WithCauses as _;
use everruns_contracts::typed_id::SessionId;
#[cfg(test)]
use everruns_core::DefaultPermissionResolver;
use everruns_durable::WorkflowEventStore;
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, LazyLock};
use utoipa::ToSchema;

use crate::common_dto::{AllowedAction, ErrorResponse};

// ============================================================================
// CommandError — protocol-agnostic, adapters map to HTTP status / MCP string
// ============================================================================

/// Stable, lower-snake-case category for a command failure. The token set is
/// part of the public MCP contract; do not rename or drop tokens without a spec update.
#[derive(Debug, thiserror::Error)]
pub enum CommandErrorKind {
    #[error("{0}")]
    BadRequest(String),
    #[error("{0}")]
    Unprocessable(String),
    #[error("{0}")]
    Forbidden(String),
    #[error("{0}")]
    NotFound(String),
    #[error("{0}")]
    Conflict(String),
    #[error("{0}")]
    RateLimited(String),
    #[error("{0}")]
    Unavailable(String),
    #[error(transparent)]
    Internal(#[from] anyhow::Error),
}

#[cfg(test)]
pub(crate) mod transport_error_test_support;

/// Command failure with optional agent-actionable extensions.
///
/// Carries the `kind`/`message` pair plus the RFC 9457 Problem Details
/// extensions (`code`, `allowed_actions`, `retry_after_seconds`). The HTTP
/// adapter (`From<CommandError> for (StatusCode, Json<ErrorResponse>)`)
/// propagates every extension. MCP `execute` keeps emitting
/// `<kind>: <message>` for bashkit compatibility; surfacing extensions over
/// MCP is a planned additive extension.
#[derive(Debug)]
pub struct CommandError {
    pub kind: CommandErrorKind,
    pub code: Option<String>,
    pub allowed_actions: Vec<AllowedAction>,
    pub retry_after_seconds: Option<u32>,
}

impl std::fmt::Display for CommandError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.kind.fmt(f)
    }
}

impl std::error::Error for CommandError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.kind)
    }
}

impl From<CommandErrorKind> for CommandError {
    fn from(kind: CommandErrorKind) -> Self {
        Self {
            kind,
            code: None,
            allowed_actions: Vec::new(),
            retry_after_seconds: None,
        }
    }
}

// Decision: `?` on an anyhow error classifies it (typed errors, pool
// exhaustion, uniqueness, known bad-request messages) instead of always
// mapping to 500, so command code never needs `.map_err(classify_anyhow)`.
impl From<anyhow::Error> for CommandError {
    fn from(e: anyhow::Error) -> Self {
        classify_anyhow(e)
    }
}

impl CommandError {
    pub fn status(&self) -> StatusCode {
        match &self.kind {
            CommandErrorKind::BadRequest(_) => StatusCode::BAD_REQUEST,
            CommandErrorKind::Unprocessable(_) => StatusCode::UNPROCESSABLE_ENTITY,
            CommandErrorKind::Forbidden(_) => StatusCode::FORBIDDEN,
            CommandErrorKind::NotFound(_) => StatusCode::NOT_FOUND,
            CommandErrorKind::Conflict(_) => StatusCode::CONFLICT,
            CommandErrorKind::RateLimited(_) => StatusCode::TOO_MANY_REQUESTS,
            CommandErrorKind::Unavailable(_) => StatusCode::SERVICE_UNAVAILABLE,
            CommandErrorKind::Internal(_) => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }

    /// Plain message for transport adapters (MCP `<kind>: <message>` etc.).
    ///
    /// For `Internal` this currently returns the underlying anyhow message,
    /// which MAY contain sensitive context (provider hints, stack-trace tail,
    /// SQL fragments). Transport adapters that emit responses to untrusted
    /// callers (HTTP body, public MCP, etc.) MUST redact the `Internal`
    /// variant themselves rather than echoing this value verbatim. The HTTP
    /// adapter (`From<CommandError> for (StatusCode, Json<ErrorResponse>)`)
    /// already does this.
    pub fn message(&self) -> String {
        self.kind.to_string()
    }

    pub fn not_found(resource: &str) -> Self {
        CommandError::not_found_msg(format!("{resource} not found"))
    }

    /// Build a NotFound with the supplied message verbatim. Use when the
    /// `"<resource> not found"` template isn't a fit (e.g. dispatch told us
    /// "Unknown command: foo").
    pub fn not_found_msg(message: impl Into<String>) -> Self {
        CommandErrorKind::NotFound(message.into()).into()
    }

    pub fn feature_not_enabled(flag: &str) -> Self {
        Self::not_found_msg(format!("Feature '{flag}' is not enabled"))
            .with_code("feature_not_enabled")
    }

    pub fn bad_request(msg: impl Into<String>) -> Self {
        CommandErrorKind::BadRequest(msg.into()).into()
    }

    pub fn unprocessable(msg: impl Into<String>) -> Self {
        CommandErrorKind::Unprocessable(msg.into()).into()
    }

    pub fn conflict(msg: impl Into<String>) -> Self {
        CommandErrorKind::Conflict(msg.into()).into()
    }

    pub fn rate_limited(msg: impl Into<String>) -> Self {
        CommandErrorKind::RateLimited(msg.into()).into()
    }
    pub fn unavailable(msg: impl Into<String>) -> Self {
        CommandErrorKind::Unavailable(msg.into()).into()
    }

    pub fn forbidden(msg: impl Into<String>) -> Self {
        CommandErrorKind::Forbidden(msg.into()).into()
    }

    pub fn internal(err: anyhow::Error) -> Self {
        CommandErrorKind::Internal(err).into()
    }

    // ---- Agent-actionable extension builders ------------------------------

    /// Attach a stable, machine-readable error code (snake_case).
    pub fn with_code(mut self, code: impl Into<String>) -> Self {
        self.code = Some(code.into());
        self
    }

    /// Attach a recovery action the caller can take.
    pub fn with_action(mut self, action: AllowedAction) -> Self {
        self.allowed_actions.push(action);
        self
    }

    /// Attach a retry hint (seconds). Only meaningful on 429 / transient 503.
    pub fn with_retry_after(mut self, seconds: u32) -> Self {
        self.retry_after_seconds = Some(seconds);
        self
    }
}

/// Convert anyhow::Error to CommandError, classifying known error patterns.
pub fn classify_anyhow(e: anyhow::Error) -> CommandError {
    // PolicyError → Forbidden
    if let Some(pe) = e.downcast_ref::<PolicyError>() {
        return CommandError::forbidden(pe.message.clone());
    }

    // BadRequestError → BadRequest
    if let Some(br) = e.downcast_ref::<crate::errors::BadRequestError>() {
        return CommandError::bad_request(br.message().to_string());
    }

    // ResourceLimitError → Conflict
    if let Some(limit) = e.downcast_ref::<crate::errors::ResourceLimitError>() {
        return limit.to_command_error();
    }

    // ResourceNotFoundError → NotFound
    if let Some(nf) = e.downcast_ref::<crate::errors::ResourceNotFoundError>() {
        return CommandError::not_found(nf.resource());
    }
    if crate::errors::is_database_pool_exhausted(&e) {
        everruns_core::report_repeated_failure!(warn, error = %e.with_causes(), "database request pool exhausted");
        return CommandError::unavailable(crate::errors::DATABASE_POOL_EXHAUSTED_DETAIL)
            .with_code(crate::errors::DATABASE_POOL_EXHAUSTED_CODE)
            .with_retry_after(crate::errors::DATABASE_POOL_RETRY_AFTER_SECONDS);
    }

    let msg = e.to_string();
    let lowered = msg.to_ascii_lowercase();

    if crate::errors::is_database_unique_violation(&e) {
        // THREAT[TM-API-005]: Keep storage diagnostics in server logs only.
        tracing::warn!(error = %e.with_causes(), "database uniqueness conflict");
        return CommandError::conflict(crate::errors::ALREADY_EXISTS_DETAIL)
            .with_code(crate::errors::ALREADY_EXISTS_CODE);
    }
    if crate::errors::is_domain_already_exists_message(&msg) {
        return CommandError::conflict(msg).with_code(crate::errors::ALREADY_EXISTS_CODE);
    }

    // EVE-437: this list catches `anyhow::bail!` strings emitted from
    // `crates/server/src/domains/**` that represent client-input or
    // already-validated resource state, not internal invariants. New entries
    // here keep older calls that have not been migrated to typed errors from
    // silently mapping to 500. New code SHOULD emit `BadRequestError`,
    // `ResourceNotFoundError`, or `PolicyError` directly so this list does
    // not have to grow indefinitely. Each substring is matched against the
    // lowercased anyhow message — keep the patterns short and unambiguous.
    let is_bad_request = [
        "cannot be assigned",
        "cannot be edited",
        "must be archived before deletion",
        "cannot delete built-in",
        "cannot modify built-in",
        "cannot publish archived",
        "cannot unpublish archived",
        "cannot update archived",
        "cannot archive built-in",
        "invalid mcp capability reference",
        "invalid skill capability reference",
        "unsupported locale",
        "unsupported timezone",
        // EVE-437: harness validation
        "harness inheritance cycle detected",
        "harness cannot inherit from itself",
        "parent harness must be active",
        "cannot archive or delete harness while child harnesses",
        // EVE-437: unique-name allocation in agents/harnesses queries
        "could not find a unique name",
        // EVE-437: eval target validation
        "eval target must specify",
        "harness_id and harness_name are mutually exclusive",
        // EVE-437: MCP server config validation (auth-mode and key checks)
        "only api key mcp servers can store an api key",
        "api key auth mode requires",
        "oauth mcp servers require a user connection",
        // EVE-649: org MCP servers reject stdio/local transports at
        // create/update — client-supplied config, not an internal invariant.
        "stdio mcp servers are not supported for organization mcp servers",
    ]
    .iter()
    .any(|pattern| lowered.contains(pattern));

    if is_bad_request {
        return CommandError::bad_request(msg);
    }

    CommandError::internal(e)
}

// ============================================================================
// HTTP error conversion
// ============================================================================

impl From<CommandError> for (StatusCode, Json<ErrorResponse>) {
    fn from(e: CommandError) -> Self {
        let status = e.status();
        let CommandError {
            kind,
            code,
            allowed_actions,
            retry_after_seconds,
        } = e;
        let mut body = match kind {
            CommandErrorKind::Internal(inner) => {
                tracing::error!(error = %inner.with_causes(), "Command error");
                ErrorResponse::new("Internal server error")
                    .with_code(code.unwrap_or_else(|| "internal_error".to_string()))
            }
            other => {
                let mut body = ErrorResponse::new(other.to_string());
                if let Some(c) = code {
                    body = body.with_code(c);
                }
                body
            }
        };
        for action in allowed_actions {
            body = body.with_action(action);
        }
        if let Some(secs) = retry_after_seconds {
            body = body.with_retry_after(secs);
        }
        body.into_response(status)
    }
}

// ============================================================================
// CommandMeta — static metadata for catalog generation
// ============================================================================

/// Path prefix marking a command as internal worker plumbing.
///
/// Decision: worker operations that are not user-facing (session schedule
/// store calls, for one) are still domain commands, so the gRPC worker and the
/// in-process worker reach them through the same `dispatch` instead of a
/// bespoke RPC plus a direct adapter each. The prefix keeps them off every
/// public surface: no REST route (`/v1/` only), no OpenAPI entry, no MCP
/// discover/query/execute, no `/v1/platform/commands`, no command tree. `Command::run`
/// refuses them to any caller but `Caller::internal`, so a worker token acting
/// for a user cannot reach them either. A path rather than a new `#[command]`
/// argument because exposure is already decided by path (`/v1/platform/durable/`,
/// `/test/`), and one rule is easier to audit than two.
pub const INTERNAL_COMMAND_PATH_PREFIX: &str = "/internal/";

#[derive(Debug, Clone)]
pub struct CommandMeta {
    pub name: &'static str,
    pub category: &'static str,
    pub description: &'static str,
    pub method: &'static str,
    pub path: &'static str,
}

impl CommandMeta {
    /// Dedicated credential entry stays outside agent tools and their transcripts.
    /// The authenticated HTTP handler still runs the command's policy normally.
    pub fn is_interactive_secret_setup(&self) -> bool {
        self.name == "register_external_agent"
    }

    /// Whether this is internal worker plumbing; see
    /// [`INTERNAL_COMMAND_PATH_PREFIX`].
    pub fn is_internal(&self) -> bool {
        self.path.starts_with(INTERNAL_COMMAND_PATH_PREFIX)
    }

    /// Undeployed split Knowledge commands remain usable by internal migration
    /// code, but are absent from discovery and public command dispatch.
    pub fn is_retired(&self) -> bool {
        matches!(self.category, "knowledge_bases" | "knowledge_indexes")
    }

    /// Feature flag required for this operation to exist in an organization's
    /// API-derived command surfaces.
    pub fn required_feature(&self) -> Option<&'static str> {
        match self.category {
            "evals" => Some("evals"),
            "skills" => Some("skills"),
            "observers" => Some("observers"),
            _ => None,
        }
    }

    pub fn is_enabled(&self, feature_flags: &FeatureFlags) -> bool {
        self.required_feature()
            .is_none_or(|flag| feature_flags.is_enabled(flag))
    }
}

// ============================================================================
// Ctx — shared execution context
// ============================================================================

static DEFAULT_DRIVER_REGISTRY: LazyLock<Arc<DriverRegistry>> =
    LazyLock::new(|| Arc::new(crate::worker_runtime::create_driver_registry()));

/// The built-in driver registry, for static driver metadata such as curated
/// model recommendations.
pub(crate) fn default_driver_registry() -> Arc<DriverRegistry> {
    DEFAULT_DRIVER_REGISTRY.clone()
}

#[cfg(test)]
pub(crate) fn all_feature_flags_for_test() -> FeatureFlags {
    // Built from the flag map so a new flag is covered without editing this helper.
    let all_on: serde_json::Map<String, serde_json::Value> = FeatureFlags::default()
        .to_map()
        .0
        .into_keys()
        .map(|name| (name, true.into()))
        .collect();
    serde_json::from_value(all_on.into()).expect("every flag in the map deserializes")
}

#[derive(Clone)]
pub struct Ctx {
    pub caller: Caller,
    // SECURITY: Threaded through every caller (HTTP/MCP/gRPC/platform) so
    // `Command::run` evaluates policies against the active (possibly
    // SaaS-custom) resolver. Never bypass via `Policy::evaluate` — that
    // hardcodes `DefaultPermissionResolver`.
    pub permission_resolver: Arc<dyn PermissionResolver>,
    pub db: Arc<StorageBackend>,
    /// Platform driver declarations used by domain validation at provider/model
    /// trust boundaries.
    pub driver_registry: Arc<DriverRegistry>,
    /// Connection providers available to the deployment. Optional because most
    /// command contexts do not inspect connector discovery.
    pub connector_registry: Option<everruns_contracts::connector::ConnectorRegistry>,
    pub feature_flags: FeatureFlags,
    pub slack_provisioner: Option<
        Arc<dyn crate::domains::agent_channels::record::slack_provisioning::SlackAppProvisioner>,
    >,
    pub capability_service: Arc<crate::services::CapabilityService>,
    pub encryption: Option<Arc<crate::storage::encryption::EncryptionService>>,
    /// Cross-transport resource-creation throttles. Commands that enforce a
    /// throttle use this shared instance so HTTP, MCP, and other adapters
    /// consume the same bucket.
    pub org_rate_limiter: Option<crate::auth::rate_limit::OrgRateLimiter>,
    pub session_service: Option<Arc<crate::domains::sessions::SessionService>>,
    pub message_service: Option<Arc<crate::domains::messages::MessageService>>,
    pub event_service: Option<Arc<crate::services::EventService>>,
    pub session_file_service: Option<Arc<crate::domains::session_files::WorkspaceFileService>>,
    /// The session whose agent runtime this caller is, when it is one.
    ///
    /// Not the session a command operates on: that arrives in the command's
    /// own params. This states who is calling, and gates exactly one thing —
    /// the session's private `/memory/user` mount (TM-TENANT-013). Internal
    /// callers that are not a session runtime (Slack, FCP, the capability
    /// service, the durable seal) leave it `None`.
    pub acting_for_session: Option<SessionId>,
    /// Why and through which surface the caller changes things; REST leaves it
    /// to the HTTP layer. See `domains::change_history`.
    pub change_intent: Option<crate::domains::change_history::ChangeIntent>,
    pub session_sandbox_service:
        Option<Arc<crate::domains::session_sandbox::SessionSandboxService>>,
    pub session_schedule_service:
        Option<Arc<crate::domains::session_schedules::SessionScheduleService>>,
    pub notification_service: Option<Arc<crate::domains::notifications::NotificationService>>,
    pub model_service: Option<Arc<crate::domains::models::ModelService>>,
    pub provider_service: Option<Arc<crate::domains::providers::ProviderService>>,
    pub model_sync_service: Option<Arc<crate::domains::models::ModelSyncService>>,
    pub eval_service: Option<Arc<crate::domains::evals::EvalService>>,
    pub sqldb_store: Option<Arc<dyn everruns_contracts::session_sqldb::SessionSqlDbStore>>,
    /// Decrypts and refreshes provider connection grants for the worker's
    /// internal connection commands. `None` without encryption.
    pub connection_resolver:
        Option<Arc<dyn everruns_core::connection_services::UserConnectionResolver>>,
    pub workflow_store: Option<Arc<dyn WorkflowEventStore + Send + Sync>>,
    pub runner: Option<Arc<dyn everruns_core::host::TurnBackend>>,
    pub fallback_harness_name: Option<String>,
    /// Outbound HTTP boundary for sanctioned egress (e.g. plugin sync from GitHub or a URL).
    pub egress_service: Option<Arc<dyn EgressService>>,
    /// System utility LLM for internal analysis.
    pub utility_llm_service: Option<Arc<dyn everruns_core::UtilityLlmService>>,
    /// The deployment's decisions service, for commands that ask typed questions.
    pub decisions: Option<Arc<dyn everruns_core::DecisionsService>>,
    /// Whether an agent answers a message nobody addressed to it (rooms).
    pub relevance: Option<Arc<crate::services::relevance::RelevanceChecker>>,
    /// Agent health check service.
    pub health_check_service: Option<Arc<crate::domains::agents::AgentHealthCheckService>>,
    /// Whole-install health checks; `None` on surfaces without the server's services.
    pub system_doctor: Option<Arc<crate::domains::system::doctor::SystemDoctor>>,
    /// Runs the OAuth catalog preset connection check; `None` on surfaces
    /// without the API layer's OAuth client (presets stay `not_checked`).
    pub mcp_oauth_checker:
        Option<Arc<dyn crate::domains::mcp_servers::connection_check::McpOAuthConnectionChecker>>,
    /// MCP event trigger subscriptions; `None` on surfaces that cannot subscribe.
    pub mcp_event_triggers: Option<Arc<crate::domains::agent_triggers::McpEventTriggers>>,
    /// The channel host Slack runs on, for a schedule trigger fired by hand
    /// that runs in a channel conversation; `None` on surfaces without it.
    pub channels: Option<Arc<crate::channels::host::ServerChannels>>,
    /// GitHub client and public URLs for agents' own GitHub Apps.
    pub github_apps: crate::github_apps::GitHubAppContext,
    /// Per-org/per-user resource caps enforced in create paths (harnesses, agents, sessions).
    /// Resolved from env so SaaS plan overrides apply across every entry path (HTTP/MCP/gRPC).
    pub resource_limits: crate::server::ResourceLimitsConfig,
}

impl Ctx {
    pub fn org_id(&self) -> i64 {
        self.caller.org_id
    }

    /// Construct a Ctx for an HTTP request.
    ///
    /// `encryption` may be `None` for domains that never need it (agents,
    /// harnesses, skills). Domains that encrypt secrets (agent channels, MCP servers)
    /// must pass `Some`.
    ///
    /// `permission_resolver` is required — pass `auth.permission_resolver`
    /// from `AuthState` so SaaS-custom resolvers are honored during
    /// enforcement. In tests that don't care about the resolver, use
    /// `Ctx::minimal_for_test`; use `with_permission_resolver` when a test
    /// needs to override the resolver explicitly.
    pub fn new(
        caller: Caller,
        db: Arc<StorageBackend>,
        capability_service: Arc<crate::services::CapabilityService>,
        encryption: Option<Arc<crate::storage::encryption::EncryptionService>>,
        permission_resolver: Arc<dyn PermissionResolver>,
    ) -> Self {
        Self {
            caller,
            permission_resolver,
            db,
            driver_registry: DEFAULT_DRIVER_REGISTRY.clone(),
            connector_registry: None,
            feature_flags: FeatureFlags::current(),
            slack_provisioner: None,
            capability_service,
            encryption,
            org_rate_limiter: None,
            session_service: None,
            message_service: None,
            event_service: None,
            session_file_service: None,
            acting_for_session: None,
            change_intent: None,
            session_sandbox_service: None,
            session_schedule_service: None,
            notification_service: None,
            model_service: None,
            provider_service: None,
            model_sync_service: None,
            eval_service: None,
            sqldb_store: None,
            connection_resolver: None,
            workflow_store: None,
            runner: None,
            fallback_harness_name: None,
            egress_service: None,
            utility_llm_service: None,
            decisions: None,
            relevance: None,
            health_check_service: None,
            system_doctor: None,
            mcp_event_triggers: None,
            channels: None,
            mcp_oauth_checker: None,
            github_apps: crate::github_apps::GitHubAppContext::from_env(),
            resource_limits: crate::server::ResourceLimitsConfig::from_env(),
        }
    }

    pub fn minimal(
        caller: Caller,
        db: Arc<StorageBackend>,
        encryption: Option<Arc<crate::storage::encryption::EncryptionService>>,
        permission_resolver: Arc<dyn PermissionResolver>,
    ) -> Self {
        let capability_service =
            Arc::new(crate::services::CapabilityService::new(db.clone(), None));
        Self::new(
            caller,
            db,
            capability_service,
            encryption,
            permission_resolver,
        )
    }

    /// Test-only convenience: construct a minimal Ctx with the OSS default
    /// resolver and all API-visible features enabled. Tests for disabled
    /// behavior must override `feature_flags` explicitly. Production code must never use this — route
    /// `AuthState.permission_resolver` through `Ctx::new` instead so SaaS
    /// overrides take effect.
    #[cfg(test)]
    pub fn minimal_for_test(
        caller: Caller,
        db: Arc<StorageBackend>,
        encryption: Option<Arc<crate::storage::encryption::EncryptionService>>,
    ) -> Self {
        Self::minimal(caller, db, encryption, Arc::new(DefaultPermissionResolver))
            .with_feature_flags(all_feature_flags_for_test())
    }

    /// Override the permission resolver. Primarily for tests; production
    /// code should pass the resolver to `Ctx::new` directly.
    pub fn with_permission_resolver(mut self, resolver: Arc<dyn PermissionResolver>) -> Self {
        self.permission_resolver = resolver;
        self
    }
}

// ============================================================================
// CLI route
// ============================================================================

// The command line is one contract, shared by `everruns-cli` and the agent-facing
// tree, so its declaration types live in the contract crate rather than in either
// consumer. Re-exported, with `#[command]`, because declarations reference them.
pub use everruns_cli_contract::{CliArg, CliExample, CliRoute};
pub use everruns_server_macros::command;

// ============================================================================
// Command trait
// ============================================================================

pub trait Command: DeserializeOwned + Serialize + Send + 'static + CommandSchema {
    type Output: Serialize + Send;

    /// Static metadata — drives MCP catalog generation.
    fn meta() -> CommandMeta;

    /// Whether this command is read-only when exposed through scripted MCP tools.
    ///
    /// Defaults to GET-only. Override for read-only POST-style helpers such as
    /// previews or search operations that accept structured bodies.
    fn read_only() -> bool {
        matches!(Self::meta().method, "GET")
    }

    /// Policy to check before execution. None = public/no auth.
    fn policy() -> Option<&'static Policy> {
        None
    }

    /// What this command changes, recorded in entity history by `run`. Reads
    /// record nothing; writes default to `change_history::registry::declared`.
    fn change() -> crate::domains::change_history::Change {
        crate::domains::change_history::registry::default_for(Self::read_only(), Self::meta().name)
    }

    /// Whether `run` holds the mutation, its history entry and (over
    /// `/v1/platform/commands`) its idempotency record in one database transaction. See
    /// `change_history::registry::transactional` for the default.
    fn transactional() -> bool {
        crate::domains::change_history::registry::transactional(
            Self::read_only(),
            Self::meta().name,
            Self::change(),
        )
    }

    /// If set, allows MCP `execute` callers to pass the value for this field as
    /// a single positional argument (e.g. `get_agent <id>` instead of
    /// `get_agent --id <id>`). bashkit's flag parser hardcodes `expected --flag`
    /// for positional args, so the command string is pre-rewritten to insert
    /// `--<positional_arg>` before the value. See EVE-323.
    fn positional_arg() -> Option<&'static str> {
        None
    }

    /// Where this command sits in the `everruns` command tree, if it is
    /// exposed there at all.
    ///
    /// Defaults to `None`: tree membership is opt-in, so internal plumbing
    /// cannot leak into a human- or agent-facing surface by being written.
    fn cli() -> Option<CliRoute> {
        None
    }

    /// JSON Schema for the command input surfaced in the MCP catalog.
    fn param_schema() -> Value {
        json_schema_for_command::<Self>()
    }

    /// JSON Schema for the command output surfaced in MCP discovery.
    ///
    /// Commands should override this when the output shape is important for
    /// scripting. The default remains a valid open schema so discovery can
    /// always report an output contract without blocking command migration.
    fn output_schema() -> Value {
        serde_json::json!({
            "type": "object",
            "additionalProperties": true,
            "description": "Output schema is not declared for this command yet."
        })
    }

    /// Short jq-oriented output shape hint for MCP scripting callers. Must be
    /// one of [`OUTPUT_SHAPES`]: MCP `discover` declares that enum in its
    /// output schema, and strict clients reject the whole result otherwise.
    fn output_shape() -> &'static str {
        "unknown"
    }

    /// Execute the command. Validation + business logic + persistence.
    ///
    /// SECURITY: Do not call this directly from HTTP/MCP/gRPC adapters —
    /// it skips the policy check. Use `Command::run` instead. `execute`
    /// stays public to allow one command to compose another (already
    /// authorized through its own `run`) without re-paying policy cost.
    fn execute(self, ctx: &Ctx) -> impl Future<Output = Result<Self::Output, CommandError>> + Send;

    /// Public entry point. Evaluates `policy()` against the active
    /// `PermissionResolver` (from `Ctx`) and then delegates to `execute`.
    ///
    /// Every caller — HTTP adapters, MCP dispatch, gRPC `ExecuteCommand`,
    /// platform capability — goes through this. If you're adding a new
    /// caller and want to skip policy, stop: write a new command.
    ///
    /// This is also the protocol-agnostic chokepoint for cross-cutting
    /// concerns: a tracing span per command, a counter and a duration
    /// histogram with `name` / `category` / `status` labels, and a debug-level
    /// log on failure. HTTP-specific concerns (request_id propagation,
    /// content-type negotiation, response body decoration) live in the HTTP
    /// `Dispatcher`, which sits between the route and this method.
    fn run(self, ctx: &Ctx) -> impl Future<Output = Result<Self::Output, CommandError>> + Send
    where
        Self: Sized,
    {
        use tracing::Instrument;

        let meta = Self::meta();
        let span = tracing::info_span!(
            "command",
            "command.name" = meta.name,
            "command.category" = meta.category,
            "command.method" = meta.method,
            "command.path" = meta.path,
            "org.id" = ctx.caller.org_id,
            "caller.internal" = ctx.caller.is_internal,
        );

        async move {
            let started_at = std::time::Instant::now();

            let result: Result<Self::Output, CommandError> = async {
                // THREAT[TM-AUTHZ-002]: internal commands serve the worker's own
                // stores; no person reaches them, whatever their role.
                if meta.is_internal() && !ctx.caller.is_internal {
                    return Err(CommandError::forbidden("Internal command"));
                }
                // A read-only personal access token runs read-only commands
                // only, whatever route dispatched this one (pat-scopes.md).
                crate::auth::pat_scope::enforce_caller(
                    &ctx.caller,
                    &CommandDescriptor::of::<Self>(),
                )?;
                if let Some(flag) = meta.required_feature()
                    && !ctx.feature_flags.is_enabled(flag)
                {
                    return Err(CommandError::feature_not_enabled(flag));
                }
                if let Some(policy) = Self::policy() {
                    policy
                        .evaluate_with(ctx.permission_resolver.as_ref(), &ctx.caller)
                        .map_err(|e| CommandError::forbidden(e.message))?;
                }
                let mutation_key = super::change_history::mutation_guard::subject(
                    ctx,
                    Self::change(),
                    &serde_json::to_value(&self).unwrap_or(Value::Null),
                );
                // Boxed: the command's future is deep, and both arms below
                // would otherwise hold it inline on the stack.
                let body = Box::pin(async {
                    // Entity history: an invalid reason fails before anything changes.
                    let pending = super::change_history::PendingChange::of(&self, ctx).await?;
                    let check_chat = Self::transactional()
                        && meta.method != "GET"
                        && matches!(
                            meta.category,
                            "agents" | "harnesses" | "agent_channels" | "agent_packages"
                        );
                    if check_chat {
                        ctx.db.lock_chat_configuration(ctx.org_id()).await?;
                    }
                    let output =
                        crate::auth::mcp_attribution::scope_command(ctx, self.execute(ctx)).await?;
                    if check_chat {
                        super::agent_channels::work_chat::validate_live(ctx).await?;
                    }
                    super::change_history::PendingChange::record(pending, &meta, ctx, &output)
                        .await?;
                    Ok(output)
                });
                // The mutation and its history commit together, or neither does.
                if let Some(key) = mutation_key {
                    super::change_history::mutation_guard::run(
                        ctx,
                        key,
                        Self::transactional(),
                        body,
                    )
                    .await
                } else if Self::transactional() {
                    crate::storage::transaction::scope(&ctx.db, body, CommandError::internal).await
                } else {
                    body.await
                }
            }
            .await;

            let elapsed_secs = started_at.elapsed().as_secs_f64();
            let status = match &result {
                Ok(_) => "ok",
                Err(err) => command_error_status_label(err),
            };

            metrics::counter!(
                crate::metrics_names::COMMANDS_TOTAL,
                "name" => meta.name,
                "category" => meta.category,
                "status" => status,
            )
            .increment(1);
            metrics::histogram!(
                crate::metrics_names::COMMAND_DURATION,
                "name" => meta.name,
                "category" => meta.category,
                "status" => status,
            )
            .record(elapsed_secs);

            if let Err(err) = &result {
                // 5xx (Internal) at error! so MCP/gRPC failures surface in
                // production logs even though those protocols don't run the
                // HTTP `From<CommandError>` converter that historically logged
                // them. 4xx remain at debug! — they're caller-induced and
                // would dominate log volume otherwise.
                match err {
                    CommandError {
                        kind: CommandErrorKind::Internal(_),
                        ..
                    } => {
                        tracing::error!(status, error = %err.with_causes(), "command failed");
                    }
                    _ => {
                        tracing::debug!(status, error = %err.with_causes(), "command failed");
                    }
                }
            }

            result
        }
        .instrument(span)
    }
}

mod status_label;
use status_label::command_error_status_label;

pub trait CommandSchema {
    fn param_schema() -> Value;
}

impl<T> CommandSchema for T
where
    T: ToSchema,
{
    fn param_schema() -> Value {
        json_schema_for::<T>()
    }
}

fn json_schema_for_command<T>() -> Value
where
    T: Command + CommandSchema,
{
    <T as CommandSchema>::param_schema()
}

pub fn delegated_param_schema<T>() -> Value
where
    T: SchemaSource,
{
    json_schema_for::<T>()
}

pub fn output_schema_for<T>() -> Value
where
    T: SchemaSource,
{
    json_schema_for::<T>()
}

/// A type whose JSON Schema a command reports: utoipa's `ToSchema` with the
/// `openapi` feature. Without it nothing reads these schemas (descriptors
/// serve `command_schemas`), and types from everruns-core/-contracts carry no
/// `ToSchema` at all, so every type qualifies.
#[cfg(feature = "openapi")]
pub trait SchemaSource: ToSchema {}
#[cfg(feature = "openapi")]
impl<T: ToSchema> SchemaSource for T {}
/// See the `openapi` variant.
#[cfg(not(feature = "openapi"))]
pub trait SchemaSource {}
#[cfg(not(feature = "openapi"))]
impl<T: ?Sized> SchemaSource for T {}

pub fn array_output_schema(item_schema: Value) -> Value {
    serde_json::json!({
        "type": "array",
        "items": item_schema
    })
}

pub fn paginated_output_schema(item_schema: Value) -> Value {
    serde_json::json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "data": {
                "type": "array",
                "items": item_schema
            },
            "total": { "type": "integer" },
            "offset": { "type": "integer" },
            "limit": { "type": "integer" }
        },
        "required": ["data", "total", "offset", "limit"]
    })
}

// Without `openapi`, `ToSchema` is a stand-in with no schema to read, and
// nothing calls this: descriptors serve the committed command schemas
// (`command_schemas`).
#[cfg(not(feature = "openapi"))]
fn json_schema_for<T>() -> Value
where
    T: SchemaSource,
{
    open_object_schema()
}

#[cfg(feature = "openapi")]
fn json_schema_for<T>() -> Value
where
    T: ToSchema,
{
    let mut schema = match serde_json::to_value(T::schema()) {
        Ok(schema) => schema,
        Err(err) => {
            tracing::warn!(
                schema_type = std::any::type_name::<T>(),
                error = %err.with_causes(),
                "failed to serialize command schema; falling back to open object schema"
            );
            return open_object_schema();
        }
    };

    rewrite_schema_refs(&mut schema);

    let mut defs = serde_json::Map::new();
    let mut refs = Vec::new();
    T::schemas(&mut refs);
    for (name, ref_or_schema) in refs {
        let mut value = match serde_json::to_value(ref_or_schema) {
            Ok(value) => value,
            Err(err) => {
                tracing::warn!(
                    schema_type = std::any::type_name::<T>(),
                    schema_name = %name,
                    error = %err.with_causes(),
                    "failed to serialize referenced schema; using open object schema in $defs"
                );
                open_object_schema()
            }
        };
        rewrite_schema_refs(&mut value);
        defs.insert(name, value);
    }

    if !defs.is_empty()
        && let Some(obj) = schema.as_object_mut()
    {
        obj.insert("$defs".to_string(), Value::Object(defs));
    }

    schema
}

fn open_object_schema() -> Value {
    serde_json::json!({
        "type": "object",
        "additionalProperties": true,
    })
}

#[cfg(feature = "openapi")]
fn rewrite_schema_refs(value: &mut Value) {
    match value {
        Value::Object(map) => {
            if let Some(Value::String(reference)) = map.get_mut("$ref")
                && let Some(name) = reference.strip_prefix("#/components/schemas/")
            {
                *reference = format!("#/$defs/{name}");
            }

            for child in map.values_mut() {
                rewrite_schema_refs(child);
            }
        }
        Value::Array(items) => {
            for item in items {
                rewrite_schema_refs(item);
            }
        }
        _ => {}
    }
}

// ============================================================================
// Paginated — generic list response
// ============================================================================

#[derive(Debug, Clone, Serialize)]
pub struct Paginated<T: Serialize> {
    pub data: Vec<T>,
    pub total: u32,
    pub offset: u32,
    pub limit: u32,
}

// ============================================================================
// CommandDescriptor — type-erased entry for inventory
// ============================================================================

type DispatchFn =
    for<'a> fn(
        serde_json::Value,
        &'a Ctx,
    ) -> Pin<Box<dyn Future<Output = Result<String, CommandError>> + Send + 'a>>;

pub struct CommandDescriptor {
    pub meta: fn() -> CommandMeta,
    pub read_only: fn() -> bool,
    pub positional_arg: fn() -> Option<&'static str>,
    pub cli: fn() -> Option<CliRoute>,
    pub param_schema: fn() -> Value,
    pub output_schema: fn() -> Value,
    pub output_shape: fn() -> &'static str,
    // SECURITY: Exposed so the policy-coverage test can assert every
    // mutating command declares a policy; do not drop.
    pub policy: fn() -> Option<&'static Policy>,
    /// What the command changes (entity history).
    pub change: fn() -> crate::domains::change_history::Change,
    /// Whether the command runs in one transaction (`Command::transactional`).
    pub transactional: fn() -> bool,
    pub dispatch: DispatchFn,
}

inventory::collect!(CommandDescriptor);

impl CommandDescriptor {
    /// Create a descriptor for a Command impl. Use with `inventory::submit!`.
    pub const fn of<C: Command>() -> Self {
        Self {
            meta: C::meta,
            read_only: C::read_only,
            positional_arg: C::positional_arg,
            cli: C::cli,
            param_schema: command_schemas::param_schema::<C>,
            output_schema: command_schemas::output_schema::<C>,
            output_shape: C::output_shape,
            policy: C::policy,
            change: C::change,
            transactional: C::transactional,
            dispatch: dispatch_for::<C>,
        }
    }
}

fn dispatch_for<C: Command>(
    params: serde_json::Value,
    ctx: &Ctx,
) -> Pin<Box<dyn Future<Output = Result<String, CommandError>> + Send + '_>> {
    Box::pin(async move {
        // Command transports encode no arguments as `{}`, while serde represents
        // Rust unit structs as `null`. Retry only the empty-object shape so
        // commands with declared fields keep their original validation errors.
        let empty_object = params.as_object().is_some_and(serde_json::Map::is_empty);
        let cmd: C = match serde_json::from_value(params) {
            Ok(cmd) => cmd,
            Err(object_error) if empty_object => serde_json::from_value(serde_json::Value::Null)
                .map_err(|_| CommandError::bad_request(object_error.to_string()))?,
            Err(error) => return Err(CommandError::bad_request(error.to_string())),
        };

        // `run` handles the policy check using the active resolver in `ctx`.
        let result = cmd.run(ctx).await?;

        serde_json::to_string(&result).map_err(|e| CommandError::internal(e.into()))
    })
}

// ============================================================================
// Dispatch table — built once, used by MCP endpoint
// ============================================================================

use std::collections::HashMap;

static DISPATCH_TABLE: LazyLock<HashMap<&'static str, &'static CommandDescriptor>> =
    LazyLock::new(|| {
        inventory::iter::<CommandDescriptor>
            .into_iter()
            .map(|desc| ((desc.meta)().name, desc))
            .collect()
    });

/// Dispatch a command by name from JSON params. Used by MCP endpoint.
pub async fn dispatch(
    name: &str,
    params: serde_json::Value,
    ctx: &Ctx,
) -> Result<String, CommandError> {
    let desc = DISPATCH_TABLE
        .get(name)
        .ok_or_else(|| CommandError::not_found_msg(format!("Unknown command: {name}")))?;
    if (desc.meta)().is_retired() {
        return Err(CommandError::not_found_msg(format!(
            "Unknown command: {name}"
        )));
    }
    (desc.dispatch)(params, ctx).await
}

/// Build catalog entries from all registered commands.
pub fn catalog_entries() -> Vec<CommandMeta> {
    inventory::iter::<CommandDescriptor>
        .into_iter()
        .map(|desc| (desc.meta)())
        .filter(|meta| !meta.is_internal() && !meta.is_retired())
        .collect()
}

#[derive(Debug, Clone, Serialize)]
pub struct CommandCatalogEntry {
    pub name: &'static str,
    pub category: &'static str,
    pub description: &'static str,
    pub method: &'static str,
    pub path: &'static str,
    pub read_only: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub positional_arg: Option<&'static str>,
    /// Tree spelling (`agents list`) when the command opted into the
    /// `everruns` command tree, so discovery can teach the spelling a caller
    /// should actually type.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cli: Option<String>,
    pub input_schema: Value,
    pub output_schema: Value,
    pub output_shape: &'static str,
}

/// Every value [`Command::output_shape`] may return. `object` is one JSON
/// object (read its fields); `unknown` covers anything without a stable jq
/// path. `#[command]` derives the shape from the output type.
pub const OUTPUT_SHAPES: [&str; 4] = ["array", "paginated", "object", "unknown"];

pub fn catalog_entries_with_schemas(
    include_schemas: bool,
    feature_flags: &FeatureFlags,
) -> Vec<CommandCatalogEntry> {
    inventory::iter::<CommandDescriptor>
        .into_iter()
        .filter(|desc| {
            let meta = (desc.meta)();
            !meta.is_internal() && !meta.is_retired() && meta.is_enabled(feature_flags)
        })
        .map(|desc| {
            let meta = (desc.meta)();
            CommandCatalogEntry {
                name: meta.name,
                category: meta.category,
                description: meta.description,
                method: meta.method,
                path: meta.path,
                read_only: (desc.read_only)(),
                positional_arg: (desc.positional_arg)(),
                cli: (desc.cli)().map(|route| route.spelling()),
                input_schema: if include_schemas {
                    (desc.param_schema)()
                } else {
                    Value::Null
                },
                output_schema: if include_schemas {
                    (desc.output_schema)()
                } else {
                    Value::Null
                },
                output_shape: (desc.output_shape)(),
            }
        })
        .collect()
}

// ============================================================================
// Validation helpers shared across domains
// ============================================================================

/// Validate an addressable name (agent, harness, etc.)
pub fn validate_name(entity: &str, name: &str) -> Result<(), CommandError> {
    crate::domains::agents::record::validate_addressable_name(name)
        .map_err(|msg| CommandError::bad_request(format!("{entity} {msg}")))
}

/// Clamp pagination params to safe defaults.
pub fn pagination(offset: Option<u32>, limit: Option<u32>) -> crate::common_dto::Pagination {
    let offset = offset.unwrap_or(0);
    let limit = limit.unwrap_or(20).min(100);
    crate::common_dto::Pagination::new(offset, limit)
}

// ============================================================================
// Lenient deserializers — accept both typed JSON values and stringly-typed
// values from the MCP CLI bridge (bashkit catalog).
// ============================================================================
//
// Context (EVE-324): inventory-registered commands expose an open JSON schema
// (`additionalProperties: true`) to bashkit because the request types own
// their own serde shape. Without per-flag type hints, bashkit's flag parser
// defaults every value to a string — so `list_capabilities --limit 5` arrives
// at dispatch as `{"limit": "5"}`. Serde then rejects that string while
// trying to populate `Option<u32>`, the dispatcher wraps the error as
// `CommandError::BadRequest`, and the bashkit adapter previously sanitized it
// into the opaque `<cmd>: callback failed` the caller saw. Today the dispatch
// layer emits `<kind>: <message>` (see `format_dispatch_error` in
// `crates/server/src/api/mcp_endpoint/catalog.rs`), and bashkit prepends the
// builtin name on its own, so the combined wire output is
// `<cmd>: <kind>: <message>` and callers can tell a `bad_request` from an
// `internal` failure — but the lenient helpers below still spare us a class
// of `bad_request: invalid type: string …` surprises.
//
// The helpers below sit between the serde field and the raw JSON: they accept
// the native typed shape (for programmatic callers) and also coerce the
// string forms bashkit produces. They are intentionally scoped to the input
// fields that are known to arrive from the flag parser — primarily pagination
// (`offset`, `limit`) and boolean toggles (`include_archived`).
/// Accept `Option<u32>` as `null`, an integer, or a numeric string.
pub fn deserialize_opt_u32_lenient<'de, D>(d: D) -> Result<Option<u32>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    use serde::Deserialize;

    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Either {
        Num(u32),
        Str(String),
    }

    match Option::<Either>::deserialize(d)? {
        None => Ok(None),
        Some(Either::Num(n)) => Ok(Some(n)),
        Some(Either::Str(s)) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                return Ok(None);
            }
            trimmed
                .parse::<u32>()
                .map(Some)
                .map_err(serde::de::Error::custom)
        }
    }
}

/// Accept `Option<serde_json::Value>` as a native JSON value, `null`, or a JSON string.
pub fn deserialize_opt_json_value_lenient<'de, D>(d: D) -> Result<Option<Value>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    use serde::Deserialize;

    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Either {
        Str(String),
        Value(Value),
    }

    match Option::<Either>::deserialize(d)? {
        None => Ok(None),
        Some(Either::Value(value)) => Ok(Some(value)),
        Some(Either::Str(raw)) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return Ok(None);
            }
            serde_json::from_str::<Value>(trimmed)
                .map(Some)
                .map_err(serde::de::Error::custom)
        }
    }
}

/// Accept `bool`, `"true"`/`"false"`/`"1"`/`"0"`/`"yes"`/`"no"` (case-insensitive),
/// or integer `0`/`1`. Missing keys fall through to serde's default handling.
pub fn deserialize_bool_lenient<'de, D>(d: D) -> Result<bool, D::Error>
where
    D: serde::Deserializer<'de>,
{
    use serde::Deserialize;

    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Either {
        Bool(bool),
        Num(i64),
        Str(String),
    }

    match Either::deserialize(d)? {
        Either::Bool(b) => Ok(b),
        Either::Num(0) => Ok(false),
        Either::Num(1) => Ok(true),
        Either::Num(n) => Err(serde::de::Error::custom(format!(
            "cannot coerce integer {n} to bool (expected 0 or 1)"
        ))),
        Either::Str(s) => match s.trim().to_ascii_lowercase().as_str() {
            "true" | "1" | "yes" | "y" | "on" => Ok(true),
            "false" | "0" | "no" | "n" | "off" => Ok(false),
            other => Err(serde::de::Error::custom(format!(
                "cannot coerce string {other:?} to bool"
            ))),
        },
    }
}

/// Option-aware variant of [`deserialize_bool_lenient`] for `Option<bool>`
/// fields that come in via the MCP/bashkit flag parser, which forwards bools
/// as JSON strings (`"true"`/`"false"`). Present values pass through the
/// lenient bool coercion; explicit `null` becomes `None`.
///
/// Pair with `#[serde(default)]` at the call site so a missing field stays
/// `None`. Without `#[serde(default)]`, serde raises `missing field` before
/// this function runs and the lenient coercion never gets a chance.
pub fn deserialize_opt_bool_lenient<'de, D>(d: D) -> Result<Option<bool>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    use serde::Deserialize;

    #[derive(Deserialize)]
    struct Wrap(#[serde(deserialize_with = "deserialize_bool_lenient")] bool);

    Ok(Option::<Wrap>::deserialize(d)?.map(|Wrap(b)| b))
}

#[cfg(test)]
mod error_tests;

#[cfg(test)]
mod lenient_tests {
    use super::*;
    use serde::Deserialize;
    use serde_json::json;

    #[derive(Debug, Deserialize, PartialEq)]
    struct PageInput {
        #[serde(default, deserialize_with = "deserialize_opt_u32_lenient")]
        offset: Option<u32>,
        #[serde(default, deserialize_with = "deserialize_opt_u32_lenient")]
        limit: Option<u32>,
    }

    #[derive(Debug, Deserialize, PartialEq)]
    struct FlagInput {
        #[serde(default, deserialize_with = "deserialize_bool_lenient")]
        include_archived: bool,
    }

    #[test]
    fn every_command_output_shape_is_in_the_declared_enum() {
        let bad: Vec<String> = inventory::iter::<CommandDescriptor>
            .into_iter()
            .filter(|desc| !OUTPUT_SHAPES.contains(&(desc.output_shape)()))
            .map(|desc| format!("{}: {:?}", (desc.meta)().name, (desc.output_shape)()))
            .collect();
        assert!(
            bad.is_empty(),
            "output_shape outside {OUTPUT_SHAPES:?}: {bad:?}"
        );
    }

    #[test]
    fn opt_u32_lenient_accepts_integer() {
        let v: PageInput = serde_json::from_value(json!({"offset": 0, "limit": 5})).unwrap();
        assert_eq!(
            v,
            PageInput {
                offset: Some(0),
                limit: Some(5)
            }
        );
    }

    #[test]
    fn opt_u32_lenient_accepts_numeric_string() {
        let v: PageInput = serde_json::from_value(json!({"offset": "10", "limit": "20"})).unwrap();
        assert_eq!(
            v,
            PageInput {
                offset: Some(10),
                limit: Some(20)
            }
        );
    }

    #[test]
    fn opt_u32_lenient_accepts_missing_and_null() {
        let missing: PageInput = serde_json::from_value(json!({})).unwrap();
        assert_eq!(
            missing,
            PageInput {
                offset: None,
                limit: None
            }
        );
        let nulled: PageInput =
            serde_json::from_value(json!({"offset": null, "limit": null})).unwrap();
        assert_eq!(
            nulled,
            PageInput {
                offset: None,
                limit: None
            }
        );
    }

    #[test]
    fn opt_u32_lenient_rejects_non_numeric_string() {
        let err = serde_json::from_value::<PageInput>(json!({"limit": "abc"})).unwrap_err();
        assert!(err.to_string().contains("invalid digit"), "got: {err}");
    }

    #[test]
    fn bool_lenient_accepts_variants() {
        for (input, expected) in [
            (json!(true), true),
            (json!(false), false),
            (json!("true"), true),
            (json!("FALSE"), false),
            (json!("1"), true),
            (json!("0"), false),
            (json!("yes"), true),
            (json!("no"), false),
            (json!(1), true),
            (json!(0), false),
        ] {
            let v: FlagInput = serde_json::from_value(json!({"include_archived": input})).unwrap();
            assert_eq!(v.include_archived, expected, "input: {input}");
        }
    }

    #[test]
    fn bool_lenient_rejects_garbage() {
        let err =
            serde_json::from_value::<FlagInput>(json!({"include_archived": "maybe"})).unwrap_err();
        assert!(err.to_string().contains("coerce string"), "got: {err}");
    }

    #[derive(Debug, Deserialize, PartialEq)]
    struct OptFlagInput {
        #[serde(default, deserialize_with = "deserialize_opt_bool_lenient")]
        enabled: Option<bool>,
    }

    #[test]
    fn opt_bool_lenient_accepts_variants() {
        for (input, expected) in [
            (json!(true), Some(true)),
            (json!(false), Some(false)),
            (json!("true"), Some(true)),
            (json!("FALSE"), Some(false)),
            (json!("1"), Some(true)),
            (json!(0), Some(false)),
            (json!(null), None),
        ] {
            let v: OptFlagInput = serde_json::from_value(json!({"enabled": input})).unwrap();
            assert_eq!(v.enabled, expected, "input: {input}");
        }
    }

    #[test]
    fn opt_bool_lenient_rejects_garbage() {
        let err = serde_json::from_value::<OptFlagInput>(json!({"enabled": "maybe"})).unwrap_err();
        assert!(err.to_string().contains("coerce string"), "got: {err}");
    }
}
