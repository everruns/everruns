---
title: GitHub-synced agents follow their repository again
description: Leftover job records from October stopped Agent source sync and five other background jobs. They are ignored now, so every job runs on its schedule.
date: 2026-12-20
kind: fix
significance: notable
products: [platform]
surfaces: [agent]
links:
  docs: [/reference/agent-package/]
---

An Agent connected to a GitHub repository is supposed to pick up every commit on
its branch within a minute. On installs that ran a release from late October,
it stopped after the first sync. A scheduled job that was cut off mid-run back
then left a "running" record behind. The scheduler counted that record as a live
run and skipped the job every five seconds from then on.

The same thing silently stopped the idle Sandbox sweep, the session task reaper,
Knowledge processing, the tool-result timeout sweep and history retention.
Scheduled jobs now count only tasks a worker is actually running, so all of
them resume after the upgrade. Read more in
[Agent packages](/reference/agent-package/).

```bash
everruns agents source get --agent-id agent_01h9
```
