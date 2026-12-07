import type { EntityLocalizations } from "../entity-localization";
import type {
  AgentCapabilityConfig,
  InitialFile,
  TokenUsage,
  ToolDefinition,
} from "./legacy-api-types";
import type { NetworkAccessList } from "./schema-types";
import type { Communication, OpenApiAgentChannelSummary } from "./schema-types";

export type AgentStatus = "active" | "archived" | "deleted";

export interface AgentHarnessSummary {
  localizations?: EntityLocalizations;
  id: string | null;
  name: string | null;
  display_name: string | null;
  source: "explicit" | "organization_default";
  status: "active" | "archived" | "deleted" | "unresolved";
}

export type AgentChannelSummary = OpenApiAgentChannelSummary;

/**
 * A conversation starter shown on a fresh Platform Chat thread. Selecting one
 * inserts its text into the composer. `icon` reuses the harness icon name set
 * (`HarnessIcon`); unknown names fall back to the default glyph.
 */
export interface ConversationStarter {
  /** Optional icon name from the harness icon set (e.g. "zap"). */
  icon?: string | null;
  /** Prompt text inserted into the composer when selected. */
  text: string;
}

/**
 * An agent's avatar, pre-rendered as square and circular PNG presets. URLs are
 * relative to the API base, public and immutable (a new upload gets a new id).
 */
export interface AgentAvatar {
  id: string;
  /** Square avatar, 256 px. */
  url: string;
  /** Circular avatar (transparent corners), 256 px. */
  circle_url: string;
  /** Edge lengths, in pixels, available for both shapes. */
  sizes: number[];
}

export interface Agent {
  localizations?: EntityLocalizations;
  service_virtual_user_id?: string | null;
  id: string;
  /** Addressable name (slug): lowercase alphanumeric and hyphens (e.g. "customer-support") */
  name: string;
  /** Human-readable display name shown in UI. Falls back to name when absent. */
  display_name: string | null;
  description: string | null;
  /**
   * Optional Markdown intro rendered as an intro box at the top of a fresh
   * Platform Chat thread. Images are allowed. Wins over the harness intro.
   * Hidden once the user inputs.
   */
  intro_markdown?: string | null;
  /**
   * Optional one-line description in simplified Markdown, shown below the chat
   * title once the intro is hidden. Wins over the harness value.
   */
  short_description?: string | null;
  /**
   * Conversation starters for a fresh Platform Chat thread. Win over the
   * harness starters when non-empty.
   */
  starters?: ConversationStarter[];
  /** Avatar shown in the UI, the A2A Agent Card and the agent's Slack app. */
  avatar?: AgentAvatar | null;
  system_prompt: string;
  /** Base execution harness this agent runs on. Required; defaults to the organization default (Conversation for new organizations). */
  harness_id: string;
  default_model_id: string | null;
  /** Organization model the agent follows instead of `default_model_id`. */
  model_role?: "research" | null;
  /** Model preset the agent takes its job models from; unset = organization defaults. */
  model_preset?: string | null;
  forked_from_agent_id?: string | null;
  root_agent_id?: string | null;
  /** Agent this one was created as part of ("Created here" on its Agents tab). */
  owner_agent_id?: string | null;
  tags: string[];
  /**
   * Built-in agents (Platform Chat) are managed by the platform and read-only:
   * the API rejects edits, archive and delete. Copy one for an editable version.
   */
  is_built_in?: boolean;
  /** Capabilities with per-agent configuration */
  capabilities: AgentCapabilityConfig[];
  /**
   * How the agent talks to people. `direct` (default): its replies are what it
   * writes. `explicit`: what it writes is private working notes, and people see
   * only the messages it sends with `send_message`.
   */
  communication?: Communication;
  /** Ceiling on output tokens per model response; absent means the provider default. */
  max_output_tokens?: number;
  /** Initial files. Optional: older records and serializers that strip empty arrays may omit this field. */
  initial_files?: InitialFile[];
  /** Tool definitions (including client-side tools), defaults to [] */
  tools?: ToolDefinition[];
  /** Network access list for URL filtering */
  network_access?: NetworkAccessList | null;
  status: AgentStatus;
  /**
   * The agent-level incident switch (EVE-1007). When true every channel of
   * this agent refuses traffic, whatever its own publish state, and resuming
   * restores each one to where it was.
   */
  exposures_suspended?: boolean;
  created_at: string;
  updated_at: string;
  archived_at: string | null;
  deleted_at: string | null;
  /** Cumulative token usage across all sessions for this agent */
  usage?: TokenUsage;
  /** Number of sessions using this agent. Present on list/detail API responses. */
  session_count?: number;
  /** Number of non-deleted apps using this agent. Present on list/detail API responses. */
  /** Harness a newly created session for this agent will resolve to. */
  effective_harness?: AgentHarnessSummary;
  /** Non-secret inbound channel summaries; schedules are separate triggers. */
  channels?: AgentChannelSummary[];
}
