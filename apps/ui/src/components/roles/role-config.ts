// The `roles` capability's agent config, as the console reads and writes it.
// Shape: docs/capabilities/roles.md ("Agent config").
import type { Agent, AgentCapabilityConfig } from "@/lib/api/types";

export const ROLES_CAPABILITY_ID = "roles";

export type OnMiss = "hold" | "deny";

export type Restriction = { tools: string[]; roles: string[]; on_miss?: OnMiss };

export type RolesConfig = {
  role_set: string;
  restrict?: Restriction[];
  manage_tools?: boolean;
  approval_timeout_seconds?: number;
} & Record<string, unknown>;

export function rolesCapability(agent: Agent): AgentCapabilityConfig | undefined {
  return agent.capabilities.find((c) => c.ref === ROLES_CAPABILITY_ID);
}

export function rolesConfig(agent: Agent): RolesConfig | null {
  const cap = rolesCapability(agent);
  if (!cap) return null;
  const config = (cap.config ?? {}) as Partial<RolesConfig>;
  return {
    ...config,
    role_set: typeof config.role_set === "string" ? config.role_set : "",
    restrict: Array.isArray(config.restrict) ? config.restrict : [],
  } as RolesConfig;
}

/** The agent's capabilities with roles set to `config`, or without roles when null. */
export function withRolesConfig(agent: Agent, config: RolesConfig | null): AgentCapabilityConfig[] {
  const others = agent.capabilities.filter((c) => c.ref !== ROLES_CAPABILITY_ID);
  if (!config) return others;
  const existing = rolesCapability(agent);
  return [...others, { ...(existing ?? {}), ref: ROLES_CAPABILITY_ID, config }];
}

/** Agents whose roles capability names this set (set names match in any case). */
export function agentsUsingRoleSet(agents: Agent[], setName: string): Agent[] {
  const name = setName.toLowerCase();
  return agents.filter((agent) => rolesConfig(agent)?.role_set.toLowerCase() === name);
}
