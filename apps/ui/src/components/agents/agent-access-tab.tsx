"use client";

// Agent > Access: what the agent may do and what people allowed, which role set the agent follows, the roles the agent
// itself holds (used when nobody spoke, such as schedules and triggers), and
// the tools only some roles may use. Writes the `roles` capability config
// (docs/capabilities/roles.md).

import { useMemo, useState } from "react";
import { Plus, Trash2, X } from "lucide-react";
import { useUiTranslations } from "@/providers/locale-provider";
import { useUpdateAgent } from "@/hooks";
import { useHeldRoles, useRoleSetMutations, useRoleSets } from "@/hooks/use-roles";
import { useCanManageRoles } from "@/components/roles/role-sets-panel";
import {
  rolesConfig,
  withRolesConfig,
  type OnMiss,
  type Restriction,
  type RolesConfig,
} from "@/components/roles/role-config";
import { Badge } from "@/components/ui/badge";
import { Button, LinkButton } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Field } from "@/components/ui/field";
import { Input } from "@/components/ui/input";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import { AgentPermissionsSection } from "@/components/permissions/agent-permissions-section";
import { PermissionGrantsSection } from "@/components/permissions/permission-grants-section";
import type { Agent } from "@/lib/api/types";

const NONE = "__none__";
const TIMEOUTS = [
  { value: "default", label: "Default", seconds: undefined },
  { value: "900", label: "15 minutes", seconds: 900 },
  { value: "3600", label: "1 hour", seconds: 3600 },
  { value: "86400", label: "1 day", seconds: 86400 },
] as const;

type Row = { tools: string; roles: string[]; on_miss: OnMiss };

function rowsOf(config: RolesConfig | null): Row[] {
  return (config?.restrict ?? []).map((r) => ({
    tools: r.tools.join(", "),
    roles: r.roles,
    on_miss: r.on_miss ?? "hold",
  }));
}

function restrictionsOf(rows: Row[]): Restriction[] {
  return rows
    .map((row) => ({
      tools: row.tools
        .split(",")
        .map((t) => t.trim())
        .filter(Boolean),
      roles: row.roles,
      on_miss: row.on_miss,
    }))
    .filter((r) => r.tools.length > 0 && r.roles.length > 0);
}

export function AgentAccessTab({ agent, canEdit }: { agent: Agent; canEdit: boolean }) {
  const ui = useUiTranslations();
  const updateAgent = useUpdateAgent();
  const { data: sets } = useRoleSets();
  const config = rolesConfig(agent);
  const set = (sets ?? []).find(
    (s) => s.name.toLowerCase() === (config?.role_set ?? "").toLowerCase(),
  );
  const [rows, setRows] = useState<Row[]>(() => rowsOf(config));
  const [dirty, setDirty] = useState(false);

  const save = (next: RolesConfig | null, reason: string, after?: () => void) =>
    updateAgent.mutate(
      { agentId: agent.id, request: { capabilities: withRolesConfig(agent, next) }, reason },
      { onSuccess: after },
    );

  const pickSet = (value: string) => {
    if (value === NONE) {
      save(null, "Turn roles off");
      return;
    }
    const name = (sets ?? []).find((s) => s.id === value)?.name;
    if (!name) return;
    // A new set's roles differ, so restrictions naming the old roles are dropped.
    const keep = config && config.role_set.toLowerCase() === name.toLowerCase();
    save(
      { ...(config ?? {}), role_set: name, restrict: keep ? (config?.restrict ?? []) : [] },
      `Use role set ${name}`,
      () => {
        if (!keep) setRows([]);
        setDirty(false);
      },
    );
  };

  const editRow = (index: number, patch: Partial<Row>) => {
    setRows((current) => current.map((row, i) => (i === index ? { ...row, ...patch } : row)));
    setDirty(true);
  };

  return (
    <div className="space-y-5">
      <AgentPermissionsSection agent={agent} canEdit={canEdit} />
      <PermissionGrantsSection agentId={agent.id} />
      <section className="space-y-4 border bg-card px-5 py-5">
        <div className="flex flex-wrap items-end justify-between gap-4">
          <Field
            id="agent-role-set"
            label={ui("Role set")}
            description={ui(
              "Whose roles count: the person whose message started the turn. Schedules and triggers act as the agent itself.",
            )}
            className="w-full max-w-md"
          >
            <Select
              value={set?.id ?? (config ? "" : NONE)}
              onValueChange={pickSet}
              disabled={!canEdit || updateAgent.isPending}
            >
              <SelectTrigger id="agent-role-set" className="w-full">
                <SelectValue placeholder={config?.role_set || ui("Pick a role set")} />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value={NONE}>{ui("None (roles off)")}</SelectItem>
                {(sets ?? []).map((s) => (
                  <SelectItem key={s.id} value={s.id}>
                    {s.name}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
          </Field>
          <LinkButton variant="link" href="/identities/roles">
            {ui(set ? "Edit role set" : "Manage role sets")}
          </LinkButton>
        </div>
        {config && !set && sets && (
          <p role="alert" className="text-sm text-destructive">
            {ui("This agent names a role set that does not exist:")} {config.role_set}.{" "}
            {ui("Nobody may give it work until you pick another.")}
          </p>
        )}
        {set && (
          <div className="flex flex-wrap gap-1.5">
            {set.roles.map((role) => (
              <Badge key={role.name} variant="outline">
                {role.name}
              </Badge>
            ))}
            <span className="text-xs text-muted-foreground">
              {set.everyone_steers
                ? ui("Everyone may give this agent work.")
                : ui("Only roles that give work may start work.")}
            </span>
          </div>
        )}
        {set && <AgentOwnRoles agent={agent} setId={set.id} roles={set.roles.map((r) => r.name)} />}
      </section>

      {config && set && (
        <section className="space-y-4 border bg-card px-5 py-5">
          <div className="flex flex-wrap items-end justify-between gap-3">
            <div>
              <h2 className="font-semibold">{ui("Restricted to")}</h2>
              <p className="text-sm text-muted-foreground">
                {ui(
                  "Tools or permissions only some roles may use. Use * as a wildcard. Anything not listed follows the settings above.",
                )}
              </p>
            </div>
            {canEdit && (
              <Button
                variant="outline"
                onClick={() => {
                  setRows((r) => [...r, { tools: "", roles: [], on_miss: "hold" }]);
                  setDirty(true);
                }}
              >
                <Plus />
                {ui("Add restriction")}
              </Button>
            )}
          </div>

          {rows.length === 0 ? (
            <p className="text-sm text-muted-foreground">
              {ui("No restrictions: every role may use every tool the agent has.")}
            </p>
          ) : (
            <div className="overflow-x-auto">
              <Table className="min-w-[680px]">
                <TableHeader>
                  <TableRow>
                    <TableHead>{ui("Tools")}</TableHead>
                    <TableHead>{ui("Restricted to")}</TableHead>
                    <TableHead>{ui("When someone else asks")}</TableHead>
                    <TableHead>
                      <span className="sr-only">{ui("Actions")}</span>
                    </TableHead>
                  </TableRow>
                </TableHeader>
                <TableBody>
                  {rows.map((row, index) => (
                    <TableRow key={index}>
                      <TableCell className="align-top">
                        <Input
                          aria-label={ui("Tools")}
                          value={row.tools}
                          placeholder="github_merge_*"
                          disabled={!canEdit}
                          className="font-mono text-xs"
                          onChange={(e) => editRow(index, { tools: e.target.value })}
                        />
                      </TableCell>
                      <TableCell className="align-top">
                        <div className="flex flex-wrap gap-x-4 gap-y-2 pt-1.5">
                          {set.roles.map((role) => {
                            const id = `restrict-${index}-${role.name}`;
                            const on = row.roles.some(
                              (r) => r.toLowerCase() === role.name.toLowerCase(),
                            );
                            return (
                              <div key={role.name} className="flex items-center gap-1.5 text-sm">
                                <Checkbox
                                  id={id}
                                  checked={on}
                                  disabled={!canEdit}
                                  onCheckedChange={(checked) =>
                                    editRow(index, {
                                      roles: checked
                                        ? [...row.roles, role.name]
                                        : row.roles.filter(
                                            (r) => r.toLowerCase() !== role.name.toLowerCase(),
                                          ),
                                    })
                                  }
                                />
                                <label htmlFor={id}>{role.name}</label>
                              </div>
                            );
                          })}
                        </div>
                      </TableCell>
                      <TableCell className="align-top">
                        <Select
                          value={row.on_miss}
                          onValueChange={(value) => editRow(index, { on_miss: value as OnMiss })}
                          disabled={!canEdit}
                        >
                          <SelectTrigger aria-label={ui("When someone else asks")} className="w-48">
                            <SelectValue />
                          </SelectTrigger>
                          <SelectContent>
                            <SelectItem value="hold">{ui("Hold for approval")}</SelectItem>
                            <SelectItem value="deny">{ui("Refuse")}</SelectItem>
                          </SelectContent>
                        </Select>
                      </TableCell>
                      <TableCell className="align-top text-right">
                        {canEdit && (
                          <Button
                            variant="ghost"
                            size="icon"
                            aria-label={ui("Remove restriction")}
                            onClick={() => {
                              setRows((r) => r.filter((_, i) => i !== index));
                              setDirty(true);
                            }}
                          >
                            <Trash2 />
                          </Button>
                        )}
                      </TableCell>
                    </TableRow>
                  ))}
                </TableBody>
              </Table>
            </div>
          )}

          <div className="flex flex-wrap items-center gap-x-6 gap-y-3 border-t pt-4">
            <div className="flex items-center gap-2 text-sm">
              <Checkbox
                id="roles-manage-tools"
                checked={config.manage_tools !== false}
                disabled={!canEdit || updateAgent.isPending}
                onCheckedChange={(checked) =>
                  save(
                    { ...config, manage_tools: checked },
                    checked ? "Let holders assign roles in chat" : "Stop role changes in chat",
                  )
                }
              />
              <label htmlFor="roles-manage-tools">
                {ui("Holders can assign roles by asking the agent")}
              </label>
            </div>
            <div className="flex items-center gap-2 text-sm">
              <span id="roles-timeout-label">{ui("A held call waits")}</span>
              <Select
                value={String(config.approval_timeout_seconds ?? "default")}
                onValueChange={(value) => {
                  const seconds = TIMEOUTS.find((t) => t.value === value)?.seconds;
                  const { approval_timeout_seconds: _old, ...rest } = config;
                  save(
                    seconds ? { ...rest, approval_timeout_seconds: seconds } : rest,
                    "Change how long a held call waits",
                  );
                }}
                disabled={!canEdit || updateAgent.isPending}
              >
                <SelectTrigger aria-labelledby="roles-timeout-label" className="w-36">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  {TIMEOUTS.map((t) => (
                    <SelectItem key={t.value} value={t.value}>
                      {ui(t.label)}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </div>
            <div className="flex-1" />
            {canEdit && dirty && (
              <div className="flex gap-2">
                <Button
                  variant="outline"
                  onClick={() => {
                    setRows(rowsOf(config));
                    setDirty(false);
                  }}
                >
                  {ui("Discard")}
                </Button>
                <Button
                  loading={updateAgent.isPending}
                  onClick={() =>
                    save(
                      { ...config, restrict: restrictionsOf(rows) },
                      "Change restricted tools",
                      () => setDirty(false),
                    )
                  }
                >
                  {ui("Save restrictions")}
                </Button>
              </div>
            )}
          </div>
          {updateAgent.error && (
            <p role="alert" className="text-sm text-destructive">
              {updateAgent.error.message}
            </p>
          )}
        </section>
      )}

      {!config && (
        <p className="text-sm text-muted-foreground">
          {ui(
            "Without a role set, anyone in the organization who uses this agent may give it work and allow what it asks for, once or for the chat.",
          )}
        </p>
      )}
    </div>
  );
}

/** The roles assigned to the agent itself in its set. */
function AgentOwnRoles({ agent, setId, roles }: { agent: Agent; setId: string; roles: string[] }) {
  const ui = useUiTranslations();
  const canManage = useCanManageRoles();
  const { data: held } = useHeldRoles(agent.id);
  const { assign, remove } = useRoleSetMutations();
  const own = useMemo(
    () => (held ?? []).filter((r) => r.role_set_id === setId && r.source === "assigned"),
    [held, setId],
  );
  const missing = roles.filter((role) => !own.some((r) => r.role === role));

  return (
    <div className="flex flex-wrap items-center gap-2 border-t pt-4">
      <span className="text-sm font-medium">{ui("This agent's own roles")}</span>
      {own.length === 0 && <span className="text-sm text-muted-foreground">{ui("None")}</span>}
      {own.map((r) => (
        <Badge key={r.role} variant="accent" className="gap-1">
          {r.role}
          {canManage && (
            <button
              type="button"
              aria-label={`${ui("Remove")} ${r.role}`}
              onClick={() => remove.mutate({ id: setId, role: r.role, holder: agent.id })}
            >
              <X className="size-3" />
            </button>
          )}
        </Badge>
      ))}
      {canManage && missing.length > 0 && (
        <Select
          value=""
          onValueChange={(role) => assign.mutate({ id: setId, role, holder: agent.id })}
        >
          <SelectTrigger aria-label={ui("Give this agent a role")} className="h-7 w-40">
            <SelectValue placeholder={ui("Add role")} />
          </SelectTrigger>
          <SelectContent>
            {missing.map((role) => (
              <SelectItem key={role} value={role}>
                {role}
              </SelectItem>
            ))}
          </SelectContent>
        </Select>
      )}
    </div>
  );
}
