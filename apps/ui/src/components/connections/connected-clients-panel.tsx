"use client";

import { useLocale as useFormattingLocale, useUiTranslations } from "@/providers/locale-provider";

import { useChatPageRows } from "@/components/chat-mode/page-view-state";

// External AI clients (Claude, ChatGPT, Cursor, ...) the viewer approved to act
// as them on /mcp, with Revoke. The other direction, servers Everruns agents
// call as the viewer, is My MCP servers above it
// (knowledge/integrations/mcp-connected-clients.md). Manage narrows a client
// to read only or to some organizations.

import { useState } from "react";
import { Plug, RefreshCw } from "lucide-react";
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
import { useConnectedClients, useRevokeConnectedClient } from "@/hooks/use-connected-clients";
import { formatRelativeTime, formatShortDate } from "@/lib/formatting";
import type { ConnectedClient } from "@/lib/api/types";
import { ClientLogo } from "./ai-client-parts";
import { ConnectedClientManageDialog } from "./connected-client-manage-dialog";

// Enterprise sign-in connections (ID-JAG): the organization's identity
// provider decides their access, so they have no Manage, only Revoke.
const MANAGED_HINT =
  "Your organization's identity provider manages this connection. It comes back when the provider signs you in again; to stop it for good, ask an admin of that organization.";

export function ConnectedClientsPanel() {
  const { displayLocale } = useFormattingLocale();
  const ui = useUiTranslations();
  const clients = useConnectedClients();
  useChatPageRows(
    "Connected AI clients",
    (clients.data ?? []).map((c) => ({
      id: c.id,
      name: c.client_name,
      created_at: c.created_at,
    })),
    { loading: clients.isLoading, error: !!clients.error },
  );

  const revoke = useRevokeConnectedClient();
  const [pending, setPending] = useState<ConnectedClient | null>(null);
  const [managing, setManaging] = useState<ConnectedClient | null>(null);

  const confirmRevoke = async () => {
    if (!pending) return;
    try {
      await revoke.mutateAsync(pending.id);
      setPending(null);
    } catch {
      // Shown in the dialog through revoke.error.
    }
  };

  const askToRevoke = (client: ConnectedClient) => {
    revoke.reset();
    setPending(client);
  };

  return (
    <section id="connected-ai-clients" className="scroll-mt-6">
      <div className="mb-4">
        <h2 className="text-xl font-semibold">{ui("My AI clients")}</h2>
        <p className="text-sm text-muted-foreground">
          {ui(
            "Apps like Claude, ChatGPT and Cursor that you approved to use Everruns MCP as you. Choose what each may do and in which organizations.",
          )}
        </p>
        <Button
          className="mt-3"
          variant="outline"
          size="sm"
          disabled={clients.isFetching}
          onClick={() => void clients.refetch()}
        >
          <RefreshCw className="size-4" /> {ui("Refresh connections")}
        </Button>
      </div>
      <QueryStateWrapper
        isLoading={clients.isLoading}
        error={clients.error}
        data={clients.data ?? []}
        errorMessagePrefix="Failed to load your connected AI clients"
        loadingSkeleton={<Skeleton className="h-32 w-full" />}
        emptyState={
          <EmptyState
            icon={<Plug />}
            title={ui("No connected AI clients")}
            description={ui(
              "When you approve an AI client to use Everruns MCP, it appears here and you can disconnect it.",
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
                  <TableHead>{ui("Redirects to")}</TableHead>
                  <TableHead>{ui("Approved")}</TableHead>
                  <TableHead>{ui("Last used")}</TableHead>
                  <TableHead>{ui("Access")}</TableHead>
                  <TableHead className="text-right">{ui("Actions")}</TableHead>
                </TableRow>
              </TableHeader>
              <TableBody>
                {items.map((client) => (
                  <TableRow key={client.id}>
                    <TableCell>
                      <div className="flex items-center gap-2">
                        <ClientLogo logo={client.logo} name={client.client_name} />
                        <div className="min-w-0">
                          <div className="font-medium">
                            {client.client_uri ? (
                              <a
                                href={client.client_uri}
                                target="_blank"
                                rel="noopener noreferrer"
                                className="hover:underline"
                              >
                                {client.client_name}
                              </a>
                            ) : (
                              client.client_name
                            )}
                          </div>
                          {client.metadata_document_host && (
                            <div className="text-xs text-muted-foreground">
                              {ui("Verified by")}{" "}
                              <span className="font-mono">{client.metadata_document_host}</span>
                            </div>
                          )}
                        </div>
                      </div>
                    </TableCell>
                    <TableCell className="font-mono text-xs">
                      {client.redirect_hosts.length > 0 ? client.redirect_hosts.join(", ") : "—"}
                    </TableCell>
                    <TableCell>{formatShortDate(client.created_at, displayLocale)}</TableCell>
                    <TableCell>
                      {client.last_used_at
                        ? formatRelativeTime(client.last_used_at, displayLocale)
                        : ui("Never")}
                    </TableCell>
                    <TableCell>
                      <div className="flex flex-wrap gap-1">
                        <Badge variant="outline">
                          {client.access === "read_only" ? ui("Read only") : ui("Read and run")}
                        </Badge>
                        {client.all_organizations ? (
                          <Badge variant="outline">{ui("All organizations")}</Badge>
                        ) : (
                          <Badge variant="outline">
                            {ui("{count} organizations", {
                              count: client.organizations.filter((org) => org.selected).length,
                            })}
                          </Badge>
                        )}
                        {client.managed_by && (
                          <Badge variant="secondary" title={ui(MANAGED_HINT)}>
                            {ui("Managed by {provider}", { provider: client.managed_by })}
                          </Badge>
                        )}
                        {client.organizations
                          .filter((org) => org.refused_because)
                          .map((org) => (
                            <Badge
                              key={org.id}
                              variant="destructive"
                              title={org.refused_because ?? undefined}
                            >
                              {ui("Blocked in {org}", { org: org.name })}
                            </Badge>
                          ))}
                      </div>
                    </TableCell>
                    <TableCell className="space-x-2 text-right">
                      {!client.managed_by && (
                        <Button
                          variant="outline"
                          size="sm"
                          onClick={() => {
                            setManaging(client);
                          }}
                        >
                          {ui("Manage")}
                        </Button>
                      )}
                      <Button variant="outline" size="sm" onClick={() => askToRevoke(client)}>
                        {ui("Revoke")}
                      </Button>
                    </TableCell>
                  </TableRow>
                ))}
              </TableBody>
            </Table>
          </div>
        )}
      </QueryStateWrapper>
      {managing && (
        <ConnectedClientManageDialog
          key={managing.id}
          client={managing}
          onClose={() => setManaging(null)}
        />
      )}
      <Dialog
        open={pending !== null}
        onOpenChange={(open) => {
          if (!open) setPending(null);
        }}
      >
        <DialogContent chatProtected="Revoke client access">
          <DialogHeader>
            <DialogTitle>
              {ui("Disconnect")} {pending?.client_name}?
            </DialogTitle>
            <DialogDescription>
              <span className="font-medium">{pending?.client_name}</span>{" "}
              {ui(
                "will lose access to Everruns within a minute. To use it again, you will need to approve it again.",
              )}
            </DialogDescription>
          </DialogHeader>
          {revoke.error && (
            <p className="text-sm text-destructive">
              {ui("The client could not be disconnected:")} {revoke.error.message}
            </p>
          )}
          <DialogFooter>
            <Button variant="outline" onClick={() => setPending(null)}>
              {ui("Cancel")}
            </Button>
            <Button variant="destructive" onClick={confirmRevoke} disabled={revoke.isPending}>
              {revoke.isPending ? ui("Revoking…") : ui("Revoke")}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </section>
  );
}
