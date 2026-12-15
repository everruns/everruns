---
title: Yolop coordinates with Everruns threads
description: Yolop moves to Everruns 0.54, so coordinator mode runs on the same threads model as Platform Chat and sub-agents run on Spawn agents.
date: 2026-12-07
kind: improvement
significance: minor
products: [yolop]
surfaces: [cli]
links:
  prs: [everruns/yolop#974]
  docs: [https://github.com/everruns/yolop/blob/main/docs/session-coordination.md]
---

Yolop now builds on Everruns 0.54. `yolop --coordinator` runs on the same
threads model as Platform Chat: the coordinator closes a finished thread with
`close_thread`, and a thread reports with `report_progress`, `finish`,
`ask_parent` and `hand_back`. A profile can turn coordinator mode on with
`ref = "threads"` and `ref = "coordinator"`; an existing `ref = "coordination"`
keeps working.

Sub-agents run on Spawn agents, and their limits take the new keys;
`ref = "subagents"` and its old keys still work:

```toml
[[capabilities]]
ref = "spawn_agents"
max_depth = 3
max_open = 12
max_total = 100
```

See [Session coordination](https://github.com/everruns/yolop/blob/main/docs/session-coordination.md).
