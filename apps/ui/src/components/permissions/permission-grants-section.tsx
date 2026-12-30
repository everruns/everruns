"use client";

// What people allowed agents to do from chats, with a way to take it back.
// A grant is taken back, never deleted: the record stays for the audit trail.

import { useUiTranslations } from "@/providers/locale-provider";
import { Button } from "@/components/ui/button";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import { usePermissionGrants, useRevokePermissionGrant } from "@/hooks/use-permissions";
import { SCOPE_LABELS, type PermissionGrant } from "@/lib/api/permissions";

export function PermissionGrantsSection({ agentId, mine }: { agentId?: string; mine?: boolean }) {
  const ui = useUiTranslations();
  const { data: grants, error, isLoading } = usePermissionGrants({ agentId, mine });
  const revoke = useRevokePermissionGrant();

  const covers = (grant: PermissionGrant) => {
    if (grant.granted_for) {
      return ui("{name} only", { name: grant.granted_for_name ?? grant.granted_for });
    }
    return grant.approved_by_name
      ? ui("This agent, whoever asks. Allowed by {name}", { name: grant.approved_by_name })
      : ui("This agent, whoever asks");
  };

  return (
    <section
      aria-label={mine ? ui("What I allowed") : ui("Allowed by people")}
      className="space-y-4 border bg-card px-5 py-5"
    >
      <div>
        <h2 className="font-semibold">{mine ? ui("What I allowed") : ui("Allowed by people")}</h2>
        <p className="text-sm text-muted-foreground">
          {ui("Given from a chat when an agent asked. Taking one back works from its next action.")}
        </p>
      </div>
      {error ? (
        <p role="alert" className="text-sm text-destructive">
          {ui("Could not load what people allowed.")}
        </p>
      ) : isLoading ? null : !grants?.length ? (
        <p className="text-sm text-muted-foreground">{ui("Nothing yet.")}</p>
      ) : (
        <div className="overflow-x-auto">
          <Table className="min-w-[560px]">
            <TableHeader>
              <TableRow>
                <TableHead>{ui("What")}</TableHead>
                {mine && <TableHead>{ui("Agent")}</TableHead>}
                <TableHead>{ui("For")}</TableHead>
                <TableHead>{ui("Until")}</TableHead>
                <TableHead>
                  <span className="sr-only">{ui("Actions")}</span>
                </TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {grants.map((grant) => (
                <TableRow key={grant.id}>
                  <TableCell>
                    <div className="text-sm">{ui(grant.title)}</div>
                    {grant.target && (
                      <div className="text-xs text-muted-foreground">{grant.target.id}</div>
                    )}
                  </TableCell>
                  {mine && <TableCell className="text-sm">{grant.agent_name ?? "-"}</TableCell>}
                  <TableCell className="text-sm">{covers(grant)}</TableCell>
                  <TableCell className="text-sm">{ui(SCOPE_LABELS[grant.scope])}</TableCell>
                  <TableCell className="text-right">
                    <Button
                      variant="ghost"
                      size="sm"
                      disabled={revoke.isPending}
                      onClick={() => revoke.mutate(grant.id)}
                    >
                      {ui("Revoke")}
                    </Button>
                  </TableCell>
                </TableRow>
              ))}
            </TableBody>
          </Table>
        </div>
      )}
      {revoke.error && (
        <p role="alert" className="text-sm text-destructive">
          {revoke.error.message}
        </p>
      )}
    </section>
  );
}
