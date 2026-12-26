import { render, screen, fireEvent, waitFor } from "@testing-library/react";
import { ConnectedClientsPanel } from "@/components/connections/connected-clients-panel";

// Connected AI clients on Settings > AI clients
// (knowledge/integrations/mcp-connected-clients.md, phase 1).
const mockUseConnectedClients = jest.fn();
const mockUseRevokeConnectedClient = jest.fn();
const mockUpdate = jest.fn();

jest.mock("@/hooks/use-connected-clients", () => ({
  useConnectedClients: () => mockUseConnectedClients(),
  useRevokeConnectedClient: () => mockUseRevokeConnectedClient(),
  useUpdateConnectedClient: () => ({
    mutateAsync: mockUpdate,
    isPending: false,
    error: null,
  }),
}));

const cursor = {
  id: "01999999-0000-7000-8000-000000000001",
  client_name: "Cursor",
  redirect_hosts: ["anysphere.cursor-retrieval"],
  access: "read_and_run",
  all_organizations: true,
  organizations: [
    { id: "org_personal", name: "Personal", selected: true },
    { id: "org_acme", name: "Acme", selected: true, refused_because: "Blocked by an admin" },
  ],
  created_at: "2026-01-02T00:00:00Z",
  last_used_at: null,
};

describe("ConnectedClientsPanel", () => {
  beforeEach(() => {
    mockUseRevokeConnectedClient.mockReturnValue({
      mutateAsync: jest.fn().mockResolvedValue(undefined),
      reset: jest.fn(),
      isPending: false,
      error: null,
    });
  });

  it("renders the empty state", () => {
    mockUseConnectedClients.mockReturnValue({ data: [], isLoading: false, error: null });

    render(<ConnectedClientsPanel />);

    expect(screen.getByText("No connected AI clients")).toBeInTheDocument();
  });

  it("refreshes OAuth approvals on demand without claiming plugin installation", () => {
    const refetch = jest.fn();
    mockUseConnectedClients.mockReturnValue({ data: [], isLoading: false, error: null, refetch });
    render(<ConnectedClientsPanel />);
    fireEvent.click(screen.getByRole("button", { name: /Refresh connections/ }));
    expect(refetch).toHaveBeenCalledTimes(1);
  });

  it("shows each client with its host, access and organizations", () => {
    mockUseConnectedClients.mockReturnValue({ data: [cursor], isLoading: false, error: null });

    render(<ConnectedClientsPanel />);

    expect(screen.getByText("Cursor")).toBeInTheDocument();
    expect(screen.getByText("C")).toBeInTheDocument();
    expect(screen.getByText("anysphere.cursor-retrieval")).toBeInTheDocument();
    expect(screen.getByText("Read and run")).toBeInTheDocument();
    expect(screen.getByText("All organizations")).toBeInTheDocument();
    expect(screen.getByText("Never")).toBeInTheDocument();
  });

  it("shows a metadata-document client's logo, website and verified host", () => {
    const claude = {
      ...cursor,
      id: "01999999-0000-7000-8000-000000000002",
      client_name: "Claude",
      metadata_document_host: "claude.ai",
      logo: "data:image/png;base64,iVBORw0KGgo=",
      client_uri: "https://claude.ai/",
    };
    mockUseConnectedClients.mockReturnValue({ data: [claude], isLoading: false, error: null });

    const { container } = render(<ConnectedClientsPanel />);

    expect(screen.getByRole("link", { name: "Claude" })).toHaveAttribute(
      "href",
      "https://claude.ai/",
    );
    expect(screen.getByText("Verified by")).toBeInTheDocument();
    expect(screen.getByText("claude.ai")).toBeInTheDocument();
    expect(container.querySelector("img")).toHaveAttribute("src", claude.logo);
    expect(screen.queryByText("C")).not.toBeInTheDocument();
  });

  it("ignores a logo that is not an inline image", () => {
    const remote = { ...cursor, logo: "https://evil.example/logo.png" };
    mockUseConnectedClients.mockReturnValue({ data: [remote], isLoading: false, error: null });

    const { container } = render(<ConnectedClientsPanel />);

    expect(container.querySelector("img")).toBeNull();
    expect(screen.getByText("C")).toBeInTheDocument();
    expect(screen.queryByText("Verified by")).not.toBeInTheDocument();
  });

  it("revokes only after confirming", async () => {
    const mutateAsync = jest.fn().mockResolvedValue(undefined);
    mockUseRevokeConnectedClient.mockReturnValue({
      mutateAsync,
      reset: jest.fn(),
      isPending: false,
      error: null,
    });
    mockUseConnectedClients.mockReturnValue({ data: [cursor], isLoading: false, error: null });

    render(<ConnectedClientsPanel />);
    fireEvent.click(screen.getByRole("button", { name: "Revoke" }));

    expect(await screen.findByText("Disconnect Cursor?")).toBeInTheDocument();
    expect(mutateAsync).not.toHaveBeenCalled();

    const buttons = screen.getAllByRole("button", { name: "Revoke" });
    fireEvent.click(buttons[buttons.length - 1]);
    await waitFor(() => expect(mutateAsync).toHaveBeenCalledWith(cursor.id));
  });

  it("cancelling the dialog keeps the client", async () => {
    const mutateAsync = jest.fn();
    mockUseRevokeConnectedClient.mockReturnValue({
      mutateAsync,
      reset: jest.fn(),
      isPending: false,
      error: null,
    });
    mockUseConnectedClients.mockReturnValue({ data: [cursor], isLoading: false, error: null });

    render(<ConnectedClientsPanel />);
    fireEvent.click(screen.getByRole("button", { name: "Revoke" }));
    fireEvent.click(await screen.findByRole("button", { name: "Cancel" }));

    await waitFor(() => expect(screen.queryByText("Disconnect Cursor?")).not.toBeInTheDocument());
    expect(mutateAsync).not.toHaveBeenCalled();
  });

  it("marks organizations whose admins refuse the client", () => {
    mockUseConnectedClients.mockReturnValue({ data: [cursor], isLoading: false, error: null });
    render(<ConnectedClientsPanel />);
    expect(screen.getByText("Blocked in Acme")).toBeInTheDocument();
  });

  it("narrows a client to read only in selected organizations", async () => {
    mockUpdate.mockResolvedValue(undefined);
    mockUseConnectedClients.mockReturnValue({ data: [cursor], isLoading: false, error: null });

    render(<ConnectedClientsPanel />);
    fireEvent.click(screen.getByRole("button", { name: "Manage" }));
    expect(await screen.findByText("Manage Cursor")).toBeInTheDocument();
    expect(screen.getByText("Blocked by an admin")).toBeInTheDocument();

    fireEvent.click(screen.getByLabelText(/Read only/));
    fireEvent.click(document.getElementById("client_all_orgs")!);
    fireEvent.click(document.getElementById("client_org_org_acme")!);
    fireEvent.click(screen.getByRole("button", { name: "Save" }));

    await waitFor(() =>
      expect(mockUpdate).toHaveBeenCalledWith({
        grantId: cursor.id,
        input: { access: "read_only", organization_ids: ["org_personal"] },
      }),
    );
  });

  it("marks a connection the identity provider manages and offers no Manage", () => {
    mockUseConnectedClients.mockReturnValue({
      data: [
        {
          ...cursor,
          all_organizations: false,
          organizations: [{ id: "org_acme", name: "Acme", selected: true }],
          managed_by: "Acme Okta",
        },
      ],
      isLoading: false,
      error: null,
    });
    render(<ConnectedClientsPanel />);
    expect(screen.getByText("Managed by Acme Okta")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Manage" })).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Revoke" })).toBeInTheDocument();
  });
});
