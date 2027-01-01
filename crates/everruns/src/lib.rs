#![deny(missing_docs)]

//! The application-facing crate for the [Everruns Framework](https://everruns.com/docs/framework/).
//!
//! Build agents, attach provider configuration, select model ids, add typed
//! tools, run isolated multi-turn sessions, bind backend-owned workspace heads
//! through Environments, read bounded history, resume typed
//! session identities, observe events, cancel work, and inspect the next model context
//! without constructing an execution host. Default features stay offline; the
//! deterministic simulator needs no credentials or network.
//! The default registry advertises only portable capabilities; hosted
//! knowledge, delegation, task, hook, and platform-management implementations
//! require an explicit Everruns Platform host.
//!
//! `everruns` is the primary Rust library in the
//! [Everruns](https://everruns.com) ecosystem. Ordinary applications begin
//! here. Engine hosting adapters use [`hosting::SessionHosting`] and
//! [`hosting::spi`] without a direct Core dependency. Embedding hosts that keep
//! their own capabilities, provider resolution, recovery budgets, MCP
//! credentials and observers compose them with [`hosting::services`]. Separately composed
//! low-level execution hosts select the `host`, `engine`, `builtins`, MCP
//! or AG-UI features of [`everruns-core`](https://docs.rs/everruns-core), with
//! [`everruns-contracts`](https://docs.rs/everruns-contracts) for neutral extension
//! types and `everruns::batteries` for concrete integration presets.
//!
//! # Example
//!
//! Run one simulated turn, importing only `everruns`:
//!
//! ```
//! # #[tokio::main]
//! # async fn main() -> Result<(), Box<dyn std::error::Error>> {
//! use everruns::{Agent, Engine, Model};
//!
//! let agent = Agent::builder()
//!     .instructions("You are a helpful assistant.")
//!     .model(Model::simulated("4"))
//!     .build()
//!     .expect("valid agent");
//! let engine = Engine::new();
//! let result = engine.create(agent).send_and_wait("What is 2 + 2?").await?;
//! assert!(result.success);
//! assert_eq!(result.response, "4");
//! # Ok(())
//! # }
//! ```

// Let code emitted by `#[everruns::tool]` resolve `::everruns::…` paths even
// inside this crate's own tests and doctests.
extern crate self as everruns;

// --- Value-first agent description and execution -------------------------
/// Serve an agent over the Agent Client Protocol (ACP).
///
/// Stability: alpha — may change without a major bump; see [`stability`].
#[cfg(all(feature = "acp", not(target_arch = "wasm32")))]
pub mod acp;
/// Serve a session over AG-UI 1.0.
///
/// Stability: alpha — may change without a major bump; see [`stability`].
#[cfg(feature = "ag-ui")]
pub mod ag_ui;
mod agent;
mod agent_state;
/// Stability: alpha — may change without a major bump; see [`stability`].
#[cfg(feature = "builtins")]
pub mod approval;
/// Stability: stable — no breaking change without a major bump; see [`stability`].
#[cfg(feature = "builtins")]
pub mod ask_user;
#[cfg(feature = "capabilities")]
pub mod capability;
mod capability_config;
/// Persistent agent-facing session databases.
#[cfg(feature = "sql-database")]
pub mod database;
/// Application-owned knowledge retrieval and indexes.
#[cfg(feature = "knowledge")]
pub mod knowledge;
#[cfg(feature = "native-services")]
mod native;
/// Stability: alpha — may change without a major bump; see [`stability`].
#[cfg(feature = "builtins")]
pub mod permissions;
/// Native Slack actions with conversation-bound credentials.
#[cfg(feature = "slack-actions")]
pub mod slack;
/// Credential verification for agent endpoints: OIDC/JWKS, OAuth 2.0
/// introspection, claim requirements. The everruns server's channel verifier.
///
/// Stability: experimental — outside the [`stability`] promises.
#[cfg(feature = "channel-auth")]
pub mod channel_auth {
    pub use everruns_core::channel_auth::*;
}
#[cfg(feature = "channels")]
pub mod channels;
pub mod checkpoints;
mod context;
#[cfg(all(unix, feature = "control"))]
pub mod control;
/// The app as a Personal Agent Protocol ("Poppy") personal agent: tools that
/// find a company by domain, message its agent, read replies, ask for a
/// person and close the conversation, for the person the app works for.
///
/// Stability: experimental — outside the [`stability`] promises.
#[cfg(feature = "poppy")]
pub mod poppy {
    pub use everruns_capabilities::capabilities::poppy_client::protocol::{AGENT_PATH, JWKS_PATH};
    pub use everruns_capabilities::capabilities::{PoppyKey, PoppyPersonalAgent};
    /// What [`PoppyPersonalAgent::with_egress`] sends requests through.
    pub use everruns_core::{
        EgressError, EgressRequest, EgressResponse, EgressResult, EgressService,
        EgressStreamResponse,
    };
}
/// What an agent said to the conversation: the one rule every surface uses to
/// pick an agent's answer, so commentary never counts as a reply.
///
/// Stability: alpha — may change without a major bump; see [`stability`].
pub mod conversation {
    pub use everruns_core::conversation::*;
}
/// When a finishing turn is checked for unfinished work, and how far the
/// automatic continuations it adds may go; see
/// [`AgentBuilder::completion_check`](crate::AgentBuilder::completion_check).
///
/// Stability: alpha — may change without a major bump; see [`stability`].
pub mod completion_check {
    pub use everruns_core::completion_check::*;
}
/// Stability: alpha — may change without a major bump; see [`stability`].
pub mod decisions;
pub mod extractions;
pub use everruns_contracts::extractions::{
    ExtractionField, ExtractionOutcome, ExtractionRequest, ExtractionType, ExtractionsService,
};
pub use extractions::{Extraction, Extractions};
/// Phrasing helpers for application-authored tool narration
/// ([`FunctionTool::narrate`], `#[everruns::tool(narrate = …)]`, and
/// `capability::Handler::narrate`). They bound and redact model-supplied
/// argument values and localize the built-in verbs the same way the
/// engine's own tools do.
///
/// ```
/// use everruns::{FunctionTool, narration};
/// use serde_json::json;
///
/// let lookup = FunctionTool::new(
///     "lookup_record",
///     "Look up one record by exact id.",
///     json!({ "type": "object", "properties": { "id": { "type": "string" } } }),
///     |args: serde_json::Value| async move { Ok::<_, String>(args) },
/// )
/// .narrate(|call| {
///     // Decline (keep the generic fallback) when the id is missing.
///     narration::safe_arg_str(call.arguments(), &["id"])?;
///     Some(narration::narrate_labeled_action(
///         call.arguments(),
///         call.phase(),
///         call.locale(),
///         ("Looking up record", "Looked up record", "Could not look up record"),
///         ("Шукаю запис", "Знайшов запис", "Не вдалося знайти запис"),
///         &["id"],
///     ))
/// });
/// # let _ = lookup;
/// ```
///
/// Stability: alpha — may change without a major bump; see [`stability`].
pub mod narration {
    pub use everruns_contracts::narration::{ToolNarration, ToolNarrationPhase};
    pub use everruns_contracts::runtime::tool_narration::{
        arg_str, narrate_labeled_action, narration_detail, safe_arg_str, truncate,
    };
}
pub use narration::{ToolNarration, ToolNarrationPhase};
mod default_workspace;
mod engine;
pub use events::{SessionEventCursor, SessionEventPage};
mod events;
pub mod hosting;
/// Wire types of the Agent Execution API, the per-agent session API that the
/// everruns server and serve both expose.
///
/// Stability: experimental — outside the [`stability`] promises.
pub use everruns_contracts::execution_api;
/// GitHub tools with application-owned credentials.
///
/// Stability: alpha — enabled by the `github` feature.
#[cfg(feature = "github")]
pub mod github {
    pub use everruns_integrations::github::{GitHub, GitHubTokenProvider, GitHubTokenRequest};
}
mod harness;
mod history;
mod hooks;
/// Stability: stable — no breaking change without a major bump; see [`stability`].
pub mod llm;

/// Stability: alpha — provider-native offline model requests.
pub mod batch;
/// MCP configuration and application-owned authentication.
/// Stability: alpha.
pub mod mcp;
/// Stability: alpha — may change without a major bump; see [`stability`].
pub mod models;
/// Built-in Engine observability integrations.
///
/// Stability: alpha — may change without a major bump; see [`stability`].
#[cfg(any(feature = "otel", feature = "braintrust"))]
pub mod observability;
mod observers;
mod package;
mod plugin;
pub use package::{
    AgentManifest, AgentPackage, PackageChange, PackageDiagnostic, PackageError, PackageFormat,
};
mod session;
mod session_environment;
/// Stability tiers and the marking convention.
pub mod stability;
mod tool;
/// Stability: experimental — outside the [`stability`] promises.
#[cfg(feature = "voice")]
pub mod voice;
/// Session-owned background work, scheduling, cancellation, and wakes.
pub mod work;
pub use agent::{Agent, AgentBuilder, BuildError, Model, SpawnAgents};
pub use capability_config::{CapabilityRef, CapabilitySpec, IntoCapability};
pub use context::{CommandArgument, CommandInfo, ContextMessage, SessionContext, ToolInfo};
pub use decisions::{Answers, Decision, Decisions, DecisionsError};
pub use engine::{Engine, EngineBuilder, InMemoryEngine};
pub use events::{
    CancellationToken, EVENT_STREAM_CAPACITY, EventStream, EventStreamError, RunOptions,
    SessionEvent, SessionEventKind,
};
#[cfg(feature = "builtins")]
pub use everruns_core::builtins::{
    AgentInstructionsConfig, CompactionConfig, CompactionStrategy, Skills, StatelessTodoList,
    ToolArgumentValidationCapability as ToolArgumentValidation, ToolSearch,
};
mod compaction_observation;
pub use compaction_observation::observe_compaction;
pub use everruns_core::compaction_observation::{CompactionObservation, CompactionVerdict};
pub use everruns_core::compaction_status::{
    CompactionEventSummary, CompactionStatus, ContextCheckpoint,
};
pub use everruns_core::decision_driver::{
    DecisionDriver, DecisionDriverCapabilities, NativePrimitives, SingleDriverService,
};
pub use everruns_core::decisions::{
    DecisionAnswer, DecisionOutcome, DecisionQuestion, DecisionRequest, DecisionUsage,
    DecisionsService,
};
#[deprecated(note = "use WorkspaceBackend")]
pub use everruns_core::host::WorkspaceBackend as WorkspaceProvider;
#[deprecated(note = "use WorkspaceBackendId")]
pub use everruns_core::host::WorkspaceBackendId as WorkspaceProviderId;
#[cfg(feature = "host-shell")]
pub use everruns_core::host::capabilities::shell::{
    ApprovalPolicy, HostShell, HostShellApproval, ShellApprovalGate, ShellApprovalRequest,
};
/// The host shell capability, its approval policy, and the seam a host fills to
/// put a person in front of a command.
#[cfg(feature = "host-shell")]
/// Be the containment worker: apply the kernel policy, then become the shell.
///
/// A single-binary host calls this from `main` with the arguments following its
/// own routing flag, and names the same flag through
/// [`SandboxLauncher::ReexecSelf`]. It never returns on success.
#[cfg(feature = "host-shell")]
pub use everruns_core::host::containment::worker::run_from_args as containment_worker;
/// Containment for the host shell: what a command may touch, and the boundary
/// `HostCompute::contained` applies.
#[cfg(feature = "host-shell")]
pub use everruns_core::host::containment::{
    ContainmentMode, SandboxLauncher, SandboxOptions, SandboxProvider,
    configure_stdio as configure_contained_stdio, danger_warning, network_access,
    provider as containment_provider,
};
pub use everruns_core::host::{
    Compute, ComputeCapabilities, ComputeError, ComputeKind, ComputeSession, Containment,
    ContainmentLevel, Durability, EnvironmentError, ExecRequest, ExecResult, HostBackends,
    NetworkPolicy,
};
pub use everruns_core::host::{DecisionRouter, LlmDecisionDriver};
#[cfg(feature = "host-compute")]
pub use everruns_core::host::{HostCompute, HostComputeSession};
#[cfg(feature = "bashkit")]
pub use everruns_integrations::bashkit::BashkitShell;
#[cfg(feature = "duckduckgo")]
pub use everruns_integrations::duckduckgo::DuckDuckGo;
#[cfg(feature = "filesystem")]
pub use everruns_integrations::filesystem::FileSystem;
/// The TypeSafe decisions provider, for [`Decisions::new`], and the
/// capability that hands the same tool to an agent.
#[cfg(feature = "typesafe")]
pub use everruns_integrations::typesafe::{Jev, TypeSafeAI};
#[cfg(feature = "images")]
pub mod images;
#[cfg(feature = "videos")]
pub mod videos;
#[cfg(feature = "web-fetch")]
pub use everruns_integrations::web_fetch::WebFetch;
#[cfg(feature = "web-search")]
pub use everruns_integrations::web_search::WebSearch;
pub use harness::{
    Harness, HarnessBuildError, HarnessBuilder, HarnessEnvironmentSessionBuilder,
    HarnessSessionBuilder,
};
pub use history::{
    HistoryCursor, HistoryCursorParseError, HistoryError, HistoryPage, HistoryPages, HistoryQuery,
    ResumeError, SessionMessage,
};
pub use hooks::{
    AgentStartContext, CompletionContext, HookFailure, HookPoint, HookRecovery, IntoHookResult,
    ToolEndContext, ToolStartContext, TurnStartContext,
};
#[cfg(feature = "images")]
pub use images::{EnvImageCredentials, ImageGeneration};
pub use llm::{Completion, CompletionError};
pub use mcp::McpServer;
pub use models::{CatalogError, ModelInfo};
pub use observers::{
    EventFilter, EventListener, ListenerStats, OBSERVER_QUEUE_CAPACITY, ObserverReport,
    ObserverStats,
};
pub use plugin::PluginError;
pub use session::{
    AttachError, COMPLETION_PURPOSE_KEY, CancelError, CapabilityChange,
    CapabilityRegistrationError, CommandOutput, CompletionRequest, EnvironmentSessionBuilder,
    InterruptedTurn, MAX_COMPLETION_MESSAGES, MAX_COMPLETION_SYSTEM_PROMPTS, RunError,
    SendDisposition, SentMessage, Session, SessionControlError, Turn, TurnHandle,
};
pub use session_environment::SessionEnvironmentError;
pub use tool::{
    FunctionTool, IntoTool, IntoToolResult, Tool, ToolAnswer, ToolCallContext, ToolResponse,
};
#[cfg(feature = "videos")]
pub use videos::VideoGeneration;

#[cfg(feature = "local")]
pub mod local;
#[cfg(any(feature = "local", feature = "sql-database"))]
pub mod sqlite;
#[cfg(feature = "local")]
pub mod threads;
#[cfg(feature = "local")]
#[deprecated(note = "use LocalGitWorkspace")]
pub use local::LocalGitWorkspace as LocalGitWorkspaceProvider;
#[cfg(feature = "local")]
pub use local::{LocalConfig, LocalGitWorkspace};

#[cfg(all(test, feature = "macros"))]
mod tool_macro_tests;

// --- Function-tool procedural macro (feature-gated) ---------------------
/// Turn a typed async function into an agent tool.
///
/// `#[everruns::tool]` generates the argument JSON Schema and adapter for a
/// plain async function so it can be handed to
/// [`AgentBuilder::tool`](crate::AgentBuilder::tool) without writing either by
/// hand. See the [`macro@tool`] documentation for supported signatures and
/// options. Requires the default-enabled `macros` feature.
#[cfg(feature = "macros")]
pub use everruns_macros::tool;

/// Runtime support for code emitted by [`macro@tool`]. Not a stable API — the
/// expansion references these items by path so the calling crate needs no
/// direct dependency on `serde`, `schemars`, or `serde_json`.
#[cfg(feature = "macros")]
#[doc(hidden)]
pub mod __macro_support {
    pub use schemars;
    pub use serde;
    pub use serde_json::{self, Value};

    /// Serialize a type's JSON Schema to a `Value` for `FunctionTool::new`.
    pub fn schema_for<T: schemars::JsonSchema>() -> Value {
        serde_json::to_value(schemars::schema_for!(T)).unwrap_or(Value::Null)
    }

    /// Deserialize the model's call arguments into the generated struct.
    pub fn from_value<T: serde::de::DeserializeOwned>(
        value: Value,
    ) -> Result<T, serde_json::Error> {
        serde_json::from_value(value)
    }

    /// Serialize a handler's success value to a `Value`.
    pub fn to_value<T: serde::Serialize + ?Sized>(value: &T) -> Result<Value, serde_json::Error> {
        serde_json::to_value(value)
    }
}

// --- Real LLM provider configuration (feature-gated) --------------------
// The default facade build stays offline; provider modules compile only when
// their feature is enabled. `openai` adds `providers::openai::OpenAI`,
// `openrouter` adds `providers::openrouter::OpenRouter`, `anthropic` adds
// `providers::anthropic::Anthropic`, `gemini` adds `providers::gemini::Gemini`,
// `bedrock` adds `providers::bedrock::Bedrock`.
pub mod providers;
/// The vendor drivers behind `providers`, for hosts that need a driver type or
/// a protocol detail the config types do not expose. Only the vendors whose
/// facade features are enabled are compiled in.
#[cfg(any(
    feature = "anthropic",
    feature = "bedrock",
    feature = "gemini",
    feature = "mistral",
    feature = "groq",
    feature = "fireworks",
    feature = "openai",
    feature = "openrouter",
    feature = "meta",
    feature = "mai",
    feature = "cloudflare",
    feature = "vercel",
    feature = "typesafe",
    feature = "chatgpt",
    feature = "codex"
))]
pub use everruns_drivers as drivers;
#[cfg(feature = "anthropic")]
pub use providers::anthropic::{Anthropic, AnthropicError};
#[cfg(feature = "bedrock")]
pub use providers::bedrock::Bedrock;
#[cfg(feature = "fireworks")]
pub use providers::fireworks::Fireworks;
#[cfg(feature = "gemini")]
pub use providers::gemini::{Gemini, GeminiError};
#[cfg(feature = "groq")]
pub use providers::groq::{Groq, GroqError};
#[cfg(feature = "mistral")]
pub use providers::mistral::{Mistral, MistralApi, MistralError};
#[cfg(feature = "openai")]
pub use providers::openai::{OpenAI, OpenAIApi, OpenAIError};
#[cfg(feature = "openrouter")]
pub use providers::openrouter::{OpenRouter, OpenRouterError};

#[cfg(feature = "openai")]
pub use providers::azure::AzureOpenAI;
#[cfg(feature = "chatgpt")]
pub use providers::chatgpt::ChatGpt;
#[cfg(feature = "cloudflare")]
pub use providers::cloudflare::Cloudflare;
#[cfg(feature = "codex")]
pub use providers::codex::Codex;
#[cfg(feature = "mai")]
pub use providers::mai::Mai;
#[cfg(feature = "meta")]
pub use providers::meta::Meta;
#[cfg(feature = "typesafe")]
pub use providers::typesafe::TypeSafe;
#[cfg(feature = "vercel")]
pub use providers::vercel::Vercel;

// --- Runtime construction and execution ---------------------------------
// Note: the value-first `AgentBuilder` above intentionally replaces the
// low-level host `AgentBuilder` at the facade root. Advanced hosts that need
// the low-level builders select `everruns-core/host` and import its host module.
pub use everruns_core::host::{
    Environment, EnvironmentBuilder, Workspace, WorkspaceBackend, WorkspaceBackendId,
    WorkspaceBinding, WorkspaceCheckpoint, WorkspaceDescriptor, WorkspaceDiff, WorkspaceError,
    WorkspaceHead, WorkspaceHeadAccess, WorkspaceHeadBuilder, WorkspaceHeadDescriptor,
    WorkspaceHeadId, WorkspaceHeadRequest, WorkspaceHeadResource, WorkspaceHeadStatus,
};

// --- Portable message, model, and platform types ------------------------
pub use everruns_contracts::turn::TurnStopReason;
// `MessageRole` is the role on stored and inspected session messages
// (`SessionMessage`, `ContextMessage`) — the common path. The wire message and
// role that travel on a direct model call live in [`llm`], so both keep the
// plain name on their own surface.
pub use everruns_contracts::driver_registry::{
    ChatDriver, CompletionOutcome, LlmCallConfig, LlmCallConfigBuilder, LlmCompletionMetadata,
    LlmContentPart, LlmResponse, LlmResponseStream, LlmStreamEvent, ToolRequestProjection,
};
pub use everruns_core::{
    ContentPart, Controls, ImageContentPart, InitialFile, InputMessage, ReasoningConfig,
    RuntimeMessageRole as MessageRole, WorkspacePolicy, WorkspacePolicyBuilder,
    WorkspacePolicyError,
};
// Reasoning is part of the public surface: `ReasoningConfig` above carries a
// `ReasoningEffort`, and the artifact types appear on assistant messages.
pub use everruns_contracts::ModelRequestDefaults;
pub use everruns_contracts::model::ReasoningEffort;
// Model identity and capability metadata: what a picker renders next to an id,
// and what an application checks before selecting one.
pub use everruns_contracts::model::{
    CostTier, Modality, ModelCost, ModelLimits, ModelModalities, ModelProfile, ModelVendor,
};
pub use everruns_contracts::reasoning::{ReasoningContentPart, ReasoningText};
pub use everruns_contracts::{ExecutionPhase, PhaseSource};
// Required by the public `ChatDriver` SPI and runtime error contract:
// downstream consumers can inspect provider failures without depending on an
// implementation crate.
pub use everruns_contracts::error::{
    AgentLoopError, BillingPressureReason, LlmError, LlmErrorKind,
};
pub use everruns_contracts::runtime_provider::{
    BearerAuth, Provider, ProviderAuth, ProviderAuthRequest, ProviderEndpoint, ProviderKey,
    StaticHeaderAuth,
};
// Credential resolution. A driver declares which environment variables it reads
// on its own descriptor, following its vendor's SDK; `EnvCredentialProvider` is
// the one place that pairs those declarations with the process environment, and
// is for standalone/CLI/dev use only.
pub use everruns_contracts::credential_provider::{
    CredentialProvider, EnvCredentialError, EnvCredentialProvider, ProviderCredentials,
    provider_from_env,
};
pub use everruns_contracts::credential_schema::{CredentialFormSchema, FieldType, FormField};
pub use everruns_contracts::driver_registry::{
    BoxedChatDriver, DiscoveredModel, DriverConfig, DriverDescriptor, DriverRegistry,
};
pub use everruns_contracts::provider::DriverId;
pub use everruns_contracts::tool_types::{ToolCall, ToolDefinition};
pub use everruns_contracts::typed_id::{MessageId, SessionId, TurnId, WorkspaceId};
pub use everruns_contracts::{IdempotencyKey, InvalidIdempotencyKey};

// --- Deterministic in-process LLM simulator -----------------------------
// `LlmSimConfig::scripted` takes `SimTurn`s, so the turn, tool-call, and
// exhaustion types belong here beside it: without them the facade exposes a
// constructor nothing outside the workspace can call.
#[cfg(not(target_arch = "wasm32"))]
pub use everruns_llmsim::{LlmSimConfig, OnExhausted, SimError, SimToolCall, SimTurn};

/// The common path: everything needed to describe an agent and run turns.
///
/// ```
/// use everruns::prelude::*;
///
/// let agent = Agent::builder()
///     .instructions("You are concise.")
///     .model(Model::simulated("Sure."))
///     .build();
/// assert!(agent.is_ok());
/// ```
pub mod prelude {
    #[cfg(feature = "bashkit")]
    pub use crate::BashkitShell;
    #[cfg(feature = "duckduckgo")]
    pub use crate::DuckDuckGo;
    #[cfg(feature = "filesystem")]
    pub use crate::FileSystem;
    #[cfg(not(target_arch = "wasm32"))]
    pub use crate::LlmSimConfig;
    #[cfg(feature = "local")]
    pub use crate::LocalConfig;
    #[cfg(feature = "local")]
    pub use crate::LocalGitWorkspace;
    #[cfg(feature = "local")]
    #[allow(deprecated)]
    #[deprecated(note = "use LocalGitWorkspace")]
    pub use crate::LocalGitWorkspaceProvider;
    #[cfg(feature = "web-fetch")]
    pub use crate::WebFetch;
    #[cfg(feature = "web-search")]
    pub use crate::WebSearch;
    #[cfg(feature = "capabilities")]
    pub use crate::capability;
    pub use crate::models;
    #[cfg(feature = "macros")]
    pub use crate::tool;
    pub use crate::work::{
        TaskOutcome, TaskRequest, WakePolicy, WakeRequest, WorkQueue, WorkSchedule,
    };
    pub use crate::{
        Agent, AgentBuilder, AgentStartContext, Answers, BuildError, CancelError,
        CancellationToken, CapabilityRef, CapabilitySpec, Completion, CompletionContext,
        CompletionError, Decision, Decisions, DecisionsError, Engine, Environment, EventFilter,
        EventListener, EventStream, EventStreamError, FunctionTool, Harness, HarnessBuildError,
        HarnessBuilder, HistoryCursor, HistoryCursorParseError, HistoryError, HistoryPage,
        HistoryPages, HistoryQuery, HookFailure, HookPoint, IdempotencyKey, InMemoryEngine,
        InitialFile, IntoCapability, IntoHookResult, IntoTool, IntoToolResult, McpServer, Model,
        ObserverReport, ObserverStats, PluginError, ResumeError, RunError, RunOptions,
        SendDisposition, SentMessage, Session, SessionContext, SessionEnvironmentError,
        SessionEvent, SessionEventKind, SessionId, SessionMessage, Tool, ToolCallContext,
        ToolEndContext, ToolInfo, ToolResponse, ToolStartContext, Turn, TurnHandle,
        TurnStartContext, Workspace, WorkspaceBackend, WorkspaceBackendId, WorkspaceDiff,
        WorkspaceError, WorkspaceHead, WorkspaceHeadAccess, WorkspaceHeadId, WorkspaceId,
        WorkspacePolicy, WorkspacePolicyBuilder, WorkspacePolicyError,
    };
    #[cfg(feature = "builtins")]
    pub use crate::{
        AgentInstructionsConfig, CompactionConfig, CompactionStrategy, Skills, StatelessTodoList,
        ToolSearch,
    };
    pub use crate::{CatalogError, ModelInfo, ModelProfile};
    #[cfg(feature = "host-shell")]
    pub use crate::{ContainmentMode, HostShell};
    pub use crate::{DriverId, EnvCredentialError, EnvCredentialProvider};
    #[cfg(feature = "openai")]
    pub use crate::{OpenAI, OpenAIApi, OpenAIError};
    #[allow(deprecated)]
    #[deprecated(note = "use WorkspaceBackend and WorkspaceBackendId")]
    pub use crate::{WorkspaceProvider, WorkspaceProviderId};
    pub use everruns_contracts::turn::TurnStopReason;
    pub use everruns_core::{ContentPart, InputMessage, RuntimeMessageRole as MessageRole};
}

/// Default integration and driver wiring selected by Framework features.
pub mod batteries;
/// Deployment-owned utility LLM bootstrap wiring.
#[cfg(feature = "utility-llm")]
pub mod utility_llm;

/// Bounded durable causal identities, independent of any exporter.
pub use everruns_contracts::runtime::causal::{CausalContext, CausalLink};
/// Background memory consolidation configuration.
pub use everruns_core::dreaming::{
    DreamBudget, DreamCommitMode, DreamDestination, DreamTrigger, DreamTriggerMode, DreamingConfig,
};

/// MCP discovery readiness reported by a session.
#[cfg(feature = "mcp")]
pub use everruns_core::host::McpDiscoveryStatus;

/// Per-server MCP readiness snapshot, change watch and probe results.
#[cfg(feature = "mcp")]
pub use everruns_core::host::{McpReadiness, McpReadinessWatch, McpServerReadiness};

#[cfg(feature = "utility-llm")]
pub mod utility_extractions;

/// Application-owned credentials for optional native services.
#[cfg(feature = "native-services")]
pub mod services;

/// Named persistent memory mounts.
pub mod memory;
pub use memory::MemoryDirectory;

/// Canonical event projections for portable traces.
pub mod trace;

/// Durable event-trigger routing and source adapters.
#[cfg(feature = "triggers")]
pub mod triggers;

/// Reusable scorers, evaluation runs and online scoring.
#[cfg(feature = "evaluation")]
pub mod evaluation;

#[cfg(feature = "channels")]
mod channel_controls;

/// Python as an optional, durable code execution interface (Monty subprocesses).
#[cfg(feature = "monty")]
pub use everruns_integrations::monty::PythonCodeMode;

/// ATIF trajectory conversion from Framework session events.
/// Stability: alpha — may change without a major bump; see [`stability`].
pub mod atif;
