"use client";
import { useUiTranslations } from "@/providers/locale-provider";
import Link from "next/link";

/**
 * The agent's own identity. It is created with the agent and never changes,
 * so this only links to where its connections are managed.
 */
export function AgentServiceAccount({
  value,
}: {
  agentId: string;
  value?: string | null;
}) {
  const ui = useUiTranslations();
  return (
    <div className="space-y-3">
      <p className="text-sm text-muted-foreground">
        {ui(
          "The agent acts as its own service account, created with the agent.",
        )}
      </p>
      {value && (
        <Link
          className="text-sm text-primary underline"
          href={`/virtual-users/${value}`}
        >
          {ui("Manage service account and connections")}
        </Link>
      )}
    </div>
  );
}
