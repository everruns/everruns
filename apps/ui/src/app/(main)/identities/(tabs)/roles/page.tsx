"use client";

import { useUiTranslations } from "@/providers/locale-provider";
import { usePageTitle } from "@/hooks";
import { PageMain } from "@/components/layout";
import { RoleSetsPanel } from "@/components/roles/role-sets-panel";

export default function RolesPage() {
  const ui = useUiTranslations();
  usePageTitle(ui("Roles"), ui("Identities"));
  return (
    <PageMain>
      <RoleSetsPanel />
    </PageMain>
  );
}
