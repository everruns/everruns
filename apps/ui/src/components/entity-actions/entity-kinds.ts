// Entity kinds the actions menu and record sheets know, and how prose names them.

/**
 * Entity kinds as the history API names them (`agent`, `harness`, ...). Only
 * kinds with their own detail page and manager notes; knowledge entries and
 * eval cases keep notes on their parent.
 */
export type EntityKind =
  | "agent"
  | "harness"
  | "skill"
  | "capability"
  | "memory"
  | "provider"
  | "model"
  | "mcp_server"
  | "plugin"
  | "actor"
  | "observer"
  | "eval"
  | "schedule";

const KIND_LABELS: Record<EntityKind, string> = {
  agent: "agent",
  harness: "harness",
  skill: "skill",
  capability: "capability",
  memory: "memory",
  provider: "provider",
  model: "model",
  mcp_server: "MCP server",
  plugin: "plugin",
  actor: "actor",
  observer: "observer",
  eval: "eval",
  schedule: "schedule",
};

export function entityKindLabel(kind: EntityKind): string {
  return KIND_LABELS[kind];
}
