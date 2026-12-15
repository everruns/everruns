---
title: GitHub triggers run cheap sensors, and agent tokens stay in their lane
description: GitHub triggers can run a saved script that wakes the agent only when it prints a finding, and each session's GitHub token holds only its own agent's rights.
date: 2026-12-08
kind: feature
significance: minor
products: [platform, cloud]
surfaces: [agent]
links:
  docs: [/features/agent-triggers/#run-a-saved-script]
release: "0.55.0"
---

Agents that watch GitHub read a lot of text strangers write, and most events
need no thinking at all.

A GitHub trigger can now [run a saved script](/features/agent-triggers/#run-a-saved-script),
like schedule and webhook triggers. With `wake_agent_on_output`, a clean run
that prints nothing ends without a model call, and one that prints a finding
hands it to the agent. A scan of every CI log costs a shell run, not a turn.

Agents that share one GitHub App, such as a coordinator and a developer, no
longer share its rights. Each session's token is cut down to what its own
agent's tools need, so a prompt-injected coordinator cannot merge.

```json
{
  "trigger_type": "github",
  "github_events": [
    "check_run.completed"
  ],
  "message": "CI finished on {{github.repository}}",
  "script": {
    "script": "scan-ci-log",
    "input": {
      "check_run": "{{payload.check_run}}"
    },
    "wake_agent_on_output": true
  }
}
```
