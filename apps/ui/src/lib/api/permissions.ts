// Permissions: what an agent may do, what it asks a person for, and what
// people allowed (knowledge/execution/permissions.md).
import { api } from "./client";
import type { components } from "./generated/openapi";

type Schemas = components["schemas"];

export type PermissionScope = Schemas["PermissionScope"];
export type PermissionTarget = Schemas["PermissionTarget"];
export type PermissionDetail = Schemas["PermissionDetail"];
export type PermissionOption = Schemas["PermissionOption"];
export type PermissionRequest = Schemas["PermissionRequest"];
export type ToolPermission = Schemas["ToolPermission"];
export type PermissionGrant = Schemas["AgentPermissionGrant"];
export type PermissionMode = Schemas["PermissionMode"];

export const PERMISSION_SCOPES: readonly PermissionScope[] = ["once", "chat", "always"];

/** Short names of the scopes, as tables and pickers show them. */
export const SCOPE_LABELS: Record<PermissionScope, string> = {
  once: "Once",
  chat: "This chat",
  always: "Always",
};

const base = "/v1/platform/permission-grants";

export type GrantFilter = { agentId?: string; mine?: boolean };

export async function listPermissionGrants(filter: GrantFilter): Promise<PermissionGrant[]> {
  const query = new URLSearchParams();
  if (filter.agentId) query.set("agent_id", filter.agentId);
  if (filter.mine) query.set("mine", "true");
  return (await api.get<PermissionGrant[]>(`${base}?${query}`)).data;
}

export async function revokePermissionGrant(id: string): Promise<void> {
  await api.delete(`${base}/${encodeURIComponent(id)}`);
}
