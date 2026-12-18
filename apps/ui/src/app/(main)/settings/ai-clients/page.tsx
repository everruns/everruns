"use client";

import { useUiTranslations } from "@/providers/locale-provider";
import { usePageTitle } from "@/hooks";
import { ConnectedClientsPanel } from "@/components/connections/connected-clients-panel";

export default function AiClientsPage() {
  const ui = useUiTranslations();
  usePageTitle(ui("My AI clients"), ui("Settings"));
  return <ConnectedClientsPanel />;
}
