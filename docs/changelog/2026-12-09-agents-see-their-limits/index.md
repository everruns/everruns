---
title: Agents see their turn limits and can report what's broken
description: Every model call now tells the agent how many calls and how much time its turn has left, and a new report_problem tool turns "my token is refused" into a Health issue.
date: 2026-12-09
kind: improvement
significance: notable
products: [platform, cloud, framework]
surfaces: [agent]
links:
  docs: [/capabilities/task-management/#report_problem, /event-reference/#agentproblem_reported]
---

A turn stops after its model-call limit (500 by default) or two hours. Until
now the agent found out about the call limit three calls before the end, and
about the time limit never, so a long unattended run could be cut off in the
middle of an edit with no report.

Now every model call ends with one line: `Turn budget: model call 37 of 500;
25 minutes elapsed of a 2-hour limit (stops at 14:05 UTC)`. The agent can
pace itself, run work in parallel, or move the rest into a background task
before time runs out. In the last three calls or the last ten minutes, the
line turns into a wrap-up notice. The hard stops stay as they were.

Agents with [Task Management](/capabilities/task-management/#report_problem)
also get `report_problem`. When a scheduled agent hits a credential that's
refused, a missing file or a tool that fails without an error, it reports it
once and carries on. That opens an **Agent reported a problem** issue on the
Health page and notifies the agent's authors, on either data plane. The
notification names the kind of problem and the tool; the agent's own words
stay on the issue.

Built-in prompts lost some outdated rules too. The Coding harness now matches
the surrounding code's comment style instead of never commenting, and it no
longer gives up and asks after two failed attempts on an unattended run.
