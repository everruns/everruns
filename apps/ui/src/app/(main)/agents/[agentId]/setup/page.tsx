"use client";

import { useLocale as useDisplayLocale, useUiTranslations } from "@/providers/locale-provider";

import { use } from "react";
import { useSearchParams } from "next/navigation";
import { useAgent } from "@/hooks/use-agents";
import { usePageTitle } from "@/hooks";
import { AgentTemplateSetup } from "@/components/agents/agent-template-setup";
import { AgentPackageSetup } from "@/components/agents/agent-package-setup";
import { PageContainer, PageMasthead, BackLink } from "@/components/layout";
import { getDisplayName } from "@/lib/entity-lifecycle";

/// Resume saved package setup, retaining legacy example setup URLs.
export default function AgentSetupPage({ params }: { params: Promise<{ agentId: string }> }) {
  const { displayLocale } = useDisplayLocale();
  const ui = useUiTranslations();
  const { agentId } = use(params);
  const template = useSearchParams()?.get("template") ?? "";
  const { data: agent, isLoading } = useAgent(agentId);
  // Cached clients can still attach a legacy query to a persisted installation.
  const packageSetup = agent?.tags.some(
    (tag) => tag === "setup:pending" || tag === "setup:adopted",
  );
  usePageTitle(ui("Set up"), ui("Agents"));

  return (
    <PageContainer>
      <BackLink href={`/agents/${agentId}`}>{ui("Back to agent")}</BackLink>
      <PageMasthead
        title={
          agent
            ? ui("Set up {value0}", { value0: getDisplayName(agent, displayLocale) })
            : ui("Set up agent")
        }
      />
      <div className="max-w-2xl">
        {template && isLoading ? (
          <p className="text-muted-foreground">{ui("Loading…")}</p>
        ) : template && !packageSetup ? (
          <AgentTemplateSetup agentId={agentId} templateName={template} />
        ) : (
          <AgentPackageSetup agentId={agentId} />
        )}
      </div>
    </PageContainer>
  );
}
