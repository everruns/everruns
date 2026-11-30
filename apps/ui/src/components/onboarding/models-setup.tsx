"use client";

import { useEffect, useState } from "react";
import { ArrowRight, Check, Loader2, Plus, RefreshCw } from "lucide-react";
import { useUiTranslations } from "@/providers/locale-provider";
import { Button } from "@/components/ui/button";
import { Combobox } from "@/components/ui/combobox";
import { ProviderIcon } from "@/components/providers/provider-icon";
import {
  ConnectProviderSheet,
  connectLabel,
  type ProviderConnectEntry,
} from "@/components/providers/connect-provider-sheet";
import { ProviderCredentialsSheet } from "@/components/providers/provider-credentials";
import { modelDefaultProblem } from "@/components/models/defaults-tab";
import { useModels, useProviders, useSyncProviderModels } from "@/hooks/use-providers";
import { useUpdateOrganization } from "@/hooks/use-organizations";
import { ApiError } from "@/lib/api/client";
import { stripConnectResultParams, useConnectErrorFromUrl } from "@/lib/connect-error";
import { isChatModel } from "@/lib/model-capabilities";
import { compareByRecency, modelLabel } from "@/lib/model-selection";
import type { DriverId, Organization, Provider } from "@/lib/api/types";
import {
  providerModelsAvailable,
  useOnboardingModelAvailability,
} from "./model-availability-context";

const FEATURED_DRIVERS: DriverId[] = ["openai", "anthropic", "openrouter"];
const connected = (provider: Provider) => provider.api_key_set || provider.managed;

/** Connections expand the catalog; choosing defaults is a separate, explicit action. */
export function ModelsSetup({
  organization,
  onContinue,
  onSkip,
}: {
  organization: Organization;
  onContinue: () => Promise<void>;
  onSkip: () => Promise<void>;
}) {
  const ui = useUiTranslations();
  const availability = useOnboardingModelAvailability();
  const providersQuery = useProviders();
  const providers = providersQuery.data ?? [];
  const modelsQuery = useModels();
  const models = modelsQuery.data ?? [];
  const updateOrganization = useUpdateOrganization();
  const syncModels = useSyncProviderModels();
  const [connectEntry, setConnectEntry] = useState<ProviderConnectEntry>();
  const [connectOpen, setConnectOpen] = useState(false);
  const [credentialsProvider, setCredentialsProvider] = useState<Provider | null>(null);
  const [draftModel, setDraftModel] = useState<string>();
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [connectError, dismissConnectError] = useConnectErrorFromUrl();

  useEffect(() => {
    if (providersQuery.isLoading || providersQuery.isError) return;
    const id = new URLSearchParams(window.location.search).get("connected_provider");
    if (!id) return;
    const provider = providers.find((candidate) => candidate.id === id);
    // URL feedback never grants access to a provider, or exposes host-managed
    // model selection. Only the current organization's fresh inventory qualifies.
    if (provider && !provider.managed && provider.api_key_set && provider.status === "active") {
      setConnectEntry({ kind: "models", provider });
      setConnectOpen(true);
    } else {
      setError(ui("The provider connection could not be confirmed. Try again."));
    }
    stripConnectResultParams();
  }, [providers, providersQuery.isLoading, providersQuery.isError, ui]);

  const modelId = draftModel ?? organization.default_model_id ?? "";
  const usableModels = models.filter(
    (model) =>
      model.enabled &&
      model.healthy &&
      !model.stale &&
      isChatModel(model) &&
      providerModelsAvailable(availability, model.provider_id),
  );
  const selected = models.find((model) => model.id === modelId);
  const usable = usableModels.some((model) => model.id === modelId);
  const options = models
    .filter((model) => model.id === modelId || usableModels.includes(model))
    .sort(compareByRecency)
    .map((model) => ({ value: model.id, label: modelLabel(model) }));
  const formOpen = connectOpen || credentialsProvider !== null;
  const catalogBusy =
    providersQuery.isLoading ||
    modelsQuery.isLoading ||
    modelsQuery.isFetching ||
    syncModels.isPending;
  const catalogError = providersQuery.isError || modelsQuery.isError;
  const problem = modelDefaultProblem(modelId, models, ui);

  const connect = (driver: DriverId) => {
    setError(null);
    const unfinished = providers.find(
      (provider) =>
        provider.provider_type === driver &&
        !connected(provider) &&
        provider.status === "active" &&
        !provider.base_url,
    );
    if (unfinished) setCredentialsProvider(unfinished);
    else {
      setConnectEntry({ kind: "form", driver });
      setConnectOpen(true);
    }
  };

  const finish = async () => {
    if (!usable || catalogBusy || catalogError || formOpen || saving) return;
    setSaving(true);
    setError(null);
    try {
      if (modelId !== organization.default_model_id) {
        await updateOrganization.mutateAsync({ default_model_id: modelId });
      }
      await onContinue();
    } catch (cause) {
      setError(
        cause instanceof ApiError ? cause.message : ui("Could not save model defaults. Try again."),
      );
    } finally {
      setSaving(false);
    }
  };

  const sync = async (provider: Provider) => {
    setError(null);
    try {
      await syncModels.mutateAsync(provider.id);
      await modelsQuery.refetch();
    } catch (cause) {
      setError(cause instanceof ApiError ? cause.message : ui("Could not sync models. Try again."));
    }
  };

  const providerRow = (provider: Provider) => (
    <div key={provider.id} className="flex min-w-0 flex-wrap items-center gap-3 border p-3">
      <ProviderIcon providerType={provider.provider_type} />
      <div className="min-w-0 flex-1">
        <p className="break-words text-sm font-medium">{provider.name}</p>
        <p className="text-xs text-muted-foreground">
          {provider.status !== "active"
            ? ui("Disabled")
            : connected(provider)
              ? ui("Connected")
              : ui("Not connected")}
        </p>
        {availability[provider.id]?.message && (
          <div role="status" className="mt-1 break-words text-xs text-muted-foreground">
            {availability[provider.id].message}
          </div>
        )}
      </div>
      {connected(provider) ? (
        <>
          <Check aria-hidden="true" className="size-4 text-success" />
          {!provider.managed && (
            <Button
              variant="ghost"
              size="icon-sm"
              aria-label={ui("Sync {name} models", { name: provider.name })}
              disabled={saving || syncModels.isPending}
              onClick={() => void sync(provider)}
            >
              <RefreshCw aria-hidden="true" className="size-3.5" />
            </Button>
          )}
        </>
      ) : (
        <Button
          variant="outline"
          size="sm"
          disabled={saving}
          onClick={() => setCredentialsProvider(provider)}
        >
          {ui("Connect")}
        </Button>
      )}
    </div>
  );

  return (
    <div className="space-y-6">
      <section aria-label={ui("Providers")} className="space-y-3">
        <div>
          <h2 className="text-sm font-semibold">{ui("Connect your providers")}</h2>
          <p className="mt-1 text-xs text-muted-foreground">
            {ui("Connect one or more providers. Their models appear together below.")}
          </p>
        </div>
        {providers.filter((provider) => provider.managed).map(providerRow)}
        {FEATURED_DRIVERS.map((driver) => {
          const accounts = providers.filter(
            (provider) =>
              provider.provider_type === driver && !provider.managed && connected(provider),
          );
          const label = connectLabel(driver);
          return (
            <div key={driver} className="flex min-w-0 flex-wrap items-center gap-3 border p-3">
              <ProviderIcon providerType={driver} />
              <div className="min-w-0 flex-1">
                <p className="text-sm font-medium">{label}</p>
                <p className="break-words text-xs text-muted-foreground">
                  {accounts.length > 0
                    ? accounts
                        .map((provider) =>
                          provider.status === "active"
                            ? provider.name
                            : ui("{name} · Disabled", { name: provider.name }),
                        )
                        .join(", ")
                    : driver === "openrouter"
                      ? ui("Sign in or use an API key")
                      : ui("API key")}
                </p>
              </div>
              {accounts.some((provider) => provider.status === "active") && (
                <Check aria-label={ui("Connected")} className="size-4 text-success" />
              )}
              <Button
                size="sm"
                variant="outline"
                disabled={saving}
                aria-label={ui("Connect {name}", { name: label })}
                onClick={() => connect(driver)}
              >
                {accounts.length > 0 ? ui("Add another") : ui("Connect")}
              </Button>
            </div>
          );
        })}
        {providers
          .filter(
            (provider) =>
              !provider.managed &&
              (!FEATURED_DRIVERS.includes(provider.provider_type) ||
                (!connected(provider) && (!!provider.base_url || provider.status !== "active"))),
          )
          .map(providerRow)}
        <Button
          variant="ghost"
          size="sm"
          disabled={saving}
          onClick={() => {
            setConnectEntry(undefined);
            setConnectOpen(true);
          }}
        >
          <Plus aria-hidden="true" className="size-3.5" />
          {ui("Other providers")}
        </Button>
      </section>

      <section className="space-y-2" aria-label={ui("Model defaults")}>
        <label htmlFor="setup-default-model" className="text-sm font-semibold">
          {ui("Default model")}
        </label>
        <Combobox
          id="setup-default-model"
          options={options}
          value={modelId}
          onValueChange={setDraftModel}
          ariaLabel={ui("Default model")}
          placeholder={ui("Select a model")}
          searchPlaceholder={ui("Search chat models…")}
          disabled={saving || catalogBusy}
          clearable={false}
          aria-invalid={!!problem}
        />
        {selected && (
          <p className="text-xs text-muted-foreground">
            {ui("From {provider}", { provider: selected.provider_name })}
          </p>
        )}
        {problem && <p className="text-xs text-destructive">{problem}</p>}
        {selected && availability[selected.provider_id]?.message && (
          <div className="break-words text-xs text-muted-foreground">
            {availability[selected.provider_id].message}
          </div>
        )}
        {!catalogBusy && usableModels.length === 0 && (
          <p className="text-xs text-muted-foreground">
            {ui("Connect a provider with an available chat model to continue.")}
          </p>
        )}
      </section>

      {notice && (
        <p role="status" className="text-sm">
          {notice}
        </p>
      )}
      {(error || connectError) && (
        <div role="alert" className="space-y-2 text-sm text-destructive">
          <p>{error ?? ui(connectError!)}</p>
          {connectError && (
            <Button size="sm" variant="ghost" onClick={dismissConnectError}>
              {ui("Dismiss")}
            </Button>
          )}
        </div>
      )}
      {catalogError && (
        <div role="alert" className="space-y-2 text-sm text-destructive">
          {ui("Could not load providers and models. Try again.")}
          <Button
            variant="outline"
            size="sm"
            disabled={catalogBusy}
            onClick={() =>
              void Promise.allSettled([providersQuery.refetch(), modelsQuery.refetch()])
            }
          >
            {ui("Try again")}
          </Button>
        </div>
      )}

      <div className="flex items-center justify-between gap-3">
        <Button variant="ghost" disabled={saving || formOpen} onClick={() => void onSkip()}>
          {ui("Skip for now")}
        </Button>
        <Button
          onClick={() => void finish()}
          disabled={!usable || catalogBusy || catalogError || formOpen || saving}
        >
          {saving ? (
            <Loader2 aria-hidden="true" className="size-4 animate-spin" />
          ) : (
            <ArrowRight aria-hidden="true" className="size-4" />
          )}
          {ui("Continue")}
        </Button>
      </div>
      <ConnectProviderSheet
        open={connectOpen}
        onOpenChange={setConnectOpen}
        providers={providers}
        initialEntry={connectEntry}
        oauthReturnTo="setup"
        onConnected={setNotice}
      />
      <ProviderCredentialsSheet
        provider={credentialsProvider}
        open={credentialsProvider !== null}
        onOpenChange={(open) => {
          if (!open) setCredentialsProvider(null);
        }}
        oauthReturnTo="setup"
        onSaved={setNotice}
      />
    </div>
  );
}
