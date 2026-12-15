// Pure helpers behind the agent Stats tab (knowledge/ui/agent-stats.md).
//
// The breakdown endpoint returns groups that add up to the whole: every
// session belongs to exactly one group. So Whole runs totals are the sum of
// the `runs` groups and This agent only totals are the sum of `started_by`.

import type {
  AgentStatsBreakdown,
  AgentStatsDay,
  AgentStatsGroup,
  ResourceStats,
} from "@/lib/api/types";

export type StatsScope = "runs" | "agent";
export type StatsMetric = "executions" | "tokens" | "cost" | "sessions";

/** Colors for other agents, in order. Raw hues are allowed for chart series (Slate). */
const AGENT_COLORS = [
  "hsl(163 60% 40%)",
  "hsl(275 45% 58%)",
  "hsl(28 80% 52%)",
  "hsl(340 55% 55%)",
  "hsl(190 65% 42%)",
  "hsl(48 75% 48%)",
  "hsl(0 0% 55%)",
];
/** This agent: the info token, so it reads as "us" in light and dark. */
export const SELF_COLOR = "hsl(var(--info))";
/** Copies of this agent: a tint of its own color. */
export const COPIES_COLOR = "hsl(var(--info) / 0.45)";

export const EMPTY_STATS: ResourceStats = {
  session_count: 0,
  active_session_count: 0,
  idle_session_count: 0,
  started_session_count: 0,
  waiting_for_tool_results_session_count: 0,
  execution_count: 0,
  total_session_duration_ms: 0,
  avg_session_duration_ms: null,
  total_input_tokens: 0,
  total_output_tokens: 0,
  total_cache_read_tokens: 0,
  total_cache_creation_tokens: 0,
  total_actual_cost_usd: 0,
  total_estimated_cost_usd: 0,
  total_cost_usd: 0,
  first_session_at: null,
  last_session_at: null,
  last_execution_at: null,
};

function earliest(a?: string | null, b?: string | null): string | null {
  if (!a) return b ?? null;
  if (!b) return a;
  return Date.parse(a) <= Date.parse(b) ? a : b;
}

function latest(a?: string | null, b?: string | null): string | null {
  if (!a) return b ?? null;
  if (!b) return a;
  return Date.parse(a) >= Date.parse(b) ? a : b;
}

/** Add stats of disjoint groups. */
export function sumStats(groups: Pick<AgentStatsGroup, "stats">[]): ResourceStats {
  const total = groups.reduce<ResourceStats>(
    (acc, { stats: s }) => ({
      session_count: acc.session_count + s.session_count,
      active_session_count: acc.active_session_count + s.active_session_count,
      idle_session_count: acc.idle_session_count + s.idle_session_count,
      started_session_count: acc.started_session_count + s.started_session_count,
      waiting_for_tool_results_session_count:
        acc.waiting_for_tool_results_session_count + s.waiting_for_tool_results_session_count,
      execution_count: acc.execution_count + s.execution_count,
      total_session_duration_ms: acc.total_session_duration_ms + s.total_session_duration_ms,
      avg_session_duration_ms: null,
      total_input_tokens: acc.total_input_tokens + s.total_input_tokens,
      total_output_tokens: acc.total_output_tokens + s.total_output_tokens,
      total_cache_read_tokens: acc.total_cache_read_tokens + s.total_cache_read_tokens,
      total_cache_creation_tokens: acc.total_cache_creation_tokens + s.total_cache_creation_tokens,
      total_actual_cost_usd: acc.total_actual_cost_usd + s.total_actual_cost_usd,
      total_estimated_cost_usd: acc.total_estimated_cost_usd + s.total_estimated_cost_usd,
      total_cost_usd: acc.total_cost_usd + s.total_cost_usd,
      first_session_at: earliest(acc.first_session_at, s.first_session_at),
      last_session_at: latest(acc.last_session_at, s.last_session_at),
      last_execution_at: latest(acc.last_execution_at, s.last_execution_at),
    }),
    EMPTY_STATS,
  );
  total.avg_session_duration_ms =
    total.session_count > 0 ? total.total_session_duration_ms / total.session_count : null;
  return total;
}

export function totalTokens(s: ResourceStats): number {
  return (
    s.total_input_tokens +
    s.total_output_tokens +
    s.total_cache_read_tokens +
    s.total_cache_creation_tokens
  );
}

/** Known recorded costs only; unknown expenses remain explicit on each source. */
export function recordedCost(group: AgentStatsGroup): number {
  return (group.cost_sources ?? []).reduce((sum, source) => sum + source.cost_usd, 0);
}

export function unpricedRecords(group: AgentStatsGroup): number {
  return (group.cost_sources ?? []).reduce((sum, source) => sum + source.unpriced_records, 0);
}

/** Another agent took part: in the runs, or as the starter of this agent's sessions. */
export function hasOtherAgents(groups: AgentStatsGroup[]): boolean {
  return groups.some((g) => g.kind === "agent" || g.kind === "other");
}

/** This agent's own groups first (itself, its copies, its own runs), then by cost. */
export function orderGroups(groups: AgentStatsGroup[]): AgentStatsGroup[] {
  const rank = (g: AgentStatsGroup) =>
    g.kind === "self" || g.kind === "direct" ? 0 : g.kind === "copies" ? 1 : 2;
  return [...groups].sort(
    (a, b) => rank(a) - rank(b) || b.stats.total_cost_usd - a.stats.total_cost_usd,
  );
}

/** A stable color per group key: this agent blue, copies a tint, others in order. */
export function groupColors(groups: AgentStatsGroup[]): Map<string, string> {
  const colors = new Map<string, string>();
  let next = 0;
  for (const g of groups) {
    if (g.kind === "self" || g.kind === "direct") colors.set(g.key, SELF_COLOR);
    else if (g.kind === "copies") colors.set(g.key, COPIES_COLOR);
    else colors.set(g.key, AGENT_COLORS[Math.min(next++, AGENT_COLORS.length - 1)]);
  }
  return colors;
}

/** Own work (this agent and its copies) vs other agents. */
export function splitOwn(groups: AgentStatsGroup[]): {
  own: ResourceStats;
  others: ResourceStats;
} {
  const own = groups.filter((g) => g.kind === "self" || g.kind === "copies" || g.kind === "direct");
  const others = groups.filter((g) => !own.includes(g));
  return { own: sumStats(own), others: sumStats(others) };
}

export function metricValue(day: AgentStatsDay, metric: StatsMetric): number {
  switch (metric) {
    case "executions":
      return day.executions;
    case "tokens":
      return day.tokens;
    case "cost":
      return day.cost_usd;
    case "sessions":
      return day.sessions;
  }
}

/** Parse `YYYY-MM-DD` as local midnight, so axis labels show that calendar day. */
export function dayStart(day: string): number {
  const [y, m, d] = day.split("-").map(Number);
  return new Date(y, m - 1, d).getTime();
}

/**
 * Dense daily rows from `from` to `to` inclusive, one column per group key.
 * Zero becomes null so a stacked bar draws no empty slice and the tooltip
 * skips agents that did nothing that day.
 */
export function dailyRows(
  days: AgentStatsDay[],
  keys: string[],
  metric: StatsMetric,
  from: string,
  to: string,
): Array<{ t: number } & Record<string, number | null>> {
  const byDay = new Map<string, Map<string, number>>();
  for (const day of days) {
    const row = byDay.get(day.day) ?? new Map<string, number>();
    row.set(day.key, (row.get(day.key) ?? 0) + metricValue(day, metric));
    byDay.set(day.day, row);
  }
  const rows: Array<{ t: number } & Record<string, number | null>> = [];
  const start = dayStart(from);
  const end = dayStart(to);
  for (let t = start, i = 0; t <= end && i < 400; i++) {
    const date = new Date(t);
    const iso = `${date.getFullYear()}-${String(date.getMonth() + 1).padStart(2, "0")}-${String(
      date.getDate(),
    ).padStart(2, "0")}`;
    const values = byDay.get(iso);
    const row: { t: number } & Record<string, number | null> = { t };
    for (const key of keys) {
      const v = values?.get(key) ?? 0;
      row[key] = v > 0 ? v : null;
    }
    rows.push(row);
    // Step by calendar day, not 24 h, so DST changes keep midnight.
    t = new Date(date.getFullYear(), date.getMonth(), date.getDate() + 1).getTime();
  }
  return rows;
}

/** Which split the page shows by default, and which switch it offers. */
export function scopeOptions(breakdown: AgentStatsBreakdown): {
  canSwitch: boolean;
  defaultScope: StatsScope;
} {
  const startsOthers = hasOtherAgents(breakdown.runs);
  return {
    canSwitch: startsOthers,
    defaultScope: startsOthers ? "runs" : "agent",
  };
}
