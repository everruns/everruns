---
title: Agents can report what's broken and get warned before the time limit
description: A new report_problem tool turns "my token is refused" into a Health issue, and agents get a wrap-up notice ten minutes before a turn's two-hour limit.
date: 2026-12-09
kind: improvement
significance: notable
products: [platform, cloud, framework]
surfaces: [agent]
links:
  docs: [/capabilities/task-management/#report_problem, /event-reference/#agentproblem_reported]
release: "0.55.0"
---

Agents with [Task Management](/capabilities/task-management/#report_problem)
now get `report_problem`. A scheduled agent that hits a refused credential, a
missing file or a broken tool reports it once and carries on:

```json
{
  "kind": "credential",
  "summary": "GitHub token returns 401 on every repository read",
  "tool": "github_get_file"
}
```

That records an
[`agent.problem_reported`](/event-reference/#agentproblem_reported) event and
opens an **Agent reported a problem** issue on the Health page. Notifications
name the kind of problem, never the agent's own words.

A turn stops after two hours or at its model-call limit. Agents now read both
limits in their instructions from the first call, and get a wrap-up notice in
the last ten minutes or three calls, so they can plan a continuation instead of
being cut off mid-edit.

The Coding harness also stopped forbidding comments and giving up after two
attempts.
