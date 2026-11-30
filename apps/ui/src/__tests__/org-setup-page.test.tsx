import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { ReactNode } from "react";
import type { ModelWithProvider, Provider } from "@/lib/api/types";
import OrgSetupPage from "@/app/(main)/orgs/[orgId]/setup/page";
import {
  OnboardingModelAvailabilityProvider,
  type OnboardingModelAvailability,
} from "@/components/onboarding/model-availability-context";

const mockPush = jest.fn();
const mockSetCurrentOrg = jest.fn();
const mockUpdateOrganization = jest.fn();
const mockCompleteOnboarding = jest.fn();
let mockProviderRows: Provider[] = [];
let mockModelRows: ModelWithProvider[] = [];
let mockDefaultModel: string | null = "model_main";
let hostAvailability: OnboardingModelAvailability = {};

const provider = (id = "provider_managed", name = "Everruns", managed = true): Provider => ({
  id,
  name,
  provider_type: "openrouter",
  api_key_set: !managed,
  managed,
  status: "active",
  created_at: "",
  updated_at: "",
});
const model = (id = "model_main", account = provider()): ModelWithProvider => ({
  id,
  model_id: "meta/muse-spark-1.3-contributor",
  provider_id: account.id,
  provider_name: account.name,
  provider_type: account.provider_type,
  display_name: "Muse Spark",
  service: "chat",
  capabilities: [],
  enabled: true,
  healthy: true,
  is_favorite: false,
  created_at: "",
  updated_at: "",
});

jest.mock("next/navigation", () => ({
  useParams: () => ({ orgId: "org_test123" }),
  useRouter: () => ({ push: mockPush }),
}));
jest.mock("@/lib/api/organizations", () => ({
  getOrganization: jest.fn().mockImplementation(async () => ({
    id: "org_test123",
    name: "Test Org",
    default_model_id: mockDefaultModel,
    default_harness_id: "harness_default",
    base_harness_id: "harness_base",
  })),
  completeOrgOnboarding: (...args: unknown[]) => mockCompleteOnboarding(...args),
}));
jest.mock("@/lib/api/harnesses", () => ({
  listHarnesses: jest.fn().mockResolvedValue([
    { id: "harness_default", name: "generic" },
    { id: "harness_base", name: "base" },
  ]),
}));
jest.mock("@/hooks/use-providers", () => ({
  useProviders: () => ({ data: mockProviderRows, isLoading: false, isError: false }),
  useModels: () => ({
    data: mockModelRows,
    isLoading: false,
    isFetching: false,
    isError: false,
    refetch: jest.fn(),
  }),
  useSyncProviderModels: () => ({ mutateAsync: jest.fn(), isPending: false }),
}));
jest.mock("@/hooks/use-organizations", () => ({
  useUpdateOrganization: () => ({ mutateAsync: mockUpdateOrganization, isPending: false }),
}));
jest.mock("@/hooks/use-platform-chat-thread", () => ({
  usePlatformChatThread: () => ({ thread: { id: "ses_platform_chat" }, isLoading: false }),
}));
jest.mock("@/providers/org-provider", () => ({
  useOrg: () => ({
    currentOrg: { public_id: "org_test123", name: "Test Org", role: "owner" },
    organizations: [{ public_id: "org_test123", name: "Test Org", role: "owner" }],
    setCurrentOrg: mockSetCurrentOrg,
    isSwitching: false,
  }),
}));
// Credential checking, encrypted creation, discovery and OAuth are covered by
// the shared connection-form suites. Here the boundary is opening/cancelling
// a connection while the organization's existing selection stays intact.
jest.mock("@/components/providers/connect-provider-sheet", () => ({
  connectLabel: (driver: string) => {
    const labels: Record<string, string> = {
      openai: "OpenAI",
      anthropic: "Anthropic",
      openrouter: "OpenRouter",
    };
    return labels[driver] ?? driver;
  },
  ConnectProviderSheet: ({
    open,
    onOpenChange,
    initialEntry,
  }: {
    open: boolean;
    onOpenChange: (open: boolean) => void;
    initialEntry?: { kind: string; driver?: string; provider?: { name: string } };
  }) =>
    open ? (
      <div
        role="dialog"
        aria-label={
          initialEntry?.kind === "models"
            ? "Review " + initialEntry.provider?.name
            : "Connect " + initialEntry?.driver
        }
      >
        <button onClick={() => onOpenChange(false)}>Cancel connection</button>
      </div>
    ) : null,
}));
jest.mock("@/components/providers/provider-credentials", () => ({
  ProviderCredentialsSheet: ({ provider, open }: { provider: Provider | null; open: boolean }) =>
    open && provider ? <div role="dialog" aria-label={"Credentials " + provider.name} /> : null,
}));
jest.mock("@/components/ui/combobox", () => ({
  Combobox: ({
    id,
    value,
    onValueChange,
    options,
    ariaLabel,
    disabled,
  }: {
    id?: string;
    value: string;
    onValueChange: (value: string) => void;
    options: { value: string; label: string }[];
    ariaLabel?: string;
    disabled?: boolean;
  }) => (
    <select
      id={id}
      aria-label={ariaLabel}
      value={value}
      disabled={disabled}
      onChange={(event) => onValueChange(event.target.value)}
    >
      <option value="">Select a model</option>
      {options.map((option) => (
        <option key={option.value} value={option.value}>
          {option.label}
        </option>
      ))}
    </select>
  ),
}));

describe("organization model setup", () => {
  let client: QueryClient;
  const wrapper = ({ children }: { children: ReactNode }) => (
    <QueryClientProvider client={client}>
      <OnboardingModelAvailabilityProvider value={hostAvailability}>
        {children}
      </OnboardingModelAvailabilityProvider>
    </QueryClientProvider>
  );

  beforeEach(() => {
    window.history.replaceState(null, "", "/orgs/org_test123/setup");
    client = new QueryClient({
      defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
    });
    mockPush.mockReset();
    mockSetCurrentOrg.mockReset();
    mockUpdateOrganization.mockReset().mockResolvedValue({});
    mockCompleteOnboarding.mockReset().mockResolvedValue({
      id: "org_test123",
      name: "Test Org",
      onboarding_completed_at: "2026-01-01T00:00:00Z",
    });
    mockDefaultModel = "model_main";
    hostAvailability = {};
    mockProviderRows = [provider()];
    mockModelRows = [model()];
  });

  async function configure() {
    render(<OrgSetupPage />, { wrapper });
    await screen.findByRole("button", { name: "Continue" }, { timeout: 5000 });
  }

  it("keeps independent provider connections available alongside the managed provider", async () => {
    await configure();
    for (const name of ["OpenAI", "Anthropic", "OpenRouter"]) {
      expect(
        screen.getByRole("button", { name: new RegExp("^Connect " + name) }),
      ).toBeInTheDocument();
    }
    expect(
      within(screen.getByRole("region", { name: "Providers" })).getByText("Everruns"),
    ).toBeInTheDocument();
    expect(screen.getByText("Connected")).toBeInTheDocument();
    expect(screen.queryByRole("radio")).not.toBeInTheDocument();
    expect(mockUpdateOrganization).not.toHaveBeenCalled();
  });

  it("continues with a usable managed provider without requiring another key", async () => {
    await configure();
    fireEvent.click(screen.getByRole("button", { name: "Continue" }));
    expect(await screen.findByRole("link", { name: /Open Platform Chat/ })).toHaveAttribute(
      "href",
      "/chats/ses_platform_chat",
    );
    expect(mockUpdateOrganization).not.toHaveBeenCalled();
  });

  it("shows the host's account availability and keeps unavailable models out of Continue", async () => {
    hostAvailability = {
      provider_managed: { status: "unavailable", message: "This account cannot run models yet." },
    };
    await configure();
    expect(screen.getAllByText("This account cannot run models yet.").length).toBeGreaterThan(0);
    expect(screen.getByRole("button", { name: "Continue" })).toBeDisabled();
    expect(screen.getByRole("button", { name: /^Connect OpenAI/ })).toBeEnabled();
    fireEvent.click(screen.getByRole("button", { name: "Skip for now" }));
    expect(await screen.findByRole("link", { name: /Add a model provider/ })).toBeInTheDocument();
  });

  it("can use another account while a host account is still being checked", async () => {
    hostAvailability = {
      provider_managed: { status: "checking", message: "Checking this account…" },
    };
    const account = provider("provider_direct", "OpenAI", false);
    mockProviderRows.push(account);
    mockModelRows.push(model("model_direct", account));
    await configure();
    expect(screen.getByRole("button", { name: "Continue" })).toBeDisabled();
    fireEvent.change(screen.getByRole("combobox", { name: "Default model" }), {
      target: { value: "model_direct" },
    });
    expect(screen.getByRole("button", { name: "Continue" })).toBeEnabled();
  });

  it("keeps skip actionable without claiming an unconnected provider is ready", async () => {
    mockProviderRows = [];
    mockModelRows = [];
    mockDefaultModel = null;
    await configure();
    expect(screen.getByRole("button", { name: "Continue" })).toBeDisabled();
    fireEvent.click(screen.getByRole("button", { name: "Skip for now" }));
    expect(await screen.findByRole("link", { name: /Add a model provider/ })).toHaveAttribute(
      "href",
      "/models/providers",
    );
    expect(screen.queryByRole("link", { name: /Open Platform Chat/ })).not.toBeInTheDocument();
  });

  it("does not count an unfinished OAuth provider row as usable intelligence", async () => {
    mockProviderRows = [
      { ...provider("provider_pending", "OpenRouter", false), api_key_set: false },
    ];
    mockModelRows = [];
    mockDefaultModel = null;
    await configure();
    expect(screen.getByRole("button", { name: "Continue" })).toBeDisabled();
    expect(
      screen.getByText("Connect a provider with an available chat model to continue."),
    ).toBeInTheDocument();
  });

  it("keeps the chosen model and other connections when an additional connection is cancelled", async () => {
    await configure();
    fireEvent.click(screen.getByRole("button", { name: /^Connect Anthropic/ }));
    expect(screen.getByRole("dialog", { name: "Connect anthropic" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Continue" })).toBeDisabled();
    fireEvent.click(screen.getByRole("button", { name: "Cancel connection" }));
    expect(screen.getByRole("combobox", { name: "Default model" })).toHaveValue("model_main");
    expect(
      within(screen.getByRole("region", { name: "Providers" })).getByText("Everruns"),
    ).toBeInTheDocument();
    expect(mockUpdateOrganization).not.toHaveBeenCalled();
    expect(mockCompleteOnboarding).not.toHaveBeenCalled();
  });

  it("combines provider catalogs and saves the explicitly chosen account before completion", async () => {
    const account = provider("provider_router", "OpenRouter", false);
    mockProviderRows.push(account);
    mockModelRows.push(model("model_router", account));
    await configure();
    const picker = screen.getByRole("combobox", { name: "Default model" });
    expect(screen.getByRole("option", { name: /Everruns/ })).toHaveValue("model_main");
    expect(screen.getByRole("option", { name: /OpenRouter/ })).toHaveValue("model_router");
    fireEvent.change(picker, { target: { value: "model_router" } });
    fireEvent.click(screen.getByRole("button", { name: "Continue" }));
    await waitFor(() => expect(mockCompleteOnboarding).toHaveBeenCalledTimes(1));
    expect(mockUpdateOrganization).toHaveBeenCalledWith({ default_model_id: "model_router" });
    expect(mockUpdateOrganization.mock.invocationCallOrder[0]).toBeLessThan(
      mockCompleteOnboarding.mock.invocationCallOrder[0],
    );
  });

  it("stays in setup if saving the model fails", async () => {
    mockDefaultModel = null;
    mockUpdateOrganization.mockRejectedValueOnce(new Error("unavailable"));
    await configure();
    fireEvent.change(screen.getByRole("combobox", { name: "Default model" }), {
      target: { value: "model_main" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Continue" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Could not save model defaults");
    expect(mockCompleteOnboarding).not.toHaveBeenCalled();
    expect(screen.getByRole("button", { name: "Continue" })).toBeEnabled();
  });

  it("waits for the default save before completing and prevents opening another connection meanwhile", async () => {
    const saved = Promise.withResolvers<unknown>();
    mockDefaultModel = null;
    mockUpdateOrganization.mockReturnValueOnce(saved.promise);
    await configure();
    fireEvent.change(screen.getByRole("combobox", { name: "Default model" }), {
      target: { value: "model_main" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Continue" }));
    expect(mockCompleteOnboarding).not.toHaveBeenCalled();
    expect(screen.getByRole("button", { name: /^Connect Anthropic/ })).toBeDisabled();
    expect(screen.getByRole("button", { name: "Other providers" })).toBeDisabled();
    expect(screen.getByRole("combobox", { name: "Default model" })).toBeDisabled();
    await act(async () => saved.resolve({}));
    expect(await screen.findByRole("link", { name: /Open Platform Chat/ })).toBeInTheDocument();
  });

  it("resumes an unfinished standard connection without creating another account", async () => {
    mockProviderRows.push({
      ...provider("provider_pending", "OpenRouter", false),
      api_key_set: false,
    });
    await configure();
    fireEvent.click(screen.getByRole("button", { name: "Connect OpenRouter" }));
    expect(screen.getByRole("dialog", { name: "Credentials OpenRouter" })).toBeInTheDocument();
  });

  it("does not implicitly resume an unrelated custom endpoint from a featured connection", async () => {
    mockProviderRows.push({
      ...provider("provider_custom", "Custom proxy", false),
      api_key_set: false,
      base_url: "https://proxy.example/v1",
    });
    await configure();
    fireEvent.click(screen.getByRole("button", { name: "Connect OpenRouter" }));
    expect(screen.getByRole("dialog", { name: "Connect openrouter" })).toBeInTheDocument();
    expect(
      screen.queryByRole("dialog", { name: "Credentials Custom proxy" }),
    ).not.toBeInTheDocument();
  });

  it("resumes model review for the connected account after OAuth", async () => {
    mockProviderRows.push(provider("provider_router", "OpenRouter", false));
    window.history.replaceState(
      null,
      "",
      "/orgs/org_test123/setup?connected=openrouter&connected_provider=provider_router",
    );
    await configure();
    expect(await screen.findByRole("dialog", { name: "Review OpenRouter" })).toBeInTheDocument();
    expect(window.location.search).toBe("");
    expect(screen.getByRole("combobox", { name: "Default model" })).toHaveValue("model_main");
    expect(mockUpdateOrganization).not.toHaveBeenCalled();
  });

  it.each(["provider_missing", "provider_managed"])(
    "does not open model review for unqualified OAuth feedback: %s",
    async (id) => {
      window.history.replaceState(null, "", "/orgs/org_test123/setup?connected_provider=" + id);
      await configure();
      expect(await screen.findByRole("alert")).toHaveTextContent("could not be confirmed");
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
      expect(mockUpdateOrganization).not.toHaveBeenCalled();
    },
  );
});
