// Role sets: who may give an agent work, approve held calls and assign
// roles (knowledge/runtime-resources/roles.md). Org admins edit sets; anyone
// who can see actors can read them.
import { api } from "./client";
import type { components } from "./generated/openapi";

export type RoleSet = components["schemas"]["RoleSet"];
export type RoleDefinition = components["schemas"]["RoleDefinition"];
export type RoleRule = components["schemas"]["RoleRule"];
export type HeldRole = components["schemas"]["HeldRole"];
export type RoleHolders = components["schemas"]["RoleHoldersView"];
export type RoleHolder = components["schemas"]["RoleHolderView"];

export type RoleSetInput = {
  name: string;
  description?: string | null;
  everyone_steers: boolean;
  roles: RoleDefinition[];
};

const base = "/v1/platform/role-sets";

export async function listRoleSets(): Promise<RoleSet[]> {
  return (await api.get<RoleSet[]>(base)).data;
}

export async function getRoleSet(id: string): Promise<RoleSet> {
  return (await api.get<RoleSet>(`${base}/${id}`)).data;
}

export async function listRoleHolders(id: string): Promise<RoleHolders[]> {
  return (await api.get<RoleHolders[]>(`${base}/${id}/holders`)).data;
}

export async function createRoleSet(input: RoleSetInput): Promise<RoleSet> {
  return (await api.post<RoleSet>(base, input)).data;
}

export async function updateRoleSet(id: string, input: RoleSetInput): Promise<RoleSet> {
  return (await api.put<RoleSet>(`${base}/${id}`, input)).data;
}

export async function archiveRoleSet(id: string): Promise<void> {
  await api.delete(`${base}/${id}`);
}

export async function assignRole(id: string, role: string, holder: string): Promise<void> {
  await api.post(`${base}/${id}/assignments`, { role, holder });
}

export async function removeRole(id: string, role: string, holder: string): Promise<void> {
  await api.post(`${base}/${id}/assignments/remove`, { role, holder });
}

export async function listHeldRoles(holder: string): Promise<HeldRole[]> {
  return (await api.get<HeldRole[]>(`/v1/platform/role-holders/${holder}/roles`)).data;
}

/** A role set as the console edits it: the stored set without its server fields. */
export function roleSetInput(set: RoleSet): RoleSetInput {
  return {
    name: set.name,
    description: set.description ?? null,
    everyone_steers: set.everyone_steers,
    roles: set.roles.map((role) => ({
      name: role.name,
      description: role.description ?? null,
      can_steer: role.can_steer ?? true,
      can_assign: role.can_assign ?? [],
      rules: role.rules ?? [],
    })),
  };
}

/** How a rule reads to people: `GitHub owner everruns`, `Slack workspace T024BE7LD`. */
export function describeRule(rule: RoleRule): string {
  const kind: Record<string, string> = {
    github: "GitHub owner",
    slack: "Slack workspace",
    everruns: "Console members of",
  };
  return `${kind[rule.provider] ?? rule.provider} ${rule.realm}`;
}
