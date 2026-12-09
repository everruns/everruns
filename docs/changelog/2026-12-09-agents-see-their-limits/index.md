---
title: Agents see their turn limits and can report what's broken
description: Every model call now shows the agent its remaining calls and time, and a new report_problem tool turns "my token is refused" into a Health issue.
date: 2026-12-09
kind: improvement
significance: notable
products: [platform, cloud, framework]
surfaces: [agent]
links:
  docs: [/capabilities/task-management/#report_problem, /event-reference/#agentproblem_reported]
---

A turn stops after 500 model calls or two hours. Agents used to learn about
the call limit three calls before the end and about the time limit never.
Now every model call ends with one line, which turns into a wrap-up notice
near either limit:

```text
Turn budget: model call 37 of 500; 25 minutes elapsed of a 2-hour limit (stops at 14:05 UTC).
```

Agents with [Task Management](/capabilities/task-management/#report_problem)
also get `report_problem`. A scheduled agent that hits a refused credential or
a broken tool reports it once and carries on. That records an
[`agent.problem_reported`](/event-reference/#agentproblem_reported) event and
opens an **Agent reported a problem** issue on the Health page. Notifications
name the kind of problem, never the agent's own words.

The Coding harness also stopped forbidding comments and giving up after two
attempts.
