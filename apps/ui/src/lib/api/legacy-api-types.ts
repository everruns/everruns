import type { CompactionStatus, ContextCompactedData, LlmCompactionInfo } from "./compaction-types";
export type { ContextCompactedData, LlmCompactionInfo } from "./compaction-types";
import type { EvalRunStatus, EvalRunSummaryView, RunSummary } from "./eval-run-types";
import type { LlmGenerationData } from "./llm-generation-types";
export type { LlmGenerationData } from "./llm-generation-types";
export type { EvalRunStatus, EvalRunSummaryView, RunSummary } from "./eval-run-types";
export type {
  ArtifactSpec,
  CreateEvalCaseRequest,
  CreateEvalRunRequest,
  EvalCase,
  EvalInputMessage,
  Scorer,
  SimulatedUser,
  ToolFixture,
} from "./eval-case-types";
export type {
  Organization,
  UpdateOrganizationRequest,
  SystemDecisionsSource,
} from "./organization-types";

import type {
  Model,
  ModelWithProvider,
  ModelCost,
  CostTier,
  ModelLimits,
  Modality,
  ModelModalities,
  ReasoningEffort,
  ReasoningEffortValue,
  ReasoningEffortConfig,
  Verbosity,
  VerbosityValue,
  VerbosityConfig,
  ModelProfile,
  CreateModelRequest,
  UpdateModelRequest,
} from "./model-types";
export type {
  Model,
  ModelWithProvider,
  ModelCost,
  CostTier,
  ModelLimits,
  Modality,
  ModelModalities,
  ReasoningEffort,
  ReasoningEffortValue,
  ReasoningEffortConfig,
  Verbosity,
  VerbosityValue,
  VerbosityConfig,
  ModelProfile,
  CreateModelRequest,
  UpdateModelRequest,
} from "./model-types";
// From legacy virtual-user-types.ts; retained as UI compatibility over generated OpenAPI schemas.

// Generated enums used by entities that remain hand-maintained here.
import type { Agent, ConversationStarter } from "./agent-types";
export type {
  Agent,
  AgentStatus,
  AgentHarnessSummary,
  AgentChannelSummary,
  ConversationStarter,
} from "./agent-types";
import type { SlackChannelConfig } from "./slack-api-types";
export type { SlackChannelConfig, SlackConnection, SlackResponsePolicy } from "./slack-api-types";
import type { DriverId } from "./provider-driver-types";
import type {
  ActCompletedData,
  ChannelAuthConfig,
  ChannelStatus,
  ContextCompactingData,
  ConversationMessageData,
  EvalTarget,
  FindingCategory,
  FindingSeverity,
  FindingSource,
  HarnessStatus,
  LlmRetryInfo,
  Memory,
  MessageRole,
  ModelMetadata,
  NetworkAccessList,
  OutputMessageDeltaData,
  OutputMessageStartedData,
  PrincipalSummary,
  ReasonCompletedData,
  ReasonItemData,
  ReasonStartedData,
  ReasonThinkingCompletedData,
  ReasonThinkingDeltaData,
  ReasonThinkingStartedData,
  ScheduleType,
  SessionActivatedData,
  SessionBinding,
  SessionIdledData,
  SessionResourceStatus,
  SessionSource,
  SessionStartedData,
  SessionTaskState,
  SkillUsage,
  TaskArtifact,
  TaskError,
  TaskInputRequest,
  TaskLinks,
  TaskMessage,
  TaskMessagePart,
  TaskWakePolicy,
  ToolCall,
  ToolCallSummary,
  ToolHints,
  ToolOutputDeltaData,
  ToolPolicy,
  ToolProgressData,
  TurnCompletedData,
  TurnFailedData,
  TurnStartedData,
} from "./schema-types";

export type { CreateAgentRequest, UpdateAgentRequest } from "./agent-request-types";

/** Pointer to the config field (and optional byte span) a finding refers to */
export interface FindingLocation {
  field: string;
  start?: number;
  end?: number;
}

/** Advisory finding from agent config checks (knowledge/evaluation/agent-checks.md) */
export interface AgentFinding {
  /** Stable rule identifier, e.g. "prompt.duplicate_paragraphs" */
  rule_id: string;
  severity: FindingSeverity;
  category: FindingCategory;
  message: string;
  location?: FindingLocation;
  /** Proposed replacement text (phase 2+) */
  fix?: string;
  source: FindingSource;
}

/** Response from on-demand agent analysis (built-in rules + LLM checkers) */
export interface AgentAnalysisResponse {
  findings: AgentFinding[];
}

export interface Harness {
  id: string;
  /** Addressable name (slug): lowercase alphanumeric and hyphens (e.g. "my-harness") */
  name: string;
  /** Human-readable display name shown in UI. Falls back to name when absent. */
  display_name: string | null;
  /** Display glyph name (e.g. "message-circle"). Set for built-in harnesses; absent otherwise. */
  icon?: string | null;
  description: string | null;
  /**
   * Optional Markdown intro rendered as an intro box at the top of a fresh
   * Platform Chat thread. Images are allowed. The agent intro wins over the
   * harness intro. Hidden once the user inputs.
   */
  intro_markdown?: string | null;
  /**
   * Optional one-line description in simplified Markdown, shown below the chat
   * title once the intro is hidden. The agent value wins.
   */
  short_description?: string | null;
  /**
   * Conversation starters for a fresh Platform Chat thread. The agent's
   * starters win when non-empty, otherwise the harness's apply.
   */
  starters?: ConversationStarter[];
  /** Base system prompt. Null/absent means the harness contributes no base prompt. */
  system_prompt?: string | null;
  parent_harness_id: string | null;
  default_model_id: string | null;
  tags: string[];
  /** Capabilities with per-harness configuration */
  capabilities: AgentCapabilityConfig[];
  /** Initial files. Optional: older records and serializers that strip empty arrays may omit this field. */
  initial_files?: InitialFile[];
  /** Network access list for URL filtering */
  network_access?: NetworkAccessList | null;
  /** Whether this harness is built-in (system-managed, readonly) */
  is_built_in: boolean;
  status: HarnessStatus;
  created_at: string;
  updated_at: string;
  archived_at: string | null;
  deleted_at: string | null;
  /** Number of sessions using this harness. Present on list/detail API responses. */
  session_count?: number;
  /** Number of non-deleted apps using this harness. Present on list/detail API responses. */
}

export interface CreateHarnessRequest {
  /** Addressable name (slug): lowercase alphanumeric and hyphens */
  name: string;
  /** Human-readable display name shown in UI */
  display_name?: string;
  description?: string;
  /** Markdown intro for fresh Platform Chat threads (agent wins). */
  intro_markdown?: string | null;
  /** One-line description in simplified Markdown (agent wins). */
  short_description?: string | null;
  /** Conversation starters (agent wins when non-empty). */
  starters?: ConversationStarter[];
  /** Optional base system prompt. Omit for a harness with no base prompt. */
  system_prompt?: string;
  parent_harness_id?: string;
  default_model_id?: string;
  tags?: string[];
  /** Capabilities with per-harness configuration */
  capabilities?: AgentCapabilityConfig[];
  initial_files?: InitialFile[];
  /** Network access list for URL filtering */
  network_access?: NetworkAccessList;
}

export interface UpdateHarnessRequest {
  /** Addressable name (slug): lowercase alphanumeric and hyphens */
  name?: string;
  /** Human-readable display name shown in UI */
  display_name?: string;
  description?: string;
  /** Markdown intro; omit to leave unchanged, null clears. */
  intro_markdown?: string | null;
  /** One-line description; omit to leave unchanged, null clears. */
  short_description?: string | null;
  /** Conversation starters; omit to leave unchanged, empty clears. */
  starters?: ConversationStarter[] | null;
  system_prompt?: string;
  parent_harness_id?: string | null;
  default_model_id?: string;
  tags?: string[];
  /** Capabilities with per-harness configuration */
  capabilities?: AgentCapabilityConfig[];
  initial_files?: InitialFile[];
  /** Network access list for URL filtering */
  network_access?: NetworkAccessList | null;
  status?: HarnessStatus;
}

/** Read-only harness example defined in code, adoptable as a real Harness */
export interface HarnessExample {
  name: string;
  display_name: string;
  description: string;
  /** Display glyph name (e.g. "bar-chart"). */
  icon?: string | null;
  tags: string[];
  /** Name of the parent harness (e.g. `generic`) the example will inherit from when imported. */
  parent_name?: string;
  capabilities: AgentCapabilityConfig[];
  dev_only: boolean;
}

// Channel UI aliases over generated OpenAPI schemas.

import type { ChannelType } from "./schema-types";
import type { VoiceChannelConfig } from "./channel-types";
export type * from "./channel-types";

/**
 * The bindings a messaging transport can offer — it keys off an inbound message.
 * Mirrors `ChannelType::allowed_bindings()` for Slack.
 */
export type SessionStrategy = Extract<SessionBinding, "per_thread" | "per_channel" | "per_user">;

/**
 * The bindings a trigger or request/reply endpoint can offer — nothing is
 * listening on a thread, so the exposure owns the session. Mirrors
 * `ChannelType::allowed_bindings()` for schedule, webhook and A2A.
 */
export type InvocationSessionMode = Extract<
  SessionBinding,
  "shared_session" | "session_per_invocation"
>;

export type AgUiToolVisibility = "none" | "generic" | "narrated";

/** Default thread expiration window for AG-UI (6 hours, in seconds). */
export const DEFAULT_AG_UI_SESSION_EXPIRATION_SECONDS = 6 * 60 * 60;

export const DEFAULT_AG_UI_GENERIC_TOOL_TEXT = "Working...";

export interface AgUiChannelConfig {
  anonymous?: boolean;
  /**
   * Optional shared token for the public AG-UI endpoint. When present, clients
   * must send it as `Authorization: Bearer <token>` or `X-Everruns-AG-UI-Token`.
   */
  token?: string;
  token_configured?: boolean;
  /**
   * How long an AG-UI thread can be resumed (in seconds) after the underlying
   * session was created. After this elapses the same `thread_id` cannot reuse
   * the existing session and must start a new one. `0` disables expiration.
   * Defaults to 6 hours.
   */
  session_expiration_seconds?: number;
  /**
   * Per-IP requests-per-minute cap on the public AG-UI endpoint for this
   * app. `0` or absent disables the per-app cap (the global API cap still
   * applies). Server-side validation rejects values above 1,000,000.
   */
  rate_limit_per_minute?: number;
  /**
   * Public tool activity visibility. Raw tool names, args, and results are
   * never exposed through the public AG-UI stream.
   */
  tool_visibility?: AgUiToolVisibility;
  /** Text shown while tools are running when tool_visibility is "generic". */
  generic_tool_text?: string;
  reasoning_summary_visible?: boolean;
  auth?: ChannelAuthConfig;
}

export interface ScheduleChannelConfig {
  cron_expression: string;
  timezone?: string;
  session_mode?: InvocationSessionMode;
  message: string;
}

export interface WebhookChannelConfig {
  token?: string;
  token_configured?: boolean;
  session_mode?: InvocationSessionMode;
  message: string;
}

/**
 * FCP (Free Communication Protocol) channel configuration.
 *
 * Minimal text-first ingress. FCP intentionally runs its own auth stack —
 * anonymous + an optional shared bearer token — and does not accept the
 * inline `ChannelAuthConfig` modes used by AG-UI and A2A.
 */
export interface FcpChannelConfig {
  anonymous?: boolean;
  /**
   * Optional shared bearer token. When set, clients must send
   * `Authorization: Bearer <token>` or `X-Everruns-FCP-Token: <token>`.
   */
  token?: string;
  token_configured?: boolean;
  /** Markdown body returned on `GET` (the FCP handshake). */
  handshake?: string;
  /** Seconds the `fcp_session` cookie keeps a session resumable. 0 disables. */
  session_expiration_seconds?: number;
  /** Per-IP requests-per-minute cap. `0` or absent disables the per-app cap. */
  rate_limit_per_minute?: number;
  /** Max seconds to wait for the agent's reply before returning 504. */
  response_timeout_seconds?: number;
}

/**
 * A2A (Agent2Agent) channel configuration.
 *
 * The plaintext API key is **never** returned by the API after creation /
 * regeneration. Reads only surface the non-secret display prefix; use
 * `addA2aChannel` / `regenerateA2aChannelKey` to obtain the plaintext (which is
 * shown exactly once).
 */
export interface A2aChannelConfig {
  api_key_hash?: string;
  api_key_prefix: string;
  session_mode?: InvocationSessionMode;
  message: string;
  agent_card_name?: string;
  agent_card_description?: string;
  /**
   * Optional per-IP rate limit applied to this app's A2A endpoint, in
   * requests per minute. `0` (or absent) disables the per-channel limit;
   * the global API limit still applies.
   */
  rate_limit_per_minute?: number;
  auth?: ChannelAuthConfig;
  /**
   * Optional shared HMAC signing secret. Plaintext is **write-only** and
   * only sent on a PATCH that intends to rotate / set the secret;
   * subsequent reads expose only the `signing_secret_configured` flag.
   * When set, A2A requests must additionally carry timestamp + signature
   * headers (TM-A2A-010).
   */
  signing_secret?: string;
  /** Read-only flag indicating whether a signing secret is configured. */
  signing_secret_configured?: boolean;
}

/** Branding shown on a Public Chat surface. All fields optional. */
export interface PublicChatBranding {
  display_name?: string;
  logo_url?: string;
  primary_color?: string;
  welcome_message?: string;
}

/**
 * CAPTCHA / bot-mitigation config for a Public Chat channel (Cloudflare
 * Turnstile). `secret_key` is write-only; reads expose only
 * `secret_key_configured`. `site_key` is public.
 */
export interface PublicChatCaptchaConfig {
  provider?: "turnstile";
  enabled?: boolean;
  site_key: string;
  secret_key?: string;
  secret_key_configured?: boolean;
}

/**
 * Public Chat channel configuration. Reuses AG-UI streaming semantics plus
 * branding and bot-mitigation tailored to a public, link-shareable chat.
 */
export interface PublicChatChannelConfig {
  anonymous?: boolean;
  token?: string;
  token_configured?: boolean;
  session_expiration_seconds?: number;
  rate_limit_per_minute?: number;
  tool_visibility?: AgUiToolVisibility;
  generic_tool_text?: string;
  auth?: ChannelAuthConfig;
  branding?: PublicChatBranding;
  captcha?: PublicChatCaptchaConfig;
}

export interface AgentChannel {
  id: string;
  channel_type: ChannelType;
  auth?: ChannelAuthConfig;
  channel_config:
    | SlackChannelConfig
    | AgUiChannelConfig
    | ScheduleChannelConfig
    | WebhookChannelConfig
    | A2aChannelConfig
    | FcpChannelConfig
    | PublicChatChannelConfig
    | VoiceChannelConfig
    | Record<string, unknown>;
  enabled: boolean;
  /**
   * Channel lifecycle, authoritative for ingress. Typed from the generated schema.
   */
  status?: ChannelStatus;
  next_run_at?: string | null;
  last_invoked_at?: string | null;
  created_at: string;
  updated_at: string;
}

// From legacy auth-types.ts: auth, user, and org types kept as UI compatibility over OpenAPI.
// ============================================
// Authentication types
// ============================================
export type AuthMode = "none" | "admin" | "full" | "external";

export type { FeatureFlags } from "./feature-flag-types";

export interface AuthConfigResponse {
  mode: AuthMode;
  /** Trusted configured origin hosting the login page. */
  login_origin?: string;
  password_auth_enabled: boolean;
  oauth_providers: string[];
  signup_enabled: boolean;
  /** True when email signup ends at a "check your email" confirmation. */
  signup_email_confirm?: boolean;
  /** Bot-mitigation challenge for abuse-prone auth forms, when configured. */
  captcha?: AuthCaptchaConfig;
}

export interface AuthCaptchaConfig {
  provider: string;
  site_key: string;
}

export interface LoginRequest {
  email: string;
  password: string;
}

export interface RegisterRequest {
  email: string;
  password: string;
  /** Captcha token; required when /v1/platform/auth/config advertises a captcha. */
  captcha_token?: string;
}

export interface TokenResponse {
  access_token: string;
  token_type: string;
  expires_in: number;
  refresh_token?: string;
}

/** Request to begin a password reset (enumeration-safe). */
export interface ForgotPasswordRequest {
  email: string;
  /** Captcha token; required when /v1/platform/auth/config advertises a captcha. */
  captcha_token?: string;
}

/** Request to complete a password reset using an emailed token. */
export interface ResetPasswordRequest {
  token: string;
  password: string;
}

/** Request to verify an email address using an emailed token. */
export interface VerifyEmailRequest {
  token: string;
}

/** Request to re-send a verification email (enumeration-safe). */
export interface ResendVerificationRequest {
  email: string;
}

/** Generic success response returned by recovery/verification endpoints. */
export interface OkResponse {
  ok: boolean;
}

/** Organization role */
export type OrgRole = "owner" | "admin" | "member";

/** Organization membership info */
export interface OrganizationMembership {
  public_id: string;
  name: string;
  role: OrgRole;
}

export interface UserInfoResponse {
  id: string;
  email: string;
  name: string;
  roles: string[];
  avatar_url?: string;
  /** Whether the account's email has been verified. Drives the in-app verify nudge. */
  email_verified: boolean;
  /** Organizations the user belongs to */
  organizations?: OrganizationMembership[];
}

export interface PersonalAccessTokenResponse {
  id: string;
  name: string;
  token: string;
  token_prefix: string;
  scopes: string[];
  expires_at?: string;
  created_at: string;
}

export interface PersonalAccessTokenListItem {
  id: string;
  name: string;
  token_prefix: string;
  scopes: string[];
  expires_at?: string;
  last_used_at?: string;
  created_at: string;
}

export interface CreatePersonalAccessTokenRequest {
  name: string;
  scopes?: ["*"] | ["read"];
  expires_in_days?: number;
}

export interface RefreshTokenRequest {
  refresh_token: string;
}

export type {
  ConnectionFormField,
  ConnectionFormSchema,
  ConnectionProvider,
  UserConnection,
  VerifyConnectionResponse,
} from "./connection-provider-types";

// From legacy capability-types.ts; retained as UI compatibility over generated OpenAPI schemas.
export type CapabilityStatus =
  | "available"
  | "coming_soon"
  | "deprecated"
  | "needs_identity"
  | "retired";

export interface Capability {
  id: CapabilityId;
  name: string;
  description: string;
  status: CapabilityStatus;
  icon?: string;
  category?: string;
  /** System prompt addition contributed by this capability */
  system_prompt?: string;
  /** Tool definitions provided by this capability */
  tool_definitions?: ToolDefinition[];
  /** Whether this is an MCP server capability */
  is_mcp?: boolean;
  /** Whether this capability is a guardrail (constrains agent behavior) */
  is_guardrail?: boolean;
  /** IDs of capabilities that this capability depends on */
  dependencies?: CapabilityId[];
  /** UI feature strings this capability contributes to */
  features?: string[];
  /** JSON Schema for capability-specific config */
  config_schema?: Record<string, unknown>;
  /** react-jsonschema-form uiSchema hints for rendering config_schema */
  config_ui_schema?: Record<string, unknown>;
  /** Number of active agents in the org referencing this capability */
  agent_count?: number;
  /** Number of active harnesses in the org referencing this capability */
  harness_count?: number;
  /** Slug under https://dev.everruns.com/capabilities/ for the public docs page */
  docs_slug?: string;
  /** Rollout flag that gates this capability, when one is required. */
  feature_flag?: string;
  /**
   * Localized display strings keyed by lowercase language tag (e.g. "uk").
   * The "en" entry carries only config_description; base strings are English.
   */
  localizations?: Record<string, CapabilityLocalization>;
}

/** Localized display strings for one locale of a capability. */
export interface CapabilityLocalization {
  name?: string;
  description?: string;
  /** One-line summary of what this capability's config controls */
  config_description?: string;
  /**
   * Overlay merged into config_schema before rendering: mirrors the schema
   * structure (properties/items) with title/description/enum_labels leaves.
   */
  config_overlay?: Record<string, unknown>;
}

export interface DeclarativeCapabilityFile {
  path: string;
  content: string;
  access?: "readonly" | "readwrite";
}

export interface DeclarativeCapabilitySkillFile {
  path: string;
  content: string;
}

export interface DeclarativeCapabilitySkill {
  name: string;
  description: string;
  instructions: string;
  files?: DeclarativeCapabilitySkillFile[];
  user_invocable?: boolean;
  disable_model_invocation?: boolean;
}

export interface DeclarativeCapabilityDefinition {
  name: string;
  display_name?: string | null;
  description: string;
  icon?: string;
  category?: string;
  system_prompt?: string;
  mcp_servers?: Record<string, unknown>;
  skills?: DeclarativeCapabilitySkill[];
  files?: DeclarativeCapabilityFile[];
  dependencies?: CapabilityId[];
  features?: string[];
  risk_level?: "low" | "medium" | "high";
}

export interface DeclarativeCapability {
  id: string;
  capability_id: CapabilityId;
  name: string;
  display_name?: string | null;
  description: string;
  status: "active" | "disabled" | "archived" | "deleted";
  definition: DeclarativeCapabilityDefinition;
  created_at: string;
  updated_at: string;
  archived_at?: string | null;
  deleted_at?: string | null;
}

export interface CreateDeclarativeCapabilityRequest {
  definition: DeclarativeCapabilityDefinition;
}

export interface UpdateDeclarativeCapabilityRequest {
  definition?: DeclarativeCapabilityDefinition;
  status?: "active" | "disabled" | "archived";
}

// From legacy command-types.ts; retained as UI compatibility over generated OpenAPI schemas.
export type CommandSource = "system" | "skill";

export interface CommandArg {
  name: string;
  description: string;
  required: boolean;
}

export interface CommandDescriptor {
  name: string;
  description: string;
  source: CommandSource;
  args?: CommandArg[];
}

export interface CommandsResponse {
  commands: CommandDescriptor[];
}

export interface ExecuteCommandRequest {
  name: string;
  arguments?: string;
  controls?: Controls;
}

export interface CommandResult {
  success: boolean;
  message: string;
  error_code?: string;
  error_fields?: Record<string, unknown>;
}

// From legacy common-types.ts; retained as UI compatibility over generated OpenAPI schemas.
// Common/shared types used across multiple domains
// ============================================
// Capability ID and config (used by agents, harnesses, capabilities)
// ============================================
/** Capability ID - extensible string-based identifier */
export type CapabilityId = string;

/** Per-agent capability configuration */
export interface AgentCapabilityConfig {
  /** Reference to the capability ID */
  ref: CapabilityId;
  /** Per-agent configuration for this capability (capability-specific) */
  config: Record<string, unknown>;
}

export interface InitialFile {
  path: string;
  content: string;
  encoding: "text" | "base64";
  is_readonly: boolean;
}

/** Tool definition - builtin tool configuration */
export interface BuiltinTool {
  type: "builtin";
  /** Tool name (used by LLM and for registry lookup) */
  name: string;
  /** Human-readable display name for UI rendering */
  display_name?: string;
  /** Tool description for LLM */
  description: string;
  /** JSON schema for tool parameters */
  parameters: Record<string, unknown>;
  /** Tool policy (auto or requires_approval) */
  policy?: ToolPolicy;
  /** Semantic hints describing the tool's behavioral properties */
  hints?: ToolHints;
}

/** Tool definition - client-side tool executed by the caller */
export interface ClientSideTool {
  type: "client_side";
  /** Tool name (used by LLM and for registry lookup) */
  name: string;
  /** Human-readable display name for UI rendering */
  display_name?: string;
  /** Tool description for LLM */
  description: string;
  /** JSON schema for tool parameters */
  parameters: Record<string, unknown>;
  /** Semantic hints describing the tool's behavioral properties */
  hints?: ToolHints;
}

/** Tool definition - builtin or client-side */
export type ToolDefinition = BuiltinTool | ClientSideTool;

// ============================================
// Token usage
// ============================================
/** Token usage statistics */
export interface TokenUsage {
  input_tokens: number;
  output_tokens: number;
  /** Tokens read from cache (reduces cost) */
  cache_read_tokens?: number;
  /** Tokens written to cache (Anthropic-specific) */
  cache_creation_tokens?: number;
  /**
   * Actual cost of this generation in USD, as reported by the provider inline
   * (e.g. OpenRouter's `usage.cost`). Absent for providers that do not report one.
   */
  actual_cost_usd?: number;
  /**
   * Estimated cost of this generation in USD, derived from the model's price-table
   * profile. Absent when there is no profile cost data for the model. Tracked
   * independently of `actual_cost_usd` so estimate-vs-actual drift can be reconciled.
   */
  estimated_cost_usd?: number;
  /**
   * Best-effort cost in USD. Aggregate usage uses this to preserve the stored
   * actual-else-estimated total across mixed generations.
   */
  effective_cost_usd?: number;
}

// ============================================
// List response wrappers
// ============================================
export interface ListResponse<T> {
  data: T[];
}

export interface PaginatedResponse<T> {
  data: T[];
  total: number;
  offset: number;
  limit: number;
}

export interface PaginationParams {
  offset?: number;
  limit?: number;
}

// From legacy durable-types.ts; retained as UI compatibility over generated OpenAPI schemas.
// Durable Execution types
// ============================================
// Durable Execution types
// ============================================
/** Worker status */
export type WorkerStatus = "active" | "draining" | "stopped" | "stale";

/** Workflow status */
export type WorkflowStatus = "pending" | "running" | "completed" | "failed" | "cancelled";

/** Task status in the queue */
export type TaskStatus = "pending" | "claimed" | "completed" | "failed" | "dead" | "cancelled";

/** Circuit breaker state */
export type CircuitBreakerState = "closed" | "open" | "half_open";

/** System health status */
export type HealthStatus = "healthy" | "degraded" | "unhealthy";

/** Worker information */
export interface DurableWorker {
  id: string;
  worker_group: string;
  activity_types: string[];
  max_concurrency: number;
  current_load: number;
  status: WorkerStatus;
  accepting_tasks: boolean;
  backpressure_reason?: string;
  started_at: string;
  last_heartbeat_at: string;
  hostname?: string;
  version?: string;
  metadata?: Record<string, unknown>;
  // Live stats (optional - may not be tracked)
  tasks_completed?: number;
  tasks_failed?: number;
  avg_task_duration_ms?: number;
}

/** Workers list summary */
export interface WorkersSummary {
  active: number;
  draining: number;
  stopped: number;
  total_capacity: number;
  total_load: number;
}

/** Workers list response */
export interface WorkersResponse {
  data: DurableWorker[];
  total: number;
  summary?: WorkersSummary;
}

/** Workflow instance */
export interface DurableWorkflow {
  id: string;
  workflow_type: string;
  status: WorkflowStatus;
  input: Record<string, unknown>;
  result?: Record<string, unknown>;
  error?: Record<string, unknown>;
  created_at: string;
  started_at?: string;
  completed_at?: string;
  // Optional linked session
  session_id?: string;
  agent_id?: string;
}

/** Workflow event */
export interface WorkflowEvent {
  id: number;
  workflow_id: string;
  sequence_num: number;
  event_type: string;
  event_data: Record<string, unknown>;
  created_at: string;
}

/** Task in the queue */
export interface DurableTask {
  id: string;
  workflow_id?: string;
  activity_id: string;
  activity_type: string;
  status: TaskStatus;
  priority: number;
  scheduled_at: string;
  visible_at: string;
  claimed_by?: string;
  claimed_at?: string;
  heartbeat_at?: string;
  attempt: number;
  max_attempts: number;
  last_error?: string;
  created_at: string;
}

/** Activity type statistics */
export interface ActivityTypeStats {
  pending: number;
  claimed: number;
  completed_last_hour: number;
  failed_last_hour: number;
  avg_duration_ms: number;
  p99_duration_ms: number;
}

/** Task queue statistics */
export interface TaskQueueStats {
  by_activity_type: Record<string, ActivityTypeStats>;
  by_priority: Record<number, number>;
  oldest_pending_task_age_ms: number;
  avg_schedule_to_start_ms: number;
  avg_execution_time_ms: number;
}

/** Dead letter queue entry */
export interface DlqEntry {
  id: string;
  original_task_id: string;
  workflow_id?: string;
  activity_id: string;
  activity_type: string;
  input: Record<string, unknown>;
  attempts: number;
  last_error: string;
  error_history: string[];
  dead_at: string;
  requeued_at?: string;
  requeue_count: number;
}

/** Circuit breaker information */
export interface CircuitBreaker {
  key: string;
  state: CircuitBreakerState;
  failure_count: number;
  success_count: number;
  last_failure_at?: string;
  opened_at?: string;
  half_open_at?: string;
  updated_at: string;
}

/** Durable system health */
export interface DurableSystemHealth {
  status: HealthStatus;
  // Workers
  total_workers: number;
  active_workers: number;
  workers_accepting: number;
  total_capacity: number;
  current_load: number;
  load_percentage: number;
  // Task queue
  pending_tasks: number;
  claimed_tasks: number;
  completed_tasks: number;
  failed_tasks: number;
  started_tasks: number;
  queue_depth_by_type?: Record<string, number>;
  // Workflows
  running_workflows: number;
  pending_workflows: number;
  completed_workflows: number;
  failed_workflows: number;
  started_workflows: number;
  // DLQ
  dlq_size: number;
  // Circuit breakers (optional - computed from circuit-breakers endpoint if needed)
  open_circuit_breakers?: string[];
}

/** Workflows list response */
export interface WorkflowsResponse {
  data: DurableWorkflow[];
  total: number;
}

/** Tasks list response */
export interface TasksResponse {
  data: DurableTask[];
  total: number;
}

/** DLQ list response */
export interface DlqResponse {
  data: DlqEntry[];
  total: number;
}

/** Workflow events list response */
export interface WorkflowEventsResponse {
  data: WorkflowEvent[];
  total: number;
}

/** Circuit breakers list response */
export interface CircuitBreakersResponse {
  data: CircuitBreaker[];
  total: number;
}

// ============================================
// Durable Schedule types
// ============================================
/** Schedule target type */
export type ScheduleTargetType = "workflow" | "activity";

/** Schedule execution status */
export type ScheduleExecutionStatus = "pending" | "running" | "completed" | "failed" | "skipped";

/** Schedule target configuration */
export interface ScheduleTarget {
  type: ScheduleTargetType;
  name: string;
  input: Record<string, unknown>;
}

/** Scheduled task */
export interface DurableSchedule {
  id: string;
  name: string;
  description?: string;
  cron_expression: string;
  timezone: string;
  target: ScheduleTarget;
  enabled: boolean;
  max_concurrent?: number;
  catch_up_missed: boolean;
  max_catch_up?: number;
  retry_policy?: Record<string, unknown>;
  last_triggered_at?: string;
  next_trigger_at?: string;
  created_at: string;
  updated_at: string;
}

/** Schedule execution record */
export interface ScheduleExecution {
  id: string;
  schedule_id: string;
  scheduled_at: string;
  started_at: string;
  completed_at?: string;
  status: ScheduleExecutionStatus;
  workflow_id?: string;
  task_id?: string;
  error?: string;
  duration_ms?: number;
  created_at: string;
}

/** Schedule statistics */
export interface ScheduleStats {
  total_executions: number;
  successful_executions: number;
  failed_executions: number;
  skipped_executions: number;
  avg_duration_ms?: number;
  last_execution_status?: ScheduleExecutionStatus;
}

/** Schedules list response */
export interface SchedulesResponse {
  data: DurableSchedule[];
  total: number;
}

/** Schedule executions list response */
export interface ScheduleExecutionsResponse {
  data: ScheduleExecution[];
  total: number;
}

export interface EnqueueTaskRequest {
  activity_type: string;
  input: Record<string, unknown>;
  max_attempts?: number;
  priority?: number;
  timeout_seconds?: number;
}

export interface EnqueueTaskResponse {
  task_id: string;
}

export interface Eval {
  id: string;
  name: string;
  description?: string;
  target?: EvalTarget;
  model_override?: string;
  tags: string[];
  status: "active" | "archived" | "deleted";
  case_count: number;
  /** Counts changes to the cases (the dataset); runs record the one they ran. */
  version?: number;
  last_run?: EvalRunSummaryView;
  created_at: string;
  updated_at: string;
}

// Provenance for an externally-executed (imported) run. Open-vocab; the
// producing system (e.g. Mira) fills what it has.
export interface EvalRunAttribution {
  system?: string;
  version?: string | null;
  url?: string | null;
  run_id?: string;
  metadata?: Record<string, unknown> | null;
}

export interface EvalRun {
  id: string;
  // "internal" = everruns executed it; "external" = imported from another eval
  // system. Absent on older runs ⇒ treat as internal.
  source?: "internal" | "external";
  attribution?: EvalRunAttribution;
  target?: EvalTarget;
  model_override?: string;
  filter_tags?: string[];
  /** The experiment this run is a variant of. */
  experiment_id?: string | null;
  variant_label?: string | null;
  status: EvalRunStatus;
  triggered_by: string;
  started_at?: string;
  completed_at?: string;
  summary?: RunSummary;
  results: EvalCaseResult[];
  created_at: string;
  updated_at: string;
}

// One named score. Stored as an ordered array (named, attributed) by both the
// external-score write-back and external imports; `scorer`/`na` are present on
// imported scores.
export interface EvalScore {
  scorer?: string;
  pass: boolean;
  value: number;
  reason?: string;
  na?: boolean;
}

// Normalized, provider-agnostic transcript for an externally-executed result.
// Rendered by the generic transcript view; native runs link a session instead.
export interface EvalTranscript {
  input?: string[];
  final_response?: string;
  tool_calls?: string[];
  output?: unknown[];
  iterations?: number;
}

// Per-result metadata envelope. External imports stash the transcript and an
// open-vocab metrics bag here (rather than dedicated columns).
export interface EvalResultMetadata {
  transcript?: EvalTranscript;
  metrics?: Record<string, number>;
  [key: string]: unknown;
}

export interface EvalCaseResult {
  id: string;
  eval_case_id: string;
  case_name?: string;
  session_id?: string;
  target?: EvalTarget;
  target_snapshot?: EvalTarget;
  status: "pending" | "running" | "passed" | "failed" | "errored" | "timeout" | "skipped";
  // Array form (named/attributed) is canonical; the legacy keyed-object form is
  // still accepted for older rows.
  scores?: EvalScore[] | Record<string, { pass: boolean; value: number; reason: string }>;
  metadata?: EvalResultMetadata;
  turns?: number;
  latency_ms?: number;
  input_tokens?: number;
  output_tokens?: number;
  error_message?: string;
  artifacts?: Record<string, string>;
  created_at: string;
  updated_at: string;
}

// Sanitized attribution shown on a public share.
export interface PublicAttribution {
  system?: string;
  version?: string;
  url?: string;
}

// Anonymous, sanitized view of one run returned by the public share endpoint.
// Omits org/internal ids, session ids, internal targets, attribution labels.
export interface PublicEvalRun {
  id: string;
  status: EvalRunStatus;
  source?: "internal" | "external";
  attribution?: PublicAttribution;
  summary?: RunSummary;
  created_at: string;
  completed_at?: string;
  results: PublicEvalCaseResult[];
}

export interface PublicEvalCaseResult {
  case_name?: string;
  // Only label-only (external) targets are exposed publicly.
  target?: EvalTarget;
  status: EvalCaseResult["status"];
  scores?: EvalScore[] | Record<string, { pass: boolean; value: number; reason: string }>;
  transcript?: EvalTranscript;
  metrics?: Record<string, number>;
  turns?: number;
  latency_ms?: number;
  input_tokens?: number;
  output_tokens?: number;
  error_message?: string;
}

// From legacy event-types.ts; retained as UI compatibility over generated OpenAPI schemas.
/** Event context for correlation */
export interface EventContext {
  turn_id?: string;
  input_message_id?: string;
  exec_id?: string;
}

/** Standard event schema matching core::Event */
export interface Event {
  id: string;
  /** Event type using dot notation (e.g., "input.message", "tool.completed") */
  type: string;
  /** ISO timestamp */
  ts: string;
  session_id: string;
  context: EventContext;
  /** Event-specific payload. Schema depends on event type. */
  data: EventData;
  metadata?: Record<string, unknown>;
  tags?: string[];
  sequence?: number;
}

/** Data for input.message event */
export interface InputMessageData {
  message: Message;
}

/** Data for output.message.replaced event (guardrail replacement) */
export interface LegacyOutputMessageReplacedData {
  turn_id: string;
  message_id: string;
  guardrail_capability_id: string;
  guardrail_id: string;
  reason_code: string;
  replacement: string;
}

/** Data for output.message.completed event */
export interface OutputMessageCompletedData {
  message: Message;
  metadata?: ModelMetadata;
  usage?: TokenUsage;
  error_code?: string;
  error_fields?: Record<string, unknown>;
  /** Error-disclosure mode applied to error_code/error_fields */
  error_disclosure?: string;
}

/** Data for act.started event */
export interface ActStartedData {
  tool_calls: ToolCallSummary[];
  headline?: string;
}

/** Data for tool.started event */
export interface ToolStartedData {
  tool_call: ToolCall;
  /** Stable fingerprint of tool name + normalized arguments */
  tool_call_fingerprint?: string;
  /** Human-readable display name for UI rendering */
  display_name?: string;
  /** Human-readable narration for timeline rendering */
  narration?: string;
}

/** Data for tool.call_requested event (client-side tool calls awaiting results) */
export interface ToolCallRequestedData {
  tool_calls: Array<{
    id: string;
    name: string;
    arguments: Record<string, unknown>;
  }>;
  tool_summaries?: ToolCallSummary[];
  headline?: string;
  completed_headline?: string;
}

/** Data for tool.completed event */
export interface ToolCompletedData {
  tool_call_id: string;
  tool_name: string;
  /** Stable fingerprint of tool name + normalized arguments */
  tool_call_fingerprint?: string;
  /** Stable fingerprint of tool name + normalized result/error */
  tool_result_fingerprint?: string;
  /** Human-readable display name for UI rendering */
  display_name?: string;
  success: boolean;
  status: "success" | "error" | "timeout" | "cancelled";
  result?: ContentPart[];
  error?: string;
  duration_ms?: number;
  narration?: string;
}

/** LLM generation metadata */
export interface LlmGenerationMetadata {
  model: string;
  provider?: string;
  usage?: TokenUsage;
  duration_ms?: number;
  time_to_first_token_ms?: number;
  success: boolean;
  error?: string;
  retry?: LlmRetryInfo | null;
  compaction?: LlmCompactionInfo;
}

/** Data for context.compacted event (compaction completed) */

/** Data for session.model.changed event (answering model switched between turns) */
export interface SessionModelChangedData {
  /** Absent when the previous turn ran on a default the server could not name. */
  previous_model_id?: string;
  previous_model_name?: string;
  model_id: string;
  model_name: string;
}

/** Per-session compaction metrics */
export interface SessionCompactionMetrics {
  compaction_count: number;
  total_messages_saved: number;
  strategy_counts: Record<string, number>;
  total_duration_ms: number;
}

/** Memory tier classification */
export type MemoryTier = "hot" | "warm" | "cold";

/** Union type for all event data types */
export type EventData =
  | InputMessageData
  | OutputMessageStartedData
  | OutputMessageDeltaData
  | LegacyOutputMessageReplacedData
  | OutputMessageCompletedData
  | TurnStartedData
  | TurnCompletedData
  | TurnFailedData
  | ReasonStartedData
  | ReasonCompletedData
  | ActStartedData
  | ActCompletedData
  | ToolStartedData
  | ToolCallRequestedData
  | ToolProgressData
  | ToolOutputDeltaData
  | ToolCompletedData
  | LlmGenerationData
  | SessionStartedData
  | SessionActivatedData
  | SessionIdledData
  | ReasonThinkingStartedData
  | ReasonThinkingDeltaData
  | ReasonThinkingCompletedData
  | ReasonItemData
  | ContextCompactingData
  | ContextCompactedData
  | SessionModelChangedData
  | ConversationMessageData
  | Record<string, unknown>; // Raw/unknown event data

// ============================================
// Event type guard helpers
// ============================================
// These narrow Event.data to the correct payload type based on Event.type,
// replacing unsafe `as` casts with runtime-checked type predicates.
/** Map from event type string to its data type */
export interface EventTypeMap {
  "input.message": InputMessageData;
  "output.message.started": OutputMessageStartedData;
  "output.message.delta": OutputMessageDeltaData;
  "output.message.replaced": LegacyOutputMessageReplacedData;
  "output.message.completed": OutputMessageCompletedData;
  /** A message the agent sent with `send_message` (explicit communication). */
  "conversation.message": ConversationMessageData;
  "turn.started": TurnStartedData;
  "turn.completed": TurnCompletedData;
  "turn.failed": TurnFailedData;
  "reason.started": ReasonStartedData;
  "reason.completed": ReasonCompletedData;
  "act.started": ActStartedData;
  "act.completed": ActCompletedData;
  "tool.started": ToolStartedData;
  "tool.call_requested": ToolCallRequestedData;
  "tool.progress": ToolProgressData;
  "tool.output.delta": ToolOutputDeltaData;
  "tool.completed": ToolCompletedData;
  "llm.generation": LlmGenerationData;
  "session.started": SessionStartedData;
  "session.activated": SessionActivatedData;
  "session.idled": SessionIdledData;
  "reason.thinking.started": ReasonThinkingStartedData;
  "reason.thinking.delta": ReasonThinkingDeltaData;
  "reason.thinking.completed": ReasonThinkingCompletedData;
  "reason.item": ReasonItemData;
  "context.compacting": ContextCompactingData;
  "context.compacted": ContextCompactedData;
  "context.compaction.skipped": { strategy: string };
  "context.compaction.failed": { strategy: string };
  "session.model.changed": SessionModelChangedData;
}

export type KnownEventType = keyof EventTypeMap;

/** Type predicate: narrows an Event to one with a known type and correctly-typed data. */
export function isEventOfType<T extends KnownEventType>(
  event: Event,
  type: T,
): event is Event & {
  type: T;
  data: EventTypeMap[T];
} {
  return event.type === type;
}

/** Narrow event data after a switch/if on event.type (returns typed data or null). */
export function getEventData<T extends KnownEventType>(
  event: Event,
  type: T,
): EventTypeMap[T] | null {
  return event.type === type ? (event.data as EventTypeMap[T]) : null;
}

/**
 * Type guard: narrows an unknown object value to Record<string, unknown>.
 * Use after checking `typeof value === 'object' && value !== null && !Array.isArray(value)`.
 */
export function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

/**
 * Type guard for ToolCallContent shape (tool-call-card, tool-activity-group).
 * Validates the essential fields at runtime.
 */
export function isToolCallContent(value: unknown): value is {
  id: string;
  name: string;
  display_name?: string;
  arguments: Record<string, unknown>;
} {
  return (
    isRecord(value) &&
    typeof value.id === "string" &&
    typeof value.name === "string" &&
    isRecord(value.arguments)
  );
}

/**
 * Type guard for ToolResultContent shape.
 */
export function isToolResultContent(value: unknown): value is {
  tool_call_id: string;
  result?: unknown;
  error?: string;
} {
  return isRecord(value) && typeof value.tool_call_id === "string";
}

export interface CreateEventRequest {
  event_type: string;
  data: Record<string, unknown>;
}

/** Allowed image content types */
export const ALLOWED_IMAGE_TYPES = ["image/png", "image/jpeg", "image/gif", "image/webp"] as const;

export type AllowedImageType = (typeof ALLOWED_IMAGE_TYPES)[number];

/** Maximum image size in bytes (100 MB) */
export const MAX_IMAGE_SIZE = 100 * 1024 * 1024;

/** File metadata (returned from upload; for model-input files such as PDFs) */
export interface FileInfo {
  id: string;
  filename: string | null;
  content_type: string;
  size_bytes: number;
  metadata: Record<string, unknown>;
  created_at: string;
}

/** Allowed attachment content types: PDFs, and zips the server unpacks */
export const ALLOWED_FILE_TYPES = ["application/pdf", "application/zip"] as const;

export type AllowedFileType = (typeof ALLOWED_FILE_TYPES)[number];

/** Allowed model-input file extensions */
export const ALLOWED_FILE_EXTENSIONS = [".pdf", ".zip"] as const;

/** Maximum model-input file size in bytes (32 MB, matches the server cap) */
export const MAX_FILE_SIZE = 32 * 1024 * 1024;

// From legacy knowledge-index-types.ts; retained as UI compatibility over generated OpenAPI schemas.
// Knowledge Index types
//
// Mirrors crates/server/src/domains/knowledge_indexes/types.rs:
// KnowledgeIndexResponse / KnowledgeIndexDocumentResponse and the request bodies.
export type KnowledgeIndexStatus = "active" | "archived" | "deleted";

export type KnowledgeIndexSourceType = "github" | "git";

export type KnowledgeIndexSyncStatus = "idle" | "pending" | "syncing" | "synced" | "failed";

export interface KnowledgeIndex {
  id: string;
  name: string;
  description?: string | null;
  source_type: KnowledgeIndexSourceType;
  /** Non-secret source coordinates. Never holds credentials. */
  source_config: Record<string, unknown>;
  embedding_model_id: string;
  vector_dim?: number | null;
  document_count: number;
  status: KnowledgeIndexStatus;
  sync_status: KnowledgeIndexSyncStatus;
  last_synced_at?: string | null;
  last_sync_error?: string | null;
  created_at: string;
  updated_at: string;
  archived_at?: string | null;
  deleted_at?: string | null;
}

export interface KnowledgeIndexDocument {
  id: string;
  index_id: string;
  source_uri: string;
  title?: string | null;
  mime_type?: string | null;
  content_hash?: string | null;
  size_bytes?: number | null;
  chunk_count: number;
  last_seen_at?: string | null;
  created_at: string;
  updated_at: string;
}

export interface CreateKnowledgeIndexRequest {
  name: string;
  description?: string;
  /** Defaults to "github" on the server. */
  source_type?: KnowledgeIndexSourceType;
  source_config?: Record<string, unknown>;
  /** Required. Must resolve to a model whose driver declares Embeddings. */
  embedding_model_id: string;
}

export interface UpdateKnowledgeIndexRequest {
  name?: string;
  /** Set to null to clear the description. */
  description?: string | null;
  source_config?: Record<string, unknown>;
  /** Required on the server; cannot be cleared. */
  embedding_model_id?: string;
}

export interface ListKnowledgeIndexesParams {
  includeArchived?: boolean;
  search?: string;
}

// From legacy memory-types.ts; retained as UI compatibility over generated OpenAPI schemas.
// Memory types
export type MemoryStatus = "active" | "archived" | "deleted";

export type MemorySourceType = "manual" | "github" | "git";

export type MemorySyncStatus = "idle" | "pending" | "syncing" | "synced" | "failed";

export type CreateMemorySource =
  | {
      type: "github";
      repository: string;
      branch?: string;
      root_folder?: string;
      sync_interval_secs?: number;
    }
  | {
      type: "git";
      url: string;
      branch?: string;
      root_folder?: string;
      sync_interval_secs?: number;
    };

export interface ListMemoriesParams {
  includeArchived?: boolean;
  search?: string;
}

/**
 * Display message role (UI layer)
 *
 * Extended role type for rendering messages in the UI.
 * Includes "tool_result" for displaying tool execution results from events.
 */
export type DisplayMessageRole = MessageRole | "tool_result";

// ContentPart discriminated union - message content parts
export type ContentPart =
  | {
      type: "text";
      text: string;
      /** Claim-level citations attached to spans of `text` (see knowledge/runtime-resources/citations.md). */
      annotations?: import("./schema-types").TextAnnotation[];
    }
  | {
      type: "image";
      url?: string;
      base64?: string;
      media_type?: string;
    }
  | {
      type: "image_file";
      image_id: string;
      filename?: string;
    }
  | {
      type: "file";
      file_id: string;
      filename?: string;
    }
  | {
      type: "resource";
      uri?: string;
      mimeType?: string;
      mime_type?: string;
      text?: string;
      resource?: {
        uri?: string;
        mimeType?: string;
        mime_type?: string;
        text?: string;
      };
    }
  | {
      type: "tool_call";
      id: string;
      name: string;
      arguments: Record<string, unknown>;
    }
  | {
      type: "tool_result";
      tool_call_id: string;
      result?: unknown;
      error?: string;
    };

// Helper type guards for ContentPart
export function isTextPart(part: ContentPart): part is {
  type: "text";
  text: string;
  annotations?: import("./schema-types").TextAnnotation[];
} {
  return part.type === "text";
}

export function isToolCallPart(part: ContentPart): part is {
  type: "tool_call";
  id: string;
  name: string;
  arguments: Record<string, unknown>;
} {
  return part.type === "tool_call";
}

export function isToolResultPart(part: ContentPart): part is {
  type: "tool_result";
  tool_call_id: string;
  result?: unknown;
  error?: string;
} {
  return part.type === "tool_result";
}

export function isImageFilePart(part: ContentPart): part is {
  type: "image_file";
  image_id: string;
  filename?: string;
} {
  return part.type === "image_file";
}

export function isFilePart(part: ContentPart): part is {
  type: "file";
  file_id: string;
  filename?: string;
} {
  return part.type === "file";
}

export function isResourcePart(part: ContentPart): part is Extract<
  ContentPart,
  {
    type: "resource";
  }
> {
  return part.type === "resource";
}

// Reasoning configuration for model controls
export interface ReasoningConfig {
  effort?: string;
}

// Runtime controls for message processing
// Model resolution priority: controls.model_id > session.model_id > agent.default_model_id > system default
export interface Controls {
  /** UUID of the model to use for this message (overrides session/agent settings) */
  model_id?: string;
  reasoning?: ReasoningConfig;
  max_tokens?: number;
  temperature?: number;
  /**
   * Generic client hints -- arbitrary key-value pairs declared by the client.
   * Session-level defaults are set at session creation; per-message values
   * override session hints key-by-key (shallow merge).
   *
   * Examples: `{ setup_connection: true, rich_media: true }`
   */
  hints?: Record<string, unknown>;
  /** Locale override for this message turn (BCP 47, e.g. `uk-UA`) */
  locale?: string;
}

/**
 * Message for UI display
 *
 * Uses DisplayMessageRole since messages can be derived from events
 * including tool.completed events which become "tool_result" messages.
 */
export interface Message {
  id: string;
  session_id: string;
  sequence: number;
  role: DisplayMessageRole;
  content: ContentPart[];
  metadata?: Record<string, unknown>;
  tool_call_id: string | null;
  /** Extended thinking content (Anthropic Claude with reasoning) */
  thinking?: string;
  /** Cryptographic signature for thinking (required for multi-turn) */
  thinking_signature?: string;
  created_at: string;
  /** Execution phase: "in_progress" (intermediate, has tool calls) or "completed" (final answer) */
  phase?: string;
}

// Message input for creating a message
export interface MessageInput {
  role: MessageRole;
  content: ContentPart[];
  metadata?: Record<string, unknown>;
  tool_call_id?: string;
}

// Request to create a message (new contract)
export interface CreateMessageRequest {
  message: MessageInput;
  controls?: Controls;
  metadata?: Record<string, unknown>;
  tags?: string[];
  // Optional active agent participant to address for this turn. When omitted,
  // the session host remains the responder (default 1:1 behavior).
  addressed_participant_id?: string | null;
}

// Helper function to create a simple text message request
export function createTextMessageRequest(text: string, controls?: Controls): CreateMessageRequest {
  return {
    message: {
      role: "user",
      content: [{ type: "text", text }],
    },
    controls,
  };
}

// Helper function to extract text from content parts
export function getTextFromContent(content: ContentPart[]): string {
  return content
    .filter(isTextPart)
    .map((part) => part.text)
    .join("\n");
}

// Helper function to get tool calls from content parts
export function getToolCallsFromContent(content: ContentPart[]): Array<{
  id: string;
  name: string;
  arguments: Record<string, unknown>;
}> {
  return content.filter(isToolCallPart).map((part) => ({
    id: part.id,
    name: part.name,
    arguments: part.arguments,
  }));
}

// From legacy payment-types.ts; retained as UI compatibility over generated OpenAPI schemas.
export type PaymentRail = "mpp_tempo" | "x402_base";

export type PaymentOwnerType = "user" | "virtual_user" | "organization";

export type PaymentStatus = "active" | "disabled" | "pending" | "succeeded" | "failed" | "released";

export interface PaymentAccount {
  id: string;
  organization_id: string;
  owner_type: PaymentOwnerType;
  owner_id: string;
  rail: PaymentRail;
  label: string;
  public_address?: string | null;
  status: PaymentStatus;
  metadata: Record<string, unknown>;
  created_at: string;
  updated_at: string;
}

export interface CreatePaymentAccountRequest {
  owner_type: PaymentOwnerType;
  owner_id: string;
  rail: PaymentRail;
  label: string;
  public_address?: string | null;
  private_key?: string;
  metadata?: Record<string, unknown>;
}

export interface UpdatePaymentAccountRequest {
  label?: string;
  public_address?: string | null;
  private_key?: string;
  status?: "active" | "disabled";
  metadata?: Record<string, unknown>;
}

export interface PaymentPolicy {
  id: string;
  organization_id: string;
  payment_account_id: string;
  subject_type: "user" | "virtual_user" | "agent" | "app" | "session" | "org";
  subject_id: string;
  allowed_capabilities: string[];
  allowed_hosts: string[];
  rail_preference: PaymentRail[];
  max_amount_usd_per_request?: number | null;
  max_amount_usd_per_turn?: number | null;
  max_amount_usd_per_day?: number | null;
  require_approval_above_usd?: number | null;
  status: PaymentStatus;
  metadata: Record<string, unknown>;
  created_at: string;
  updated_at: string;
}

export interface CreatePaymentPolicyRequest {
  payment_account_id: string;
  subject_type: PaymentPolicy["subject_type"];
  subject_id: string;
  allowed_capabilities: string[];
  allowed_hosts: string[];
  rail_preference: PaymentRail[];
  max_amount_usd_per_request?: number | null;
  max_amount_usd_per_turn?: number | null;
  max_amount_usd_per_day?: number | null;
  require_approval_above_usd?: number | null;
  metadata?: Record<string, unknown>;
}

export interface UpdatePaymentPolicyRequest {
  allowed_capabilities?: string[];
  allowed_hosts?: string[];
  rail_preference?: PaymentRail[];
  max_amount_usd_per_request?: number | null;
  max_amount_usd_per_turn?: number | null;
  max_amount_usd_per_day?: number | null;
  require_approval_above_usd?: number | null;
  status?: "active" | "disabled";
  metadata?: Record<string, unknown>;
}

export interface PaymentAttempt {
  id: string;
  organization_id: string;
  payment_account_id?: string | null;
  session_id?: string | null;
  capability: string;
  operation: string;
  rail?: PaymentRail | null;
  amount_usd: number;
  currency: string;
  target_url: string;
  request_hash?: string | null;
  status: PaymentStatus;
  error_message?: string | null;
  receipt: Record<string, unknown>;
  created_at: string;
  updated_at: string;
}

// From legacy plugin-types.ts; retained as UI compatibility over generated OpenAPI schemas.
// Plugin Marketplace and Installed Plugin types
// See knowledge/integrations/plugins.md for the data model and API sketch.
// ============================================
// Marketplace types
// ============================================
/** Status of a registered marketplace */
export type MarketplaceStatus = "active" | "disabled";

/** Where a marketplace's catalog is fetched from. `local_path` is dev-only. */
export type MarketplaceSourceType = "github" | "url" | "local_path";

/** Source configuration; the populated field follows `source_type` */
export interface MarketplaceSource {
  /** GitHub repo `owner/repo` (source_type "github") */
  repo?: string;
  /** Direct HTTPS URL to a marketplace.json (source_type "url") */
  url?: string;
  /** Local filesystem path (source_type "local_path", dev-only) */
  path?: string;
}

/** A registered plugin marketplace (org-scoped catalog) */
export interface Marketplace {
  id: string;
  name: string;
  source_type: MarketplaceSourceType;
  source: MarketplaceSource;
  status: MarketplaceStatus;
  /** ISO timestamp of the last successful sync */
  last_synced_at: string | null;
  /** Resolved commit SHA if source is a git repo */
  last_synced_sha: string | null;
  created_at: string;
  updated_at: string;
}

/** Request to register a new marketplace */
export interface CreateMarketplaceRequest {
  name: string;
  source_type: MarketplaceSourceType;
  /** `owner/repo` for github, HTTPS URL for url, filesystem path for local_path */
  source: string;
}

/** Request to update a marketplace */
export interface UpdateMarketplaceRequest {
  name?: string;
  status?: MarketplaceStatus;
}

// ============================================
// Marketplace catalog entry types
// ============================================
/** A plugin entry as it appears in a marketplace's synced catalog */
export interface MarketplaceCatalogEntry {
  /** Plugin name (kebab-case) */
  name: string;
  /** Human-readable display name */
  display_name: string | null;
  description: string | null;
  version: string | null;
  author: string | null;
  category: string | null;
  /** Whether this plugin is already installed in the current org */
  installed: boolean;
}

// ============================================
// Installed plugin types
// ============================================
/** Status of an installed plugin */
export type InstalledPluginStatus = "active" | "disabled";

/** Install warning about unsupported plugin components (e.g. hooks, lspServers) */
export type InstalledPluginWarning = string;

/** An installed plugin (compiled into the capability registry) */
export interface InstalledPlugin {
  id: string;
  /** Kebab-case plugin name used for display and discovery */
  name: string;
  display_name: string | null;
  description: string | null;
  version: string | null;
  /** Pinned commit SHA at install time */
  pinned_sha: string | null;
  /** Name of the marketplace this was installed from */
  marketplace: string | null;
  /** Stable capability reference: `plugin:{install_id}` */
  capability_ref: string;
  status: InstalledPluginStatus;
  /** Install-time warnings for unsupported plugin components */
  warnings: InstalledPluginWarning[];
  /** Authenticated MCP servers that need an explicit acting identity before activation */
  identity_required: string[];
  /** True when the marketplace catalog has a newer version or SHA */
  update_available: boolean;
  created_at: string;
  updated_at: string;
}

// From legacy provider-types.ts; retained as UI compatibility over generated OpenAPI schemas.
// LLM Provider and Model types
// ============================================
// LLM Provider types
// ============================================
export type * from "./provider-config-types";

export type { Session, SessionStatus } from "./session-types";

/** Session counts grouped by status */
export interface SessionStats {
  total: number;
  active: number;
  idle: number;
  started: number;
  waiting_for_tool_results: number;
}

export interface CreateSessionRequest {
  /** How the session was started. Clients may declare `chat`, `playground`, or `api`
   *  (the default); every other source is
   *  server-owned. */
  source?: SessionSource;
  /** Harness ID for this session. If omitted, the harness is derived from the agent (when one is supplied), else the org default harness. */
  harness_id?: string;
  /** Harness name, resolved within the org. Mutually exclusive with `harness_id`. */
  harness_name?: string;
  /** Agent ID to work in this session (optional). Mutually exclusive with `agent_name`. */
  agent_id?: string;
  /** Agent name to work in this session (optional). Mutually exclusive with `agent_id`. */
  agent_name?: string;
  virtual_user_id?: string;
  playground_user_id?: string;
  title?: string;
  locale?: string;
  tags?: string[];
  model_id?: string;
  /** Session-level system prompt override (prepended to agent prompt) */
  system_prompt?: string | null;
  /** Session-level initial files (additive to agent initial_files) */
  initial_files?: InitialFile[];
  /**
   * Session-level client hints -- arbitrary key-value pairs that tell the
   * server what the client can handle. Per-message `controls.hints` override
   * these key-by-key (shallow merge).
   */
  hints?: Record<string, unknown>;
  /** Network access list for URL filtering */
  network_access?: NetworkAccessList;
}

export interface SessionSchedule {
  id: string;
  session_id: string;
  owner_principal_id: string;
  resolved_owner_user_id?: string | null;
  owner?: PrincipalSummary | null;
  effective_owner?: PrincipalSummary | null;
  description: string;
  cron_expression?: string;
  scheduled_at?: string;
  timezone: string;
  enabled: boolean;
  schedule_type: ScheduleType;
  next_trigger_at?: string;
  last_triggered_at?: string;
  trigger_count: number;
  created_at: string;
  updated_at: string;
  /** Set when the schedule was deleted. The row stays on the session recording. */
  deleted_at?: string | null;
}

export interface UpdateSessionScheduleRequest {
  enabled?: boolean;
}

/** A resource registered in the session resource registry. */
export interface SessionResourceEntry {
  /** Caller-provided stable ID (unique per session). */
  resource_id: string;
  session_id: string;
  /** Resource kind: "sandbox", "subagent", "browser_session", etc. */
  kind: string;
  /** Human-readable label. */
  display_name: string;
  status: SessionResourceStatus;
  /** Kind-specific non-secret metadata. */
  metadata: Record<string, unknown>;
  created_at: string;
  updated_at: string;
}

/** True when the task state is terminal (succeeded, failed, canceled). */
export function isTerminalTaskState(state: SessionTaskState): boolean {
  return state === "succeeded" || state === "failed" || state === "canceled";
}

/** Progress shape shared with background tool execution; `steps` is a thread's checklist. */
export type TaskProgress = import("./schema-types").BackgroundProgress;

/** A unit of background work owned by a session. */
export interface SessionTask {
  /** `task_*` public ID. */
  id: string;
  session_id: string;
  /**
   * Root of the owning session's delegation tree (EVE-680). Surfaced on API
   * reads so cross-session tooling can group a whole tree's tasks by one id.
   * `null`/absent for a top-level session that is its own root.
   */
  root_session_id?: string | null;
  /** Task kind: "subagent", "external_agent", "background_tool", "monitor", etc. */
  kind: string;
  /** Human-readable label. */
  display_name: string;
  /** Kind-specific input (instructions, tool args, external agent id). */
  spec: unknown;
  state: SessionTaskState;
  /** Short live status line ("polling remote task", "iteration 4/10"). */
  state_detail?: string;
  progress?: TaskProgress;
  /** Pending ask while `awaiting_input`; cleared when answered. */
  input_request?: TaskInputRequest;
  /** Cooperative cancel intent. A flag, not a state. */
  cancel_requested_at?: string;
  /** Human-readable outcome. */
  summary?: string;
  /** Machine result in the session VFS: `/.tasks/{task_id}/result.json`. */
  result_path?: string;
  artifacts?: TaskArtifact[];
  error?: TaskError;
  /** Execution attempt, starting at 1. Incremented on re-attach. */
  attempt: number;
  worker_id?: string;
  heartbeat_at?: string;
  links?: TaskLinks;
  wake_policy: TaskWakePolicy;
  created_at: string;
  started_at?: string;
  finished_at?: string;
  updated_at: string;
}

/** Task snapshot plus its recent message thread. */
export interface SessionTaskDetail {
  task: SessionTask;
  messages: TaskMessage[];
}

/** Request to post an inbound message (steering or input answer) to a task. */
export interface PostTaskMessageRequest {
  content: TaskMessagePart[];
  in_reply_to?: string;
}

// ============================================
// Session File types (Virtual Filesystem)
// ============================================
/** File metadata without content */
export interface FileInfo {
  id: string;
  session_id: string;
  path: string;
  name: string;
  is_directory: boolean;
  is_readonly: boolean;
  size_bytes: number;
  created_at: string;
  updated_at: string;
}

/** Request to create a file or directory */
export interface CreateFileRequest {
  path: string;
  content?: string;
  encoding?: string;
  is_readonly?: boolean;
  /** Set to true to create a directory instead of a file */
  is_directory?: boolean;
}

/** Map keyed by SkillId (e.g. `skill_<32hex>`); skills with zero usage are absent. */
export type SkillUsageMap = Record<string, SkillUsage>;
