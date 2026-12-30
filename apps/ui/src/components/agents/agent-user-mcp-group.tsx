"use client";

// "User servers of the person chatting" in the agent MCP sheet.
// Spec: knowledge/integrations/user-mcp-servers.md (D2, UI).
//
// Shown when the agent has the `user_mcp` capability. The switches edit that
// capability's settings. Which servers join a turn depends on who is chatting,
// so the only list this sheet can show is the viewer's own: each of their
// servers whose name an agent or capability server already uses is reported
// as skipped, because the agent's server wins a name clash.

import { useUiTranslations } from "@/providers/locale-provider";
import { useState } from "react";
import { AlertTriangle, UserRound } from "lucide-react";
import { Badge } from "@/components/ui/badge";
import { LinkButton } from "@/components/ui/button";
import { Card, CardContent, CardHeader, CardTitle } from "@/components/ui/card";
import { Label } from "@/components/ui/label";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { Switch } from "@/components/ui/switch";
import { useUpdateAgent } from "@/hooks/use-agents";
import { useUserMcpServers } from "@/hooks/use-user-mcp-servers";
import type { Agent, AgentMcpAttachment } from "@/lib/api/types";

export const USER_MCP_CAPABILITY_ID = "user_mcp";

type Setting = "use" | "allow_custom_urls";

const SETTINGS: { key: Setting; label: string; help: string; fallback: boolean }[] = [
  {
    key: "use",
    label: "Use their servers",
    help: "The enabled MCP servers of the person chatting join their turns, signed in as them.",
    fallback: true,
  },
  {
    key: "allow_custom_urls",
    label: "Allow servers outside the catalog",
    help: "The agent may also offer a server by address, not only from the MCP catalog. The person allows each one.",
    fallback: false,
  },
];

type Manage = "ask" | "allow" | "off";

// `manage` on lets the agent change servers without asking, left out asks the
// person, off gives it no tools for it (knowledge/integrations/user-mcp-servers.md).
const MANAGE: { value: Manage; label: string; config: boolean | undefined }[] = [
  { value: "ask", label: "Ask the person first", config: undefined },
  { value: "allow", label: "Without asking", config: true },
  { value: "off", label: "Off", config: false },
];

function settingValue(config: Record<string, unknown>, setting: (typeof SETTINGS)[number]) {
  const value = config[setting.key];
  return typeof value === "boolean" ? value : setting.fallback;
}

export function AgentUserMcpGroup({
  agent,
  attachments,
  readOnly = false,
}: {
  agent: Agent;
  attachments: AgentMcpAttachment[];
  readOnly?: boolean;
}) {
  const capability = agent.capabilities.find((c) => c.ref === USER_MCP_CAPABILITY_ID);
  if (!capability) return null;
  return (
    <UserMcpGroup
      agent={agent}
      attachments={attachments}
      config={capability.config ?? {}}
      definitionReadOnly={readOnly}
    />
  );
}

function UserMcpGroup({
  agent,
  attachments,
  config,
  definitionReadOnly,
}: {
  agent: Agent;
  attachments: AgentMcpAttachment[];
  config: Record<string, unknown>;
  definitionReadOnly: boolean;
}) {
  const ui = useUiTranslations();
  const updateAgent = useUpdateAgent();
  const { data: myServers = [] } = useUserMcpServers("me");
  const [error, setError] = useState<string | null>(null);

  const readOnly = definitionReadOnly || agent.is_built_in === true;
  const manage =
    MANAGE.find((option) => option.config === (config.manage as boolean | undefined))?.value ??
    "ask";
  const byName = new Map(attachments.map((attachment) => [attachment.name, attachment]));
  const clashes = myServers.filter((server) => byName.has(server.name));

  const save = async (key: Setting | "manage", value: boolean | undefined) => {
    setError(null);
    const { [key]: _old, ...rest } = config;
    const next = value === undefined ? rest : { ...rest, [key]: value };
    const capabilities = agent.capabilities.map((c) =>
      c.ref === USER_MCP_CAPABILITY_ID ? { ...c, config: next } : c,
    );
    try {
      await updateAgent.mutateAsync({ agentId: agent.id, request: { capabilities } });
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : "The request failed. Try again.");
    }
  };

  return (
    <Card>
      <CardHeader className="space-y-1">
        <CardTitle className="flex flex-wrap items-center gap-2">
          <UserRound className="size-4" />
          {ui("User servers of the person chatting")}
          <Badge variant="outline">{ui("Acts as the person")}</Badge>
        </CardTitle>
        <p className="text-sm text-muted-foreground">
          {ui(
            "Each person's own servers from Settings > My MCP servers. Not used by unattended runs or conversations with several people.",
          )}
        </p>
      </CardHeader>
      <CardContent className="space-y-4">
        <div className="space-y-3">
          <div className="flex items-start justify-between gap-4">
            <div className="space-y-0.5">
              <Label id="user-mcp-manage-label">{ui("Let the agent manage them")}</Label>
              <p className="text-xs text-muted-foreground">
                {ui(
                  "Add from the catalog, turn on, turn off, remove and connect servers in chat. Turning off and removing never ask.",
                )}
              </p>
            </div>
            <Select
              value={manage}
              disabled={readOnly || updateAgent.isPending}
              onValueChange={(value) =>
                save("manage", MANAGE.find((option) => option.value === value)?.config)
              }
            >
              <SelectTrigger aria-labelledby="user-mcp-manage-label" className="w-48 shrink-0">
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                {MANAGE.map((option) => (
                  <SelectItem key={option.value} value={option.value}>
                    {ui(option.label)}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
          </div>
          {SETTINGS.map((setting) => {
            const id = `user-mcp-${setting.key}`;
            const disabled =
              readOnly ||
              updateAgent.isPending ||
              (setting.key === "allow_custom_urls" && manage === "off");
            return (
              <div key={setting.key} className="flex items-start justify-between gap-4">
                <div className="space-y-0.5">
                  <Label htmlFor={id}>{ui(setting.label)}</Label>
                  <p className="text-xs text-muted-foreground">{ui(setting.help)}</p>
                </div>
                <Switch
                  id={id}
                  aria-label={ui(setting.label)}
                  checked={settingValue(config, setting)}
                  disabled={disabled}
                  onCheckedChange={(value) => save(setting.key, value)}
                />
              </div>
            );
          })}
          {readOnly && (
            <p className="text-xs text-muted-foreground">
              {ui("Built-in agent: these settings are managed by the platform.")}
            </p>
          )}
          {error && <p className="text-sm text-destructive">{error}</p>}
        </div>

        {clashes.length > 0 && (
          <ul className="space-y-1" aria-label={ui("Skipped user servers")}>
            {clashes.map((server) => {
              const winner = byName.get(server.name);
              const kind = winner?.source === "capability" ? "capability" : "agent";
              return (
                <li
                  key={server.id}
                  className="flex items-start gap-2 text-xs text-muted-foreground"
                >
                  <AlertTriangle className="mt-0.5 size-3 shrink-0 text-destructive" />
                  <span>
                    {ui("Your server")}{" "}
                    <span className="font-mono text-foreground">{server.name}</span>{" "}
                    {ui("is skipped here: name clash with")} {kind} {ui("server")}{" "}
                    <span className="font-mono text-foreground">{server.name}</span>
                    {ui(", which is used instead.")}
                  </span>
                </li>
              );
            })}
          </ul>
        )}

        <LinkButton href="/settings/mcp-servers" variant="outline" size="sm">
          {ui("My MCP servers")}
        </LinkButton>
      </CardContent>
    </Card>
  );
}
