import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { ToolApprovalRequests } from "@/components/chat/tool-approval-tool-call";
import type { PermissionRequest } from "@/lib/api/permissions";

const mockSubmit = jest.fn();
let mockHeld: Array<{ role: string }> = [];

jest.mock("@/lib/api/sessions", () => ({
  submitToolApprovals: (...args: unknown[]) => mockSubmit(...args),
}));
jest.mock("@/providers/auth-provider", () => ({ useAuth: () => ({ user: { id: "user-me" } }) }));
jest.mock("@/hooks/use-roles", () => ({
  useHeldRoles: () => ({ data: mockHeld, isLoading: false }),
}));

const merge: PermissionRequest = {
  permission: "github.pull_request.merge",
  title: "Merge pull requests",
  target: { type: "github_repository", id: "everruns/svit" },
  acts_as: "agent",
  requested_for: "Ann",
  details: [{ type: "fields", fields: [{ label: "Pull request", value: "41" }] }],
  reason: "You asked me to land the fix.",
  options: [
    {
      permission: "github.pull_request.merge",
      title: "Merge pull requests",
      includes: ["github.pull_request.merge"],
      scopes: ["once", "chat"],
    },
  ],
  approvers: {},
};
const addServer: PermissionRequest = {
  permission: "mcp.server.add",
  title: "Add MCP servers from the catalog",
  target: { type: "mcp_server", id: "linear" },
  acts_as: "person",
  options: [
    {
      permission: "mcp.server.add",
      title: "Add MCP servers from the catalog",
      includes: ["mcp.server.add"],
      scopes: ["once", "chat", "always"],
    },
    {
      permission: "mcp.manage",
      title: "Manage my MCP servers",
      includes: ["mcp.server.add", "mcp.server.remove"],
      scopes: ["chat", "always"],
    },
  ],
  approvers: { people: ["user-me"] },
  then: "sign_in",
};

const held = (id: string, permission: PermissionRequest) => ({
  id: `tool_approval_${id}`,
  arguments: { tool: "some_tool", permission, expires_at: "2099-01-05T00:00:00Z" },
});

function renderCards(...requests: Array<ReturnType<typeof held>>) {
  return render(
    <ToolApprovalRequests sessionId="session_1" requests={requests} toolResultsMap={new Map()} />,
  );
}

beforeEach(() => {
  mockHeld = [];
  mockSubmit.mockReset();
  mockSubmit.mockImplementation(async (_id, decisions) => ({
    status: "active",
    resolved: decisions.map((d: { tool_call_id: string; decision: string }) => ({
      tool_call_id: d.tool_call_id,
      tool: "some_tool",
      outcome: d.decision,
    })),
  }));
});

describe("permission requests in chat", () => {
  it("shows the facts, quotes the agent and sends how long it is allowed for", async () => {
    renderCards(held("1", merge));
    expect(screen.getByText("Merge pull requests in everruns/svit?")).toBeInTheDocument();
    expect(screen.getByText("41")).toBeInTheDocument();
    expect(screen.getByText("Ann only")).toBeInTheDocument();
    expect(screen.getByText("You asked me to land the fix.")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Always allow" })).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Allow in this chat" }));
    await waitFor(() =>
      expect(mockSubmit).toHaveBeenCalledWith("session_1", [
        {
          tool_call_id: "tool_approval_1",
          decision: "allow",
          permission: "github.pull_request.merge",
          scope: "chat",
        },
      ]),
    );
    expect(
      await screen.findByText("Allowed: Merge pull requests in everruns/svit"),
    ).toBeInTheDocument();
  });

  it("opens on the single action; a group has no once", async () => {
    renderCards(held("1", addServer));
    const once = screen.getByRole("button", { name: "Allow once" });
    expect(once).toBeEnabled();
    fireEvent.click(screen.getByRole("radio", { name: /Manage my MCP servers/ }));
    expect(once).toBeDisabled();
    fireEvent.click(screen.getByRole("button", { name: "Always allow" }));
    await waitFor(() =>
      expect(mockSubmit.mock.calls[0][1][0]).toMatchObject({
        permission: "mcp.manage",
        scope: "always",
      }),
    );
  });

  it("only lets someone who may answer allow it", async () => {
    const guarded = { ...merge, approvers: { roles: ["Maintainer"] } };
    const view = renderCards(held("1", guarded));
    expect(screen.getByText("Waiting for Maintainer")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Allow once" })).not.toBeInTheDocument();
    view.unmount();

    mockHeld = [{ role: "maintainer" }];
    renderCards(held("1", guarded));
    expect(screen.getByRole("button", { name: "Allow once" })).toBeInTheDocument();
  });

  it("waits for the person whose account it uses", async () => {
    renderCards(held("1", { ...addServer, requested_for: "Ann", approvers: { people: ["ann"] } }));
    expect(screen.getByText("Waiting for Ann")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Cancel request" }));
    await waitFor(() =>
      expect(mockSubmit).toHaveBeenCalledWith("session_1", [
        { tool_call_id: "tool_approval_1", decision: "reject" },
      ]),
    );
  });

  it("sends one answer without waiting for the rest", async () => {
    renderCards(
      held("1", merge),
      held("2", { ...merge, target: { type: "github_repository", id: "everruns/styk" } }),
    );
    fireEvent.click(screen.getAllByRole("button", { name: "Allow once" })[0]);
    await waitFor(() =>
      expect(mockSubmit).toHaveBeenCalledWith(
        "session_1",
        [expect.objectContaining({ tool_call_id: "tool_approval_1" })],
        true,
      ),
    );
    expect(await screen.findByText(/^Allowed: .*svit/)).toBeInTheDocument();
    expect(screen.getByText("Merge pull requests in everruns/styk?")).toBeInTheDocument();
  });

  it("collects the answers when the session settles them together", async () => {
    mockSubmit.mockRejectedValueOnce(
      new Error("This session waits for several answers: give them together"),
    );
    renderCards(held("1", merge), held("2", merge));
    fireEvent.click(screen.getAllByRole("button", { name: "Allow once" })[0]);
    expect(await screen.findByText("Waiting for your other answers.")).toBeInTheDocument();
    await waitFor(() =>
      expect(screen.getAllByRole("button", { name: "Allow once" })[1]).toBeEnabled(),
    );
    fireEvent.click(screen.getAllByRole("button", { name: "Allow once" })[1]);
    await waitFor(() => expect(mockSubmit).toHaveBeenCalledTimes(2));
    expect(mockSubmit.mock.calls[1][1]).toHaveLength(2);
  });

  it("sends a note with a no", async () => {
    renderCards(held("1", merge));
    fireEvent.click(screen.getByRole("button", { name: "Deny with a note" }));
    fireEvent.change(screen.getByRole("textbox"), { target: { value: "Wait for Olena" } });
    fireEvent.click(screen.getByRole("button", { name: "Deny" }));
    await waitFor(() =>
      expect(mockSubmit).toHaveBeenCalledWith("session_1", [
        { tool_call_id: "tool_approval_1", decision: "reject", note: "Wait for Olena" },
      ]),
    );
  });
});
