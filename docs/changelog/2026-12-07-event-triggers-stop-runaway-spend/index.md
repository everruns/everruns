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
---

A trigger on CI failures met a red main branch and a wave of dependency
updates: 29 events in two hours, 19 coding sessions, one empty provider key.
Nothing stood between an event and a new run, and the work those runs handed
to subagents did not count against any unattended limit.

Event triggers now pass the same kind of checks schedules do:

- Ten CI reruns on one branch become one run. Another CI result for the
  same branch and workflow within 10 minutes is recorded as `coalesced`.
- After 12 runs in an hour, events are `skipped` and Health says so. At 36
  events in an hour the trigger turns itself off, since something is looping.
- Each trigger gets a $2 daily budget on its first event, and the agent's
  budgets and the organization's daily limit on unattended work are checked
  before a run starts, not after.
- Subagents and threads started by a triggered or scheduled session now count
  as unattended work and charge the trigger's budget.

Every held event shows in the trigger's delivery history with the reason.
