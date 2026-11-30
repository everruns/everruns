---
type: Decision
title: "Agent Stats Tab"
description: "Why the agent Stats tab splits its numbers by agent: whole runs for an agent that hands work to others, who started the sessions for an agent that takes work, and how the split adds up without counting a session twice."
tags:
  - everruns
  - ui
  - agents
  - delegation
  - cost
---

# Agent Stats Tab

Status: approved in the project thread on 2026-11-29 (mockups 1-4); shipped with the
`GET /v1/platform/agents/{agent_id}/stats/breakdown` read.

## Problem

The Stats tab counted only sessions whose agent is this one. A coordinator such as
Everruns Housekeeping hands most of its work to a worker through
[threads](../runtime-resources/threads.md), so its tab said $5 while its runs cost
$19, and nothing showed which agent spent the rest. The worker's tab had the
opposite gap: its numbers did not say they came from someone else's runs.

## Decision

1. **Groups that add up.** The read returns two splits. `runs` is every session in a
   run this agent started (a run is a top-level session and every session whose
   `root_session_id` points at it), grouped by the agent that ran it: `self` (the
   run's first session), `copies` (this agent again inside its own run), and each
   other agent. `started_by` is this agent's own sessions, grouped by the agent that
   started their run, with `direct` for its own runs. Every session is in exactly one
   group, so the client adds groups for totals and nothing is counted twice.
2. **Whole runs by default** when the agent starts other agents; a switch shows
   This agent only (the sum of `started_by`). An agent that starts nobody gets no
   switch.
3. **Each number shows who spent it.** A thin split bar under every total, one
   color per agent (this agent the info token, its copies a tint of it, others in a
   fixed order), and a table with each agent's sessions, executions, tokens, cost,
   share of cost and last activity. A child row links to that agent's own Stats.
   Badges: This agent, Spawned, Created here (`owner_agent_id`), Team (in the
   delegation list), Not on team (it was used but is not on the list now), Archived.
4. **The child's side.** A worker's tab shows Started by: each parent agent and Its
   own runs.
5. **Activity over time.** Daily stacked bars by group, for executions, tokens,
   cost or new sessions. Days are cut in the viewer's time zone (`tz`), and a period
   starts at that zone's midnight so totals and the first bar cover the same days.
   All time shows the last 90 days of bars.
6. **Hand-offs.** Tasks that start another session (`subagent`, `session`,
   `agent_handoff`, `assignment`) inside the agent's runs, by outcome: finished,
   did not finish (failed, cancelled, handed back), open.

## Periods

All time reads the session counters, so it matches `/stats` exactly. 7 and 30 days
read the activity inside the window: generations for tokens and cost, `turn.started`
for executions; a session counts when it was created or active then. Session time
stays the whole session's duration.

## Left out

- `/stats` keeps its shape; Harness Stats still uses it.
- Data plane v2 orgs read the same control plane tables as `/stats`; whatever those
  hold for cell sessions is what the tab shows.
- Per-thread outcomes per child agent and a typical-thread figure are not shown:
  hand-off counts are per run tree, not per child.

Source: [`agent_stats.rs`](../../crates/server/src/api/agent_stats.rs),
[`agent_breakdown.rs`](../../crates/server/src/storage/repositories/sessions/agent_breakdown.rs),
[`agent-stats-panel.tsx`](../../apps/ui/src/components/stats/agent-stats-panel.tsx).
