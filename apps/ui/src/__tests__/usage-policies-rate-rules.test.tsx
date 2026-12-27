import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { ReactNode } from "react";
import { UsagePolicies } from "@/components/costs/usage-policies";
import * as budgetsApi from "@/lib/api/budgets";
import type { Budget } from "@/lib/api/types";

jest.mock("@/lib/api/budgets");
jest.mock("@/lib/api/costs", () => ({
  ...jest.requireActual("@/lib/api/costs"),
  getCostSettings: jest.fn().mockResolvedValue({ timezone: "UTC" }),
  updateCostSettings: jest.fn(),
}));
jest.mock("@/hooks/use-agents", () => ({
  useAgents: () => ({
    data: [{ id: "agent_hk", name: "housekeeping", display_name: "Housekeeping" }],
  }),
}));
jest.mock("@/hooks/use-members", () => ({ useMembers: () => ({ data: [] }) }));
jest.mock("@/providers/org-provider", () => ({
  useOrg: () => ({ currentOrg: { public_id: "org_1" } }),
}));

const listBudgets = jest.mocked(budgetsApi.listBudgets);
const updateBudget = jest.mocked(budgetsApi.updateBudget);

function budget(policy: Record<string, unknown>): Budget {
  return {
    id: "bdgt_hk",
    organization_id: "org_1",
    subject_type: "agent",
    subject_id: "agent_hk",
    currency: "usd",
    limit: 5,
    soft_limit: 4,
    balance: 2.31,
    period: { type: "calendar", unit: "day" },
    period_started_at: "2026-12-25T00:00:00.000Z",
    policy,
    status: "active",
    created_at: "2026-12-07T00:00:00.000Z",
    updated_at: "2026-12-25T00:00:00.000Z",
  } as Budget;
}

function renderPolicies() {
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
  });
  const wrapper = ({ children }: { children: ReactNode }) => (
    <QueryClientProvider client={queryClient}>{children}</QueryClientProvider>
  );
  return render(<UsagePolicies canManage />, { wrapper });
}

describe("UsagePolicies spending speed", () => {
  beforeEach(() => {
    jest.clearAllMocks();
    updateBudget.mockImplementation(async (_id, body) => budget(body.policy ?? {}) as never);
  });

  it("lists a speed rule as a chip and keeps it on save", async () => {
    listBudgets.mockResolvedValue([
      budget({ rate_rules: [{ window_minutes: 60, at_amount: 1, action: "steer" }] }),
    ]);
    renderPolicies();

    expect(await screen.findByText(/Steer above \$1\.00 \/ hour/)).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Edit usage policy" }));
    expect(await screen.findByText("Spending speed")).toBeInTheDocument();
    expect(screen.getByLabelText("Speed threshold")).toHaveValue("1");

    fireEvent.click(screen.getByRole("button", { name: "Save usage policy" }));
    await waitFor(() => expect(updateBudget).toHaveBeenCalled());
    const [, body] = updateBudget.mock.calls[0];
    expect(body.policy).toEqual(
      expect.objectContaining({
        rate_rules: [{ window_minutes: 60, at_amount: 1, action: "steer" }],
      }),
    );
  });

  it("adds a default steer rule of $1 within 1 hour", async () => {
    listBudgets.mockResolvedValue([budget({ name: "Housekeeping" })]);
    renderPolicies();

    fireEvent.click(await screen.findByRole("button", { name: "Edit usage policy" }));
    fireEvent.click(await screen.findByRole("button", { name: "Add speed rule" }));
    const remove = screen.getAllByRole("button", { name: "Remove speed rule" });
    expect(remove).toHaveLength(1);

    fireEvent.click(screen.getByRole("button", { name: "Save usage policy" }));
    await waitFor(() => expect(updateBudget).toHaveBeenCalled());
    const [, body] = updateBudget.mock.calls[0];
    expect(body.policy).toEqual(
      expect.objectContaining({
        name: "Housekeeping",
        rate_rules: [{ window_minutes: 60, at_amount: 1, action: "steer" }],
      }),
    );
  });

  it("refuses a percent over 100", async () => {
    listBudgets.mockResolvedValue([
      budget({ rate_rules: [{ window_minutes: 15, at_percent: 25, action: "ask" }] }),
    ]);
    renderPolicies();

    expect(await screen.findByText(/Ask above 25% \/ 15 minutes/)).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Edit usage policy" }));
    fireEvent.change(await screen.findByLabelText("Speed threshold"), {
      target: { value: "150" },
    });
    expect(screen.getByRole("button", { name: "Save usage policy" })).toBeDisabled();
  });
});
