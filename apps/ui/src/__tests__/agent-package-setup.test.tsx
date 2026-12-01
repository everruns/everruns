import { serialize, deserialize } from "node:v8";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { AgentPackageSetup } from "@/components/agents/agent-package-setup";
import { api } from "@/lib/api/client";

jest.mock("@/lib/api/client", () => ({ api: { get: jest.fn(), put: jest.fn(), post: jest.fn() } }));
jest.mock("@/providers/org-provider", () => ({
  useOrg: () => ({ currentOrg: { public_id: "org_test" } }),
}));
let mockCanManage = true;
jest.mock("@/hooks/use-policies", () => ({ usePolicies: () => ({ can: () => mockCanManage }) }));
const mocked = jest.mocked(api);
const draft = {
  setup: {
    version: 1,
    inputs: {
      type: "object",
      required: ["owner"],
      properties: { owner: { type: "string", title: "Owner", minLength: 1 } },
    },
    guidance: "Choose your maintenance owner.",
    bindings: [],
  },
  answers: { owner: "U123" },
  revision: 4,
  completed: false,
  started: false,
  requirements: [],
  provenance: {},
};
function show(data: unknown = draft) {
  mocked.get.mockResolvedValue({ data } as never);
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
  });
  return render(
    <QueryClientProvider client={client}>
      <AgentPackageSetup agentId="agent_1" />
    </QueryClientProvider>,
  );
}
beforeAll(() => {
  globalThis.structuredClone = <T,>(value: T): T => deserialize(serialize(value));
});
beforeEach(() => {
  jest.clearAllMocks();
  mockCanManage = true;
});

it("restores answers and saves a draft against the loaded revision without starting", async () => {
  mocked.put.mockResolvedValue({
    data: { ...draft, revision: 5, answers: { owner: "U456" } },
  } as never);
  show();
  const input = await screen.findByLabelText(/Owner/);
  expect(input).toHaveValue("U123");
  fireEvent.change(input, { target: { value: "U456" } });
  fireEvent.click(screen.getByRole("button", { name: "Save for later" }));
  await waitFor(() =>
    expect(mocked.put).toHaveBeenCalledWith("/v1/platform/agents/agent_1/setup", {
      revision: 4,
      answers: { owner: "U456" },
      finish: false,
    }),
  );
  expect(mocked.post).not.toHaveBeenCalled();
});

it("keeps answers when a stale save is refused", async () => {
  mocked.put.mockRejectedValue(new Error("Setup changed; reload before saving"));
  show();
  const input = await screen.findByLabelText(/Owner/);
  fireEvent.change(input, { target: { value: "U789" } });
  fireEvent.click(screen.getByRole("button", { name: "Save for later" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("Setup changed");
  expect(input).toHaveValue("U789");
});

it("activation is explicit after configuration", async () => {
  mocked.post.mockResolvedValue({
    data: { ...draft, completed: true, started: true, revision: 6 },
  } as never);
  show({ ...draft, completed: true });
  const start = await screen.findByRole("button", { name: "Start agent" });
  expect(mocked.post).not.toHaveBeenCalled();
  fireEvent.click(start);
  await waitFor(() =>
    expect(mocked.post).toHaveBeenCalledWith("/v1/platform/agents/agent_1/setup/start", {
      revision: 4,
      confirm_unchecked: false,
    }),
  );
  expect(await screen.findByText("Agent setup is complete.")).toBeInTheDocument();
});

it("preserves newlines while entering multiple repository names", async () => {
  show({
    ...draft,
    setup: {
      ...draft.setup,
      inputs: {
        type: "object",
        properties: {
          repositories: {
            type: "array",
            title: "Repositories",
            items: { type: "string" },
            "x-everruns-picker": "github.repositories",
          },
        },
      },
    },
    answers: { repositories: [] },
  });
  const input = await screen.findByRole("textbox", { name: /Repositories/ });
  fireEvent.change(input, { target: { value: "acme/first\n" } });
  expect(input).toHaveValue("acme/first\n");
  fireEvent.change(input, { target: { value: "acme/first\nacme/second" } });
  expect(input).toHaveValue("acme/first\nacme/second");
});

it("keeps setup read-only without agent management permission", async () => {
  mockCanManage = false;
  show();
  expect(await screen.findByRole("button", { name: "Save for later" })).toBeDisabled();
  expect(screen.getByRole("button", { name: "Finish setup" })).toBeDisabled();
  expect(await screen.findByLabelText(/Owner/)).toBeDisabled();
  expect(mocked.put).not.toHaveBeenCalled();
});
