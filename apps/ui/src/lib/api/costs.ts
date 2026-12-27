// Org costs: the price list, the costs summary, and the org's calendar
// timezone. Policy management (what used to be budgets) stays on
// `/v1/platform/budgets`; the UI calls them usage policies.

import { changeReasonOptions } from "./change-history";
import { api } from "./client";

/** Where an amount came from. `mixed` only appears on grouped lines. */
export type CostBasis = "host" | "rate" | "provider" | "list_price" | "unpriced" | "mixed";

export type CostMeter = "model.tokens" | "sandbox.time";

export interface CostRate {
  id: string;
  meter: CostMeter;
  match: Record<string, string>;
  unit_price_usd?: number;
  list_price_multiplier?: number;
  unit: string;
  effective_from: string;
  retired: boolean;
  reason?: string;
  created_at: string;
}

export interface CreateCostRateRequest {
  meter: CostMeter;
  match?: Record<string, string>;
  unit_price_usd?: number;
  list_price_multiplier?: number;
  effective_from?: string;
}

export interface CostSummaryLine {
  key?: string;
  label?: string;
  basis: CostBasis;
  cost_usd: number;
  unpriced_records: number;
  records: number;
  quantity: number;
}

export interface CostSummary {
  from: string;
  to: string;
  timezone: string;
  cost_usd: number;
  unpriced_records: number;
  by_basis: CostSummaryLine[];
  by_source: CostSummaryLine[];
  by_agent: CostSummaryLine[];
  by_user: CostSummaryLine[];
  by_started_by: CostSummaryLine[];
  by_day: CostSummaryLine[];
  /** Runs where an agent handed work to other agents, by the agent they started with. */
  runs_with_agents: RunsWithAgentsLine[];
}

/** One agent's spend within the runs another agent led. */
export interface RunsWithAgentsShare {
  agent_id?: string;
  agent_name?: string;
  /** `lead` (the agent the runs started with), `created_here` or `linked`. */
  relation: "lead" | "created_here" | "linked";
  cost_usd: number;
}

/** The runs one agent led: whole-run cost and who spent it. */
export interface RunsWithAgentsLine {
  agent_id: string;
  agent_name: string;
  runs: number;
  cost_usd: number;
  by_agent: RunsWithAgentsShare[];
}

export interface AgentCost {
  agent_id: string;
  from: string;
  cost_usd: number;
  unpriced_records: number;
}

export interface CostSettings {
  timezone?: string | null;
}

export async function listCostRates(): Promise<CostRate[]> {
  return (await api.get<CostRate[]>("/v1/platform/cost-rates")).data;
}

// A rate's "why" is the ordinary change reason (the Everruns-Change-Reason
// header), which the server stores on the price list row.
export async function createCostRate(
  input: CreateCostRateRequest,
  reason?: string,
): Promise<CostRate> {
  return (await api.post<CostRate>("/v1/platform/cost-rates", input, changeReasonOptions(reason)))
    .data;
}

export async function retireCostRate(rateId: string, reason?: string): Promise<CostRate> {
  return (
    await api.post<CostRate>(
      `/v1/platform/cost-rates/${rateId}/retire`,
      {},
      changeReasonOptions(reason),
    )
  ).data;
}

export async function getCostSummary(params?: {
  from?: string;
  to?: string;
}): Promise<CostSummary> {
  const search = new URLSearchParams();
  if (params?.from) search.set("from", params.from);
  if (params?.to) search.set("to", params.to);
  const qs = search.toString();
  return (await api.get<CostSummary>(`/v1/platform/costs/summary${qs ? `?${qs}` : ""}`)).data;
}

export async function getAgentCost(agentId: string): Promise<AgentCost> {
  return (await api.get<AgentCost>(`/v1/platform/agents/${agentId}/costs`)).data;
}

export async function getCostSettings(): Promise<CostSettings> {
  return (await api.get<CostSettings>("/v1/platform/costs/settings")).data;
}

export async function updateCostSettings(input: CostSettings): Promise<CostSettings> {
  return (await api.patch<CostSettings>("/v1/platform/costs/settings", input)).data;
}

/** Let this session continue past a usage policy's "ask to continue" step. */
export async function continueSessionPastAsk(sessionId: string): Promise<void> {
  await api.post(`/v1/platform/sessions/${sessionId}/resume`);
}

export type PolicyStepAction = "notify" | "ask" | "stop";

export interface PolicyStep {
  at_percent: number;
  action: PolicyStepAction;
}

export type RateAction = "steer" | "ask" | "stop";

/** Spend over an amount (or a percent of the limit) within a sliding window. */
export interface RateRule {
  window_minutes: number;
  at_amount?: number | null;
  at_percent?: number | null;
  action?: RateAction;
}

/** What a usage policy does as spend grows. Stored on the budget row. */
export interface UsagePolicy {
  name?: string;
  steps?: PolicyStep[];
  source?: "all" | "managed" | "own_keys";
  rate_rules?: RateRule[];
}

/** "1 hour", "15 minutes", "1 day": the shortest exact wording. */
export function windowLabel(minutes: number): {
  count: number;
  unit: "minute" | "hour" | "day";
} {
  if (minutes % 1440 === 0) return { count: minutes / 1440, unit: "day" };
  if (minutes % 60 === 0) return { count: minutes / 60, unit: "hour" };
  return { count: minutes, unit: "minute" };
}

/** The steps a policy runs; without explicit steps, the long-standing defaults. */
export function effectiveSteps(
  policy: UsagePolicy | undefined,
  limit: number,
  softLimit?: number | null,
): PolicyStep[] {
  if (policy?.steps?.length) return [...policy.steps].sort((a, b) => a.at_percent - b.at_percent);
  const steps: PolicyStep[] = [{ at_percent: 80, action: "notify" }];
  if (softLimit != null && limit > 0) {
    steps.push({
      at_percent: Math.min(100, (softLimit / limit) * 100),
      action: "ask",
    });
  }
  steps.push({ at_percent: 100, action: "stop" });
  return steps.sort((a, b) => a.at_percent - b.at_percent);
}
