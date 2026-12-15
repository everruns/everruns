"use client";

import { useUiTranslations } from "@/providers/locale-provider";
import { z } from "zod";
import { usePageSettingsDraft } from "@/components/chat-mode/use-page-settings-draft";
import { useTextPageFormDraft } from "@/components/chat-mode/use-text-page-form-draft";

import { ScopedCredentialsPanel } from "@/components/credentials/scoped-credentials-panel";
import { OrganizationIcon } from "@/components/icons/facet-icons";
import { useEffect, useRef, useState } from "react";
import { useRouter } from "next/navigation";
import { AlertCircle, Check, Loader2, Plus } from "lucide-react";
import { ModelPicker } from "@/components/models/model-picker";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card } from "@/components/ui/card";
import { CopyButton } from "@/components/ui/copy-button";
import { EntityIdentity } from "@/components/ui/entity-identity";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Skeleton } from "@/components/ui/skeleton";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import { HarnessSelect } from "@/components/harnesses/harness-select";
import { EgressAllowlistSettings } from "@/components/organizations/egress-allowlist-settings";
import { AdminWorkloadSettings } from "@/components/organizations/workload-settings";
import { QualityMonitoringSettings } from "@/components/organizations/quality-monitoring-settings";
import { EverrunsGitHubAppSettings } from "@/components/organizations/everruns-github-app-settings";
import {
  useCreateOrganization,
  useOrganization,
  useUpdateOrganization,
} from "@/hooks/use-organizations";
import { useHarnesses, usePageTitle } from "@/hooks";
import { useOrg } from "@/providers/org-provider";
import { cn } from "@/lib/utils";
import { ApiError } from "@/lib/api/client";
import type { OrgRole } from "@/lib/api/types";

const ROLE_LABELS: Record<OrgRole, string> = {
  owner: "Owner",
  admin: "Admin",
  member: "Member",
};

type SettingsGroupKey = "identity" | "models" | "harnesses";
type AutoSaveState = "idle" | "dirty" | "saving" | "saved" | "error";

interface GroupSaveState {
  state: AutoSaveState;
  error: string | null;
}

interface OrganizationDraft {
  name: string;
  defaultModelId: string;
  defaultHarnessId: string;
  baseHarnessId: string;
}

const CONTROL_CLASS_NAME = "w-full";
const AUTOSAVE_DELAY_MS = 700;
const settingsSchema = z.strictObject({
  name: z.string(),
  default_model_id: z.string(),
  default_harness_id: z.string(),
  base_harness_id: z.string(),
});
const INITIAL_SAVE_STATES: Record<SettingsGroupKey, GroupSaveState> = {
  identity: { state: "idle", error: null },
  models: { state: "idle", error: null },
  harnesses: { state: "idle", error: null },
};

export default function OrganizationPage() {
  const ui = useUiTranslations();
  usePageTitle(ui("Organization"), ui("Settings"));
  const router = useRouter();
  const { currentOrg, organizations, setCurrentOrg, hasRole } = useOrg();
  const { data: organization, isLoading, error } = useOrganization();
  const { data: harnesses = [] } = useHarnesses();
  const updateOrganization = useUpdateOrganization();
  const createOrganization = useCreateOrganization();
  // Backend gate: PATCH /v1/platform/orgs/:org is admin-only
  // (`is_org_admin_of_public_db`, crates/server/src/api/organizations/mod.rs). Members
  // used to get editable controls that always failed with 403, so the UI mirrors
  // that check and renders read-only instead.
  const canManage = hasRole("admin");
  const genericHarnessId = harnesses.find((h) => h.name === "Generic")?.id || "";
  const baseHarnessFallbackId = harnesses.find((h) => h.name === "Base")?.id || "";
  const organizationId = organization?.id;
  const organizationName = organization?.name;
  const organizationDefaultModelId = organization?.default_model_id || "";
  const organizationDefaultHarnessId = organization?.default_harness_id || genericHarnessId;
  const organizationBaseHarnessId = organization?.base_harness_id || baseHarnessFallbackId;

  const [legacyName, setName] = useState("");
  const [legacyDefaultModelId, setDefaultModelId] = useState("");
  const [legacyDefaultHarnessId, setDefaultHarnessId] = useState("");
  const [legacyBaseHarnessId, setBaseHarnessId] = useState("");
  const [saveStates, setSaveStates] = useState(INITIAL_SAVE_STATES);
  const [createDialogOpen, setCreateDialogOpen] = useState(false);
  const [newOrgName, setNewOrgName] = useState("");

  const settings = usePageSettingsDraft({
    schema: settingsSchema,
    values: {
      name: organizationName ?? "",
      default_model_id: organizationDefaultModelId,
      default_harness_id: organizationDefaultHarnessId,
      base_harness_id: organizationBaseHarnessId,
    },
    entityType: "organization",
    entityId: organizationId,
    label: ui("Organization settings"),
    enabled: !!organizationId,
    writable: canManage && !!organizationId && !updateOrganization.isPending,
    save: async (values) => {
      if (!values.name.trim() || !values.default_harness_id || !values.base_harness_id)
        throw new Error("Name and harness defaults are required.");
      // Displayed harness fallbacks are not explicit settings. A name-only
      // Save must leave those implicit defaults and other untouched fields alone.
      await updateOrganization.mutateAsync({
        ...(values.name.trim() !== organizationName ? { name: values.name.trim() } : {}),
        ...(values.default_model_id !== organizationDefaultModelId
          ? { default_model_id: values.default_model_id || null }
          : {}),
        ...(values.default_harness_id !== organizationDefaultHarnessId
          ? { default_harness_id: values.default_harness_id }
          : {}),
        ...(values.base_harness_id !== organizationBaseHarnessId
          ? { base_harness_id: values.base_harness_id }
          : {}),
      });
    },
  });
  const name = settings.adopted ? settings.values.name : legacyName;
  const defaultModelId = settings.adopted ? settings.values.default_model_id : legacyDefaultModelId;
  const defaultHarnessId = settings.adopted
    ? settings.values.default_harness_id
    : legacyDefaultHarnessId;
  const baseHarnessId = settings.adopted ? settings.values.base_harness_id : legacyBaseHarnessId;
  const createDraft = useTextPageFormDraft({
    fields: ["name"],
    values: { name: newOrgName },
    entityType: "organization",
    label: ui("Create organization"),
    formId: "create",
    priority: 30,
    enabled: createDialogOpen,
    baseline: "new",
    dirty: !!newOrgName,
    writable: !createOrganization.isPending,
    apply: (values) => setNewOrgName(values.name),
  });

  const draftRef = useRef<OrganizationDraft>({
    name: "",
    defaultModelId: "",
    defaultHarnessId: "",
    baseHarnessId: "",
  });
  const saveTimersRef = useRef<Partial<Record<SettingsGroupKey, ReturnType<typeof setTimeout>>>>(
    {},
  );
  const saveVersionsRef = useRef<Record<SettingsGroupKey, number>>({
    identity: 0,
    models: 0,
    harnesses: 0,
  });
  useEffect(() => {
    if (!settings.adopted) return;
    for (const group of Object.keys(saveTimersRef.current) as SettingsGroupKey[]) {
      clearTimeout(saveTimersRef.current[group]);
      delete saveTimersRef.current[group];
      saveVersionsRef.current[group] += 1;
    }
  }, [settings.adopted]);
  const loadedOrganizationIdRef = useRef<string | undefined>(undefined);

  useEffect(() => {
    if (
      !organizationId ||
      !organizationName ||
      loadedOrganizationIdRef.current === organizationId
    ) {
      return;
    }

    for (const group of Object.keys(saveTimersRef.current) as SettingsGroupKey[]) {
      clearTimeout(saveTimersRef.current[group]);
      delete saveTimersRef.current[group];
    }
    for (const group of Object.keys(saveVersionsRef.current) as SettingsGroupKey[]) {
      saveVersionsRef.current[group] += 1;
    }
    loadedOrganizationIdRef.current = organizationId;

    setName(organizationName);
    setDefaultModelId(organizationDefaultModelId);
    setDefaultHarnessId(organizationDefaultHarnessId);
    setBaseHarnessId(organizationBaseHarnessId);
    const draft = {
      name: organizationName,
      defaultModelId: organizationDefaultModelId,
      defaultHarnessId: organizationDefaultHarnessId,
      baseHarnessId: organizationBaseHarnessId,
    };

    draftRef.current = draft;
    setSaveStates(INITIAL_SAVE_STATES);
  }, [
    organizationId,
    organizationName,
    organizationDefaultModelId,
    organizationDefaultHarnessId,
    organizationBaseHarnessId,
  ]);

  useEffect(() => {
    const saveTimers = saveTimersRef.current;
    const saveVersions = saveVersionsRef.current;
    return () => {
      for (const group of Object.keys(saveTimers) as SettingsGroupKey[]) {
        clearTimeout(saveTimers[group]);
        saveVersions[group] += 1;
      }
    };
  }, []);

  const setDraft = (nextDraft: OrganizationDraft) => {
    draftRef.current = nextDraft;
    setName(nextDraft.name);
    setDefaultModelId(nextDraft.defaultModelId);
    setDefaultHarnessId(nextDraft.defaultHarnessId);
    setBaseHarnessId(nextDraft.baseHarnessId);
  };

  const scheduleAutoSave = (group: SettingsGroupKey, nextDraft: OrganizationDraft) => {
    if (!canManage) return;
    draftRef.current = nextDraft;
    saveVersionsRef.current[group] += 1;
    const saveVersion = saveVersionsRef.current[group];

    setSaveStates((current) => ({
      ...current,
      [group]: { state: "dirty", error: null },
    }));

    if (saveTimersRef.current[group]) {
      clearTimeout(saveTimersRef.current[group]);
    }

    if (
      (group === "identity" && !nextDraft.name.trim()) ||
      (group === "harnesses" && (!nextDraft.defaultHarnessId || !nextDraft.baseHarnessId))
    ) {
      return;
    }

    saveTimersRef.current[group] = setTimeout(async () => {
      delete saveTimersRef.current[group];
      setSaveStates((current) => ({
        ...current,
        [group]: { state: "saving", error: null },
      }));

      const payload =
        group === "identity"
          ? { name: nextDraft.name.trim() }
          : group === "models"
            ? { default_model_id: nextDraft.defaultModelId || null }
            : {
                default_harness_id: nextDraft.defaultHarnessId,
                base_harness_id: nextDraft.baseHarnessId,
              };

      try {
        await updateOrganization.mutateAsync(payload);

        if (saveVersionsRef.current[group] !== saveVersion) {
          return;
        }

        if (group === "identity") {
          setDraft({ ...draftRef.current, name: nextDraft.name.trim() });
        }
        setSaveStates((current) => ({
          ...current,
          [group]: { state: "saved", error: null },
        }));
      } catch (err) {
        if (saveVersionsRef.current[group] !== saveVersion) {
          return;
        }

        setSaveStates((current) => ({
          ...current,
          [group]: {
            state: "error",
            error: getOrganizationSaveError(err),
          },
        }));
      }
    }, AUTOSAVE_DELAY_MS);
  };

  const handleNameChange = (e: React.ChangeEvent<HTMLInputElement>) => {
    const nextName = e.target.value;
    if (settings.adopted) {
      settings.setValues({ ...settings.values, name: nextName });
      return;
    }
    const nextDraft = { ...draftRef.current, name: nextName };
    setName(nextName);
    scheduleAutoSave("identity", nextDraft);
  };

  const handleKeyDown = (e: React.KeyboardEvent<HTMLInputElement>) => {
    if (settings.adopted) return;
    if (e.key === "Enter" && saveTimersRef.current.identity) {
      clearTimeout(saveTimersRef.current.identity);
      delete saveTimersRef.current.identity;
      scheduleAutoSave("identity", draftRef.current);
    }
  };

  const handleCreateOrg = async (e: React.FormEvent) => {
    e.preventDefault();
    if (createDraft.blocked || !newOrgName.trim()) return;

    const org = await createOrganization.mutateAsync({
      name: newOrgName.trim(),
    });
    setCurrentOrg({ public_id: org.id, name: org.name, role: "owner" });
    setNewOrgName("");
    setCreateDialogOpen(false);
    router.push(`/orgs/${org.id}/setup`);
  };

  return (
    <div className="space-y-8">
      <section>
        <div className="mb-6">
          <h2 className="text-xl font-semibold">{ui("Organization")}</h2>
          <p className="text-sm text-muted-foreground">
            {ui("Manage organization-level defaults and identity.")}
          </p>
        </div>

        {settings.controls}

        {error ? (
          <Card className="p-8 text-center">
            <AlertCircle className="h-12 w-12 mx-auto text-destructive mb-4" />
            <h3 className="text-lg font-medium mb-2">{ui("Failed to load organization")}</h3>
            <p className="text-muted-foreground">{error.message}</p>
          </Card>
        ) : isLoading ? (
          <Card className="p-6">
            <div className="space-y-6">
              <div className="space-y-2">
                <Skeleton className="h-4 w-24" />
                <Skeleton className="h-10 w-full" />
              </div>
              <div className="space-y-2">
                <Skeleton className="h-4 w-32" />
                <Skeleton className="h-10 w-full" />
              </div>
              <div className="space-y-2">
                <Skeleton className="h-4 w-28" />
                <Skeleton className="h-10 w-full" />
              </div>
            </div>
          </Card>
        ) : (
          <div className="space-y-6">
            {!canManage && (
              <Card className="flex items-start gap-3 border-warning/30 bg-warning/5 p-4 text-sm">
                <AlertCircle className="mt-0.5 h-4 w-4 shrink-0 text-warning" />
                <p>
                  {ui(
                    "Only organization owners and admins can change these settings. You have read-only access as a member.",
                  )}
                </p>
              </Card>
            )}
            <SettingsGroup
              title={ui("Identity")}
              description={ui("Name and stable identifier for this organization.")}
              status={canManage ? <AutoSaveBadge saveState={saveStates.identity} /> : null}
              error={saveStates.identity.error}
            >
              <SettingsRow
                label={ui("Organization name")}
                description={ui(
                  "Shown in navigation, resource ownership, and member-facing views.",
                )}
                htmlFor="org-name"
              >
                <Input
                  id="org-name"
                  value={name}
                  onChange={handleNameChange}
                  onKeyDown={handleKeyDown}
                  placeholder={ui("Organization name")}
                  readOnly={!canManage || settings.pending}
                  className={cn(CONTROL_CLASS_NAME, !canManage && "bg-muted")}
                />
              </SettingsRow>

              <SettingsRow
                label={ui("Organization ID")}
                description={ui("Use this ID when making API calls scoped to this organization.")}
                htmlFor="org-id"
              >
                <div className="flex items-center gap-2">
                  <Input
                    id="org-id"
                    value={organization?.id || currentOrg?.public_id || ""}
                    readOnly
                    className="w-full font-mono text-sm bg-muted"
                  />
                  <CopyButton
                    value={organization?.id || currentOrg?.public_id || ""}
                    label={ui("Copy ID: {value0}", {
                      value0: organization?.id || currentOrg?.public_id || "",
                    })}
                    kind="id"
                  />
                </div>
              </SettingsRow>
            </SettingsGroup>

            <SettingsGroup
              title={ui("Models")}
              description={ui(
                "Default for agents and sessions without an explicit model. Everruns Chat has its own selection in Chat settings.",
              )}
              status={canManage ? <AutoSaveBadge saveState={saveStates.models} /> : null}
              error={saveStates.models.error}
            >
              <SettingsRow
                label={ui("Default model")}
                description={ui("Leave empty to use the platform default, GPT-6.2 Sol.")}
                htmlFor="default-model"
              >
                <ModelPicker
                  id="default-model"
                  organizationDefault
                  value={defaultModelId}
                  onChange={(value) => {
                    if (settings.adopted) {
                      settings.setValues({ ...settings.values, default_model_id: value });
                      return;
                    }
                    const nextDraft = { ...draftRef.current, defaultModelId: value };
                    setDefaultModelId(value);
                    scheduleAutoSave("models", nextDraft);
                  }}
                  placeholder={ui("Platform default · GPT-6 Luna")}
                  disabled={!canManage || settings.pending}
                  className={CONTROL_CLASS_NAME}
                />
              </SettingsRow>
            </SettingsGroup>

            <SettingsGroup
              title={ui("Harnesses")}
              description={ui(
                "Harness fallbacks applied when Sessions do not set their own runtime Sandbox.",
              )}
              status={canManage ? <AutoSaveBadge saveState={saveStates.harnesses} /> : null}
              error={saveStates.harnesses.error}
            >
              <SettingsRow
                label={ui("Default harness")}
                description={ui(
                  "Used as the normal starting harness in the UI. New orgs default this to Generic.",
                )}
                htmlFor="default-harness"
              >
                <HarnessSelect
                  id="default-harness"
                  value={defaultHarnessId}
                  onValueChange={(value) => {
                    if (settings.adopted) {
                      settings.setValues({ ...settings.values, default_harness_id: value });
                      return;
                    }
                    const nextDraft = { ...draftRef.current, defaultHarnessId: value };
                    setDefaultHarnessId(value);
                    scheduleAutoSave("harnesses", nextDraft);
                  }}
                  placeholder={ui("Select default harness")}
                  disabled={!canManage || settings.pending}
                  className={CONTROL_CLASS_NAME}
                />
              </SettingsRow>

              <SettingsRow
                label={ui("Base harness")}
                description={ui(
                  "Used only when a session starts without an explicit harness. New orgs default this to Base.",
                )}
                htmlFor="base-harness"
              >
                <HarnessSelect
                  id="base-harness"
                  value={baseHarnessId}
                  onValueChange={(value) => {
                    if (settings.adopted) {
                      settings.setValues({ ...settings.values, base_harness_id: value });
                      return;
                    }
                    const nextDraft = { ...draftRef.current, baseHarnessId: value };
                    setBaseHarnessId(value);
                    scheduleAutoSave("harnesses", nextDraft);
                  }}
                  placeholder={ui("Select base harness")}
                  disabled={!canManage || settings.pending}
                  className={CONTROL_CLASS_NAME}
                />
              </SettingsRow>

              {harnesses.length === 0 && (
                <div className="px-5 pb-4 text-xs text-muted-foreground">
                  {ui("Harnesses will appear after org init.")}
                </div>
              )}
            </SettingsGroup>

            <EgressAllowlistSettings />
            <AdminWorkloadSettings />
            {organization && (
              <QualityMonitoringSettings
                key={organization.id}
                organization={organization}
                canManage={canManage}
              />
            )}

            {canManage && <EverrunsGitHubAppSettings />}
            {canManage && (
              <ScopedCredentialsPanel owner={{ scope: "organization", usage: "service" }} />
            )}
          </div>
        )}
      </section>

      <section>
        <div className="mb-6 flex flex-col items-stretch gap-3 xl:flex-row xl:items-center xl:justify-between">
          <div>
            <h2 className="text-xl font-semibold">{ui("Organizations")}</h2>
            <p className="text-sm text-muted-foreground">
              {ui("All organizations you are a member of.")}
            </p>
          </div>
          <Button className="w-full xl:w-auto" onClick={() => setCreateDialogOpen(true)}>
            <Plus className="h-4 w-4 mr-2" />
            {ui("Create Organization")}
          </Button>
        </div>

        {organizations.length === 0 ? (
          <Card className="p-8 text-center">
            <OrganizationIcon className="h-12 w-12 mx-auto text-muted-foreground mb-4" />
            <h3 className="text-lg font-medium mb-2">{ui("No organizations")}</h3>
            <p className="text-muted-foreground">
              {ui("Create an organization to start managing shared resources.")}
            </p>
          </Card>
        ) : (
          <Card className="overflow-hidden">
            <div className="overflow-x-auto">
              <Table aria-label={ui("Organizations")} className="min-w-[42rem]">
                <TableHeader>
                  <TableRow>
                    <TableHead>{ui("Organization")}</TableHead>
                    <TableHead>{ui("Role")}</TableHead>
                    <TableHead>{ui("Status")}</TableHead>
                    <TableHead className="text-right">{ui("Actions")}</TableHead>
                  </TableRow>
                </TableHeader>
                <TableBody>
                  {organizations.map((org) => {
                    const isCurrent = currentOrg?.public_id === org.public_id;
                    return (
                      <TableRow key={org.public_id} data-state={isCurrent ? "selected" : undefined}>
                        <TableCell className="font-medium">
                          <EntityIdentity value={org.public_id}>{org.name}</EntityIdentity>
                        </TableCell>
                        <TableCell>{ROLE_LABELS[org.role]}</TableCell>
                        <TableCell>
                          {isCurrent ? (
                            <Badge variant="accent">
                              <Check className="h-3 w-3" />
                              {ui("Current")}
                            </Badge>
                          ) : (
                            <span className="text-muted-foreground">{ui("Available")}</span>
                          )}
                        </TableCell>
                        <TableCell className="text-right">
                          <Button
                            variant="outline"
                            size="sm"
                            disabled={isCurrent}
                            aria-label={ui("Switch to {value0}", { value0: org.name })}
                            onClick={() => setCurrentOrg(org)}
                          >
                            {ui("Switch")}
                          </Button>
                        </TableCell>
                      </TableRow>
                    );
                  })}
                </TableBody>
              </Table>
            </div>
          </Card>
        )}
      </section>

      <Dialog open={createDialogOpen} onOpenChange={setCreateDialogOpen}>
        <DialogContent>
          <DialogHeader>
            <DialogTitle>{ui("Create Organization")}</DialogTitle>
            <DialogDescription>
              {ui("Create a new organization. You will be added as a member automatically.")}
            </DialogDescription>
          </DialogHeader>
          <form onSubmit={handleCreateOrg} className="space-y-4">
            {createDraft.notice}
            <div className="space-y-2">
              <Label htmlFor="new-org-name">{ui("Name")}</Label>
              <Input
                id="new-org-name"
                value={newOrgName}
                onChange={(e) => setNewOrgName(e.target.value)}
                placeholder={ui("Organization name")}
                required
              />
            </div>
            {createOrganization.isError && (
              <p className="text-sm text-destructive">
                {ui("Failed to create:")} {createOrganization.error.message}
              </p>
            )}
            <DialogFooter>
              <Button type="button" variant="outline" onClick={() => setCreateDialogOpen(false)}>
                {ui("Cancel")}
              </Button>
              <Button type="submit" disabled={createOrganization.isPending || !newOrgName.trim()}>
                {createOrganization.isPending ? ui("Creating...") : ui("Create")}
              </Button>
            </DialogFooter>
          </form>
        </DialogContent>
      </Dialog>
    </div>
  );
}

function getOrganizationSaveError(error: unknown): string {
  if (error instanceof ApiError) {
    return error.message;
  }
  if (error instanceof TypeError) {
    return "Unable to reach the server";
  }
  return "Could not save this setting";
}

function SettingsGroup({
  title,
  description,
  status,
  error,
  children,
}: {
  title: string;
  description: string;
  status: React.ReactNode;
  error: string | null;
  children: React.ReactNode;
}) {
  const headingId = `organization-settings-${title.toLowerCase()}`;
  return (
    <section aria-labelledby={headingId}>
      <div className="mb-3 flex items-start justify-between gap-4">
        <div>
          <h3 id={headingId} className="text-sm font-semibold text-foreground">
            {title}
          </h3>
          <p className="mt-1 text-sm text-muted-foreground">{description}</p>
        </div>
        {status}
      </div>
      <Card className="overflow-hidden p-0 gap-0">{children}</Card>
      {error && (
        <p role="alert" className="mt-2 text-sm text-destructive">
          {error}
        </p>
      )}
    </section>
  );
}

function SettingsRow({
  label,
  description,
  htmlFor,
  children,
}: {
  label: string;
  description: string;
  htmlFor: string;
  children: React.ReactNode;
}) {
  return (
    <div className="grid gap-3 border-b px-5 py-4 last:border-b-0 xl:grid-cols-[minmax(0,1fr)_minmax(18rem,24rem)] xl:items-center">
      <div className="min-w-0">
        <Label htmlFor={htmlFor} className="text-sm font-medium">
          {label}
        </Label>
        <p className="mt-1 text-sm leading-5 text-muted-foreground">{description}</p>
      </div>
      <div className="min-w-0">{children}</div>
    </div>
  );
}

function AutoSaveBadge({ saveState }: { saveState: GroupSaveState }) {
  const ui = useUiTranslations();
  // Nothing edited yet: no badge. A "Saved" chip before any change claims an action
  // that never happened.
  if (saveState.state === "idle") return null;

  if (saveState.state === "saving") {
    return (
      <Badge role="status" aria-live="polite" variant="outline" className="text-muted-foreground">
        <Loader2 className="h-3 w-3 animate-spin" />
        {ui("Saving")}
      </Badge>
    );
  }

  if (saveState.state === "error") {
    return <Badge variant="destructive">{ui("Not saved")}</Badge>;
  }

  if (saveState.state === "dirty") {
    return (
      <Badge role="status" aria-live="polite" variant="secondary">
        {ui("Unsaved changes")}
      </Badge>
    );
  }

  return (
    <Badge role="status" aria-live="polite" variant="outline" className="text-success">
      <Check className="h-3 w-3" />
      {ui("Saved")}
    </Badge>
  );
}
