---
title: "Slack tells you when an agent is stuck"
description: "Agents and their helpers post in Slack when they wait for a permission, stop on a limit or go silent for 30 minutes, with buttons to continue."
date: 2026-12-31
kind: feature
significance: notable
products: [platform]
surfaces: [agent]
links:
  docs: [/capabilities/slack/]
---

A helper that needed a permission, or ran out of credits, used to show it only
in the console, so work could sit for hours. Now a message appears in the Slack
conversation where the work was asked for:

- **It waits for a permission.** Allow or refuse it right there.
- **It stopped on something only you can fix**, such as a used-up budget. Fix it
  and press **Continue**.
- **It has done nothing for 30 minutes.** Press **Stop and try again**.

Each problem gets one message, which shrinks to the result once it is solved.
Every agent with a Slack channel does this without setup. Turn it off for a
channel in its `channel_config`:

```json
{
  "stuck_agent_notices": false
}
```

See [Stuck Agents](/capabilities/slack/#stuck-agents).
