---
title: Health tells you when an agent's GitHub App lacks a permission
description: Everruns now checks each agent's GitHub App against what the agent does, and opens a Health issue with a link to the App's settings before a run hits a 403.
date: 2026-12-04
kind: improvement
significance: notable
products: [platform, cloud]
release: "0.54.0"
surfaces: [ui, api]
links:
  docs: [/features/mcp/]
---

A housekeeping agent got the GitHub MCP server's Dependabot tools, but its
GitHub App was never granted Dependabot alerts, so the first run would only
learn that from a 403. A merge had already been refused for a workflow edit.

Everruns now derives what an agent's App needs from what the agent does:
Workflows write when it may merge, and alert reads when a GitHub MCP server
acting as the agent exposes alert tools. New Apps ask for exactly that. For
existing Apps, a Health issue names the gap and links the App's settings; it
closes once the installation accepts. Check any agent from the CLI:

```bash
everruns agents github get --agent-id agent_01h9
# "missing_permissions": ["vulnerability_alerts:read", "workflows:write"]
```

See [MCP](/features/mcp/).
