"use client";
import { useUiTranslations } from "@/providers/locale-provider";
import { AdminWorkloadSettings } from "@/components/organizations/workload-settings";
import Link from "next/link";

/**
 * The agent's own identity. It is created with the agent and never changes,
 * so approvals can be scoped to this agent and its reviewed revision.
 */
export function AgentServiceAccount({
  agentId,
  value,
}: {
  agentId: string;
  value?: string | null;
}) {
  const ui = useUiTranslations();
  return (
    <div className="space-y-3">
      <p className="text-sm text-muted-foreground">
        {ui("The agent acts as its own service account, created with the agent.")}
      </p>
      {value && (
        <Link className="text-sm text-primary underline" href={`/identities/${value}`}>
          {ui("Manage service account and connections")}
        </Link>
      )}
      {value && <AdminWorkloadSettings agentId={agentId} />}
    </div>
  );
}
