import type { ResourceStats } from "./legacy-api-types";

/** One group of sessions in an agent stats breakdown. */
export interface AgentStatsGroup {
  /** `self`, `copies`, `direct`, `other`, or the other agent's id; daily rows refer to it. */
  key: string;
  kind: "self" | "copies" | "direct" | "agent" | "other";
  agent_id?: string | null;
  agent_name?: string | null;
  created_here: boolean;
  archived: boolean;
  stats: ResourceStats;
}

/** One group's activity on one day. */
export interface AgentStatsDay {
  day: string;
  key: string;
  executions: number;
  tokens: number;
  cost_usd: number;
  sessions: number;
}

export type AgentStatsPeriod = "7d" | "30d" | "all";

/** Agent stats split by agent: who worked in its runs, who started its sessions. */
export interface AgentStatsBreakdown {
  period: AgentStatsPeriod;
  since?: string | null;
  time_zone: string;
  daily_from: string;
  daily_to: string;
  runs: AgentStatsGroup[];
  started_by: AgentStatsGroup[];
  runs_daily: AgentStatsDay[];
  started_by_daily: AgentStatsDay[];
  handoffs: { finished: number; not_finished: number; open: number };
}
