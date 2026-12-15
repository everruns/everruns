---
title: Agent Stats show the agents that did the work
description: An agent that hands work to other agents now shows whole-run totals on its Stats tab, with each agent's share of sessions, tokens and cost by day.
date: 2026-11-29
kind: improvement
significance: minor
products: [platform, cloud]
release: "0.54.0"
surfaces: [ui, api]
links:
  docs: [/features/costs/]
---

A coordinator that hands work to other agents through threads used to show only
its own sessions on its Stats tab: $5, while its runs cost $19. The tab now opens
on **Whole runs**, the coordinator plus every agent that worked in a run it
started, with each session counted once.

![Stats tab of a coordinator on Whole runs, with a split bar under each total, the Agents in these runs table and daily cost stacked by agent](./agent-stats@2x.png)

A bar under every number shows each agent's share, a table lists each agent's
sessions, tokens and cost, and the daily chart splits executions, tokens or cost
by agent for 7 days, 30 days or all time. A worker's tab shows which agents
started its sessions. The same numbers come from the API:

```bash
curl "$EVERRUNS_URL/v1/platform/agents/$AGENT_ID/stats/breakdown?period=30d&tz=America/Chicago" \
  -H "Authorization: Bearer $EVERRUNS_API_KEY"
```

See [Costs and Usage Policies](/features/costs/).
