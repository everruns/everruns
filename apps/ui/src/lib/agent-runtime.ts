// System ("runtime") capabilities on an agent.
//
// Decision (2026-12-18 harness redesign): loop behaviour such as compaction,
// tool search and tool-call repair comes from the harness and is hidden from
// the capability picker. An agent changes it in Advanced · Runtime by writing
// its own ref over the harness's: a config to reconfigure, or the marker
// `{"enabled": false}` to switch it off (the server drops switched-off refs
// before a turn; locked ones refuse the marker).

import type { AgentCapabilityConfig, Capability } from "@/lib/api/types";

export const TURNED_OFF = { enabled: false } as const;

export function isSystemCapability(capability: Pick<Capability, "tier"> | undefined): boolean {
  return capability?.tier === "system";
}

export function isTurnedOff(config: unknown): boolean {
  return (
    typeof config === "object" &&
    config !== null &&
    (config as Record<string, unknown>).enabled === false
  );
}

/** Groups for the Runtime section, in display order. Unlisted ids go last. */
export const RUNTIME_GROUPS: { label: string; ids: string[] }[] = [
  {
    label: "Context",
    ids: [
      "compaction",
      "prompt_caching",
      "tool_output_persistence",
      "tool_output_distillation",
      "output_truncation",
      "infinity_context",
    ],
  },
  {
    label: "Tool handling",
    ids: [
      "tool_call_repair",
      "error_disclosure",
      "loop_detection",
      "progress_guard",
      "parallel_tool_calls",
      "auto_tool_search",
      "tool_search",
      "native_async_tools",
    ],
  },
  {
    label: "Model specific",
    ids: [
      "claude_message_threads",
      "claude_tool_search",
      "openai_tool_search",
      "gemini_stateless",
      "openai_server_tools",
      "openrouter_server_tools",
    ],
  },
  {
    label: "Budgets and limits",
    ids: ["budgeting", "self_budget", "usage_limit_auto_continue"],
  },
  {
    label: "Session context",
    ids: [
      "message_metadata",
      "current_time",
      "channel_context",
      "human_intent",
      "automatic_session_titles",
      "session",
      "resource_discovery",
    ],
  },
  {
    label: "Loaders and commands",
    ids: ["agent_instructions", "skills", "plugins", "system_commands", "btw"],
  },
];

export interface RuntimeState {
  /** Runs for this agent. */
  on: boolean;
  /** The agent has its own ref (a config or a switch) over the harness. */
  changed: boolean;
  /** Supplied by the agent's harness. */
  inHarness: boolean;
  /** The config that applies: the agent's own, else the harness's. */
  config: Record<string, unknown>;
}

function asRecord(config: unknown): Record<string, unknown> {
  return typeof config === "object" && config !== null && !Array.isArray(config)
    ? (config as Record<string, unknown>)
    : {};
}

export function runtimeState(
  id: string,
  agent: AgentCapabilityConfig[],
  harness: AgentCapabilityConfig[],
): RuntimeState {
  const own = agent.find((entry) => entry.ref === id);
  const inherited = harness.find((entry) => entry.ref === id);
  const inHarness = Boolean(inherited) && !isTurnedOff(inherited?.config);
  if (own) {
    const off = isTurnedOff(own.config);
    return {
      on: !off,
      changed: true,
      inHarness,
      config: off ? asRecord(inherited?.config) : asRecord(own.config),
    };
  }
  return {
    on: inHarness,
    changed: false,
    inHarness,
    config: asRecord(inherited?.config),
  };
}

/** Switch a system capability on or off for this agent. */
export function setRuntimeEnabled(
  agent: AgentCapabilityConfig[],
  id: string,
  enabled: boolean,
  inHarness: boolean,
): AgentCapabilityConfig[] {
  const rest = agent.filter((entry) => entry.ref !== id);
  if (enabled) {
    // Back to the harness's own ref, or added with defaults when it has none.
    return inHarness ? rest : [...rest, { ref: id, config: {} }];
  }
  return inHarness ? [...rest, { ref: id, config: { ...TURNED_OFF } }] : rest;
}

/** Give a system capability this agent's own config. */
export function setRuntimeConfig(
  agent: AgentCapabilityConfig[],
  id: string,
  config: Record<string, unknown>,
): AgentCapabilityConfig[] {
  const index = agent.findIndex((entry) => entry.ref === id);
  if (index === -1) return [...agent, { ref: id, config }];
  return agent.map((entry, position) => (position === index ? { ...entry, config } : entry));
}

/** Drop every runtime change, so the harness decides again. */
export function resetRuntime(
  agent: AgentCapabilityConfig[],
  systemIds: Set<string>,
): AgentCapabilityConfig[] {
  return agent.filter((entry) => !systemIds.has(entry.ref));
}
