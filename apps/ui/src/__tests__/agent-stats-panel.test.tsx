import { fireEvent, render, screen, within } from "@testing-library/react";
import { AgentStatsPanel } from "@/components/stats/agent-stats-panel";
import {
  dailyRows,
  EMPTY_STATS,
  groupColors,
  orderGroups,
  scopeOptions,
  sumStats,
} from "@/components/stats/agent-stats-model";
import type { Agent, AgentStatsBreakdown, AgentStatsGroup, ResourceStats } from "@/lib/api/types";

jest.mock("next/link", () => ({
  __esModule: true,
  default: ({ href, children, ...props }: { href: string; children: React.ReactNode }) => (
    <a href={href} {...props}>
      {children}
    </a>
  ),
}));
jest.mock("@/components/charts/time-series-chart", () => ({
  TimeSeriesChart: ({ ariaLabel, series }: { ariaLabel: string; series: { key: string }[] }) => (
    <div role="img" aria-label={ariaLabel} data-series={series.map((s) => s.key).join(",")} />
  ),
  ChartLegend: () => null,
}));
jest.mock("@/components/agents/agent-members-tab", () => ({
  agentMembers: () => [{ agent_id: "agent_dev" }],
}));

function stats(over: Partial<ResourceStats>): ResourceStats {
  return { ...EMPTY_STATS, ...over };
}

function group(over: Partial<AgentStatsGroup> & Pick<AgentStatsGroup, "key" | "kind">) {
  return {
    agent_id: null,
    agent_name: null,
    created_here: false,
    archived: false,
    stats: EMPTY_STATS,
    cost_sources: over.stats?.total_cost_usd
      ? [
          {
            key: "model",
            kind: "llm_generation",
            label: "Model requests",
            cost_usd: over.stats.total_cost_usd,
            records: 1,
            unpriced_records: 0,
            basis: "provider",
          },
        ]
      : [],
    ...over,
  } as AgentStatsGroup;
}

const self = group({
  key: "self",
  kind: "self",
  stats: stats({
    session_count: 16,
    execution_count: 131,
    total_cost_usd: 5,
    first_session_at: "2026-11-19T11:36:57Z",
    last_execution_at: "2026-11-29T16:10:26Z",
  }),
});
const dev = group({
  key: "agent_dev",
  kind: "agent",
  agent_id: "agent_dev",
  agent_name: "Everruns Developer",
  stats: stats({
    session_count: 23,
    execution_count: 412,
    total_cost_usd: 14.2,
    first_session_at: "2026-11-20T08:04:00Z",
    last_execution_at: "2026-11-29T15:58:00Z",
  }),
});

function breakdown(over: Partial<AgentStatsBreakdown> = {}): AgentStatsBreakdown {
  return {
    period: "30d",
    since: "2026-10-31T05:00:00Z",
    time_zone: "America/Chicago",
    daily_from: "2026-11-27",
    daily_to: "2026-11-29",
    runs: [dev, self],
    started_by: [group({ ...self, key: "direct", kind: "direct" })],
    runs_daily: [
      {
        day: "2026-11-28",
        key: "self",
        executions: 3,
        tokens: 10,
        cost_usd: 0.1,
        sessions: 1,
      },
      {
        day: "2026-11-28",
        key: "agent_dev",
        executions: 7,
        tokens: 20,
        cost_usd: 0.3,
        sessions: 1,
      },
    ],
    started_by_daily: [],
    handoffs: { finished: 19, not_finished: 2, open: 2 },
    ...over,
  };
}

const agent = {
  id: "agent_hk",
  name: "everruns-housekeeping",
  capabilities: [],
} as unknown as Agent;

function renderPanel(data: AgentStatsBreakdown, onPeriodChange = jest.fn()) {
  return render(
    <AgentStatsPanel
      agent={agent}
      agentName="Everruns Housekeeping"
      breakdown={data}
      isLoading={false}
      error={null}
      period="30d"
      onPeriodChange={onPeriodChange}
    />,
  );
}

describe("agent stats model", () => {
  it("adds disjoint groups and recomputes the average", () => {
    const total = sumStats([
      group({
        key: "a",
        kind: "self",
        stats: stats({ session_count: 1, total_session_duration_ms: 100 }),
      }),
      group({
        key: "b",
        kind: "agent",
        stats: stats({ session_count: 3, total_session_duration_ms: 500 }),
      }),
    ]);
    expect(total.session_count).toBe(4);
    expect(total.avg_session_duration_ms).toBe(150);
  });

  it("keeps the earliest first and the latest last timestamp", () => {
    const total = sumStats([self, dev]);
    expect(total.first_session_at).toBe("2026-11-19T11:36:57Z");
    expect(total.last_execution_at).toBe("2026-11-29T16:10:26Z");
  });

  it("orders this agent, then its copies, then others by cost", () => {
    const copies = group({ key: "copies", kind: "copies" });
    const cheap = group({
      ...dev,
      key: "agent_cheap",
      stats: stats({ total_cost_usd: 1 }),
    });
    expect(orderGroups([cheap, dev, copies, self]).map((g) => g.key)).toEqual([
      "self",
      "copies",
      "agent_dev",
      "agent_cheap",
    ]);
  });

  it("gives this agent the info color and other agents distinct hues", () => {
    const colors = groupColors(orderGroups([dev, self]));
    expect(colors.get("self")).toBe("hsl(var(--info))");
    expect(colors.get("agent_dev")).not.toBe(colors.get("self"));
  });

  it("fills every day and leaves idle days empty", () => {
    const rows = dailyRows(
      breakdown().runs_daily,
      ["self", "agent_dev"],
      "executions",
      "2026-11-27",
      "2026-11-29",
    );
    expect(rows).toHaveLength(3);
    expect(rows[0].self).toBeNull();
    expect(rows[1].self).toBe(3);
    expect(rows[1].agent_dev).toBe(7);
  });

  it("offers Whole runs only when the agent starts other agents", () => {
    expect(scopeOptions(breakdown())).toEqual({
      canSwitch: true,
      defaultScope: "runs",
    });
    expect(scopeOptions(breakdown({ runs: [self] }))).toEqual({
      canSwitch: false,
      defaultScope: "agent",
    });
  });
});

describe("AgentStatsPanel", () => {
  it("includes arbitrary recorded services and unknown costs in the selected scope", () => {
    const cost = (key: string, cost_usd: number, unpriced_records = 0) => ({
      key,
      kind: key,
      label: key,
      cost_usd,
      unpriced_records,
      records: unpriced_records + 1,
      basis: "provider",
    });
    const priced = {
      ...self,
      cost_sources: [
        cost("Model requests", 5),
        cost("Sandbox runtime", 12.5, 2),
        cost("Paid search", 2),
      ],
    };
    const child = {
      ...dev,
      cost_sources: [cost("Model requests", 14.2), cost("Images", 3), cost("Custom service", 0, 1)],
    };
    renderPanel(
      breakdown({
        runs: [priced, child],
        started_by: [{ ...priced, key: "direct", kind: "direct" }],
      }),
    );
    expect(screen.getAllByText("Recorded cost").length).toBeGreaterThan(0);
    expect(screen.getAllByText("$36.70").length).toBeGreaterThan(0);
    expect(screen.getByText("3 unpriced records · Partial estimate")).toBeInTheDocument();
    expect(screen.getAllByText("Paid search").length).toBeGreaterThan(0);
    expect(screen.getAllByText("Images").length).toBeGreaterThan(0);
    expect(screen.getAllByText("Custom service").length).toBeGreaterThan(0);
    expect(
      screen.getByText(/Shared organization charges and unreported costs are excluded/),
    ).toBeInTheDocument();
    expect(screen.getByText("Session lifetime")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "This agent only" }));
    expect(screen.getAllByText("$19.50").length).toBeGreaterThan(0);
    expect(screen.queryByText("Images")).not.toBeInTheDocument();
    expect(screen.queryByText("Custom service")).not.toBeInTheDocument();
  });

  it("does not present an unpriced service as zero spend", () => {
    const unknown = {
      ...self,
      cost_sources: [
        {
          key: "new-service",
          kind: "new-service",
          label: "New service",
          cost_usd: 0,
          unpriced_records: 1,
          records: 1,
          basis: "unpriced",
        },
      ],
    };
    renderPanel(breakdown({ runs: [unknown], started_by: [unknown] }));
    expect(screen.getAllByText("Unpriced").length).toBeGreaterThan(0);
  });

  it("shows whole runs by default with each agent's share", () => {
    renderPanel(breakdown());
    expect(screen.getByRole("button", { name: "Whole runs" })).toHaveAttribute(
      "aria-pressed",
      "true",
    );
    // 16 + 23 sessions, $5.00 + $14.20.
    expect(screen.getAllByText("39").length).toBeGreaterThan(0);
    expect(screen.getAllByText("$19.20").length).toBeGreaterThan(0);
    const table = within(screen.getByTestId("agent-stats-groups"));
    expect(table.getByText("This agent")).toBeInTheDocument();
    expect(table.getByRole("link", { name: "Everruns Developer" })).toHaveAttribute(
      "href",
      "/agents/agent_dev?tab=stats",
    );
    expect(table.getByText("Team")).toBeInTheDocument();
    expect(table.getByText("74%")).toBeInTheDocument();
    expect(screen.getByTestId("agent-stats-handoffs")).toHaveTextContent("19");
  });

  it("switches to this agent only", () => {
    renderPanel(breakdown());
    fireEvent.click(screen.getByRole("button", { name: "This agent only" }));
    expect(screen.queryByTestId("agent-stats-groups")).not.toBeInTheDocument();
    expect(screen.queryByTestId("agent-stats-handoffs")).not.toBeInTheDocument();
    expect(screen.getByText("16")).toBeInTheDocument();
  });

  it("shows who started a child agent's sessions", () => {
    const parent = group({
      key: "agent_hk",
      kind: "agent",
      agent_id: "agent_hk",
      agent_name: "Everruns Housekeeping",
      stats: stats({ session_count: 23, total_cost_usd: 14.2 }),
    });
    const own = group({
      key: "direct",
      kind: "direct",
      stats: stats({ session_count: 2, total_cost_usd: 0.51 }),
    });
    renderPanel(
      breakdown({
        runs: [own],
        started_by: [parent, own],
        handoffs: { finished: 0, not_finished: 0, open: 0 },
      }),
    );
    expect(screen.queryByRole("button", { name: "Whole runs" })).not.toBeInTheDocument();
    const table = within(screen.getByTestId("agent-stats-groups"));
    expect(table.getByText("Parent agent")).toBeInTheDocument();
    expect(table.getByText("Its own runs")).toBeInTheDocument();
    expect(screen.getByText("23 from other agents · 2 own runs")).toBeInTheDocument();
  });

  it("keeps today's layout for an agent with no other agents", () => {
    renderPanel(
      breakdown({
        runs: [self],
        started_by: [group({ ...self, key: "direct", kind: "direct" })],
      }),
    );
    expect(screen.queryByTestId("agent-stats-groups")).not.toBeInTheDocument();
    expect(screen.getByRole("img", { name: "Executions per day" })).toBeInTheDocument();
  });

  it("changes the period", () => {
    const onPeriodChange = jest.fn();
    renderPanel(breakdown(), onPeriodChange);
    fireEvent.click(screen.getByRole("button", { name: "7 days" }));
    expect(onPeriodChange).toHaveBeenCalledWith("7d");
  });
});
