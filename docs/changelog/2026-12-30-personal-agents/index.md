---
title: "Each person can shape a shared agent for themselves"
description: "Ask an agent for a schedule, a lasting instruction or a new tool, and it changes only for you. It can also work in a browser window on your computer."
date: 2026-12-30
kind: feature
significance: major
products: [platform, cli]
surfaces: [agent, cli]
links:
  docs: [/capabilities/self-setup/, /capabilities/personal-browser/, /capabilities/user-mcp-servers/]
---

Tell an agent "every weekday at 8, go through my open issues" or "always answer
me in Ukrainian", and it sets that up for you alone. The agent its owner wrote
stays as it is, and so does everyone else's. This works in Slack too: link your
Everruns account there once, then answer the agent's permission cards in the
chat.

```toml
capabilities = [
  { ref = "self_setup", config = { capabilities = ["web_search"] } },
  { ref = "user_mcp" },
  { ref = "personal_browser" },
]
```

With [Self-Setup](/capabilities/self-setup/), your schedules run as you, with
your own [MCP servers](/capabilities/user-mcp-servers/).

[Personal Browser](/capabilities/personal-browser/) covers the sites only you
are signed in to. Start a Chrome window with its own profile on your computer,
and the agent asks before it works there:

```bash
everruns browser
```
