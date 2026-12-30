import { PageChatProvider } from "@/test-utils/page-chat-provider";
import { type ChatModeState } from "@/components/chat-mode/chat-mode-context";
import type { PageDraftAdapter } from "@/components/chat-mode/page-draft";
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import GitHubTriggerPage from "@/app/(main)/agents/[agentId]/triggers/[triggerId]/page";
import { ciFilter, conditionValues, splitList, withCondition } from "@/lib/github-ci-filter";

let mockCanManage = true;
jest.mock("@/hooks/use-policies", () => ({ usePolicies: () => ({ can: () => mockCanManage }) }));

const create = jest.fn().mockResolvedValue({});
const push = jest.fn();

jest.mock("next/navigation", () => ({
  useRouter: () => ({ push }),
  usePathname: () => "/agents/agent_1/triggers/new",
  useSearchParams: () => new URLSearchParams(search),
}));
jest.mock("@/providers/feature-flags-provider", () => ({
  useFeatureFlag: () => false,
}));
jest.mock("@/hooks/use-agents", () => ({
  useAgent: () => ({ data: { id: "agent_1", name: "Reviewer" }, isLoading: false }),
}));
jest.mock("@/hooks/use-agent-triggers", () => ({
  useAgentTriggers: () => ({ data: [], isLoading: false }),
  useCreateAgentTrigger: () => ({ mutateAsync: create, isPending: false }),
  useUpdateAgentTrigger: () => ({ mutateAsync: jest.fn(), isPending: false }),
  useDeleteAgentTrigger: () => ({ mutate: jest.fn(), isPending: false }),
  useRunAgentTrigger: () => ({ mutate: jest.fn(), isPending: false }),
}));
let connected = true;
let search = "type=github";
const connect = jest.fn();
jest.mock("@/hooks/use-agent-github", () => ({
  useAgentGitHub: () => ({
    data: {
      connected,
      app_created: connected,
      identity_id: "ident_1",
      suggested_owners: [{ login: "acme", kind: "organization" }],
    },
    isLoading: false,
  }),
  useConnectAgentGitHub: (_agentId: string, returnTo?: string) => ({
    mutateAsync: async (ownerOrg?: string) => connect(returnTo, ownerOrg),
    isPending: false,
  }),
  useGitHubRepositories: () => ({
    data: [{ full_name: "acme/api", private: false, html_url: "u" }],
  }),
}));

// A pre-fulfilled thenable lets React's `use()` read params without suspending.
const params = Object.assign(Promise.resolve({ agentId: "agent_1", triggerId: "new" }), {
  status: "fulfilled",
  value: { agentId: "agent_1", triggerId: "new" },
});
const page = () => <GitHubTriggerPage params={params} />;

describe("GitHub trigger page", () => {
  beforeEach(() => {
    mockCanManage = true;
    connected = true;
    search = "type=github";
    create.mockClear();
    connect.mockClear();
  });

  it("sends changes_only when CI should only wake on a flip", async () => {
    render(page());
    expect(screen.queryByRole("checkbox", { name: "Only when the CI result changes" })).toBeNull();
    fireEvent.click(await screen.findByRole("checkbox", { name: "CI workflow finished" }));
    fireEvent.click(screen.getByRole("checkbox", { name: "Only when the CI result changes" }));
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(create).toHaveBeenCalled());
    const request = create.mock.calls[0][0];
    expect(request.github_events).toContain("workflow_run.completed");
    expect(request.filter).toEqual({
      conditions: [],
      changes_only: { path: "github.ci.outcome" },
    });
  });

  it("creates a github trigger with selected events and repositories", async () => {
    render(page());
    fireEvent.click(await screen.findByRole("checkbox", { name: "Pull request closed" }));
    fireEvent.click(screen.getByRole("checkbox", { name: "acme/api" }));
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(create).toHaveBeenCalled());
    const request = create.mock.calls[0][0];
    expect(request.trigger_type).toBe("github");
    expect(request.session_mode).toBe("per_thread");
    expect(request.repositories).toEqual(["acme/api"]);
    expect(request.github_events).toContain("pull_request.closed");
    expect(request.github_events).toContain("pull_request.opened");
    expect(request.message).toContain("{{github.repository}}");
  });

  it("connects in a chosen organization and comes back to the prefilled trigger", async () => {
    connected = false;
    search = "type=github&events=workflow_run.completed";
    render(page());
    expect(screen.getByText(/before adding a GitHub trigger/)).toBeInTheDocument();
    expect(screen.queryByRole("checkbox")).not.toBeInTheDocument();
    fireEvent.click(await screen.findByRole("button", { name: "Connect GitHub" }));
    fireEvent.click(await screen.findByRole("menuitem", { name: "acme" }));
    await waitFor(() =>
      expect(connect).toHaveBeenCalledWith(
        "/agents/agent_1/triggers/new?type=github&events=workflow_run.completed",
        "acme",
      ),
    );
    // The menu lives inside the trigger editor's form; opening it must not save.
    expect(create).not.toHaveBeenCalled();
  });

  it("types another organization inside the editor without submitting it", async () => {
    connected = false;
    render(page());
    fireEvent.click(await screen.findByRole("button", { name: "Connect GitHub" }));
    fireEvent.click(await screen.findByRole("menuitem", { name: "Another organization…" }));
    const input = await screen.findByLabelText("GitHub organization");
    fireEvent.change(input, { target: { value: "beta-labs" } });
    fireEvent.keyDown(input, { key: "Enter" });
    await waitFor(() =>
      expect(connect).toHaveBeenCalledWith("/agents/agent_1/triggers/new?type=github", "beta-labs"),
    );
    expect(create).not.toHaveBeenCalled();
  });

  it("names the events the trigger listens to", () => {
    search = "type=github&events=workflow_run.completed";
    const { unmount } = render(page());
    expect(screen.getByText(/CI events/)).toBeInTheDocument();
    unmount();
    search = "type=github";
    render(page());
    expect(screen.getByText(/Pull request events/)).toBeInTheDocument();
  });
});

it("stages trigger text without changing conditions or saving, and enforces page permissions", () => {
  global.structuredClone = (value) => JSON.parse(JSON.stringify(value));
  let adapter: PageDraftAdapter;
  const mode: ChatModeState = {
    page: { route: "/agents/agent_1/triggers/new", label: "New trigger" },
    pageContainer: { current: null },
    open: true,
    setOpen: () => {},
    actions: [],
    recordAction: () => {},
    registerPage: (_page, value) => {
      adapter = value!;
      return () => {};
    },
  };
  const { rerender } = render(<PageChatProvider value={mode}>{page()}</PageChatProvider>);
  const before = adapter!.read(adapter!.binding!);
  act(() => {
    adapter!.patch(before.binding, before.revision, {
      message: "Review only completed CI failures.",
    });
  });
  expect(screen.getByDisplayValue("Review only completed CI failures.")).toBeInTheDocument();
  expect(create).not.toHaveBeenCalled();
  mockCanManage = false;
  rerender(<PageChatProvider value={mode}>{page()}</PageChatProvider>);
  const locked = adapter!.read(adapter!.binding!);
  expect(locked.writable).toBe(false);
  expect(() => adapter!.patch(locked.binding, locked.revision, { message: "Forbidden" })).toThrow(
    /read-only/,
  );
});

// Webhooks are triggers now (EVE-1006): created here, not under New channel.
describe("Webhook trigger page", () => {
  beforeEach(() => {
    mockCanManage = true;
    search = "type=webhook";
    create.mockClear();
    create.mockResolvedValue({ id: "trg_new" });
    push.mockClear();
  });

  it("creates a webhook trigger with a generated token and opens its page", async () => {
    render(page());
    expect(screen.getByRole("link", { name: "Webhook" })).toHaveAttribute("aria-current", "page");
    const token = screen.getByLabelText("Token") as HTMLInputElement;
    expect(token.value).toMatch(/^[0-9a-f]{48}$/);
    fireEvent.change(screen.getByLabelText("Message"), {
      target: { value: "Process {{payload}}" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(create).toHaveBeenCalled());
    expect(create.mock.calls[0][0]).toEqual({
      trigger_type: "webhook",
      message: "Process {{payload}}",
      session_mode: "shared_session",
      enabled: true,
      token: token.value,
    });
    await waitFor(() => expect(push).toHaveBeenCalledWith("/agents/agent_1/triggers/trg_new"));
  });

  it("does not save a webhook without a token", async () => {
    render(page());
    fireEvent.change(screen.getByLabelText("Token"), { target: { value: "" } });
    fireEvent.change(screen.getByLabelText("Message"), { target: { value: "Go" } });
    expect(screen.getByRole("button", { name: "Save" })).toBeDisabled();
  });
});

describe("GitHub CI filter", () => {
  it("builds nothing when the draft narrows nothing", () => {
    expect(ciFilter({ changesOnly: false })).toBeUndefined();
    expect(ciFilter({ changesOnly: false, branches: [" "], workflows: [] })).toBeUndefined();
  });

  it("replaces one condition and keeps the others", () => {
    const start = ciFilter({ changesOnly: true, branches: ["main"], workflows: ["CI"] });
    const next = withCondition(start, "github.ci.branch", ["main", " release ", "main"]);
    expect(conditionValues(next, "github.ci.branch")).toEqual(["main", "release"]);
    expect(conditionValues(next, "github.ci.workflow")).toEqual(["CI"]);
    expect(next.changes_only).toEqual({ path: "github.ci.outcome" });
    const cleared = withCondition(next, "github.ci.branch", []);
    expect(conditionValues(cleared, "github.ci.branch")).toEqual([]);
    expect(cleared.conditions).toHaveLength(1);
  });

  it("splits comma-separated fields", () => {
    expect(splitList(" main, release ,,")).toEqual(["main", "release"]);
  });
});
