import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import {
  AdminWorkloadSettings,
  WorkloadSettings,
} from "@/components/organizations/workload-settings";
import { api } from "@/lib/api/client";

jest.mock("@/lib/api/client", () => ({
  api: { get: jest.fn(), post: jest.fn(), delete: jest.fn() },
}));
jest.mock("@/hooks/use-agents", () => ({
  useAgents: () => ({ data: [{ id: "agent_1", name: "Tickets", identity_id: "identity_1" }] }),
}));
jest.mock("@/hooks/use-change-history", () => ({
  useEntityHistory: () => ({ data: { pages: [{ entries: [{ revision: 7 }] }] } }),
}));
jest.mock("@/providers/locale-provider", () => ({
  useLocale: () => ({ displayLocale: "en" }),
  useUiTranslations: () => (s: string) => s,
}));

const base = "/v1/platform/orgs/org_1/workload";
function mount(settings: object, agentId?: string) {
  (api.get as jest.Mock).mockResolvedValue({
    data: {
      enabled: true,
      issuer: "https://example.org",
      keys: [{ kid: "key1" }],
      bindings: [],
      events: [],
      ...settings,
    },
  });
  return render(
    <QueryClientProvider client={new QueryClient()}>
      <WorkloadSettings org="org_1" agentId={agentId} />
    </QueryClientProvider>,
  );
}

beforeEach(() => jest.clearAllMocks());

it("does not expose controls when the platform feature is disabled", async () => {
  const { container } = mount({ enabled: false });
  await waitFor(() => expect(api.get).toHaveBeenCalled());
  expect(container).toBeEmptyDOMElement();
});

it("binds the selected service identity and reviewed revision to the explicit tool list", async () => {
  const { container } = mount({});
  fireEvent.click(await screen.findByText("Approve agent access", { selector: "summary" }));
  fireEvent.change(screen.getByRole("combobox"), { target: { value: "agent_1" } });
  const form = container.querySelector("form")!;
  for (const [name, value] of Object.entries({
    revision: "7",
    resource: "https://example.org/mcp",
    authorization_server: "https://auth.example.org",
    token_endpoint: "https://auth.example.org/token",
    scopes: "read list",
    tools: "list_tickets",
  })) {
    fireEvent.change(form.querySelector('[name="' + name + '"]')!, { target: { value } });
  }
  fireEvent.submit(form);
  await waitFor(() =>
    expect(api.post).toHaveBeenCalledWith(
      base,
      expect.objectContaining({
        agent: "agent_1",
        actor: "identity_1",
        revision: 7,
        source: "api",
        trigger_id: null,
        scopes: ["read", "list"],
        tools: ["list_tickets"],
      }),
    ),
  );
});

it("requires confirmation for revocation", async () => {
  mount({ bindings: [{ agent: "agent_1", revision: 7, tools: ["read"], scopes: ["read"] }] });
  fireEvent.click(await screen.findByText("Revoke"));
  expect(api.delete).not.toHaveBeenCalled();
  fireEvent.click(screen.getByText("Confirm"));
  await waitFor(() => expect(api.delete).toHaveBeenCalledWith(base + "/agent_1"));
});

jest.mock("@/providers/org-provider", () => ({
  useOrg: () => ({ currentOrg: { public_id: "org_1" }, hasRole: () => false }),
}));

it("skips the management request for members", () => {
  const { container } = render(<AdminWorkloadSettings />);
  expect(container).toBeEmptyDOMElement();
  expect(api.get).not.toHaveBeenCalled();
});

it("limits the agent drawer to its own service identity", async () => {
  mount(
    { bindings: [{ agent: "agent_2", revision: 1, scopes: ["other"], tools: ["other"] }] },
    "agent_1",
  );
  fireEvent.click(await screen.findByText("Approve agent access", { selector: "summary" }));
  expect(screen.getByRole("combobox")).toBeDisabled();
  expect(screen.getByRole("combobox")).toHaveValue("agent_1");
  expect(screen.queryByText("Revoke")).not.toBeInTheDocument();
  expect(screen.queryByText("Rotate signing key")).not.toBeInTheDocument();
  expect(screen.queryByText("Workload activity")).not.toBeInTheDocument();
});

it("filters the activity log using an encoded search value", async () => {
  mount({});
  fireEvent.click(await screen.findByText("Workload activity"));
  fireEvent.change(screen.getByRole("searchbox"), { target: { value: "agent_1&tool" } });
  fireEvent.click(screen.getByRole("button", { name: "Search" }));
  await waitFor(() => expect(api.get).toHaveBeenCalledWith(base + "?search=agent_1%26tool"));
});

it("leaves a new organization inactive until its admin confirms key creation", async () => {
  mount({ keys: [] });
  const create = await screen.findByRole("button", { name: "Create signing key" });
  expect(api.post).not.toHaveBeenCalled();
  expect(screen.queryByText("Approve agent access")).not.toBeInTheDocument();
  fireEvent.click(create);
  expect(api.post).not.toHaveBeenCalled();
  fireEvent.click(screen.getByRole("button", { name: "Confirm" }));
  await waitFor(() => expect(api.post).toHaveBeenCalledWith(base + "/rotate", {}));
});
