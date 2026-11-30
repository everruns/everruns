import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { ReactNode } from "react";
import { ModelsShell as ModelsPage } from "@/app/(main)/models/(tabs)/models-shell";
import { updateModel } from "@/lib/api/providers";
import { ApiError } from "@/lib/api/client";
import type { ModelWithProvider, Organization } from "@/lib/api/types";

const mockUseSearchParams = jest.fn();
const mockRouterReplace = jest.fn();
const mockRouter = { push: jest.fn(), replace: mockRouterReplace };
let mockPathname = "/models";

jest.mock("next/navigation", () => ({
  usePathname: () => mockPathname,
  useSearchParams: () => mockUseSearchParams(),
  // Stable, like Next.js's router: effects that depend on it rerun only on change.
  useRouter: () => mockRouter,
}));

jest.mock("next/link", () => ({
  __esModule: true,
  default: ({ children, href }: { children: React.ReactNode; href: string }) => (
    <a href={href}>{children}</a>
  ),
}));

let mockCanManage = true;
jest.mock("@/hooks/use-policies", () => ({
  usePolicies: () => ({ can: () => mockCanManage }),
}));

const mockProviders = [
  {
    id: "provider-1",
    name: "OpenAI Production",
    provider_type: "openai",
    status: "active",
    api_key_set: true,
    base_url: "https://api.openai.com/v1",
    created_at: "2024-01-01T00:00:00Z",
    updated_at: "2024-01-01T00:00:00Z",
  },
  {
    id: "provider-2",
    name: "Anthropic Dev",
    provider_type: "anthropic",
    status: "active",
    api_key_set: true,
    base_url: null,
    created_at: "2024-01-01T00:00:00Z",
    updated_at: "2024-01-01T00:00:00Z",
  },
];

const model = (overrides: Partial<ModelWithProvider>): ModelWithProvider =>
  ({
    id: "model-1",
    model_id: "gpt-5.2",
    display_name: "GPT-5.2",
    provider_id: "provider-1",
    provider_name: "OpenAI Production",
    provider_type: "openai",
    healthy: true,
    enabled: true,
    capabilities: ["chat", "function_calling"],
    created_at: "2024-01-01T00:00:00Z",
    updated_at: "2024-01-01T00:00:00Z",
    ...overrides,
  }) as ModelWithProvider;

const mockUseProviders = jest.fn();
const mockUseModels = jest.fn();
const mockSetModelsEnabled = jest.fn();
const mockReview = jest.fn();
const mockUpdateOrganization = jest.fn((_data: unknown) => Promise.resolve());

jest.mock("@/hooks/use-providers", () => ({
  useImageDefault: () => ({
    data: null,
    setDefault: { isPending: false, mutateAsync: jest.fn() },
  }),
  useDecisionDefault: () => ({
    data: null,
    setDefault: { isPending: false, mutateAsync: jest.fn() },
  }),
  useProvidersConfig: () => ({ data: undefined }),
  useModelProfiles: () => ({ data: [] }),
  useProviders: () => mockUseProviders(),
  useModels: () => mockUseModels(),
  useCreateModel: () => ({ mutateAsync: jest.fn(), isPending: false }),
  useCreateProvider: () => ({ mutateAsync: jest.fn(), isPending: false }),
  useDeleteModel: () => ({ mutateAsync: jest.fn(), isPending: false }),
  useSyncProviderModels: () => ({ mutateAsync: jest.fn(), isPending: false }),
  useUpdateProvider: () => ({ mutateAsync: jest.fn(), isPending: false }),
  useSetModelsEnabled: () => ({ mutateAsync: mockSetModelsEnabled, isPending: false }),
  useReviewProviderModels: () => ({ mutateAsync: mockReview, isPending: false }),
}));

const mockBaseOrg: Organization = {
  id: "org_1",
  name: "Test Org",
  default_model_id: "model-1",
  default_harness_id: null,
  base_harness_id: null,
  default_provider_per_service: {},
  system_decisions: "deployment",
  created_at: "2024-01-01",
  updated_at: "2024-01-01",
  onboarding_completed_at: "2024-01-01",
};
let mockOrg = { ...mockBaseOrg };

jest.mock("@/hooks/use-organizations", () => ({
  useOrganization: () => ({
    data: mockOrg,
    isLoading: false,
    error: null,
  }),
  useUpdateOrganization: () => ({
    mutateAsync: (data: unknown) => mockUpdateOrganization(data),
    isPending: false,
  }),
}));

jest.mock("@/lib/api/providers", () => ({
  updateModel: jest.fn(),
  checkProviderCredentials: jest.fn(),
  providerSupportsOAuth: jest.fn(() => false),
  providerOAuthAuthorizeUrl: jest.fn(),
}));

describe("ModelsPage", () => {
  let queryClient: QueryClient;
  const wrapper = ({ children }: { children: ReactNode }) => (
    <QueryClientProvider client={queryClient}>{children}</QueryClientProvider>
  );
  const setModels = (data: ModelWithProvider[]) =>
    mockUseModels.mockReturnValue({ data, isLoading: false, error: null });

  beforeEach(() => {
    jest.clearAllMocks();
    mockCanManage = true;
    mockOrg = { ...mockBaseOrg };
    queryClient = new QueryClient({
      defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
    });
    mockUseProviders.mockReturnValue({ data: mockProviders, isLoading: false, error: null });
    setModels([model({})]);
    mockUseSearchParams.mockReturnValue(new URLSearchParams());
    mockPathname = "/models";
    mockSetModelsEnabled.mockResolvedValue({ failed: [] });
    mockReview.mockResolvedValue(undefined);
  });

  it("links each tab to its own path", () => {
    render(<ModelsPage />, { wrapper });
    expect(screen.getByRole("link", { name: /^Models/ })).toHaveAttribute("href", "/models");
    expect(screen.getByRole("link", { name: /^Providers/ })).toHaveAttribute(
      "href",
      "/models/providers",
    );
    expect(screen.getByRole("link", { name: /^Defaults/ })).toHaveAttribute(
      "href",
      "/models/defaults",
    );
  });

  it("opens the tab its path names", () => {
    mockPathname = "/models/providers";
    render(<ModelsPage />, { wrapper });
    // The Providers tab, not the model list with its status filter.
    expect(screen.queryByRole("button", { name: /^Enabled/ })).not.toBeInTheDocument();
  });

  it("explains a provider sign-in that did not finish and clears it from the URL", () => {
    mockPathname = "/models/providers";
    mockUseSearchParams.mockReturnValue(new URLSearchParams("connect_error=expired"));
    render(<ModelsPage />, { wrapper });
    expect(
      screen.getByText(/sign-in expired or was started in another browser/),
    ).toBeInTheDocument();
    expect(mockRouterReplace).toHaveBeenCalledWith("/models/providers", { scroll: false });
  });

  it("keeps filters as query params on the tab's path", () => {
    mockUseSearchParams.mockReturnValue(new URLSearchParams("provider=provider-1"));
    render(<ModelsPage />, { wrapper });
    fireEvent.click(screen.getByRole("button", { name: /^Available/ }));
    expect(mockRouterReplace).toHaveBeenCalledWith("/models?provider=provider-1&status=available", {
      scroll: false,
    });
  });

  it("labels rows and marks the org default", () => {
    render(<ModelsPage />, { wrapper });
    expect(screen.getByText("GPT-5.2")).toBeInTheDocument();
    expect(screen.getByText("Org default")).toBeInTheDocument();
  });

  it("shows enabled models by default once there are any", () => {
    setModels([model({}), model({ id: "model-2", display_name: "GPT Old", enabled: false })]);
    render(<ModelsPage />, { wrapper });
    expect(screen.getByText("GPT-5.2")).toBeInTheDocument();
    expect(screen.queryByText("GPT Old")).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: /Enabled/, pressed: true })).toBeInTheDocument();
  });

  it("filters by the provider in the URL", () => {
    mockUseSearchParams.mockReturnValue(new URLSearchParams("provider=provider-2&status=all"));
    setModels([
      model({}),
      model({
        id: "model-2",
        display_name: "Claude Sonnet 5.5",
        provider_id: "provider-2",
        provider_name: "Anthropic Dev",
        provider_type: "anthropic",
      }),
    ]);
    render(<ModelsPage />, { wrapper });
    expect(screen.getByText("Claude Sonnet 5.5")).toBeInTheDocument();
    expect(screen.queryByText("GPT-5.2")).not.toBeInTheDocument();
    expect(screen.getByRole("link", { name: /Clear provider filter/ })).toHaveAttribute(
      "href",
      "/models",
    );
  });

  it("sorts newest release first, undated last", () => {
    mockUseSearchParams.mockReturnValue(new URLSearchParams("status=all"));
    setModels([
      model({ id: "undated", display_name: "GPT Undated" }),
      model({
        id: "older",
        display_name: "GPT Older",
        profile: { release_date: "2024-01-01" },
      } as Partial<ModelWithProvider>),
      model({
        id: "newer",
        display_name: "GPT Newer",
        profile: { release_date: "2025-04-14" },
      } as Partial<ModelWithProvider>),
    ]);
    render(<ModelsPage />, { wrapper });
    const order = ["GPT Newer", "GPT Older", "GPT Undated"].map((name) => screen.getByText(name));
    expect(
      order[0].compareDocumentPosition(order[1]) & Node.DOCUMENT_POSITION_FOLLOWING,
    ).toBeTruthy();
    expect(
      order[1].compareDocumentPosition(order[2]) & Node.DOCUMENT_POSITION_FOLLOWING,
    ).toBeTruthy();
  });

  it("pages a large catalog", () => {
    mockUseSearchParams.mockReturnValue(new URLSearchParams("status=all"));
    setModels(
      Array.from({ length: 120 }, (_, i) =>
        model({ id: `m-${i}`, display_name: `Model ${i}`, enabled: false }),
      ),
    );
    render(<ModelsPage />, { wrapper });
    expect(screen.getByText("Showing 50 of 120")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Show 50 more" }));
    expect(screen.getByText("Showing 100 of 120")).toBeInTheDocument();
  });

  it("reviews new models in bulk and marks the provider reviewed", async () => {
    setModels([
      model({}),
      model({ id: "new-1", display_name: "GPT New", enabled: false, is_new: true }),
    ]);
    render(<ModelsPage />, { wrapper });
    expect(screen.getByText(/1 new model discovered/)).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Review" }));

    const drawer = await screen.findByRole("dialog");
    fireEvent.click(within(drawer).getByRole("checkbox", { name: /GPT New/ }));
    fireEvent.click(within(drawer).getByRole("button", { name: "Enable 1 model" }));

    await waitFor(() =>
      expect(mockSetModelsEnabled).toHaveBeenCalledWith([{ id: "new-1", enabled: true }]),
    );
    expect(mockReview).toHaveBeenCalledWith(["provider-1"]);
  });

  it("is read-only without the models permission", () => {
    mockCanManage = false;
    render(<ModelsPage />, { wrapper });
    expect(screen.queryByRole("button", { name: "Connect provider" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /Disable/ })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /Add model/ })).not.toBeInTheDocument();
  });

  it("shows an error when models fail to load", () => {
    mockUseModels.mockReturnValue({ data: [], isLoading: false, error: new Error("Network") });
    render(<ModelsPage />, { wrapper });
    expect(screen.getByText(/Failed to load models/)).toBeInTheDocument();
  });

  it("disables Add model when no providers exist", () => {
    mockUseProviders.mockReturnValue({ data: [], isLoading: false, error: null });
    render(<ModelsPage />, { wrapper });
    expect(screen.getByRole("button", { name: /Add model/ })).toBeDisabled();
  });

  it("groups defaults into Chat, Decisions, Images and Other services", () => {
    mockPathname = "/models/defaults";
    render(<ModelsPage />, { wrapper });
    const chat = screen.getByRole("region", { name: "Chat" });
    const decisions = screen.getByRole("region", { name: "Decisions" });
    const other = screen.getByRole("region", { name: "Other services" });
    expect(within(chat).getByLabelText("Default model")).toBeInTheDocument();
    expect(within(decisions).getByLabelText("Default decision model")).toBeInTheDocument();
    expect(
      within(decisions).getByRole("combobox", { name: "System decisions" }),
    ).toBeInTheDocument();
    const images = screen.getByRole("region", { name: "Images" });
    expect(within(images).getByLabelText("Default image model")).toBeInTheDocument();
    for (const label of ["Realtime (voice)", "Embeddings", "Rerank"]) {
      expect(within(other).getByLabelText(label)).toBeInTheDocument();
    }
  });

  it.each(["Default", "Small", "Coding", "Research"])(
    "saves the %s model and reasoning together",
    async (label) => {
      mockPathname = "/models/defaults";
      const role = label.toLowerCase();
      mockOrg = { ...mockBaseOrg, [`${role}_model_id`]: "model-1" };
      setModels([
        model({
          profile: {
            reasoning: true,
            reasoning_effort: {
              values: [
                { value: "low", name: "Low" },
                { value: "high", name: "High" },
              ],
              default: "low",
            },
          } as ModelWithProvider["profile"],
        }),
      ]);
      render(<ModelsPage />, { wrapper });
      fireEvent.change(screen.getByRole("combobox", { name: `${label} model · Reasoning` }), {
        target: { value: "high" },
      });
      await waitFor(() =>
        expect(mockUpdateOrganization).toHaveBeenCalledWith({
          [`${role}_model_id`]: "model-1",
          [`${role}_model_request_defaults`]: { reasoning_effort: "high" },
        }),
      );
    },
  );

  it("labels inherited coding reasoning as the default model settings", () => {
    mockPathname = "/models/defaults";
    mockOrg = {
      ...mockBaseOrg,
      coding_model_id: null,
      default_model_request_defaults: { reasoning_effort: "low" },
    };
    render(<ModelsPage />, { wrapper });
    const coding = screen.getByRole("combobox", { name: "Coding model · Reasoning" });
    expect(within(coding).getByRole("option", { name: "Use default model reasoning" })).toHaveValue(
      "",
    );
  });

  it("keeps unsupported reasoning levels visible and lets an admin clear them", async () => {
    const { ModelDefaultReasoning } = await import("@/components/models/model-default-reasoning");
    const change = jest.fn();
    render(
      <ModelDefaultReasoning
        label="Default model"
        value="high"
        disabled={false}
        model={model({})}
        onChange={change}
      />,
    );
    expect(screen.getByRole("status")).toHaveTextContent("no longer supports");
    fireEvent.change(screen.getByRole("combobox"), { target: { value: "" } });
    expect(change).toHaveBeenCalledWith("");
  });

  it("lets the organization answer system decisions with its own model", async () => {
    mockPathname = "/models/defaults";
    render(<ModelsPage />, { wrapper });
    const trigger = screen.getByRole("combobox", { name: "System decisions" });
    expect(trigger).toHaveTextContent("Deployment default");
    fireEvent.click(trigger);
    const option = await screen.findByRole("option", {
      name: "This organization's decision model",
    });
    fireEvent.pointerDown(option, { pointerType: "mouse" });
    fireEvent.click(option);
    await waitFor(() =>
      expect(mockUpdateOrganization).toHaveBeenCalledWith({ system_decisions: "organization" }),
    );
  });

  // EVE-954 / Sentry EVERRUNS-1Y: a rejected action used to escape the async
  // handler unhandled — nothing on screen, the control silently reverting, and
  // the rejection reported to Sentry as an unhandled promise rejection.
  it("reports a failed toggle to the operator instead of rejecting unhandled", async () => {
    (updateModel as jest.Mock).mockRejectedValueOnce(
      new ApiError(404, "Not Found", "Model not found"),
    );
    const unhandled = jest.fn();
    window.addEventListener("unhandledrejection", unhandled);

    render(<ModelsPage />, { wrapper });
    fireEvent.click(screen.getByRole("button", { name: /Disable/i }));

    expect(await screen.findByRole("alert")).toHaveTextContent(
      "Failed to disable model: Model not found",
    );
    expect(unhandled).not.toHaveBeenCalled();
    window.removeEventListener("unhandledrejection", unhandled);
  });

  it("clears a previous failure when the next action succeeds", async () => {
    (updateModel as jest.Mock)
      .mockRejectedValueOnce(new ApiError(404, "Not Found", "Model not found"))
      .mockResolvedValueOnce(undefined);

    render(<ModelsPage />, { wrapper });
    fireEvent.click(screen.getByRole("button", { name: /Disable/i }));
    expect(await screen.findByRole("alert")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: /Disable/i }));
    await waitFor(() => expect(screen.queryByRole("alert")).not.toBeInTheDocument());
  });

  it("reports a non-Error rejection without rendering [object Object]", async () => {
    (updateModel as jest.Mock).mockRejectedValueOnce({ nope: true });
    render(<ModelsPage />, { wrapper });
    fireEvent.click(screen.getByRole("button", { name: /Disable/i }));
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "Failed to disable model: Unexpected error",
    );
  });
});

// Consumer action tests stub the decision boundary; dialog lifecycle is covered separately.
jest.mock("@/components/ui/confirmation-provider", () => ({
  useConfirmation: () => (message: string) => Promise.resolve(window.confirm(message)),
}));
