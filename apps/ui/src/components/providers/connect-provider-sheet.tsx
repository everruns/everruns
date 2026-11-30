"use client";

// Connect provider: one sheet for connect, discover, and choose models.
//
// Connecting a provider, syncing it, and picking which of its models agents may
// use is one task, so the sheet carries it end to end:
//   1. pick a driver (with how many of it are already connected),
//   2. name it and paste credentials (several instances of one driver are
//      allowed, so the name is what tells them apart in model pickers),
//   3. choose models from what the provider just listed, recommended ones
//      already ticked.
// Creating a provider with a credential discovers its models server-side
// before the request returns, which is what makes step 3 possible.
//
// Drivers that support sign-in ask "How to connect" first (see
// provider-credentials.tsx): signing in leaves the page for the provider's
// consent screen, and its models are reviewed from the "new models" prompt
// when the browser comes back; pasting a key continues to step 3 here.

import { useUiTranslations } from "@/providers/locale-provider";
import { useEffect, useMemo, useRef, useState } from "react";
import { usePageFormDraft } from "@/components/chat-mode/use-page-form-draft";
import {
  isPublicDraftLocation,
  providerConnectDraftSchema,
} from "@/components/chat-mode/page-form-schemas";
import { ArrowLeft } from "lucide-react";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import {
  Drawer,
  DrawerContent,
  DrawerDescription,
  DrawerFooter,
  DrawerHeader,
  DrawerTitle,
} from "@/components/ui/drawer";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import {
  ProviderIcon,
  getProviderDescription,
  getProviderLabel,
} from "@/components/providers/provider-icon";
import {
  ModelSelectionList,
  initialSelection,
  selectionActionLabel,
} from "@/components/models/model-selection";
import {
  useCreateProvider,
  useModels,
  useProvidersConfig,
  useReviewProviderModels,
  useSetModelsEnabled,
} from "@/hooks/use-providers";
import { ApiError } from "@/lib/api/client";
import { providerOAuthAuthorizeUrl, type ProviderOAuthReturnTo } from "@/lib/api/providers";
import { isDriverOffered } from "@/lib/api/provider-driver-types";
import type { DriverId, Provider } from "@/lib/api/types";
import { selectionChanges } from "@/lib/model-selection";
import {
  CredentialFields,
  defaultCredentialValues,
  nonEmptyCredentials,
} from "./credential-fields";
import { CredentialCheckStatus } from "./credential-check-status";
import {
  BASE_URL_REQUIRED,
  PROVIDER_TYPES,
  getBaseUrlPlaceholder,
  useDriverCredentialSchema,
} from "./provider-drivers";
import {
  ConnectMethodOptions,
  ContinueToProviderLabel,
  KeyConsoleHint,
  keyCheckAllowsSave,
  type ConnectMethod,
} from "./provider-credentials";
import { useCredentialCheck } from "./use-credential-check";

// The order drivers are listed in: the ones most orgs connect first, then the
// rest of the catalog.
const CONNECT_ORDER: DriverId[] = [
  "anthropic",
  "openai",
  "gemini",
  "openrouter",
  "mistral",
  "meta",
  ...PROVIDER_TYPES,
];

// Driver labels double as the default provider name, so the catalog label is
// shortened where it carries a disambiguator nobody needs in a name.
const CONNECT_LABELS: Partial<Record<DriverId, string>> = {
  openai: "OpenAI",
};

export function connectLabel(driver: DriverId): string {
  return CONNECT_LABELS[driver] ?? getProviderLabel(driver);
}

/** Derive a provider name that does not collide with one already connected. */
export function uniqueProviderName(base: string, taken: string[]): string {
  const existing = new Set(taken.map((n) => n.trim().toLowerCase()));
  if (!existing.has(base.toLowerCase())) return base;
  for (let n = 2; ; n += 1) {
    const candidate = `${base} ${n}`;
    if (!existing.has(candidate.toLowerCase())) return candidate;
  }
}

/** Names are unique per org, compared without case or surrounding spaces. */
export function isProviderNameTaken(name: string, providers: Provider[]): boolean {
  const wanted = name.trim().toLowerCase();
  return providers.some((provider) => provider.name.trim().toLowerCase() === wanted);
}

function connectMethod(driver: DriverId, supportsOAuth: boolean): string {
  if (supportsOAuth) return "Key or sign-in";
  if (driver === "bedrock") return "Access keys";
  if (BASE_URL_REQUIRED.includes(driver)) return "Endpoint + key";
  return "API key";
}

export type ProviderConnectEntry =
  | { kind: "form"; driver: DriverId }
  | { kind: "models"; provider: Provider };

type Step = { kind: "list" } | ProviderConnectEntry;

type ConnectProviderSheetProps = {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  providers: Provider[];
  /** Called once the sheet finishes, with a one-line summary for the page. */
  onConnected: (summary: string) => void;
  /** Start at a connection or resume model review after browser authorization. */
  initialEntry?: ProviderConnectEntry;
  oauthReturnTo?: ProviderOAuthReturnTo;
};

export function ConnectProviderSheet({ open, onOpenChange, ...flow }: ConnectProviderSheetProps) {
  return (
    <Drawer open={open} onOpenChange={onOpenChange}>
      {open && <ConnectProviderContent {...flow} onOpenChange={onOpenChange} />}
    </Drawer>
  );
}

function ConnectProviderContent({
  onOpenChange,
  providers,
  onConnected,
  initialEntry,
  oauthReturnTo,
}: Omit<ConnectProviderSheetProps, "open">) {
  const ui = useUiTranslations();
  // Mount once per open: no stale step flashes, and closing discards credentials.
  const [step, setStep] = useState<Step>(initialEntry ?? { kind: "list" });

  const title =
    step.kind === "list"
      ? ui("Connect provider")
      : step.kind === "form"
        ? ui("Connect {name}", { name: connectLabel(step.driver) })
        : ui("Choose {name} models", { name: step.provider.name });

  return (
    <DrawerContent className="sm:max-w-xl">
      <DrawerHeader className="flex-row items-center gap-2 p-0 pr-8">
        {step.kind === "form" && (
          <Button
            variant="ghost"
            size="icon-sm"
            aria-label={ui("Back")}
            onClick={() => setStep({ kind: "list" })}
          >
            <ArrowLeft className="icon-sharp size-4" />
          </Button>
        )}
        <DrawerTitle>{title}</DrawerTitle>
      </DrawerHeader>
      {step.kind === "list" && (
        <DriverList providers={providers} onPick={(driver) => setStep({ kind: "form", driver })} />
      )}
      {step.kind === "form" && (
        <ConnectForm
          key={step.driver}
          driver={step.driver}
          providers={providers}
          oauthReturnTo={oauthReturnTo}
          onCancel={() => onOpenChange(false)}
          onCreated={(provider) => setStep({ kind: "models", provider })}
        />
      )}
      {step.kind === "models" && (
        <ChooseModelsStep
          provider={step.provider}
          onDone={(summary) => {
            onConnected(summary);
            onOpenChange(false);
          }}
        />
      )}
    </DrawerContent>
  );
}

function DriverList({
  providers,
  onPick,
}: {
  providers: Provider[];
  onPick: (driver: DriverId) => void;
}) {
  const ui = useUiTranslations();
  const { data: config } = useProvidersConfig();
  const drivers = useMemo(() => [...new Set(CONNECT_ORDER)].filter(isDriverOffered), []);
  return (
    <>
      <DrawerDescription>
        {ui("Several providers of one kind can be connected, for example two Azure resources.")}
      </DrawerDescription>
      <ul className="-mx-6 min-h-0 flex-1 divide-y overflow-y-auto border-y">
        {drivers.map((driver) => {
          const connected = providers.filter((p) => p.provider_type === driver).length;
          const supportsOAuth =
            config?.drivers?.find((d) => d.driver === driver)?.supports_oauth ??
            driver === "openrouter";
          return (
            <li key={driver}>
              <button
                type="button"
                onClick={() => onPick(driver)}
                className="flex w-full items-center gap-3 px-6 py-3 text-left transition-colors hover:bg-muted focus-visible:bg-muted focus-visible:outline-none"
              >
                <ProviderIcon providerType={driver} size="sm" showBackground={false} />
                <span className="flex min-w-0 flex-1 flex-col gap-0.5">
                  <span className="text-sm font-medium">{connectLabel(driver)}</span>
                  <span className="truncate text-xs text-muted-foreground">
                    {getProviderDescription(driver)}
                  </span>
                </span>
                {connected > 0 && (
                  <Badge variant="success">
                    {connected} {ui("connected")}
                  </Badge>
                )}
                <span className="whitespace-nowrap text-xs text-muted-foreground">
                  {connected > 0 ? ui("Add another") : connectMethod(driver, supportsOAuth)}
                </span>
              </button>
            </li>
          );
        })}
      </ul>
    </>
  );
}

function errorText(error: unknown, fallback: string): string {
  if (error instanceof ApiError && error.message) return error.message;
  return fallback;
}

function ConnectForm({
  driver,
  providers,
  onCancel,
  onCreated,
  oauthReturnTo,
}: {
  driver: DriverId;
  providers: Provider[];
  onCancel: () => void;
  onCreated: (provider: Provider) => void;
  oauthReturnTo?: ProviderOAuthReturnTo;
}) {
  const ui = useUiTranslations();
  const createProvider = useCreateProvider();
  const { schema, supportsOAuth } = useDriverCredentialSchema(driver);
  const existing = providers.filter((provider) => provider.provider_type === driver);
  const label = connectLabel(driver);
  const [name, setName] = useState(() =>
    uniqueProviderName(
      label,
      providers.map((p) => p.name),
    ),
  );
  const baseUrlRequired = BASE_URL_REQUIRED.includes(driver);
  const [customEndpoint, setCustomEndpoint] = useState(baseUrlRequired);
  const [baseUrl, setBaseUrl] = useState("");
  const [credentials, setCredentials] = useState<Record<string, string>>({});
  const [method, setMethod] = useState<ConnectMethod>("signin");
  const [error, setError] = useState<string | null>(null);
  const [redirecting, setRedirecting] = useState(false);
  const signingIn = supportsOAuth && method === "signin";
  const nameRef = useRef<HTMLInputElement>(null);
  const chat = usePageFormDraft({
    schema: providerConnectDraftSchema,
    entityType: "provider",
    entityId: `new:${driver}`,
    label: ui("Connect provider"),
    priority: 30,
    values: { name, custom_endpoint: customEndpoint, base_url: baseUrl },
    enabled: isPublicDraftLocation(baseUrl),
    baseline: driver,
    dirty: !!name || !!baseUrl,
    writable: !createProvider.isPending && !redirecting,
    apply: (values) => {
      setName(values.name);
      setCustomEndpoint(values.custom_endpoint);
      setBaseUrl(values.base_url);
    },
  });

  useEffect(() => {
    setCredentials(defaultCredentialValues(schema));
  }, [schema]);

  const { state: check } = useCredentialCheck({
    providerType: driver,
    credentials,
    baseUrl: customEndpoint ? baseUrl : undefined,
    enabled: !signingIn,
  });

  const trimmedName = name.trim();
  const duplicate = trimmedName !== "" && isProviderNameTaken(trimmedName, providers);
  const submitted = nonEmptyCredentials(credentials);
  const hasCredential = Object.keys(submitted).length > 0;
  const endpoint = customEndpoint ? baseUrl.trim() : "";
  const formReady =
    trimmedName !== "" && !duplicate && (!baseUrlRequired || endpoint !== "") && !redirecting;

  const create = () =>
    createProvider.mutateAsync({
      name: trimmedName,
      provider_type: driver,
      base_url: endpoint || undefined,
      credentials: hasCredential && !signingIn ? submitted : undefined,
    });

  const handleSubmit = async (event: React.FormEvent) => {
    event.preventDefault();
    if (signingIn) {
      void handleSignIn();
      return;
    }
    if (chat.blocked || !formReady || !hasCredential || !keyCheckAllowsSave(check)) return;
    setError(null);
    try {
      onCreated(await create());
    } catch (err) {
      setError(errorText(err, `Could not connect ${label}. Please try again.`));
    }
  };

  // OAuth drivers need the provider row first: consent binds its state to the provider id.
  const handleSignIn = async () => {
    if (chat.blocked || !formReady) return;
    setError(null);
    setRedirecting(true);
    try {
      const provider = await create();
      window.location.assign(providerOAuthAuthorizeUrl(provider.id, oauthReturnTo));
    } catch (err) {
      setRedirecting(false);
      setError(errorText(err, `Could not start the ${label} sign-in. Please try again.`));
    }
  };

  const keyFields = schema ? (
    <div className="space-y-2">
      <CredentialFields
        schema={schema}
        values={credentials}
        onChange={(key, value) => setCredentials((prev) => ({ ...prev, [key]: value }))}
        idPrefix="connect-provider"
      />
      <CredentialCheckStatus state={check} />
      <KeyConsoleHint driver={driver} />
    </div>
  ) : null;

  return (
    <form onSubmit={handleSubmit} className="flex min-h-0 flex-1 flex-col gap-4">
      {chat.notice}
      <div className="-mx-6 flex min-h-0 flex-1 flex-col gap-4 overflow-y-auto px-6">
        {existing.length > 0 && (
          <div className="flex flex-col gap-1.5 border bg-muted/40 p-3 text-xs">
            <span className="font-medium">{ui("Already connected")}</span>
            {existing.map((provider) => (
              <span key={provider.id} className="flex justify-between gap-3">
                <span className="font-medium">{provider.name}</span>
                <span className="truncate font-mono text-muted-foreground">
                  {provider.base_url ?? ui("Driver default")}
                </span>
              </span>
            ))}
            <span className="text-muted-foreground">
              {ui("This adds another")} {label}{" "}
              {ui(
                "provider with its own credentials and models. Give it a name that tells them apart in model pickers.",
              )}
            </span>
          </div>
        )}

        <div className="space-y-1.5">
          <Label htmlFor="connect-provider-name">{ui("Name")}</Label>
          <Input
            id="connect-provider-name"
            ref={nameRef}
            value={name}
            onChange={(event) => setName(event.target.value)}
            aria-invalid={duplicate || undefined}
            aria-describedby="connect-provider-name-hint"
          />
          <p
            id="connect-provider-name-hint"
            className={duplicate ? "text-xs text-destructive" : "text-xs text-muted-foreground"}
          >
            {duplicate
              ? ui("A provider with this name already exists. Names must be unique.")
              : ui("Shown in model pickers as “Model (Name)”.")}
          </p>
        </div>

        {baseUrlRequired || customEndpoint ? (
          <div className="space-y-1.5">
            <Label htmlFor="connect-provider-endpoint">
              {ui("Endpoint")}
              {baseUrlRequired ? "" : ui(" (optional)")}
            </Label>
            <Input
              id="connect-provider-endpoint"
              className="font-mono"
              value={baseUrl}
              onChange={(event) => setBaseUrl(event.target.value)}
              placeholder={getBaseUrlPlaceholder(driver)}
            />
            {driver === "azure_openai" && (
              <p className="text-xs text-muted-foreground">
                {ui(
                  "Your Azure OpenAI `.../openai/v1` endpoint on `openai.azure.com` or `services.ai.azure.com`.",
                )}
              </p>
            )}
          </div>
        ) : (
          <button
            type="button"
            className="self-start text-xs text-muted-foreground underline-offset-4 hover:text-foreground hover:underline"
            onClick={() => setCustomEndpoint(true)}
          >
            {ui("Use a custom endpoint")}
          </button>
        )}

        {supportsOAuth ? (
          <ConnectMethodOptions
            label={label}
            method={method}
            onMethodChange={setMethod}
            keyFields={keyFields}
            idPrefix="connect-provider"
          />
        ) : (
          keyFields
        )}

        {error && (
          <p role="alert" className="text-sm text-destructive">
            {error}
          </p>
        )}
      </div>

      <DrawerFooter className="flex-row flex-wrap justify-end gap-2 p-0">
        <Button type="button" variant="outline" onClick={onCancel}>
          {ui("Cancel")}
        </Button>
        {signingIn ? (
          <Button type="submit" disabled={chat.blocked || !formReady || createProvider.isPending}>
            {redirecting ? ui("Redirecting…") : <ContinueToProviderLabel label={label} />}
          </Button>
        ) : (
          <Button
            type="submit"
            disabled={
              chat.blocked ||
              !formReady ||
              !hasCredential ||
              !keyCheckAllowsSave(check) ||
              createProvider.isPending
            }
          >
            {createProvider.isPending ? ui("Connecting…") : ui("Connect")}
          </Button>
        )}
      </DrawerFooter>
    </form>
  );
}

function ChooseModelsStep({
  provider,
  onDone,
}: {
  provider: Provider;
  onDone: (summary: string) => void;
}) {
  const ui = useUiTranslations();
  const { data: models = [], isFetching } = useModels();
  const setModelsEnabled = useSetModelsEnabled();
  const review = useReviewProviderModels();
  const [error, setError] = useState<string | null>(null);
  const discovered = useMemo(
    () => models.filter((model) => model.provider_id === provider.id && !model.stale),
    [models, provider.id],
  );
  const [selected, setSelected] = useState<Set<string> | null>(null);

  // Seed once the provider's models arrive (the create invalidated the list).
  useEffect(() => {
    if (selected === null && !isFetching && discovered.length > 0) {
      setSelected(initialSelection(discovered, { recommend: true }));
    }
  }, [selected, isFetching, discovered]);

  const finish = async () => {
    setError(null);
    const changes = selected ? selectionChanges(discovered, selected) : [];
    const { failed } = await setModelsEnabled.mutateAsync(changes);
    if (failed.length > 0) {
      setError(`${failed.length} of ${changes.length} models could not be updated. Try again.`);
      return;
    }
    await review.mutateAsync([provider.id]).catch(() => undefined);
    const enabled = discovered.filter((model) => selected?.has(model.id)).length;
    onDone(
      enabled > 0
        ? `${provider.name} connected. ${enabled} ${enabled === 1 ? "model" : "models"} enabled.`
        : `${provider.name} connected.`,
    );
  };

  if (isFetching && selected === null) {
    return <p className="text-sm text-muted-foreground">{ui("Discovering models…")}</p>;
  }

  if (discovered.length === 0) {
    return (
      <>
        <DrawerDescription>
          {provider.name}{" "}
          {ui(
            "is connected, but it listed no models yet. Sync it from its card once the account has access, or add a model by hand.",
          )}
        </DrawerDescription>
        <DrawerFooter className="flex-row justify-end p-0">
          <Button onClick={() => onDone(`${provider.name} connected.`)}>{ui("Done")}</Button>
        </DrawerFooter>
      </>
    );
  }

  const busy = setModelsEnabled.isPending || review.isPending;
  return (
    <>
      <DrawerDescription>
        {provider.name} {ui("lists")} {discovered.length}{" "}
        {discovered.length === 1 ? ui("model") : ui("models")}
        {ui(
          ". Recommended ones are ticked: the newest of each family and calibrated decision models.",
        )}
      </DrawerDescription>
      <ModelSelectionList
        models={discovered}
        selected={selected ?? new Set()}
        onSelectedChange={setSelected}
      />
      {error && (
        <p role="alert" className="text-sm text-destructive">
          {error}
        </p>
      )}
      <DrawerFooter className="flex-row justify-end gap-2 p-0">
        <Button onClick={() => void finish()} disabled={busy}>
          {busy ? ui("Saving…") : selectionActionLabel(discovered, selected ?? new Set(), "enable")}
        </Button>
      </DrawerFooter>
    </>
  );
}
