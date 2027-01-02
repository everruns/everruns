import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { OrgAiClientsPanel } from "@/components/connections/org-ai-clients-panel";

// Organization admins: Settings > AI clients
// (knowledge/integrations/mcp-connected-clients.md, "Organization control").
const mockUseOrgAiClients = jest.fn();
const mockSetMode = jest.fn();
const mockSetRule = jest.fn();
const mockSetRuleAsync = jest.fn();
const mockProviders = jest.fn((): { data: unknown[]; isLoading: boolean; error: Error | null } => ({
  data: [],
  isLoading: false,
  error: null,
}));
const mockCreateProvider = jest.fn();
const mockRemoveProvider = jest.fn();

jest.mock("@/hooks/use-connected-clients", () => ({
  useOrgAiClients: () => mockUseOrgAiClients(),
  useSetOrgAiClientMode: () => ({ mutate: mockSetMode, isPending: false, error: null }),
  useSetOrgAiClientRule: () => ({
    mutate: mockSetRule,
    mutateAsync: mockSetRuleAsync,
    isPending: false,
    error: null,
  }),
  useOrgIdentityProviders: () => mockProviders(),
  useCreateOrgIdentityProvider: () => ({
    mutateAsync: mockCreateProvider,
    isPending: false,
    error: null,
  }),
  useRemoveOrgIdentityProvider: () => ({
    mutate: mockRemoveProvider,
    isPending: false,
    error: null,
  }),
}));

jest.mock("@/providers/org-provider", () => ({
  useOrg: () => ({ currentOrg: { public_id: "org_acme", name: "Acme" } }),
}));

const person = {
  grant_id: "01999999-0000-7000-8000-000000000011",
  user_id: "01999999-0000-7000-8000-000000000021",
  name: "Dana",
  email: "dana@example.com",
  access: "read_only",
  approved_at: "2026-12-01T00:00:00Z",
  last_used_at: null,
  removed: false,
};

const claude = {
  client_id: "https://claude.ai/oauth/mcp-oauth-client-metadata",
  client_name: "Claude",
  metadata_document_host: "claude.ai",
  redirect_hosts: ["claude.ai"],
  rule: "none",
  status: "allowed_by_policy",
  people: [person],
  last_used_at: null,
};

const helper = {
  client_id: "dcr_helper",
  client_name: "My MCP Helper",
  metadata_document_host: null,
  redirect_hosts: ["127.0.0.1"],
  rule: "none",
  status: "not_verified",
  people: [{ ...person, grant_id: "g2", name: "Alex", access: "read_and_run" }],
  last_used_at: null,
};

describe("OrgAiClientsPanel", () => {
  beforeEach(() => {
    mockSetMode.mockReset();
    mockSetRule.mockReset();
    mockSetRuleAsync.mockReset();
  });

  it("shows the policy, each client, who uses it and its status here", () => {
    mockUseOrgAiClients.mockReturnValue({
      data: { mode: "verified", clients: [claude, helper] },
      isLoading: false,
      error: null,
    });
    render(<OrgAiClientsPanel />);

    expect(screen.getByLabelText(/Verified clients only/)).toBeChecked();
    expect(screen.getByText("Allowed by policy")).toBeInTheDocument();
    expect(screen.getByText("Refused: not verified")).toBeInTheDocument();
    expect(screen.getByText("Dana ·", { exact: false })).toBeInTheDocument();
    // A refused client offers Allow, an admitted one Block.
    expect(screen.getByRole("button", { name: "Allow" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Block" })).toBeInTheDocument();
  });

  it("changes the mode and blocks a client", () => {
    mockUseOrgAiClients.mockReturnValue({
      data: { mode: "any", clients: [claude] },
      isLoading: false,
      error: null,
    });
    render(<OrgAiClientsPanel />);

    fireEvent.click(screen.getByLabelText(/Approved clients only/));
    expect(mockSetMode).toHaveBeenCalledWith("approved");

    fireEvent.click(screen.getByRole("button", { name: "Block" }));
    expect(mockSetRule).toHaveBeenCalledWith({ client_id: claude.client_id, rule: "block" });
  });

  it("removes one person in Manage and saves the organization rule", async () => {
    mockSetRuleAsync.mockResolvedValue(undefined);
    mockUseOrgAiClients.mockReturnValue({
      data: { mode: "any", clients: [claude] },
      isLoading: false,
      error: null,
    });
    render(<OrgAiClientsPanel />);

    fireEvent.click(screen.getByRole("button", { name: "Manage" }));
    fireEvent.click(await screen.findByRole("button", { name: "Remove" }));
    expect(mockSetRule).toHaveBeenCalledWith({
      client_id: claude.client_id,
      user_id: person.user_id,
      rule: "block",
    });

    fireEvent.click(screen.getByLabelText(/^Allowed/));
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() =>
      expect(mockSetRuleAsync).toHaveBeenCalledWith({ client_id: claude.client_id, rule: "allow" }),
    );
  });

  it("shows the empty state", () => {
    mockUseOrgAiClients.mockReturnValue({
      data: { mode: "any", clients: [] },
      isLoading: false,
      error: null,
    });
    render(<OrgAiClientsPanel />);
    expect(screen.getByText("No AI clients act in this organization")).toBeInTheDocument();
  });

  it("lists trusted identity providers and adds one", async () => {
    mockUseOrgAiClients.mockReturnValue({
      data: {
        mode: "any",
        clients: [{ ...claude, people: [{ ...person, via_identity_provider: "Acme Okta" }] }],
      },
      isLoading: false,
      error: null,
    });
    mockProviders.mockReturnValue({
      data: [
        {
          id: "01999999-0000-7000-8000-000000000031",
          name: "Acme Okta",
          issuer: "https://acme.okta.com",
          max_access: "read_and_run",
          linked_people: 12,
          created_at: "2026-12-18T00:00:00Z",
        },
      ],
      isLoading: false,
      error: null,
    });
    mockCreateProvider.mockResolvedValue(undefined);
    render(<OrgAiClientsPanel />);

    expect(screen.getByText("https://acme.okta.com")).toBeInTheDocument();
    expect(screen.getByText("via Acme Okta")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Remove" }));
    expect(mockRemoveProvider).toHaveBeenCalledWith("01999999-0000-7000-8000-000000000031");

    fireEvent.click(screen.getByRole("button", { name: "Add identity provider" }));
    fireEvent.change(screen.getByLabelText("Name"), { target: { value: "Entra" } });
    fireEvent.change(screen.getByLabelText("Issuer URL"), {
      target: { value: "https://login.example/tenant/v2.0" },
    });
    fireEvent.click(screen.getByLabelText(/Read only/));
    fireEvent.click(screen.getByRole("button", { name: "Add" }));
    await waitFor(() =>
      expect(mockCreateProvider).toHaveBeenCalledWith({
        name: "Entra",
        issuer: "https://login.example/tenant/v2.0",
        tenant: null,
        jwks_uri: null,
        max_access: "read_only",
      }),
    );
  });
});
