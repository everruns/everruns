"use client";

// Agent > Access > Permissions: what the agent may do on its own, what it
// asks a person for and what nobody can allow from chat. Rows come from the
// permissions the agent's tools declare; a name typed here (such as
// `mcp.linear.*`) covers tools that declare none.

import { useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { useUiTranslations } from "@/providers/locale-provider";
import { useUpdateAgent } from "@/hooks";
import { previewAgent } from "@/lib/api/agents";
import { Button } from "@/components/ui/button";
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
import {
  PERMISSION_SCOPES,
  SCOPE_LABELS,
  type PermissionMode,
  type PermissionScope,
} from "@/lib/api/permissions";
import type { Agent } from "@/lib/api/types";
import {
  permissionRows,
  readSettings,
  withSettings,
  type PermissionRow,
  type Setting,
} from "./permission-config";

const DEFAULT = "default";
const MODES: readonly PermissionMode[] = ["allow", "auto", "ask", "never"];
const MODE_LABELS: Record<PermissionMode, string> = {
  allow: "Allow",
  auto: "Auto",
  ask: "Ask",
  never: "Never",
};

export function AgentPermissionsSection({ agent, canEdit }: { agent: Agent; canEdit: boolean }) {
  const ui = useUiTranslations();
  const updateAgent = useUpdateAgent();
  const [name, setName] = useState("");
  const settings = readSettings(agent);
  const preview = useQuery({
    queryKey: ["agent-permissions", agent.id, agent.effective_harness?.name, agent.capabilities],
    queryFn: () =>
      previewAgent({
        agent_id: agent.id,
        harness: agent.effective_harness?.name ?? undefined,
        system_prompt: "",
        capabilities: agent.capabilities,
      }),
    staleTime: 60_000,
    retry: false,
  });
  const rows = permissionRows(preview.data?.tools ?? [], settings);
  const busy = !canEdit || updateAgent.isPending;

  const change = (permission: string, setting: Setting | null, after?: () => void) => {
    const next = { ...settings };
    if (setting) next[permission] = setting;
    else delete next[permission];
    updateAgent.mutate(
      {
        agentId: agent.id,
        request: { capabilities: withSettings(agent, next) },
        reason: `Change what ${permission} needs`,
      },
      { onSuccess: after },
    );
  };

  return (
    <section
      aria-label={ui("Permissions")}
      className="space-y-4 border bg-card px-5 py-5"
      data-testid="agent-permissions"
    >
      <div>
        <h2 className="font-semibold">{ui("Permissions")}</h2>
        <p className="text-sm text-muted-foreground">
          {ui(
            "Allow runs without asking. Auto lets a reviewer model decide and ask when unsure. Ask shows a card in the chat. Never cannot be allowed from chat.",
          )}
        </p>
      </div>
      {preview.error && (
        <p role="alert" className="text-sm text-destructive">
          {ui("Could not read what this agent's tools need. Saved settings are shown.")}
        </p>
      )}
      {rows.length === 0 ? (
        !preview.isLoading && (
          <p className="text-sm text-muted-foreground">
            {ui("None of this agent's tools asks for a permission.")}
          </p>
        )
      ) : (
        <div className="overflow-x-auto">
          <Table className="min-w-[620px]">
            <TableHeader>
              <TableRow>
                <TableHead>{ui("Permission")}</TableHead>
                <TableHead>{ui("Setting")}</TableHead>
                <TableHead>{ui("A person can allow it for up to")}</TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {rows.map((row) => (
                <Row
                  key={`${row.group ?? ""}/${row.name}`}
                  row={row}
                  setting={settings[row.name]}
                  inherited={row.group ? settings[row.group] : undefined}
                  disabled={busy}
                  onChange={(setting) => change(row.name, setting)}
                />
              ))}
            </TableBody>
          </Table>
        </div>
      )}
      {canEdit && (
        <form
          className="flex max-w-lg gap-2"
          onSubmit={(event) => {
            event.preventDefault();
            const trimmed = name.trim();
            if (trimmed) change(trimmed, { mode: "ask" }, () => setName(""));
          }}
        >
          <Input
            aria-label={ui("Permission name")}
            className="font-mono text-xs"
            placeholder="mcp.linear.*"
            value={name}
            onChange={(event) => setName(event.target.value)}
          />
          <Button type="submit" variant="outline" disabled={busy || !name.trim()}>
            {ui("Add permission")}
          </Button>
        </form>
      )}
      {updateAgent.error && (
        <p role="alert" className="text-sm text-destructive">
          {updateAgent.error.message}
        </p>
      )}
    </section>
  );
}

function Row({
  row,
  setting,
  inherited,
  disabled,
  onChange,
}: {
  row: PermissionRow;
  setting?: Setting;
  inherited?: Setting;
  disabled: boolean;
  onChange: (setting: Setting | null) => void;
}) {
  const ui = useUiTranslations();
  const title = row.title ? ui(row.title) : row.name;
  const mode = setting?.mode ?? inherited?.mode ?? row.fallback;
  const unset = inherited
    ? ui("Same as group")
    : row.fallback
      ? ui("Default: {mode}", { mode: ui(MODE_LABELS[row.fallback]) })
      : row.members
        ? ui("Set for each action")
        : ui("Remove setting");
  const scopes = PERMISSION_SCOPES.filter(
    (scope) =>
      PERMISSION_SCOPES.indexOf(scope) <= PERMISSION_SCOPES.indexOf(row.longest ?? "always") &&
      // A group is a standing yes, so once makes no sense for it.
      !(row.members && scope === "once"),
  );
  return (
    <TableRow>
      <TableCell className={row.group ? "pl-8" : undefined}>
        <div className={row.members ? "text-sm font-semibold" : "text-sm"}>
          {title}
          {!!row.members && (
            <span className="ml-2 text-xs font-normal text-muted-foreground">
              {ui("{count} actions", { count: row.members })}
            </span>
          )}
        </div>
        {row.title && <div className="font-mono text-xs text-muted-foreground">{row.name}</div>}
      </TableCell>
      <TableCell>
        <Select
          value={setting?.mode ?? DEFAULT}
          disabled={disabled}
          onValueChange={(value) =>
            onChange(
              value === DEFAULT ? null : { ...(setting ?? {}), mode: value as PermissionMode },
            )
          }
        >
          <SelectTrigger aria-label={`${ui("Setting")}: ${title}`} className="w-44">
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            <SelectItem value={DEFAULT}>{unset}</SelectItem>
            {MODES.map((value) => (
              <SelectItem key={value} value={value}>
                {ui(MODE_LABELS[value])}
              </SelectItem>
            ))}
          </SelectContent>
        </Select>
      </TableCell>
      <TableCell className="text-sm text-muted-foreground">
        {mode === "allow" ? (
          ui("Not needed")
        ) : mode === "never" ? (
          ui("Not available")
        ) : setting ? (
          <Select
            value={setting.up_to ?? DEFAULT}
            disabled={disabled}
            onValueChange={(value) =>
              onChange(
                value === DEFAULT
                  ? { mode: setting.mode }
                  : { ...setting, up_to: value as PermissionScope },
              )
            }
          >
            <SelectTrigger
              aria-label={`${ui("A person can allow it for up to")}: ${title}`}
              className="w-40"
            >
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value={DEFAULT}>{ui("No extra limit")}</SelectItem>
              {scopes.map((scope) => (
                <SelectItem key={scope} value={scope}>
                  {ui(SCOPE_LABELS[scope])}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
        ) : inherited ? (
          ui("Same as group")
        ) : row.members ? (
          "-"
        ) : (
          ui(SCOPE_LABELS[row.longest ?? "always"])
        )}
      </TableCell>
    </TableRow>
  );
}
