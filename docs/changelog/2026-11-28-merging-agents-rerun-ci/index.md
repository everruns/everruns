---
title: Agents that merge can re-run their own failed CI
description: An agent allowed to merge pull requests now gets Actions write on its own GitHub App, so it can re-run a flaky CI job instead of asking you to click.
date: 2026-11-28
kind: improvement
significance: minor
products: [platform, cloud]
release: "0.54.0"
surfaces: [agent]
links:
  docs: [/capabilities/github/]
---

A maintenance agent that lands green pull requests kept getting stuck on red
runs that were not its fault: a cancelled job, a runner that lost its network.
Its GitHub App could read Actions but not re-run anything, so it had to ask a
person to press "Re-run failed jobs".

Now an agent whose [GitHub](/capabilities/github/) settings allow merging also
asks for **Actions: write** on its own GitHub App, and can re-run those jobs
itself:

```json
{
  "ref": "github",
  "config": {
    "allow_merge": true
  }
}
```

Agents that only review or comment keep read-only Actions. An existing
App shows `actions:write` as missing on the agent's GitHub card until its owner
accepts the new permission on GitHub.
