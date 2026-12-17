---
title: Helper agents borrow MCP sign-ins and Slack threads from the agent that starts them
description: One per-agent setting now decides, for GitHub, MCP sign-ins and Slack, whether a helper uses the starting agent's connection or its own.
date: 2026-12-17
kind: feature
significance: minor
products: [platform, cloud]
surfaces: [api, cli]
links:
  docs: [/features/mcp/#who-a-server-acts-as, /capabilities/slack/#how-the-agent-replies]
---

Yesterday a helper agent learned to [use its starter's GitHub App](/changelog/2026-12-16-github-helper-agents/). The same rule now covers the other connections an agent holds as itself.

A helper that never signed in to an MCP server [uses the starting agent's sign-in](/features/mcp/#who-a-server-acts-as) to it, so a coordinator signs in once for its whole team. A person's sign-in is never lent, and the helper still reaches only the servers attached to it.

A helper can also [post into its starter's Slack thread](/capabilities/slack/#how-the-agent-replies), as the starter's bot with its own name in front. That one is off by default, since a helper's messages usually belong in its starter's answer:

```sh
everruns agents helper-connections set --agent-id agent_01h9 --kind slack --mode inherit
everruns agents helper-connections get --agent-id agent_01h9
```
