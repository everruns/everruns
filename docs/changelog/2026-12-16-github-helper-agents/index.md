---
title: Helper agents work on GitHub through the agent that starts them
description: An agent started by another agent now acts through the starting agent's GitHub App by default, with a per-agent switch to keep its own.
date: 2026-12-16
kind: feature
significance: minor
products: [platform, cloud]
surfaces: [ui, api, cli]
links:
  docs: [/capabilities/github/#authentication]
---

A coding helper that a coordinator starts as a subagent or thread no longer needs a GitHub App of its own. By default it [acts through the starting agent's App](/capabilities/github/#authentication), so its pull requests and comments show under that agent's bot. Each token is still narrowed to what the helper itself may do, such as push or merge.

An agent that should always appear as itself, for example a reviewer with its own App, picks **Use this agent's own GitHub** under **When another agent starts it** on its GitHub card, or from the CLI:

```sh
everruns agents github as-helper --agent-id agent_01h9 --as-helper own
```
