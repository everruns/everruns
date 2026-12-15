---
title: Event triggers can no longer run away with your budget
description: GitHub, webhook and MCP event triggers now merge CI bursts per branch, stop at 12 runs an hour, and get a $2 daily budget that counts their subagents.
date: 2026-12-07
kind: fix
significance: notable
products: [platform]
surfaces: [operations]
links:
  docs: [/features/agent-triggers/#limits-on-event-triggers]
release: "0.55.0"
---

A trigger on CI failures met a red main branch and a wave of dependency
updates: 29 events in two hours, 19 coding sessions, one empty provider key.
Nothing checked an event before it started a run.

Event triggers now get [limits](/features/agent-triggers/#limits-on-event-triggers)
like schedules have:

- CI reruns on one branch become one run: another result for the same branch
  and workflow within 10 minutes is `coalesced`.
- After 12 runs in an hour, events are `skipped` and Health says so. At 36
  events in an hour the trigger turns itself off.
- Each trigger gets a $2 daily budget, checked with the agent's budgets and
  the organization's unattended limit before a run starts.
- Subagents and threads of a triggered session count as unattended work.

The trigger's delivery history shows every held event with the reason.
