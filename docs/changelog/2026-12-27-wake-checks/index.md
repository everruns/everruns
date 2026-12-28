---
title: "Triggers can check an event before they wake the agent"
description: "A trigger or schedule can run a script and ask a decision model one yes/no question first, so events that need no work cost no agent turn."
date: 2026-12-27
kind: feature
significance: notable
products: [platform]
surfaces: [api, cli]
links:
  docs: [/features/agent-triggers/, /capabilities/session-schedules/]
---

Our agent that looks after repositories woke for every matching GitHub event,
read its instructions, and mostly decided there was nothing to do. A trigger can now
settle that first. Give it a yes/no question:

```json
{
  "wake_if": {
    "question": "Does this comment ask the maintainers to do something?",
    "threshold": 0.6
  }
}
```

A decision model scores the answer, and the agent starts only at the threshold
or above. A saved script can run before the question. Delivery history shows
the score behind every skip, and a check that breaks wakes the agent. On a
trigger that posts into Slack, skipped events never reach the conversation. See
[Agent Triggers](/features/agent-triggers/).

Agents get the same for their own wake-ups: `create_schedule` can wait for a
thread to finish or a pull request's checks to complete, and skips the turns in
between. See [Schedules](/capabilities/session-schedules/).
