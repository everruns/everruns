import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import OrganizationPage from "@/app/(main)/settings/organization/page";
import { ApiError } from "@/lib/api/client";
import { PageChatProvider } from "@/test-utils/page-chat-provider";
import type { ChatModeState } from "@/components/chat-mode/chat-mode-context";

jest.mock("@/components/organizations/workload-settings", () => ({
  AdminWorkloadSettings: () => <div data-testid="workload-settings" />,
}));

jest.mock("@/components/credentials/scoped-credentials-panel", () => ({
  ScopedCredentialsPanel: ({ owner }: { owner: { scope: string; usage: string } }) => (
    <div data-testid="scoped-credentials" data-scope={owner.scope} data-usage={owner.usage} />
  ),
}));

const mockPush = jest.fn();
const mockSetCurrentOrg = jest.fn();
const mockMutateAsync = jest.fn();
const mockUpdateOrganization = jest.fn();
const mockSaveEgressPatterns = jest.fn();
type MockEgressAllowlist = {
  granted: boolean;
  open?: boolean;
  patterns: string[];
  mode: string;
  max_patterns: number;
  can_edit: boolean;
  can_grant: boolean;
};
let mockEgressAllowlist: MockEgressAllowlist | undefined;
let mockOrganization = {
  id: "org-1",
  name: "Current Org",
  default_model_id: "model-1" as string | null,
  default_harness_id: "harness-generic",
  base_harness_id: "harness-base",
};

jest.mock("next/navigation", () => ({
  useRouter: () => ({
    push: mockPush,
  }),
}));

const ROLE_LEVELS: Record<string, number> = { owner: 3, admin: 2, member: 1 };
let viewerRole: "owner" | "admin" | "member" = "owner";

jest.mock("@/providers/org-provider", () => ({
  useOrg: () => ({
    currentOrg: { public_id: "org-1", name: "Current Org", role: viewerRole },
    organizations: [
      { public_id: "org-1", name: "Current Org", role: viewerRole },
      { public_id: "org-2", name: "Second Org", role: "member" },
    ],
    setCurrentOrg: mockSetCurrentOrg,
    hasRole: (required: string) => (ROLE_LEVELS[viewerRole] ?? 0) >= (ROLE_LEVELS[required] ?? 0),
  }),
}));

jest.mock("@/hooks/use-organizations", () => ({
  useOrganization: () => ({
    data: mockOrganization,
    isLoading: false,
    error: null,
  }),
  useUpdateOrganization: () => ({
    mutateAsync: mockUpdateOrganization,
    isPending: false,
    isError: false,
    isSuccess: false,
    error: null,
  }),
  useCreateOrganization: () => ({
    mutateAsync: mockMutateAsync,
    isPending: false,
    isError: false,
    error: null,
  }),
  useOrgEgressAllowlist: () => ({
    data: mockEgressAllowlist,
    isLoading: false,
    error: null,
  }),
  useSetOrgEgressAllowlist: () => ({
    mutateAsync: mockSaveEgressPatterns,
    isPending: false,
    error: null,
  }),
}));

jest.mock("@/hooks", () => ({
  useHarnesses: () => ({
    data: [
      { id: "harness-generic", name: "Generic" },
      { id: "harness-base", name: "Base" },
    ],
  }),
  usePageTitle: jest.fn(),
}));

jest.mock("@/components/models/model-picker", () => ({
  ModelPicker: ({
    value,
    onChange,
    disabled,
  }: {
    value: string;
    onChange: (value: string) => void;
    disabled?: boolean;
  }) => (
    <select
      aria-label="Default model"
      value={value}
      disabled={disabled}
      onChange={(e) => onChange(e.target.value)}
    >
      <option value="">No default model</option>
      <option value="model-1">Default Model</option>
      <option value="model-2">Alternate Model</option>
    </select>
  ),
}));

jest.mock("@/components/harnesses/harness-select", () => ({
  HarnessSelect: ({
    value,
    onValueChange,
    placeholder,
    disabled,
  }: {
    value: string;
    onValueChange: (value: string) => void;
    placeholder: string;
    disabled?: boolean;
  }) => (
    <select
      aria-label={placeholder}
      value={value}
      disabled={disabled}
      onChange={(e) => onValueChange(e.target.value)}
    >
      <option value="harness-generic">Generic</option>
      <option value="harness-base">Base</option>
    </select>
  ),
}));

jest.mock("@/components/organizations/everruns-github-app-settings", () => ({
  EverrunsGitHubAppSettings: () => <section aria-label="Everruns GitHub App" />,
}));

jest.mock("@/components/organizations/quality-monitoring-settings", () => ({
  QualityMonitoringSettings: () => <section aria-label="Compaction monitoring" />,
}));

describe("OrganizationPage", () => {
  beforeEach(() => {
    viewerRole = "owner";
    mockPush.mockClear();
    mockSetCurrentOrg.mockClear();
    mockMutateAsync.mockClear();
    mockUpdateOrganization.mockClear();
    mockUpdateOrganization.mockResolvedValue({});
    mockEgressAllowlist = undefined;
    mockSaveEgressPatterns.mockReset();
    mockSaveEgressPatterns.mockResolvedValue({});
    mockOrganization = {
      id: "org-1",
      name: "Current Org",
      default_model_id: "model-1",
      default_harness_id: "harness-generic",
      base_harness_id: "harness-base",
    };
  });

  it("renders accessible organizations separately from general settings", () => {
    render(<OrganizationPage />);

    // Nothing was edited, so no section claims to have saved anything.
    expect(screen.queryByText("Saved")).not.toBeInTheDocument();

    expect(screen.getByRole("heading", { name: "Organization" })).toBeInTheDocument();
    expect(screen.getByRole("heading", { name: "Models" })).toBeInTheDocument();
    expect(screen.getByRole("heading", { name: "Harnesses" })).toBeInTheDocument();
    expect(screen.getByLabelText("Default model")).toBeInTheDocument();
    expect(screen.getByLabelText("Select default harness")).toBeInTheDocument();
    expect(screen.getByLabelText("Select base harness")).toBeInTheDocument();
    expect(screen.getByRole("heading", { name: "Organizations" })).toBeInTheDocument();
    expect(screen.getByRole("table", { name: "Organizations" })).toBeInTheDocument();
    expect(screen.getByRole("columnheader", { name: "Organization" })).toBeInTheDocument();
    expect(screen.queryByRole("columnheader", { name: "ID" })).not.toBeInTheDocument();
    expect(screen.getByRole("columnheader", { name: "Role" })).toBeInTheDocument();
    expect(screen.getByRole("columnheader", { name: "Status" })).toBeInTheDocument();
    expect(screen.getByRole("columnheader", { name: "Actions" })).toBeInTheDocument();
    expect(screen.getAllByText("Current Org").length).toBeGreaterThan(0);
    expect(screen.getByText("Second Org")).toBeInTheDocument();
    expect(screen.getByDisplayValue("org-1")).toBeInTheDocument();
    expect(screen.getAllByRole("button", { name: "Copy ID: org-1" })).not.toHaveLength(0);
    expect(screen.getByRole("button", { name: "Copy ID: org-2" })).toBeInTheDocument();
    expect(screen.getByText("Current")).toBeInTheDocument();
  });

  describe("member (read-only)", () => {
    beforeEach(() => {
      viewerRole = "member";
    });

    it("renders every org setting read-only with an explanatory notice", () => {
      render(<OrganizationPage />);

      expect(
        screen.getByText(/Only organization owners and admins can change these settings/),
      ).toBeInTheDocument();
      expect(screen.getByLabelText("Organization name")).toHaveAttribute("readonly");
      expect(screen.getByLabelText("Default model")).toBeDisabled();
      expect(screen.getByLabelText("Select default harness")).toBeDisabled();
      expect(screen.getByLabelText("Select base harness")).toBeDisabled();
      // The idle "Saved" badge is misleading when the viewer cannot save at all.
      expect(screen.queryByText("Saved")).not.toBeInTheDocument();
    });

    it("hides the Everruns GitHub App links, which only admins manage", () => {
      render(<OrganizationPage />);
      expect(screen.queryByRole("region", { name: "Everruns GitHub App" })).not.toBeInTheDocument();
    });

    it("never issues an update that the backend would reject with 403", async () => {
      jest.useFakeTimers();

      render(<OrganizationPage />);

      fireEvent.change(screen.getByLabelText("Organization name"), {
        target: { value: "Renamed Org" },
      });

      await act(async () => {
        jest.advanceTimersByTime(700);
        await Promise.resolve();
      });

      expect(mockUpdateOrganization).not.toHaveBeenCalled();
      expect(screen.queryByText("Unsaved changes")).not.toBeInTheDocument();

      jest.useRealTimers();
    });

    it("still lists organizations and allows creating one", () => {
      render(<OrganizationPage />);

      expect(screen.getByRole("table", { name: "Organizations" })).toBeInTheDocument();
      expect(screen.getByRole("button", { name: "Create Organization" })).toBeEnabled();
    });
  });

  it("shows admins the Everruns GitHub App links", () => {
    viewerRole = "admin";
    render(<OrganizationPage />);
    expect(screen.getByRole("region", { name: "Everruns GitHub App" })).toBeInTheDocument();
  });

  it("switches to another organization", () => {
    render(<OrganizationPage />);

    fireEvent.click(screen.getByRole("button", { name: "Switch to Second Org" }));

    expect(mockSetCurrentOrg).toHaveBeenCalledWith({
      public_id: "org-2",
      name: "Second Org",
      role: "member",
    });
  });

  it("creates a new organization and routes to setup", async () => {
    mockMutateAsync.mockResolvedValue({ id: "org-3", name: "New Org" });

    render(<OrganizationPage />);

    fireEvent.click(screen.getByRole("button", { name: "Create Organization" }));
    fireEvent.change(screen.getByLabelText("Name"), { target: { value: "New Org" } });
    fireEvent.click(screen.getByRole("button", { name: "Create" }));

    await waitFor(() => {
      expect(mockMutateAsync).toHaveBeenCalledWith({ name: "New Org" });
      expect(mockSetCurrentOrg).toHaveBeenCalledWith({
        public_id: "org-3",
        name: "New Org",
        role: "owner",
      });
      expect(mockPush).toHaveBeenCalledWith("/orgs/org-3/setup");
    });
  });

  it("autosaves organization identity changes", async () => {
    jest.useFakeTimers();

    render(<OrganizationPage />);

    fireEvent.change(screen.getByLabelText("Organization name"), {
      target: { value: "Renamed Org" },
    });

    expect(screen.getByText("Unsaved changes")).toBeInTheDocument();

    await act(async () => {
      jest.advanceTimersByTime(700);
      await Promise.resolve();
    });

    await waitFor(() => {
      expect(mockUpdateOrganization).toHaveBeenCalledWith({
        name: "Renamed Org",
      });
    });

    jest.useRealTimers();
  });

  it("autosaves only the changed model setting", async () => {
    jest.useFakeTimers();

    render(<OrganizationPage />);

    fireEvent.change(screen.getByLabelText("Default model"), {
      target: { value: "model-2" },
    });

    await act(async () => {
      jest.advanceTimersByTime(700);
      await Promise.resolve();
    });

    expect(mockUpdateOrganization).toHaveBeenLastCalledWith({
      default_model_id: "model-2",
    });

    jest.useRealTimers();
  });

  it("clears the default model override when the selection is empty", async () => {
    jest.useFakeTimers();

    render(<OrganizationPage />);

    fireEvent.change(screen.getByLabelText("Default model"), {
      target: { value: "" },
    });

    await act(async () => {
      jest.advanceTimersByTime(700);
      await Promise.resolve();
    });

    expect(mockUpdateOrganization).toHaveBeenLastCalledWith({ default_model_id: null });
    jest.useRealTimers();
  });

  it.each([
    [
      new ApiError(403, "Forbidden", "Only organization admins can update organization settings"),
      "Only organization admins can update organization settings",
    ],
    [new TypeError("Failed to fetch"), "Unable to reach the server"],
  ])("shows actionable model save errors contextually", async (error, message) => {
    jest.useFakeTimers();
    mockUpdateOrganization.mockRejectedValueOnce(error);

    render(<OrganizationPage />);
    fireEvent.change(screen.getByLabelText("Default model"), {
      target: { value: "model-2" },
    });

    await act(async () => {
      jest.advanceTimersByTime(700);
      await Promise.resolve();
    });

    await waitFor(() => expect(screen.getByRole("alert")).toHaveTextContent(message));
    expect(screen.getByRole("region", { name: "Models" })).toHaveTextContent(message);
    expect(screen.getByRole("region", { name: "Harnesses" })).not.toHaveTextContent(message);

    jest.useRealTimers();
  });

  it("saves model and harness changes independently while requests overlap", async () => {
    jest.useFakeTimers();
    let resolveModel: () => void = () => {};
    let resolveHarness: () => void = () => {};
    mockUpdateOrganization.mockImplementation((payload) => {
      return new Promise<void>((resolve) => {
        if ("default_model_id" in payload) resolveModel = resolve;
        else resolveHarness = resolve;
      });
    });

    render(<OrganizationPage />);
    fireEvent.change(screen.getByLabelText("Default model"), {
      target: { value: "model-2" },
    });
    fireEvent.change(screen.getByLabelText("Select default harness"), {
      target: { value: "harness-base" },
    });

    await act(async () => {
      jest.advanceTimersByTime(700);
      await Promise.resolve();
    });

    expect(mockUpdateOrganization).toHaveBeenCalledWith({ default_model_id: "model-2" });
    expect(mockUpdateOrganization).toHaveBeenCalledWith({
      default_harness_id: "harness-base",
      base_harness_id: "harness-base",
    });
    expect(screen.getByRole("region", { name: "Models" })).toHaveTextContent("Saving");
    expect(screen.getByRole("region", { name: "Harnesses" })).toHaveTextContent("Saving");

    await act(async () => {
      resolveHarness();
      await Promise.resolve();
    });
    expect(screen.getByRole("region", { name: "Harnesses" })).toHaveTextContent("Saved");
    expect(screen.getByRole("region", { name: "Models" })).toHaveTextContent("Saving");

    await act(async () => {
      resolveModel();
      await Promise.resolve();
    });
    expect(screen.getByRole("region", { name: "Models" })).toHaveTextContent("Saved");

    jest.useRealTimers();
  });

  it("omits an empty default model from autosave payloads", async () => {
    jest.useFakeTimers();
    mockOrganization = {
      ...mockOrganization,
      default_model_id: null,
    };

    render(<OrganizationPage />);

    fireEvent.change(screen.getByLabelText("Organization name"), {
      target: { value: "Renamed Org" },
    });

    await act(async () => {
      jest.advanceTimersByTime(700);
      await Promise.resolve();
    });

    await waitFor(() => {
      expect(mockUpdateOrganization).toHaveBeenCalledWith({
        name: "Renamed Org",
      });
    });

    jest.useRealTimers();
  });

  it("ignores stale autosaves after the loaded organization changes", async () => {
    jest.useFakeTimers();
    let resolveSave: () => void = () => {};
    mockUpdateOrganization.mockReturnValueOnce(
      new Promise<void>((resolve) => {
        resolveSave = resolve;
      }),
    );

    const { rerender } = render(<OrganizationPage />);

    fireEvent.change(screen.getByLabelText("Organization name"), {
      target: { value: "Renamed Org" },
    });

    await act(async () => {
      jest.advanceTimersByTime(700);
      await Promise.resolve();
    });

    mockOrganization = {
      id: "org-2",
      name: "Second Org",
      default_model_id: "model-1",
      default_harness_id: "harness-generic",
      base_harness_id: "harness-base",
    };

    rerender(<OrganizationPage />);

    await act(async () => {
      resolveSave();
      await Promise.resolve();
    });

    expect(screen.getByLabelText("Organization name")).toHaveValue("Second Org");

    jest.useRealTimers();
  });

  it("saves only changed Adoption settings without pinning implicit harness defaults", async () => {
    mockOrganization.default_harness_id = "";
    mockOrganization.base_harness_id = "";
    const mode: ChatModeState = {
      page: { route: "/settings/organization", label: "Organization" },
      pageContainer: { current: null },
      open: true,
      setOpen: () => {},
      actions: [],
      recordAction: () => {},
      registerPage: () => () => {},
    };
    render(
      <PageChatProvider value={mode}>
        <OrganizationPage />
      </PageChatProvider>,
    );
    fireEvent.change(screen.getByLabelText("Organization name"), {
      target: { value: "Reviewed Org" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Save changes" }));
    await waitFor(() =>
      expect(mockUpdateOrganization).toHaveBeenCalledWith({ name: "Reviewed Org" }),
    );
  });

  describe("outbound allowlist", () => {
    const allowlist = (overrides: Partial<MockEgressAllowlist> = {}): MockEgressAllowlist => ({
      granted: false,
      patterns: [],
      mode: "curated-writes",
      max_patterns: 50,
      can_edit: true,
      can_grant: false,
      ...overrides,
    });

    it("tells org admins a platform administrator must enable it", () => {
      mockEgressAllowlist = allowlist({ patterns: ["api.acme.com"] });
      render(<OrganizationPage />);

      expect(screen.getByRole("heading", { name: "Outbound allowlist" })).toBeInTheDocument();
      expect(screen.getByText(/A platform administrator must enable this/)).toBeInTheDocument();
      expect(screen.queryByLabelText("Host patterns")).not.toBeInTheDocument();
      expect(screen.queryByRole("switch")).not.toBeInTheDocument();
    });

    it("lets a granted org admin save one pattern per line", async () => {
      mockEgressAllowlist = allowlist({ granted: true, patterns: ["api.acme.com"] });
      render(<OrganizationPage />);

      const editor = screen.getByLabelText("Host patterns");
      expect(editor).toHaveValue("api.acme.com");
      fireEvent.change(editor, { target: { value: "api.acme.com\n\n *.acme.io " } });
      await act(async () => {
        fireEvent.click(screen.getByRole("button", { name: "Save" }));
      });

      expect(mockSaveEgressPatterns).toHaveBeenCalledWith(["api.acme.com", "*.acme.io"]);
    });

    it("shows a granted list read-only to members", () => {
      mockEgressAllowlist = allowlist({
        granted: true,
        patterns: ["api.acme.com"],
        can_edit: false,
      });
      render(<OrganizationPage />);

      expect(screen.getByLabelText("Host patterns")).toHaveAttribute("readonly");
      expect(screen.queryByRole("button", { name: "Save" })).not.toBeInTheDocument();
    });

    it("tells an org with open outbound access the list is not needed", () => {
      mockEgressAllowlist = allowlist({ open: true });
      render(<OrganizationPage />);

      expect(screen.getByText(/This organization has open outbound access/)).toBeInTheDocument();
    });

    it("never offers a grant toggle, even to platform users", () => {
      mockEgressAllowlist = allowlist({ can_grant: true });
      render(<OrganizationPage />);

      expect(screen.queryByRole("switch")).not.toBeInTheDocument();
    });
  });
});

it("shows organization credential management only to organization managers", () => {
  viewerRole = "owner";
  const { rerender } = render(<OrganizationPage />);
  expect(screen.getByTestId("scoped-credentials")).toHaveAttribute("data-scope", "organization");
  expect(screen.getByTestId("scoped-credentials")).toHaveAttribute("data-usage", "service");
  viewerRole = "member";
  rerender(<OrganizationPage />);
  expect(screen.queryByTestId("scoped-credentials")).not.toBeInTheDocument();
});
