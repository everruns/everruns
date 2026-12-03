"use client";

// Agent Stats tab: totals, who spent them, and daily activity by agent.
// Design: knowledge/ui/agent-stats.md. The numbers come from
// GET /v1/platform/agents/{id}/stats/breakdown, whose groups add up to the
// whole; agent-stats-model.ts holds the arithmetic.

import Link from "next/link";
import { useMemo, useState } from "react";
import { BarChart3, Clock, DollarSign, Play, Zap } from "lucide-react";
import { Badge } from "@/components/ui/badge";
import { BASIS_LABELS } from "@/components/costs/cost-basis";
import type { CostBasis } from "@/lib/api/costs";
import { SegmentedControl } from "@/components/ui/segmented-control";
import { Skeleton } from "@/components/ui/skeleton";
import {
  ChartLegend,
  TimeSeriesChart,
  type TimeSeries,
} from "@/components/charts/time-series-chart";
import { agentMembers } from "@/components/agents/agent-members-tab";
import { formatStatsDuration } from "@/components/stats/resource-stats-panel";
import {
  dailyRows,
  groupColors,
  hasOtherAgents,
  orderGroups,
  recordedCost as groupCost,
  unpricedRecords,
  scopeOptions,
  splitOwn,
  sumStats,
  totalTokens,
  type StatsMetric,
  type StatsScope,
} from "@/components/stats/agent-stats-model";
import type {
  Agent,
  AgentStatsBreakdown,
  AgentStatsGroup,
  AgentStatsPeriod,
  ResourceStats,
} from "@/lib/api/types";
import { formatCompactNumber, formatCostUsd, formatDate, formatTokens } from "@/lib/formatting";
import { useLocale, useUiTranslations } from "@/providers/locale-provider";

const DAY_MS = 86_400_000;

interface Props {
  agent: Agent;
  /** The agent's localized display name. */
  agentName: string;
  breakdown: AgentStatsBreakdown | undefined;
  isLoading: boolean;
  error: unknown;
  period: AgentStatsPeriod;
  onPeriodChange: (period: AgentStatsPeriod) => void;
}

type Translate = (text: string) => string;

function Split({
  groups,
  colors,
  value,
}: {
  groups: AgentStatsGroup[];
  colors: Map<string, string>;
  value: (s: ResourceStats, group: AgentStatsGroup) => number;
}) {
  const parts = groups.map((g) => ({ key: g.key, v: value(g.stats, g) })).filter((p) => p.v > 0);
  if (groups.length < 2 || parts.length === 0) return null;
  return (
    <div className="mt-3 flex h-1.5 gap-0.5" aria-hidden>
      {parts.map((p) => (
        <i
          key={p.key}
          className="block h-full"
          style={{ flex: p.v, background: colors.get(p.key) }}
        />
      ))}
    </div>
  );
}

function Kpi({
  title,
  value,
  detail,
  icon: Icon,
  children,
}: {
  title: string;
  value: string;
  detail: string;
  icon: typeof BarChart3;
  children?: React.ReactNode;
}) {
  return (
    <div className="border bg-card p-4">
      <div className="flex items-center justify-between text-sm font-medium">
        {title}
        <Icon className="size-4 text-muted-foreground" />
      </div>
      <div className="mt-2 text-2xl font-semibold tabular-nums tracking-tight">{value}</div>
      <p className="text-xs text-muted-foreground">{detail}</p>
      {children}
    </div>
  );
}

function Section({
  title,
  note,
  actions,
  children,
  testId,
}: {
  title: string;
  note?: string;
  actions?: React.ReactNode;
  children: React.ReactNode;
  testId?: string;
}) {
  return (
    <section className="border bg-card" aria-label={title} data-testid={testId}>
      <header className="flex flex-wrap items-center gap-x-3 gap-y-1 border-b px-4 py-3">
        <h2 className="text-base font-semibold">{title}</h2>
        {note && <span className="text-xs text-muted-foreground">{note}</span>}
        {actions && <div className="ml-auto">{actions}</div>}
      </header>
      {children}
    </section>
  );
}

function Row({ label, value }: { label: React.ReactNode; value: React.ReactNode }) {
  return (
    <div className="flex items-center justify-between gap-4 px-4 py-2 text-sm">
      <span className="text-muted-foreground">{label}</span>
      <span className="text-right font-medium tabular-nums">{value}</span>
    </div>
  );
}

function Dot({ color }: { color?: string }) {
  return <i className="mr-2 inline-block size-2.5 shrink-0" style={{ background: color }} />;
}

function groupLabel(g: AgentStatsGroup, agentName: string, ui: Translate): string {
  switch (g.kind) {
    case "self":
      return agentName;
    case "copies":
      return `${ui("Copies of")} ${agentName}`;
    case "direct":
      return ui("Its own runs");
    case "other":
      return ui("Sessions without an agent");
    default:
      return g.agent_name ?? g.agent_id ?? ui("Unknown agent");
  }
}

function GroupName({
  group,
  agentName,
  scope,
  members,
  color,
}: {
  group: AgentStatsGroup;
  agentName: string;
  scope: StatsScope;
  members: Set<string>;
  color?: string;
}) {
  const ui = useUiTranslations();
  const label = groupLabel(group, agentName, ui);
  const badge =
    group.kind === "self"
      ? ui("This agent")
      : group.kind === "copies"
        ? ui("Spawned")
        : group.kind !== "agent"
          ? null
          : scope === "agent"
            ? ui("Parent agent")
            : group.archived
              ? ui("Archived")
              : group.created_here
                ? ui("Created here")
                : group.agent_id && members.has(group.agent_id)
                  ? ui("Team")
                  : ui("Not on team");
  const sub =
    group.kind === "copies"
      ? ui("This agent again, started inside its own runs")
      : group.kind === "direct"
        ? ui("Started by people, triggers or the API")
        : null;
  return (
    <div className={group.kind === "copies" ? "pl-5" : undefined}>
      <div className="flex items-center gap-2 whitespace-nowrap font-medium">
        <Dot color={color} />
        {group.kind === "agent" && group.agent_id ? (
          <Link
            href={`/agents/${group.agent_id}?tab=stats`}
            className="underline decoration-border underline-offset-4 hover:decoration-foreground"
          >
            {label}
          </Link>
        ) : (
          <span>{label}</span>
        )}
        {badge && <Badge variant={group.kind === "self" ? "secondary" : "outline"}>{badge}</Badge>}
      </div>
      {sub && <div className="mt-0.5 pl-[18px] text-xs text-muted-foreground">{sub}</div>}
    </div>
  );
}

function GroupsTable({
  groups,
  colors,
  agentName,
  scope,
  members,
  totalLabel,
}: {
  groups: AgentStatsGroup[];
  colors: Map<string, string>;
  agentName: string;
  scope: StatsScope;
  members: Set<string>;
  totalLabel: string;
}) {
  const ui = useUiTranslations();
  const { displayLocale } = useLocale();
  const total = sumStats(groups);
  const totalCost = groups.reduce((sum, group) => sum + groupCost(group), 0);
  const unpricedTotal = groups.reduce((sum, group) => sum + unpricedRecords(group), 0);
  const lastActive = new Intl.DateTimeFormat(displayLocale, {
    month: "short",
    day: "numeric",
    hour: "numeric",
    minute: "2-digit",
  });
  const head = "px-4 py-2 text-xs font-medium text-muted-foreground";
  const cell = "px-4 py-2.5 text-right tabular-nums whitespace-nowrap";
  return (
    <div className="overflow-x-auto">
      <table className="w-full border-collapse text-sm">
        <thead>
          <tr className="border-b">
            <th className={`${head} text-left`}>
              {scope === "runs" ? ui("Agent") : ui("Started by")}
            </th>
            <th className={`${head} text-right`}>{ui("Sessions")}</th>
            <th className={`${head} text-right`}>{ui("Executions")}</th>
            <th className={`${head} text-right`}>{ui("Tokens")}</th>
            <th className={`${head} text-right`}>{ui("Recorded cost")}</th>
            <th className={`${head} text-right`}>{ui("Share of recorded cost")}</th>
            <th className={`${head} text-right`}>{ui("Last active")}</th>
          </tr>
        </thead>
        <tbody>
          {groups.map((g) => {
            const share = totalCost > 0 ? (groupCost(g) / totalCost) * 100 : 0;
            return (
              <tr key={g.key} className="border-b last:border-b-0">
                <td className="px-4 py-2.5">
                  <GroupName
                    group={g}
                    agentName={agentName}
                    scope={scope}
                    members={members}
                    color={colors.get(g.key)}
                  />
                </td>
                <td className={cell}>{formatCompactNumber(g.stats.session_count)}</td>
                <td className={cell}>{formatCompactNumber(g.stats.execution_count)}</td>
                <td className={cell}>{formatTokens(totalTokens(g.stats))}</td>
                <td className={cell}>
                  {groupCost(g) === 0 && unpricedRecords(g) > 0
                    ? ui("Unpriced")
                    : formatCostUsd(groupCost(g))}
                </td>
                <td className={cell}>
                  <span className="inline-flex items-center gap-2">
                    <span className="relative inline-block h-1.5 w-24 bg-muted" aria-hidden>
                      <i
                        className="absolute inset-y-0 left-0 block"
                        style={{
                          width: `${share}%`,
                          background: colors.get(g.key),
                        }}
                      />
                    </span>
                    <span className="w-10">{totalCost > 0 ? `${Math.round(share)}%` : "—"}</span>
                  </span>
                </td>
                <td className={`${cell} text-muted-foreground`}>
                  {g.stats.last_execution_at
                    ? lastActive.format(new Date(g.stats.last_execution_at))
                    : ui("Never")}
                </td>
              </tr>
            );
          })}
          <tr className="border-t font-semibold">
            <td className="px-4 py-2.5">{totalLabel}</td>
            <td className={cell}>{formatCompactNumber(total.session_count)}</td>
            <td className={cell}>{formatCompactNumber(total.execution_count)}</td>
            <td className={cell}>{formatTokens(totalTokens(total))}</td>
            <td className={cell}>
              {totalCost === 0 && unpricedTotal > 0 ? ui("Unpriced") : formatCostUsd(totalCost)}
            </td>
            <td colSpan={2}>
              <span className="sr-only">{ui("Total")}</span>
            </td>
          </tr>
        </tbody>
      </table>
    </div>
  );
}

export function AgentStatsPanel({
  agent,
  agentName,
  breakdown,
  isLoading,
  error,
  period,
  onPeriodChange,
}: Props) {
  const ui = useUiTranslations();
  const { displayLocale } = useLocale();
  const [chosenScope, setScope] = useState<StatsScope | null>(null);
  const [metric, setMetric] = useState<StatsMetric>("executions");
  const members = useMemo(
    () => new Set((agentMembers(agent) ?? []).map((m) => m.agent_id)),
    [agent],
  );

  const periodControl = (
    <SegmentedControl
      label={ui("Period")}
      value={period}
      onValueChange={(v) => onPeriodChange(v as AgentStatsPeriod)}
      options={[
        { value: "7d", label: ui("7 days") },
        { value: "30d", label: ui("30 days") },
        { value: "all", label: ui("All time") },
      ]}
    />
  );

  if (isLoading && !breakdown) {
    return (
      <div className="grid gap-3 md:grid-cols-2 lg:grid-cols-3 xl:grid-cols-5">
        {Array.from({ length: 5 }).map((_, index) => (
          <Skeleton key={index} className="h-32 w-full" />
        ))}
      </div>
    );
  }
  if (error && !breakdown) {
    return (
      <div className="border bg-card py-8 text-center text-sm text-destructive">
        {ui("Failed to load stats.")}
      </div>
    );
  }
  if (!breakdown) return null;

  const { canSwitch, defaultScope } = scopeOptions(breakdown);
  const scope: StatsScope = canSwitch ? (chosenScope ?? defaultScope) : "agent";
  const groups = orderGroups(scope === "runs" ? breakdown.runs : breakdown.started_by);
  const days = scope === "runs" ? breakdown.runs_daily : breakdown.started_by_daily;
  const colors = groupColors(groups);
  const stats = sumStats(groups);
  const sources = new Map<string, NonNullable<AgentStatsGroup["cost_sources"]>[number]>();
  for (const group of groups)
    for (const source of group.cost_sources ?? []) {
      const previous = sources.get(source.key);
      sources.set(
        source.key,
        previous
          ? {
              ...source,
              cost_usd: previous.cost_usd + source.cost_usd,
              unpriced_records: previous.unpriced_records + source.unpriced_records,
              records: previous.records + source.records,
              basis: previous.basis === source.basis ? source.basis : "mixed",
            }
          : { ...source },
      );
    }
  const costSources = [...sources.values()].sort(
    (a, b) => b.cost_usd - a.cost_usd || a.key.localeCompare(b.key),
  );
  const recordedCost = costSources.reduce((sum, source) => sum + source.cost_usd, 0);
  const unpriced = costSources.reduce((sum, source) => sum + source.unpriced_records, 0);
  const split = groups.length > 1;
  // A worker started only by other agents still shows who started it.
  const showGroups = split || hasOtherAgents(groups);
  const { own, others } = splitOwn(groups);
  const fromOthers = scope === "agent" && hasOtherAgents(breakdown.started_by);
  const tokens = totalTokens(stats);
  const cached = stats.total_cache_read_tokens + stats.total_cache_creation_tokens;

  const sessionsDetail =
    scope === "runs" && split
      ? `${formatCompactNumber(own.session_count)} ${ui("own")} · ${formatCompactNumber(
          others.session_count,
        )} ${ui("in other agents")}`
      : fromOthers
        ? own.session_count > 0
          ? `${formatCompactNumber(others.session_count)} ${ui("from other agents")} · ${formatCompactNumber(
              own.session_count,
            )} ${ui("own runs")}`
          : `${formatCompactNumber(others.session_count)} ${ui("from other agents")}`
        : `${formatCompactNumber(stats.active_session_count)} ${ui("active")} / ${formatCompactNumber(
            stats.idle_session_count,
          )} ${ui("idle")}`;
  const executionsDetail =
    scope === "runs" && split
      ? `${formatCompactNumber(own.execution_count)} ${ui("own")} · ${formatCompactNumber(
          others.execution_count,
        )} ${ui("in other agents")}`
      : `${(stats.session_count > 0 ? stats.execution_count / stats.session_count : 0).toFixed(1)} ${ui(
          "per session",
        )}`;

  const series: TimeSeries[] = groups.map((g) => ({
    key: g.key,
    label: groupLabel(g, agentName, ui),
    color: colors.get(g.key) ?? "hsl(var(--muted-foreground))",
    kind: "bar",
    stack: "s",
  }));
  const rows = dailyRows(
    days,
    groups.map((g) => g.key),
    metric,
    breakdown.daily_from,
    breakdown.daily_to,
  );
  const formatMetric = (v: number) =>
    metric === "cost"
      ? formatCostUsd(v)
      : metric === "tokens"
        ? formatTokens(v)
        : formatCompactNumber(v);
  const dateLabel = new Intl.DateTimeFormat(displayLocale, {
    month: "short",
    day: "numeric",
  });
  const metricLabel = {
    executions: ui("Executions per day"),
    tokens: ui("Tokens per day"),
    cost: ui("Recorded cost per day"),
    sessions: ui("New sessions per day"),
  }[metric];
  const handoffs = breakdown.handoffs;
  const handoffTotal = handoffs.finished + handoffs.not_finished + handoffs.open;
  const showHandoffs = scope === "runs" && handoffTotal > 0;

  return (
    <div className="space-y-4" data-testid="agent-stats">
      <div className="flex flex-wrap items-center gap-3">
        {canSwitch && (
          <SegmentedControl
            label={ui("Which sessions")}
            value={scope}
            onValueChange={(v) => setScope(v as StatsScope)}
            options={[
              { value: "runs", label: ui("Whole runs") },
              { value: "agent", label: ui("This agent only") },
            ]}
          />
        )}
        <span className="text-sm text-muted-foreground">
          {scope === "runs"
            ? ui("This agent plus the agents it handed work to, each session counted once.")
            : fromOthers
              ? ui("This agent's own sessions, split by who started the run.")
              : ui("This agent's own sessions.")}
        </span>
        <div className="ml-auto">{periodControl}</div>
      </div>

      <div className="grid gap-3 md:grid-cols-2 lg:grid-cols-3 xl:grid-cols-5">
        <Kpi
          title={ui("Sessions")}
          value={formatCompactNumber(stats.session_count)}
          detail={sessionsDetail}
          icon={BarChart3}
        >
          <Split groups={groups} colors={colors} value={(s) => s.session_count} />
        </Kpi>
        <Kpi
          title={ui("Executions")}
          value={formatCompactNumber(stats.execution_count)}
          detail={executionsDetail}
          icon={Play}
        >
          <Split groups={groups} colors={colors} value={(s) => s.execution_count} />
        </Kpi>
        <Kpi
          title={ui("Session lifetime")}
          value={formatStatsDuration(stats.total_session_duration_ms)}
          detail={`${ui("Includes idle time")} · ${ui("Avg")} ${formatStatsDuration(stats.avg_session_duration_ms)}`}
          icon={Clock}
        >
          <Split groups={groups} colors={colors} value={(s) => s.total_session_duration_ms} />
        </Kpi>
        <Kpi
          title={ui("Tokens")}
          value={formatTokens(tokens)}
          detail={
            split
              ? `${tokens > 0 ? Math.round((cached / tokens) * 100) : 0}% ${ui("cached")}`
              : `${formatTokens(stats.total_input_tokens)} ${ui("input")} / ${formatTokens(
                  stats.total_output_tokens,
                )} ${ui("output")}`
          }
          icon={Zap}
        >
          <Split groups={groups} colors={colors} value={totalTokens} />
        </Kpi>
        <Kpi
          title={ui("Recorded cost")}
          value={
            recordedCost === 0 && unpriced > 0
              ? ui("Unpriced")
              : costSources.length === 0 && stats.total_cost_usd > 0
                ? ui("Not available")
                : formatCostUsd(recordedCost)
          }
          detail={
            unpriced > 0
              ? `${formatCompactNumber(unpriced)} ${unpriced === 1 ? ui("unpriced record") : ui("unpriced records")} · ${ui("Partial estimate")}`
              : ui("Recorded usage only · Not a complete bill")
          }
          icon={DollarSign}
        >
          <Split
            groups={groups}
            colors={colors}
            value={(_, group) =>
              (group.cost_sources ?? []).reduce((sum, source) => sum + source.cost_usd, 0)
            }
          />
          <Link
            href="/settings/costs"
            className="mt-2 inline-block text-xs underline underline-offset-2"
          >
            {ui("Review costs")}
          </Link>
        </Kpi>
      </div>

      <Section
        title={ui("Cost breakdown")}
        note={ui("Shared organization charges and unreported costs are excluded.")}
        testId="agent-stats-costs"
      >
        {costSources.length > 0 ? (
          <div className="divide-y">
            {costSources.map((source) => (
              <div
                key={source.key}
                className="flex flex-wrap items-center justify-between gap-2 px-4 py-3 text-sm"
              >
                <span className="min-w-0 max-w-full break-words">
                  {source.key === "aggregate:other" ? ui("Other recorded sources") : source.label}
                  {source.key !== "aggregate:other" && (
                    <span className="block text-xs text-muted-foreground">
                      {source.kind === "llm_generation"
                        ? ui("Model requests")
                        : source.kind === "sandbox_time"
                          ? ui("Sandbox runtime")
                          : source.kind.replaceAll("_", " ")}
                    </span>
                  )}
                </span>
                <span className="ml-auto text-right">
                  <span className="font-medium tabular-nums">
                    {source.cost_usd === 0 && source.unpriced_records > 0
                      ? ui("Unpriced")
                      : formatCostUsd(source.cost_usd)}
                  </span>
                  <span className="ml-3 text-xs text-muted-foreground">
                    {ui(
                      BASIS_LABELS[
                        (Object.hasOwn(BASIS_LABELS, source.basis)
                          ? source.basis
                          : "mixed") as CostBasis
                      ],
                    )}
                    {source.unpriced_records > 0 ? ` · ${ui("Partial estimate")}` : ""}
                  </span>
                </span>
              </div>
            ))}
          </div>
        ) : (
          <p className="px-4 py-3 text-sm text-muted-foreground">
            {ui("No recorded costs in this period.")}
          </p>
        )}
        <p className="border-t px-4 py-3 text-xs text-muted-foreground">
          {ui(
            "Model requests can include provider-hosted tools and containers. Images, paid search, web fetch, storage, indexing and other services appear when their costs are reported. Provider bills may include charges outside this view.",
          )}
        </p>
      </Section>

      {showGroups && (
        <>
          <div className="flex flex-wrap gap-x-4 gap-y-1 text-xs text-muted-foreground">
            {series.map((s) => (
              <span key={s.key} className="inline-flex items-center">
                <Dot color={s.color} />
                {s.label}
              </span>
            ))}
          </div>
          <Section
            title={scope === "runs" ? ui("Agents in these runs") : ui("Started by")}
            note={
              scope === "runs"
                ? ui("Every agent that worked in a run this agent started.")
                : ui("Who started the runs this agent worked in.")
            }
            testId="agent-stats-groups"
          >
            <GroupsTable
              groups={groups}
              colors={colors}
              agentName={agentName}
              scope={scope}
              members={members}
              totalLabel={scope === "runs" ? ui("Whole runs") : ui("All sessions")}
            />
          </Section>
        </>
      )}

      <Section
        title={ui("Activity")}
        note={
          split
            ? `${metricLabel}, ${scope === "runs" ? ui("by agent") : ui("by who started the run")}`
            : metricLabel
        }
        actions={
          <SegmentedControl
            label={ui("Chart metric")}
            value={metric}
            onValueChange={(v) => setMetric(v as StatsMetric)}
            options={[
              { value: "executions", label: ui("Executions") },
              { value: "tokens", label: ui("Tokens") },
              { value: "cost", label: ui("Recorded cost") },
              { value: "sessions", label: ui("Sessions") },
            ]}
          />
        }
        testId="agent-stats-activity"
      >
        <div className="px-4 pt-3 pb-4">
          {metric === "cost" && (
            <p className="mb-2 text-xs text-muted-foreground">
              {ui("Known amounts only; unpriced costs are not zero.")}
            </p>
          )}
          {period === "all" && (
            <p className="mb-2 text-xs text-muted-foreground">{ui("Last 90 days")}</p>
          )}
          {split && (
            <div className="mb-2">
              <ChartLegend series={series} />
            </div>
          )}
          <TimeSeriesChart
            rows={rows}
            series={series}
            height={200}
            bucketMs={DAY_MS}
            formatX={(t) => dateLabel.format(new Date(t))}
            formatY={formatMetric}
            formatValue={formatMetric}
            ariaLabel={metricLabel}
          />
        </div>
      </Section>

      <div className={`grid gap-4 ${showHandoffs ? "lg:grid-cols-3" : "lg:grid-cols-2"}`}>
        {showHandoffs && (
          <Section
            title={ui("Hand-offs")}
            note={ui("Work this agent's runs handed to another session")}
            testId="agent-stats-handoffs"
          >
            <div className="mx-4 mt-3 flex h-5 gap-0.5" aria-hidden>
              {[
                [handoffs.finished, "hsl(var(--success))"],
                [handoffs.not_finished, "hsl(var(--warning))"],
                [handoffs.open, "hsl(var(--info))"],
              ]
                .filter(([n]) => Number(n) > 0)
                .map(([n, color]) => (
                  <i
                    key={String(color)}
                    className="block"
                    style={{ flex: Number(n), background: String(color) }}
                  />
                ))}
            </div>
            <div className="py-1.5">
              <Row
                label={
                  <>
                    <Dot color="hsl(var(--success))" />
                    {ui("Finished")}
                  </>
                }
                value={formatCompactNumber(handoffs.finished)}
              />
              <Row
                label={
                  <>
                    <Dot color="hsl(var(--warning))" />
                    {ui("Did not finish")}
                  </>
                }
                value={formatCompactNumber(handoffs.not_finished)}
              />
              <Row
                label={
                  <>
                    <Dot color="hsl(var(--info))" />
                    {ui("Open")}
                  </>
                }
                value={formatCompactNumber(handoffs.open)}
              />
            </div>
          </Section>
        )}
        <Section title={ui("Session Status")}>
          <div className="py-1.5">
            <Row label={ui("Active")} value={formatCompactNumber(stats.active_session_count)} />
            <Row
              label={ui("Waiting for tools")}
              value={formatCompactNumber(stats.waiting_for_tool_results_session_count)}
            />
            <Row label={ui("Started")} value={formatCompactNumber(stats.started_session_count)} />
            <Row label={ui("Idle")} value={formatCompactNumber(stats.idle_session_count)} />
          </div>
        </Section>
        <Section title={ui("Timeline")}>
          <div className="py-1.5">
            <Row
              label={ui("First session")}
              value={
                stats.first_session_at
                  ? formatDate(stats.first_session_at, displayLocale)
                  : ui("Never")
              }
            />
            <Row
              label={ui("Latest session")}
              value={
                stats.last_session_at
                  ? formatDate(stats.last_session_at, displayLocale)
                  : ui("Never")
              }
            />
            <Row
              label={ui("Latest execution")}
              value={
                stats.last_execution_at
                  ? formatDate(stats.last_execution_at, displayLocale)
                  : ui("Never")
              }
            />
            <Row label={ui("Cached tokens")} value={formatTokens(cached)} />
          </div>
        </Section>
      </div>
    </div>
  );
}
