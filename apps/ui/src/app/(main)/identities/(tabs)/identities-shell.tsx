"use client";

// Identities: the people who talk to agents (Actors) and the role sets that
// say what they may ask for (Roles). Each tab is its own path (`/identities`,
// `/identities/roles`); the shell is the tabs' layout.

import { useUiTranslations } from "@/providers/locale-provider";
import type { ReactNode } from "react";
import { usePathname } from "next/navigation";
import { Plus, ShieldCheck, Users } from "lucide-react";
import { VirtualUserIcon } from "@/components/icons/facet-icons";
import { LinkButton } from "@/components/ui/button";
import { PageBreadcrumb, PageContainer, PageMasthead, SectionTabs } from "@/components/layout";
import { useRoleSets } from "@/hooks/use-roles";
import { tabFromPath, tabHref } from "@/lib/tab-routes";

const TABS = ["actors", "roles"] as const;
type Tab = (typeof TABS)[number];
const tabPath = (tab: Tab) => tabHref("/identities", tab, "actors");

const DESCRIPTIONS: Record<Tab, string> = {
  actors:
    "People who talk to your agents from Slack, GitHub, chat and the API: their profiles, connections and roles. Org membership is not changed.",
  roles:
    "Role sets say who may give an agent work, approve its restricted tools and assign roles. Each agent picks one set.",
};

export function IdentitiesShell({ children }: { children: ReactNode }) {
  const ui = useUiTranslations();
  const tab = tabFromPath(usePathname(), "/identities", TABS, "actors");
  const sets = useRoleSets();

  const tabs = [
    {
      value: "actors",
      href: tabPath("actors"),
      label: ui("Actors"),
      icon: <Users className="icon-sharp size-3.5" />,
    },
    {
      value: "roles",
      href: tabPath("roles"),
      label: ui("Roles"),
      icon: <ShieldCheck className="icon-sharp size-3.5" />,
      count: sets.data?.length,
    },
  ];

  return (
    <PageContainer>
      <PageBreadcrumb items={[{ label: ui("Identities") }]} />
      <PageMasthead
        icon={<VirtualUserIcon />}
        title={ui("Identities")}
        description={ui(DESCRIPTIONS[tab])}
        actions={
          tab === "actors" ? (
            <LinkButton variant="accent" href="/identities/new">
              <Plus className="size-4" />
              {ui("New actor")}
            </LinkButton>
          ) : undefined
        }
      />
      <SectionTabs aria-label={ui("Identities sections")} value={tab} items={tabs} />
      {children}
    </PageContainer>
  );
}
