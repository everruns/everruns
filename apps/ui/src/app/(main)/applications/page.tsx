"use client";
import { useOrg } from "@/providers/org-provider";
import { useState } from "react";
import { useRouter } from "next/navigation";
import { PanelsTopLeft, Plus, ArrowUpRight, Pencil, Layers, Users } from "lucide-react";
import {
  PageContainer,
  PageBreadcrumb,
  PageMasthead,
  PageControlStrip,
  PageMain,
  SectionTabs,
  EmptyState,
} from "@/components/layout/page-layout";
import { Button, LinkButton } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  EntityCard,
  EntityCardDescription,
  EntityCardDetail,
  EntityCardFooter,
} from "@/components/ui/entity-card";
import { EntityStatus } from "@/components/ui/entity-status";
import { SearchInput } from "@/components/ui/search-input";
import { Card, CardContent } from "@/components/ui/card";
import { useApplications } from "@/hooks/use-applications";
import { createApplication, type Application } from "@/lib/api/applications";
import { useUiTranslations } from "@/providers/locale-provider";
import { usePageTitle } from "@/hooks";
export default function ApplicationsPage() {
  const ui = useUiTranslations();
  const { currentOrg } = useOrg();
  const canManage = currentOrg?.role === "owner" || currentOrg?.role === "admin";
  usePageTitle(ui("Applications"));
  const router = useRouter();
  const [status, setStatus] = useState("all");
  const [search, setSearch] = useState("");
  // Load the complete list so status counts and filters describe the same set.
  const { data, isLoading, error } = useApplications(true);
  const applications = data ?? [];
  const query = search.trim().toLocaleLowerCase();
  const visible = applications.filter(
    (app) =>
      (status === "all" || app.status === status) &&
      `${app.name} ${app.slug} ${app.description}`.toLocaleLowerCase().includes(query),
  );
  const [creating, setCreating] = useState(false),
    [name, setName] = useState(""),
    [slug, setSlug] = useState(""),
    [slugEdited, setSlugEdited] = useState(false),
    [busy, setBusy] = useState(false),
    [failure, setFailure] = useState("");
  async function create(e: React.FormEvent) {
    e.preventDefault();
    setBusy(true);
    setFailure("");
    try {
      const app = await createApplication({
        name,
        slug,
        description: "",
        config: {
          membership: "org_users",
          invites: [],
          show_in_sidebar: false,
          automations: false,
        },
        resources: [],
      });
      router.push(`/applications/${app.id}`);
    } catch (e) {
      setFailure((e as Error).message);
    } finally {
      setBusy(false);
    }
  }
  return (
    <PageContainer>
      <PageBreadcrumb items={[{ label: ui("Applications") }]} />
      <PageMasthead
        icon={<PanelsTopLeft />}
        title={ui("Applications")}
        description={ui(
          "Publish a place to work: chats, rooms and shared memory with one audience.",
        )}
        actions={
          <Button variant="accent" disabled={!canManage} onClick={() => setCreating(true)}>
            <Plus className="mr-2 size-4" />
            {ui("New application")}
          </Button>
        }
      />
      {creating && (
        <Card className="max-w-xl">
          <CardContent>
            <form onSubmit={create} className="grid gap-4">
              <h2 className="font-semibold">{ui("New application")}</h2>
              <label className="grid gap-2 text-sm">
                {ui("Name")}
                <Input
                  required
                  maxLength={120}
                  value={name}
                  onChange={(e) => {
                    setName(e.target.value);
                    if (!slugEdited)
                      setSlug(
                        e.target.value
                          .toLowerCase()
                          .replace(/[^a-z0-9]+/g, "-")
                          .replace(/-$/, ""),
                      );
                  }}
                />
              </label>
              <label className="grid gap-2 text-sm">
                {ui("URL slug")}
                <Input
                  required
                  pattern="[a-z](?:[a-z0-9]|-){1,46}[a-z0-9]"
                  value={slug}
                  onChange={(e) => {
                    setSlug(e.target.value);
                    setSlugEdited(true);
                  }}
                  placeholder="content-studio"
                />
                <span className="text-xs text-muted-foreground">
                  {ui(
                    "Unique within this organization. Set once; the default address adds a random suffix.",
                  )}
                </span>
              </label>
              <div className="flex gap-2">
                <Button type="submit" variant="accent" disabled={busy}>
                  {ui("Create application")}
                </Button>
                <Button type="button" variant="ghost" onClick={() => setCreating(false)}>
                  {ui("Cancel")}
                </Button>
              </div>
            </form>
          </CardContent>
        </Card>
      )}
      {failure && (
        <p role="alert" className="text-destructive">
          {failure}
        </p>
      )}
      <PageControlStrip className="flex flex-wrap items-center justify-between gap-4">
        <SearchInput
          type="search"
          aria-label={ui("Search applications")}
          placeholder={ui("Search applications")}
          value={search}
          onChange={(event) => setSearch(event.target.value)}
          containerClassName="w-full sm:w-72"
        />
        <SectionTabs
          aria-label={ui("Application status")}
          value={status}
          onValueChange={setStatus}
          items={[
            { value: "all", label: ui("All"), count: applications.length },
            {
              value: "published",
              label: ui("Published"),
              count: applications.filter((app) => app.status === "published").length,
            },
            {
              value: "draft",
              label: ui("Draft"),
              count: applications.filter((app) => app.status === "draft").length,
            },
            {
              value: "archived",
              label: ui("Archived"),
              count: applications.filter((app) => app.status === "archived").length,
            },
          ]}
        />
      </PageControlStrip>
      <PageMain>
        {isLoading ? (
          <p role="status">{ui("Loading...")}</p>
        ) : error ? (
          <p role="alert" className="text-destructive">
            {ui("Could not load applications")}
          </p>
        ) : applications.length === 0 ? (
          <EmptyState
            icon={<PanelsTopLeft className="size-8" />}
            title={ui("Your first application starts here")}
            description={ui("Bring your agents and resources together for a dedicated audience.")}
          />
        ) : visible.length === 0 ? (
          <EmptyState
            icon={<PanelsTopLeft className="size-8" />}
            title={ui("No applications match your filters.")}
            action={
              <Button
                variant="outline"
                onClick={() => {
                  setSearch("");
                  setStatus("all");
                }}
              >
                {ui("Clear filters")}
              </Button>
            }
          />
        ) : (
          <div className="grid gap-4 md:grid-cols-2 xl:grid-cols-3">
            {visible.map((app) => (
              <ApplicationCard key={app.id} app={app} canManage={canManage} />
            ))}
          </div>
        )}
      </PageMain>
    </PageContainer>
  );
}

function ApplicationCard({ app, canManage }: { app: Application; canManage: boolean }) {
  const ui = useUiTranslations();
  const chats = app.resources.filter((r) => r.kind === "chat").length;
  const rooms = app.resources.filter((r) => r.kind === "room").length;
  const memories = app.resources.filter((r) => r.kind === "memory").length;
  const status =
    app.status === "published" ? "Published" : app.status === "draft" ? "Draft" : "Archived";
  const audience =
    app.config.membership === "org_users"
      ? "Organization users"
      : app.config.membership === "invites"
        ? "Invited people"
        : "Anyone who signs in";
  return (
    <EntityCard
      title={app.name}
      href={`/applications/${app.id}`}
      icon={<PanelsTopLeft className="size-5 text-muted-foreground" />}
      headerActions={
        <EntityStatus
          status={app.status}
          label={status}
          tone={app.status === "published" ? "success" : "muted"}
        />
      }
      footer={
        <EntityCardFooter
          meta={<span className="break-all font-mono">{app.slug}</span>}
          actions={
            <div className="flex items-center gap-1">
              {app.status === "published" && app.public_url && (
                <LinkButton
                  href={app.public_url}
                  target="_blank"
                  rel="noopener noreferrer"
                  variant="ghost"
                  size="sm"
                >
                  <ArrowUpRight className="size-3.5" />
                  {ui("Open application")}
                </LinkButton>
              )}
              {canManage && (
                <LinkButton href={`/applications/${app.id}`} variant="ghost" size="sm">
                  <Pencil className="size-3.5" />
                  {ui("Edit")}
                </LinkButton>
              )}
            </div>
          }
        />
      }
    >
      <EntityCardDescription>
        {app.description || ui("Configure chats, rooms, memory and audience.")}
      </EntityCardDescription>
      <div className="space-y-2">
        <EntityCardDetail icon={<Layers className="size-3.5" />} label={ui("Resources")}>
          <span className="text-foreground">
            {[
              ui(chats === 1 ? "{count} Chat" : "{count} Chats", { count: chats }),
              ui(rooms === 1 ? "{count} Room" : "{count} Rooms", { count: rooms }),
              ui(memories === 1 ? "{count} Memory" : "{count} Memories", { count: memories }),
            ].join(" · ")}
          </span>
        </EntityCardDetail>
        <EntityCardDetail icon={<Users className="size-3.5" />} label={ui("Audience")}>
          <span className="text-foreground">{ui(audience)}</span>
        </EntityCardDetail>
      </div>
    </EntityCard>
  );
}
