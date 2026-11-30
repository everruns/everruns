"use client";
import { useConfirmation } from "@/components/ui/confirmation-provider";

// Library → Models: models, the providers that serve them, and org defaults.
//
// Providers moved here from Settings: they are something people build and
// maintain, like agents or MCP servers, and connecting one, syncing it and
// choosing its models is one task. One page with four tabs keeps that task in
// one place (knowledge/ui/models-and-providers.md).
//
// Each tab is its own path (`/models`, `/models/presets`, `/models/providers`,
// `/models/defaults`)
// and the provider and status filters are query params, so links from
// elsewhere land on the view they name. This shell is the tabs' layout: the
// drawers and notices it owns survive switching tabs. Old `?tab=` links and
// `/settings/providers` redirect here (lib/tab-routes.ts).

import { useUiTranslations } from "@/providers/locale-provider";
import { useEffect, useMemo, useState, type ReactNode } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { usePathname, useRouter, useSearchParams } from "next/navigation";
import { Cpu, Layers, Plus, PlugZap, SlidersHorizontal } from "lucide-react";
import { ModelsIcon } from "@/components/icons/facet-icons";
import { Button } from "@/components/ui/button";
import { Notice, NoticeDescription } from "@/components/ui/notice";
import {
  PageBreadcrumb,
  PageContainer,
  PageMain,
  PageMasthead,
  SectionTabs,
} from "@/components/layout";
import { AddModelDialog } from "@/components/models/add-model-dialog";
import { DefaultsTab } from "@/components/models/defaults-tab";
import { PresetsTab } from "@/components/models/presets-tab";
import { ModelSelectionDrawer } from "@/components/models/model-selection";
import { ModelsTab, type StatusFilter } from "@/components/models/models-tab";
import { ConnectProviderSheet } from "@/components/providers/connect-provider-sheet";
import { getProviderLabel } from "@/components/providers/provider-icon";
import { ProvidersTab } from "@/components/providers/providers-tab";
import { usePageTitle } from "@/hooks";
import { useOrganization } from "@/hooks/use-organizations";
import { usePolicies } from "@/hooks/use-policies";
import {
  useDecisionDefault,
  useDeleteModel,
  useModels,
  useProviders,
  useReviewProviderModels,
  useSetModelsEnabled,
} from "@/hooks/use-providers";
import { ApiError } from "@/lib/api/client";
import { connectErrorMessage } from "@/lib/connect-error";
import { updateModel } from "@/lib/api/providers";
import type { DriverId, ModelWithProvider, Provider } from "@/lib/api/types";
import { queryKeys } from "@/lib/query-keys";
import { useChatMode } from "@/components/chat-mode/chat-mode-context";
import { applyModelSelection } from "@/lib/api/model-selection";
import { selectionChanges } from "@/lib/model-selection";
import { tabFromPath, tabHref } from "@/lib/tab-routes";

const TABS = ["models", "presets", "providers", "defaults"] as const;
type Tab = (typeof TABS)[number];
const tabPath = (tab: Tab) => tabHref("/models", tab, "models");
type PageNotice = { kind: "success" | "error"; text: string };

function errorDetail(error: unknown): string {
  if (error instanceof ApiError) return error.message;
  if (error instanceof Error && error.message) return error.message;
  return "Unexpected error";
}

type Selection =
  | { kind: "review"; models: ModelWithProvider[] }
  | { kind: "choose"; provider: Provider };

export function ModelsShell({ children }: { children?: ReactNode }) {
  const requestConfirmation = useConfirmation();
  const ui = useUiTranslations();
  usePageTitle(ui("Models"));
  const queryClient = useQueryClient();
  const chatMode = useChatMode();
  const [applyingSelection, setApplyingSelection] = useState(false);
  const router = useRouter();
  const searchParams = useSearchParams();
  const pathname = usePathname();
  const tab = tabFromPath(pathname, "/models", TABS, "models");
  const providerId = searchParams.get("provider");
  const statusParam = searchParams.get("status");

  const {
    data: providers = [],
    isLoading: providersLoading,
    error: providersError,
  } = useProviders();
  const { data: models = [], isLoading: modelsLoading, error: modelsError } = useModels();
  const { data: org } = useOrganization();
  const decisionDefault = useDecisionDefault();
  const deleteModel = useDeleteModel();
  const setModelsEnabled = useSetModelsEnabled();
  const reviewModels = useReviewProviderModels();
  // Providers and models share one permission (`org:models:manage`).
  const { can } = usePolicies("models");
  const canManage = can("model.manage");

  const [connectOpen, setConnectOpen] = useState(false);
  const [addModelOpen, setAddModelOpen] = useState(false);
  const [selection, setSelection] = useState<Selection | null>(null);
  const [selectionError, setSelectionError] = useState<string | null>(null);
  const [togglingModelId, setTogglingModelId] = useState<string | null>(null);
  const [notice, setNotice] = useState<PageNotice | null>(null);

  // Enabled models are the default view once there are any: with hundreds of
  // discovered models, the unfiltered list is mostly noise.
  const hasEnabled = models.some((model) => model.enabled);
  const status: StatusFilter =
    statusParam === "all" || statusParam === "enabled" || statusParam === "available"
      ? statusParam
      : hasEnabled
        ? "enabled"
        : "all";

  const setParams = (changes: Record<string, string | null>) => {
    const params = new URLSearchParams(searchParams.toString());
    for (const [key, value] of Object.entries(changes)) {
      if (value === null) params.delete(key);
      else params.set(key, value);
    }
    router.replace(`${tabPath(tab)}${params.size ? `?${params}` : ""}`, { scroll: false });
  };

  // Back from a provider's sign-in page (`?connected=<driver>`, or
  // `?connect_error=<code>` when the sign-in did not finish).
  const connected = searchParams.get("connected");
  const connectError = searchParams.get("connect_error");
  useEffect(() => {
    if (!connected && !connectError) return;
    if (connectError) {
      setNotice({ kind: "error", text: connectErrorMessage(connectError) });
    } else if (connected && connected !== "chatgpt") {
      setNotice({
        kind: "success",
        text: `${getProviderLabel(connected as DriverId)} connected. Review its models from the provider card.`,
      });
    }
    const params = new URLSearchParams(searchParams.toString());
    params.delete("connected");
    params.delete("connect_error");
    params.delete("connected_provider");
    router.replace(`${pathname}${params.size ? `?${params}` : ""}`, { scroll: false });
  }, [connected, connectError, pathname, router, searchParams]);

  const counts = useMemo(
    () => ({ models: models.length, providers: providers.length }),
    [models, providers],
  );

  // A failed action is shown, never left as an unhandled rejection (EVE-954),
  // and the next action that succeeds clears it.
  const run = async (summary: string, action: () => Promise<void>) => {
    try {
      await action();
      setNotice((current) => (current?.kind === "error" ? null : current));
    } catch (error) {
      console.error(`${summary}:`, error);
      setNotice({ kind: "error", text: `${summary}: ${errorDetail(error)}` });
    }
  };

  const handleToggleEnabled = async (modelId: string, enabled: boolean) => {
    setTogglingModelId(modelId);
    await run(`Failed to ${enabled ? "enable" : "disable"} model`, async () => {
      await updateModel(modelId, { enabled });
      await queryClient.invalidateQueries({ queryKey: queryKeys.models.all });
      if (!enabled) await queryClient.invalidateQueries({ queryKey: queryKeys.organizations.all });
    });
    setTogglingModelId(null);
  };

  const handleUpdate = async (modelId: string, data: Parameters<typeof updateModel>[1]) => {
    let ok = false;
    await run("Failed to update model", async () => {
      await updateModel(modelId, data);
      await queryClient.invalidateQueries({ queryKey: queryKeys.models.all });
      ok = true;
    });
    return ok;
  };

  const handleDelete = async (modelId: string) => {
    if (!(await requestConfirmation("Are you sure you want to delete this model?"))) return;
    await run("Failed to delete model", () => deleteModel.mutateAsync(modelId));
  };

  const selectionModels =
    selection?.kind === "review"
      ? selection.models
      : selection?.kind === "choose"
        ? models.filter((model) => model.provider_id === selection.provider.id)
        : [];

  const applySelection = async (selected: Set<string>, reviewedModels: ModelWithProvider[]) => {
    setSelectionError(null);
    const changes = selectionChanges(chatMode ? reviewedModels : selectionModels, selected);
    let failed: string[] = [];
    if (chatMode) {
      setApplyingSelection(true);
      try {
        await applyModelSelection(
          changes.map((change) => {
            const original = reviewedModels.find((model) => model.id === change.id)!;
            return {
              ...change,
              provider_id: original.provider_id,
              expected_enabled: original.enabled,
            };
          }),
        );
        await queryClient.invalidateQueries({ queryKey: queryKeys.models.all });
      } catch (error) {
        setSelectionError(errorDetail(error));
        return;
      } finally {
        setApplyingSelection(false);
      }
    } else {
      failed = (await setModelsEnabled.mutateAsync(changes)).failed;
    }
    if (failed.length > 0) {
      setSelectionError(
        `${failed.length} of ${changes.length} models could not be updated. Try again.`,
      );
      return;
    }
    // Choosing or reviewing a provider's models settles what is new about it.
    const reviewed = [...new Set(selectionModels.map((model) => model.provider_id))];
    await reviewModels.mutateAsync(reviewed).catch(() => undefined);
    const enabledNow = selectionModels.filter((model) => selected.has(model.id)).length;
    setNotice({
      kind: "success",
      text:
        selection?.kind === "choose"
          ? `${selection.provider.name}: ${enabledNow} of ${selectionModels.length} models enabled.`
          : `${enabledNow} of ${selectionModels.length} new models enabled.`,
    });
    setSelection(null);
  };

  const tabs = [
    {
      value: "models",
      href: tabPath("models"),
      label: ui("Models"),
      icon: <Cpu className="icon-sharp size-3.5" />,
      count: counts.models,
    },
    {
      value: "presets",
      href: tabPath("presets"),
      label: ui("Presets"),
      icon: <Layers className="icon-sharp size-3.5" />,
    },
    {
      value: "providers",
      href: tabPath("providers"),
      label: ui("Providers"),
      icon: <PlugZap className="icon-sharp size-3.5" />,
      count: counts.providers,
    },
    {
      value: "defaults",
      href: tabPath("defaults"),
      label: ui("Defaults"),
      icon: <SlidersHorizontal className="icon-sharp size-3.5" />,
    },
  ];

  return (
    <PageContainer>
      <PageBreadcrumb items={[{ label: ui("Models") }]} />
      <PageMasthead
        icon={<ModelsIcon />}
        title={ui("Models")}
        description={ui("Connect providers and choose which of their models your agents can use.")}
        actions={
          canManage ? (
            <Button variant="accent" onClick={() => setConnectOpen(true)}>
              <Plus className="size-4" />
              {ui("Connect provider")}
            </Button>
          ) : undefined
        }
      />

      <SectionTabs aria-label={ui("Models sections")} value={tab} items={tabs} />

      {notice && (
        <Notice
          variant={notice.kind === "success" ? "success" : "destructive"}
          role={notice.kind === "success" ? "status" : "alert"}
        >
          <NoticeDescription className="flex items-center gap-3">
            <span className="flex-1">{notice.text}</span>
            <button
              type="button"
              className="text-xs text-muted-foreground hover:text-foreground"
              onClick={() => setNotice(null)}
            >
              {ui("Dismiss")}
            </button>
          </NoticeDescription>
        </Notice>
      )}

      <PageMain>
        {tab === "models" && (
          <ModelsTab
            models={models}
            providers={providers}
            modelsLoading={modelsLoading}
            modelsError={modelsError}
            providerId={providerId}
            onProviderChange={(id) => setParams({ provider: id })}
            status={status}
            onStatusChange={(value) => setParams({ status: value })}
            canManage={canManage}
            defaultModelId={org?.default_model_id ?? null}
            decisionDefault={decisionDefault.data ?? null}
            onGoToDefaults={() => router.push(tabPath("defaults"))}
            onConnect={() => setConnectOpen(true)}
            onAddModel={() => setAddModelOpen(true)}
            onReviewNew={(newModels) => {
              setSelectionError(null);
              setSelection({ kind: "review", models: newModels });
            }}
            onChooseModels={(provider) => {
              setSelectionError(null);
              setSelection({ kind: "choose", provider });
            }}
            onToggleEnabled={(id, enabled) => void handleToggleEnabled(id, enabled)}
            togglingModelId={togglingModelId}
            onUpdate={handleUpdate}
            onDelete={(id) => void handleDelete(id)}
          />
        )}
        {tab === "presets" && (
          <PresetsTab models={models} canManage={canManage} onNotice={setNotice} />
        )}
        {tab === "providers" && (
          <ProvidersTab
            providers={providers}
            providersLoading={providersLoading}
            providersError={providersError}
            models={models}
            modelsLoading={modelsLoading}
            canManage={canManage}
            onConnect={() => setConnectOpen(true)}
            onReviewNew={(provider) => {
              setSelectionError(null);
              setSelection({
                kind: "review",
                models: models.filter((model) => model.provider_id === provider.id && model.is_new),
              });
            }}
            onNotice={setNotice}
          />
        )}
        {tab === "defaults" && (
          <DefaultsTab models={models} providers={providers} canManage={canManage} />
        )}
      </PageMain>

      <ConnectProviderSheet
        open={connectOpen && canManage}
        onOpenChange={setConnectOpen}
        providers={providers}
        onConnected={(text) => {
          setNotice({ kind: "success", text });
          router.push(tabPath("providers"));
        }}
      />
      <ModelSelectionDrawer
        open={selection !== null && canManage}
        onOpenChange={(open) => !open && setSelection(null)}
        title={
          selection?.kind === "choose"
            ? ui("Choose {value0} models", { value0: selection.provider.name })
            : ui("Review new models")
        }
        description={
          selection?.kind === "choose"
            ? ui("Ticked models are enabled for agents. Unticking one disables it.")
            : ui("These models appeared since the last review. Recommended ones are ticked.")
        }
        models={selectionModels}
        mode={selection?.kind === "choose" ? "edit" : "enable"}
        recommend={selection?.kind === "review"}
        showProvider={selection?.kind === "review"}
        onApply={(selected, reviewedModels) => void applySelection(selected, reviewedModels)}
        applying={setModelsEnabled.isPending || reviewModels.isPending}
        error={selectionError}
      />
      <AddModelDialog
        writable={canManage}
        providers={providers}
        open={addModelOpen && canManage}
        onOpenChange={setAddModelOpen}
      />
      {children}
    </PageContainer>
  );
}
