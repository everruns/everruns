---
title: Agent files now hold schedules, every channel and what the Agent needs
description: Agent definitions carry named triggers and a requires section, and two-way GitHub sync keeps every channel and trigger in the repository without credentials.
date: 2026-11-30
kind: feature
significance: minor
products: [platform, cloud]
release: "0.54.0"
surfaces: [api, cli]
links:
  docs: [/how-to/define-agents-as-files/]
---

An Agent synced to GitHub used to leave its schedules, and any channel created in Everruns,
behind. A repository showed the instructions but not the 8 am run or the Slack channel it reported
to. [Agent files](/how-to/define-agents-as-files/) now hold all of it:

```toml
[triggers.daily-report]
type = "schedule"
channel = "slack"

[triggers.daily-report.config]
cron_expression = "0 0 18 * * * *"
timezone = "America/Chicago"
message = "Post today's report."

[requires]
providers = ["openrouter"]
channels = ["slack"]

[[requires.connections]]
provider = "daytona"
name = "Daytona"
```

Two-way sync writes every channel and trigger to the repository and applies edits made there.
Tokens, webhook secrets and the exact Slack conversation stay in Everruns. `requires` lists what
another organization must set up first: validate and import report each item as met or missing.
