"use client";

import { useOrg } from "@/providers/org-provider";
import { useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useLocale, useUiTranslations } from "@/providers/locale-provider";
import { useAgents } from "@/hooks/use-agents";
import { useEntityHistory } from "@/hooks/use-change-history";
import { getDisplayName } from "@/lib/entity-lifecycle";
import { api } from "@/lib/api/client";
import { Button } from "@/components/ui/button";
import { Card } from "@/components/ui/card";
import { Input } from "@/components/ui/input";

type Binding = {
  agent: string;
  actor: string;
  revision: number;
  source: string;
  trigger_id: string | null;
  resource: string;
  authorization_server: string;
  token_endpoint: string;
  target_account: string | null;
  scopes: string[];
  tools: string[];
};

type Settings = {
  enabled: boolean;
  issuer: string;
  keys: { kid: string }[];
  bindings: Binding[];
  events: {
    id: number;
    created_at: string;
    event: string;
    agent?: string;
    revision?: number;
    session_id?: string;
    user_id?: string;
    tool?: string;
  }[];
};

export function AdminWorkloadSettings({ agentId }: { agentId?: string }) {
  const { currentOrg, hasRole } = useOrg();
  if (!currentOrg || !hasRole("admin")) return null;
  return (
    <WorkloadSettings
      key={currentOrg.public_id + (agentId ?? "")}
      org={currentOrg.public_id}
      agentId={agentId}
    />
  );
}

export function WorkloadSettings({ org, agentId }: { org: string; agentId?: string }) {
  const ui = useUiTranslations();
  const { displayLocale } = useLocale();
  const client = useQueryClient();
  const base = `/v1/platform/orgs/${org}/workload`;
  const [search, setSearch] = useState("");
  const [selected, setSelected] = useState(agentId ?? "");
  const [schedule, setSchedule] = useState(false);
  const [confirm, setConfirm] = useState("");
  const { data } = useQuery({
    queryKey: ["workload", org, search],
    queryFn: async () =>
      (await api.get<Settings>(base + "?search=" + encodeURIComponent(search))).data,
    placeholderData: (previous) => previous,
    retry: false,
  });
  const { data: agents } = useAgents({ enabled: !!data?.enabled });
  const agent = agents?.find((a) => a.id === selected);
  const history = useEntityHistory(selected, !!agent);
  const revision = history.data?.pages[0]?.entries[0]?.revision;
  const mutation = useMutation({
    mutationFn: async (action: Binding | string) => {
      if (typeof action !== "string") await api.post(base, action);
      else if (action === "rotate") await api.post(base + "/rotate", {});
      else await api.delete(base + "/" + encodeURIComponent(action));
    },
    onSuccess: async () => {
      setConfirm("");
      setSelected(agentId ?? "");
      setSchedule(false);
      await client.invalidateQueries({ queryKey: ["workload", org] });
    },
  });
  if (!data?.enabled || (agentId && !data.keys.length)) return null;
  const bindings = data.bindings.filter((rule) => !agentId || rule.agent === agentId);
  const busy = mutation.isPending;
  const eventNames: Record<string, string> = {
    key_created: ui("Signing key created"),
    approved: ui("Access approved"),
    revoked: ui("Access revoked"),
    grant_signed: ui("Grant signed"),
    discovered: ui("Tools discovered"),
    discovery_failed: ui("Discovery failed"),
    called: ui("Tool called"),
    call_failed: ui("Tool call failed"),
    denied: ui("Access denied"),
  };
  function actionButton(action: string, label: string) {
    return confirm === action ? (
      <span className="flex gap-2">
        <Button size="sm" disabled={busy} onClick={() => mutation.mutate(action)}>
          {ui("Confirm")}
        </Button>
        <Button size="sm" variant="outline" onClick={() => setConfirm("")}>
          {ui("Cancel")}
        </Button>
      </span>
    ) : (
      <Button size="sm" variant="outline" disabled={busy} onClick={() => setConfirm(action)}>
        {label}
      </Button>
    );
  }
  return (
    <Card className="space-y-4 p-5 text-sm">
      <header className="flex flex-wrap items-center justify-between gap-2">
        <h3 className="font-medium">{ui("MCP workload identity")}</h3>
        {!agentId &&
          actionButton(
            "rotate",
            data.keys.length ? ui("Rotate signing key") : ui("Create signing key"),
          )}
      </header>
      <div className="break-all text-muted-foreground">
        {!agentId && (
          <p className="mb-2 break-normal">
            {ui("Register the issuer and JWKS with the partner before approving an agent.")}
          </p>
        )}
        {confirm === "rotate" && (
          <p className="mb-2 break-normal">
            {ui(
              "A new key can be created every five minutes. Previous public keys remain available for ten minutes.",
            )}
          </p>
        )}
        <p>
          {ui("Issuer")} <code>{data.issuer}</code>
        </p>
        <p>
          JWKS <code>{data.issuer}/jwks</code>
        </p>
        {data.keys.map((key) => (
          <p key={key.kid}>
            <code>kid {key.kid}</code>
          </p>
        ))}
      </div>
      {bindings.map((rule) => (
        <div key={rule.agent} className="space-y-1 break-all border-t pt-3">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <code>
              {rule.agent} · r{rule.revision}
            </code>
            {actionButton(rule.agent, ui("Revoke"))}
          </div>
          <p>
            {rule.resource} · {rule.source} {rule.trigger_id}
          </p>
          <p>
            {ui("Tools")} · {rule.tools.join(", ")}
          </p>
          <p>
            {ui("Scopes")} · {rule.scopes.join(", ")}
          </p>
          <details>
            <summary>{ui("Details")}</summary>
            <p>
              {rule.actor} · {rule.target_account}
            </p>
            <p>{rule.authorization_server}</p>
            <p>{rule.token_endpoint}</p>
          </details>
        </div>
      ))}
      {!!data.keys.length && (!agentId || !bindings.length) && (
        <details className="border-t pt-3">
          <summary className="cursor-pointer font-medium">{ui("Approve agent access")}</summary>
          <p className="my-3 text-muted-foreground">
            {ui(
              "Anyone who can run this agent can use its approved tools. Review the revision before granting access.",
            )}
          </p>
          <form
            key={bindings.length}
            className="grid gap-3 sm:grid-cols-2"
            onSubmit={(e) => {
              e.preventDefault();
              if (!agent?.identity_id || !revision || busy || (agentId && agent.id !== agentId))
                return;
              const form = new FormData(e.currentTarget);
              const value = (name: string) => String(form.get(name) ?? "").trim();
              if (Number(value("revision")) !== revision) return;
              mutation.mutate({
                agent: agent.id,
                actor: agent.identity_id,
                revision: Number(value("revision")),
                source: schedule ? "schedule" : "api",
                trigger_id: value("trigger_id") || null,
                resource: value("resource"),
                authorization_server: value("authorization_server"),
                token_endpoint: value("token_endpoint"),
                target_account: value("target_account") || null,
                scopes: value("scopes").split(/\s+/),
                tools: value("tools").split(/\s+/),
              });
            }}
          >
            <label>
              {ui("Agent")}
              <select
                disabled={!!agentId}
                required
                className="block h-9 w-full rounded-md border bg-background px-2"
                value={selected}
                onChange={(e) => setSelected(e.target.value)}
              >
                <option value="">—</option>
                {agents
                  ?.filter(
                    (a) =>
                      (!agentId || a.id === agentId) &&
                      a.identity_id &&
                      !data.bindings.some((b) => b.agent === a.id),
                  )
                  .map((a) => (
                    <option key={a.id} value={a.id}>
                      {getDisplayName(a, displayLocale)} · {a.id}
                    </option>
                  ))}
              </select>
            </label>
            <label>
              {ui("Revision")} {revision ? `(r${revision})` : ""}
              <Input
                key={selected}
                name="revision"
                type="number"
                min={revision ?? 1}
                max={revision ?? undefined}
                required
              />
            </label>
            {agent && <code className="break-all sm:col-span-2">{agent.identity_id}</code>}
            <label>
              {ui("Resource URL")}
              <Input name="resource" type="url" required />
            </label>
            <label>
              {ui("Authorization server")}
              <Input name="authorization_server" type="url" required />
            </label>
            <label>
              {ui("Token endpoint")}
              <Input name="token_endpoint" type="url" required />
            </label>
            <label>
              {ui("Target account (optional)")}
              <Input name="target_account" />
            </label>
            <label>
              {ui("Scopes (space-separated)")}
              <Input name="scopes" required />
            </label>
            <label>
              {ui("Tools (space-separated)")}
              <Input name="tools" required />
            </label>
            <label>
              <input
                type="checkbox"
                checked={schedule}
                onChange={(e) => setSchedule(e.target.checked)}
              />{" "}
              {ui("Scheduled sessions only")}
            </label>
            {schedule && (
              <label>
                {ui("Trigger ID (optional)")}
                <Input name="trigger_id" />
              </label>
            )}
            <Button className="sm:col-span-2" type="submit" disabled={busy || !revision}>
              {ui("Approve agent access")} · {schedule ? ui("Scheduled sessions only") : "API"}
            </Button>
          </form>
        </details>
      )}
      {mutation.isError && (
        <p role="alert" className="text-destructive">
          {ui("Change failed. Check the revision, policy and key rotation interval.")}
        </p>
      )}
      {!agentId && (
        <details className="border-t pt-3">
          <summary className="cursor-pointer font-medium">{ui("Workload activity")}</summary>
          <form
            className="my-3 flex gap-2"
            onSubmit={(e) => {
              e.preventDefault();
              const next = String(new FormData(e.currentTarget).get("search") ?? "").trim();
              if (next === search)
                void client.invalidateQueries({ queryKey: ["workload", org, search] });
              setSearch(next);
            }}
          >
            <Input type="search" name="search" aria-label={ui("Search")} defaultValue={search} />
            <Button variant="outline" type="submit">
              {ui("Search")}
            </Button>
          </form>
          {!data.events.length && (
            <p className="text-muted-foreground">{ui("No matching activity")}</p>
          )}
          <ul className="max-h-72 divide-y overflow-auto">
            {data.events.map((event) => (
              <li key={event.id} className="break-all py-2">
                <time>{new Date(event.created_at).toLocaleString(displayLocale)}</time> ·{" "}
                <strong>{eventNames[event.event] ?? event.event}</strong> {event.tool}
                <p className="text-muted-foreground">
                  {event.agent} {event.revision && `r${event.revision}`}{" "}
                  {event.user_id ?? event.session_id}
                </p>
              </li>
            ))}
          </ul>
        </details>
      )}
    </Card>
  );
}
