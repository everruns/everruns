"use client";

// Organization admins: which external AI clients members use here, and which
// clients this organization accepts (knowledge/integrations/mcp-connected-clients.md,
// "Organization control"). Precedence on the server: a member removal, then
// block, then allow, then the mode.

import { useState } from "react";
import { Plug } from "lucide-react";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Skeleton } from "@/components/ui/skeleton";
import { QueryStateWrapper } from "@/components/query-state-wrapper";
import { EmptyState } from "@/components/layout";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import {
  useOrgAiClients,
  useSetOrgAiClientMode,
  useSetOrgAiClientRule,
} from "@/hooks/use-connected-clients";
import { formatRelativeTime } from "@/lib/formatting";
import type {
  OrgAiClient,
  OrgAiClientMode,
  OrgAiClientRule,
  OrgAiClientStatus,
} from "@/lib/api/types";
import { useLocale as useFormattingLocale, useUiTranslations } from "@/providers/locale-provider";
import { useOrg } from "@/providers/org-provider";
import { ClientLogo, RadioCards } from "./ai-client-parts";
import { OrgIdentityProvidersSection } from "./org-identity-providers-section";

const STATUS_LABELS: Record<OrgAiClientStatus, string> = {
  allowed: "Allowed",
  allowed_by_policy: "Allowed by policy",
  blocked: "Blocked",
  not_verified: "Refused: not verified",
  not_approved: "Refused: not approved",
};

const MODE_OPTIONS = [
  {
    value: "any" as const,
    label: "Any client",
    hint: "Members decide. Blocked clients below are still refused.",
  },
  {
    value: "verified" as const,
    label: "Verified clients only",
    hint: "Only clients identified by a metadata document (Claude, ChatGPT, Cursor). Self-registered ones are refused.",
  },
  {
    value: "approved" as const,
    label: "Approved clients only",
    hint: "Only clients an admin marked Allowed below.",
  },
];

function statusIsRefused(status: OrgAiClientStatus) {
  return status !== "allowed" && status !== "allowed_by_policy";
}

export function OrgAiClientsPanel() {
  const ui = useUiTranslations();
  const { displayLocale } = useFormattingLocale();
  const { currentOrg } = useOrg();
  const clients = useOrgAiClients();
  const setMode = useSetOrgAiClientMode();
  const setRule = useSetOrgAiClientRule();
  // The dialog reads the live row, so Remove and Restore show at once.
  const [managingId, setManagingId] = useState<string | null>(null);
  const managing = clients.data?.clients.find((client) => client.client_id === managingId);
  const mode: OrgAiClientMode = clients.data?.mode ?? "any";

  return (
    <section id="organization-ai-clients" className="space-y-6">
      <div>
        <h1 className="text-xl font-semibold">{ui("AI clients")}</h1>
        <p className="text-sm text-muted-foreground">
          {ui(
            "External AI clients (Claude, ChatGPT, Cursor, ...) that members of {org} approved to act as them here, and which clients this organization accepts.",
            { org: currentOrg?.name ?? "" },
          )}
        </p>
      </div>
      <div className="max-w-2xl space-y-2">
        <RadioCards<OrgAiClientMode>
          name="org_ai_client_mode"
          legend={ui("Which clients may act in this organization")}
          options={MODE_OPTIONS}
          value={mode}
          disabled={clients.isLoading || setMode.isPending}
          onChange={(next) => setMode.mutate(next)}
        />
        <p className="text-xs text-muted-foreground">
          {ui(
            "Applies to every member. A client that is not allowed stops working here within a minute; it keeps working in the member's other organizations.",
          )}
        </p>
        {setMode.error && (
          <p className="text-sm text-destructive">
            {ui("The policy could not be saved:")} {setMode.error.message}
          </p>
        )}
      </div>
      <OrgIdentityProvidersSection />
      <QueryStateWrapper
        isLoading={clients.isLoading}
        error={clients.error}
        data={clients.data?.clients ?? []}
        errorMessagePrefix="Failed to load AI clients"
        loadingSkeleton={<Skeleton className="h-32 w-full" />}
        emptyState={
          <EmptyState
            icon={<Plug />}
            title={ui("No AI clients act in this organization")}
            description={ui(
              "When a member approves an AI client to use Everruns MCP here, it appears in this list.",
            )}
          />
        }
      >
        {(items) => (
          <div className="border">
            <Table>
              <TableHeader>
                <TableRow>
                  <TableHead>{ui("Client")}</TableHead>
                  <TableHead>{ui("People")}</TableHead>
                  <TableHead>{ui("Last used")}</TableHead>
                  <TableHead>{ui("Status here")}</TableHead>
                  <TableHead className="text-right">{ui("Actions")}</TableHead>
                </TableRow>
              </TableHeader>
              <TableBody>
                {items.map((client) => {
                  const active = client.people.filter((person) => !person.removed);
                  return (
                    <TableRow key={client.client_id}>
                      <TableCell>
                        <div className="flex items-center gap-2">
                          <ClientLogo logo={client.logo} name={client.client_name} />
                          <div className="min-w-0">
                            <div className="font-medium">{client.client_name}</div>
                            <div className="text-xs text-muted-foreground">
                              {client.metadata_document_host ? (
                                <>
                                  {ui("Verified by")}{" "}
                                  <span className="font-mono">{client.metadata_document_host}</span>
                                </>
                              ) : (
                                <>
                                  {ui("Self-registered, redirects to")}{" "}
                                  <span className="font-mono">
                                    {client.redirect_hosts.join(", ") || "—"}
                                  </span>
                                </>
                              )}
                            </div>
                          </div>
                        </div>
                      </TableCell>
                      <TableCell className="text-sm">
                        {active.map((person) => (
                          <div key={person.grant_id}>
                            {person.name} ·{" "}
                            <span className="text-muted-foreground">
                              {person.access === "read_only" ? ui("Read only") : ui("Read and run")}
                            </span>
                            {person.via_identity_provider && (
                              <Badge variant="outline" className="ml-1">
                                {ui("via {provider}", { provider: person.via_identity_provider })}
                              </Badge>
                            )}
                          </div>
                        ))}
                        {active.length === 0 && (
                          <span className="text-muted-foreground">{ui("Nobody")}</span>
                        )}
                      </TableCell>
                      <TableCell>
                        {client.last_used_at
                          ? formatRelativeTime(client.last_used_at, displayLocale)
                          : ui("Never")}
                      </TableCell>
                      <TableCell>
                        <Badge variant={statusIsRefused(client.status) ? "destructive" : "outline"}>
                          {ui(STATUS_LABELS[client.status])}
                        </Badge>
                      </TableCell>
                      <TableCell className="space-x-2 text-right">
                        <Button
                          variant="outline"
                          size="sm"
                          onClick={() => setManagingId(client.client_id)}
                        >
                          {ui("Manage")}
                        </Button>
                        {client.rule === "block" ? (
                          <Button
                            variant="outline"
                            size="sm"
                            disabled={setRule.isPending}
                            onClick={() =>
                              setRule.mutate({
                                client_id: client.client_id,
                                rule: "none",
                              })
                            }
                          >
                            {ui("Unblock")}
                          </Button>
                        ) : statusIsRefused(client.status) ? (
                          <Button
                            variant="outline"
                            size="sm"
                            disabled={setRule.isPending}
                            onClick={() =>
                              setRule.mutate({
                                client_id: client.client_id,
                                rule: "allow",
                              })
                            }
                          >
                            {ui("Allow")}
                          </Button>
                        ) : (
                          <Button
                            variant="outline"
                            size="sm"
                            disabled={setRule.isPending}
                            onClick={() =>
                              setRule.mutate({
                                client_id: client.client_id,
                                rule: "block",
                              })
                            }
                          >
                            {ui("Block")}
                          </Button>
                        )}
                      </TableCell>
                    </TableRow>
                  );
                })}
              </TableBody>
            </Table>
          </div>
        )}
      </QueryStateWrapper>
      <p className="text-xs text-muted-foreground">
        {ui(
          "Changes are recorded in the audit log. Members can still revoke their own clients in Settings > My AI clients.",
        )}
      </p>
      {managing && (
        <OrgAiClientManageDialog
          key={managing.client_id}
          client={managing}
          mode={mode}
          onClose={() => setManagingId(null)}
        />
      )}
    </section>
  );
}

function OrgAiClientManageDialog({
  client,
  mode,
  onClose,
}: {
  client: OrgAiClient;
  mode: OrgAiClientMode;
  onClose: () => void;
}) {
  const ui = useUiTranslations();
  const { displayLocale } = useFormattingLocale();
  const setRule = useSetOrgAiClientRule();
  const [rule, setRuleChoice] = useState<OrgAiClientRule>(client.rule);
  const modeLabel = MODE_OPTIONS.find((option) => option.value === mode)?.label ?? "";

  const save = async () => {
    try {
      if (rule !== client.rule) {
        await setRule.mutateAsync({ client_id: client.client_id, rule });
      }
      onClose();
    } catch {
      // Shown below through setRule.error.
    }
  };

  const removePerson = (userId: string, removed: boolean) => {
    setRule.mutate({
      client_id: client.client_id,
      user_id: userId,
      rule: removed ? "none" : "block",
    });
  };

  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open) onClose();
      }}
    >
      <DialogContent chatProtected="Manage organization AI client">
        <DialogHeader>
          <DialogTitle>{client.client_name}</DialogTitle>
          <DialogDescription>
            {client.metadata_document_host
              ? ui("Verified by {host}.", {
                  host: client.metadata_document_host,
                })
              : ui("Self-registered.")}{" "}
            {client.redirect_hosts.length > 0 &&
              ui("Redirects to {hosts}.", {
                hosts: client.redirect_hosts.join(", "),
              })}
          </DialogDescription>
        </DialogHeader>
        <div className="space-y-5">
          <RadioCards<OrgAiClientRule>
            name="org_ai_client_rule"
            legend={ui("Organization rule")}
            value={rule}
            onChange={setRuleChoice}
            options={[
              {
                value: "allow",
                label: "Allowed",
                hint: "Members may use it here, whatever the policy.",
              },
              { value: "none", label: "Follow the policy", hint: modeLabel },
              {
                value: "block",
                label: "Blocked",
                hint: "Refused for every member here.",
              },
            ]}
          />
          <div className="space-y-2">
            <div className="text-sm font-medium">{ui("People using it here")}</div>
            {client.people.map((person) => (
              <div
                key={person.grant_id}
                className="flex items-center justify-between gap-3 border p-2"
              >
                <div className="min-w-0 text-sm">
                  <div className="font-medium">
                    {person.name}{" "}
                    {person.removed && <Badge variant="destructive">{ui("Removed")}</Badge>}
                  </div>
                  <div className="text-xs text-muted-foreground">
                    {person.access === "read_only" ? ui("Read only") : ui("Read and run")} ·{" "}
                    {person.last_used_at
                      ? formatRelativeTime(person.last_used_at, displayLocale)
                      : ui("Never used")}
                  </div>
                </div>
                <Button
                  variant="outline"
                  size="sm"
                  disabled={setRule.isPending}
                  onClick={() => removePerson(person.user_id, person.removed)}
                >
                  {person.removed ? ui("Restore") : ui("Remove")}
                </Button>
              </div>
            ))}
            <p className="text-xs text-muted-foreground">
              {ui(
                "Remove cuts that person's client off in this organization only. It does not touch their other organizations.",
              )}
            </p>
          </div>
          {setRule.error && (
            <p className="text-sm text-destructive">
              {ui("The change could not be saved:")} {setRule.error.message}
            </p>
          )}
        </div>
        <DialogFooter>
          <Button variant="outline" onClick={onClose}>
            {ui("Cancel")}
          </Button>
          <Button onClick={save} disabled={setRule.isPending}>
            {setRule.isPending ? ui("Saving…") : ui("Save")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
