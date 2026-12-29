// The `permissions` capability's agent config, and the permissions an agent's
// tools declare (knowledge/execution/permissions.md).
import type { Agent, AgentCapabilityConfig, ToolDefinition } from "@/lib/api/types";
import type { PermissionMode, PermissionScope, ToolPermission } from "@/lib/api/permissions";

export const PERMISSIONS_CAPABILITY_ID = "permissions";

export type Setting = { mode: PermissionMode; up_to?: PermissionScope };
export type Settings = Record<string, Setting>;

const MODES: readonly string[] = ["allow", "auto", "ask", "never"];

export function readSettings(agent: Agent): Settings {
  const config = agent.capabilities.find((c) => c.ref === PERMISSIONS_CAPABILITY_ID)?.config;
  const raw = config?.permissions;
  if (!raw || typeof raw !== "object") return {};
  const settings: Settings = {};
  for (const [name, value] of Object.entries(raw as Record<string, unknown>)) {
    const setting = (typeof value === "string" ? { mode: value } : value) as Setting | null;
    if (setting && MODES.includes(setting.mode)) settings[name] = setting;
  }
  return settings;
}

/** The agent's capabilities with these settings; other settings are kept. */
export function withSettings(agent: Agent, settings: Settings): AgentCapabilityConfig[] {
  const existing = agent.capabilities.find((c) => c.ref === PERMISSIONS_CAPABILITY_ID);
  const others = agent.capabilities.filter((c) => c !== existing);
  const { permissions: _old, ...rest } = (existing?.config ?? {}) as Record<string, unknown>;
  const permissions = Object.fromEntries(
    Object.entries(settings).map(([name, setting]) => [
      name,
      setting.up_to ? setting : setting.mode,
    ]),
  );
  const config = Object.keys(permissions).length > 0 ? { ...rest, permissions } : rest;
  if (Object.keys(config).length === 0) return others;
  return [...others, { ...(existing ?? {}), ref: PERMISSIONS_CAPABILITY_ID, config }];
}

export type PermissionRow = {
  name: string;
  /** Absent for a name only the settings know. */
  title?: string;
  /** What applies without a setting. */
  fallback?: PermissionMode;
  longest?: PermissionScope;
  /** The group it is listed under. */
  group?: string;
  /** Set on a group: how many of its actions this agent has. */
  members?: number;
};

function declared(permission: ToolPermission): ToolPermission[] {
  return [
    permission,
    ...(permission.cases ?? []).flatMap((entry) => declared(entry.permission as ToolPermission)),
  ];
}

/** One row per permission: groups first with their actions, then the rest. */
export function permissionRows(tools: ToolDefinition[], settings: Settings): PermissionRow[] {
  const all = new Map<string, ToolPermission>();
  for (const tool of tools) {
    const permission = (tool.hints as { permission?: ToolPermission } | undefined)?.permission;
    if (!permission) continue;
    for (const entry of declared(permission)) if (!all.has(entry.name)) all.set(entry.name, entry);
  }
  const rows: PermissionRow[] = [];
  const listed = new Set<string>();
  const row = (permission: ToolPermission, group?: string): PermissionRow => ({
    name: permission.name,
    title: permission.title,
    fallback: permission.default ?? "ask",
    longest: permission.longest ?? "always",
    group,
  });
  for (const permission of all.values()) {
    const group = permission.groups?.[0];
    if (!group || listed.has(permission.name)) continue;
    const members = [...all.values()].filter((entry) => group.includes.includes(entry.name));
    rows.push({
      name: group.name,
      title: group.title,
      longest: group.longest ?? "always",
      members: members.length,
    });
    listed.add(group.name);
    for (const member of members) {
      if (listed.has(member.name)) continue;
      rows.push(row(member, group.name));
      listed.add(member.name);
    }
  }
  for (const permission of all.values()) {
    if (listed.has(permission.name)) continue;
    rows.push(row(permission));
    listed.add(permission.name);
  }
  for (const name of Object.keys(settings)) {
    if (!listed.has(name)) rows.push({ name });
  }
  return rows;
}
