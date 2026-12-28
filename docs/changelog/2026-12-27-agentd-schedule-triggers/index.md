---
title: "agentd runs your agents' schedules on its own"
description: "Schedule triggers in a pushed agent definition now fire on agentd with no controller, and agentd push takes whole agent package folders, team members included."
date: 2026-12-27
kind: feature
significance: minor
products: [platform]
surfaces: [api, cli]
links:
  docs: [/agentd/api/#schedule-triggers, /agentd/quickstart/]
---

An agent that should wake up every morning used to need a controller to wake
it. Now the schedule lives in the agent's definition and agentd fires it
([schedule triggers](/agentd/api/#schedule-triggers)):

```toml
[triggers.daily-run]
type = "schedule"

[triggers.daily-run.config]
cron_expression = "0 8 * * *"
timezone = "America/Chicago"
message = "Run the daily goals."
```

Each run starts a new session labelled `agentd.trigger=daily-run`, or, with
`session_mode = "shared_session"`, sends its message to one session the
trigger keeps. A run fires once per scheduled time, even across a leader
change, and after downtime the missed run fires once, not in a burst. Webhook
and GitHub triggers still need a controller.

[`agentd push ./agents`](/agentd/quickstart/) also reads agent package
folders: an `agent.toml` folder goes with its instructions, files and skills,
and each agent in its `team/` folder is pushed as its own agent.
