"use client";

import { useUiTranslations } from "@/providers/locale-provider";
import { usePageTitle } from "@/hooks";
import { OrgAiClientsPanel } from "@/components/connections/org-ai-clients-panel";
import { useOrg } from "@/providers/org-provider";

export default function OrganizationAiClientsPage() {
  const ui = useUiTranslations();
  usePageTitle(ui("AI clients"), ui("Settings"));
  const { hasRole } = useOrg();
  // The API refuses non-admins too; this only avoids a page of errors.
  if (!hasRole("admin")) {
    return <p role="alert">{ui("Only organization admins can manage AI clients.")}</p>;
  }
  return <OrgAiClientsPanel />;
}
