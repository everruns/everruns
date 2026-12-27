---
title: "Browserless, Modal and MCP Events become built in"
description: "Browserless, Modal and MCP Events no longer need feature flags. Observers and evals keep organization opt-in, and the Sprites integration is removed."
date: 2026-11-12
kind: breaking
significance: minor
products: [platform]
release: "0.53.0"
surfaces: [ui, api]
links:
  docs: [/capabilities/browser-use/]
---

[Modal](https://github.com/everruns/everruns/blob/73ba620812d4585051951b1c1c78ba0c6aaf4e2f/docs/integrations/modal.md), Browserless [browser use](/capabilities/browser-use/) and
computer use are available without feature toggles. Add the capability to an agent and
connect your own provider account. Credentials and tool authorization remain required.

Capability pickers load the complete catalog, keeping installed plugins visible as
the built-in catalog grows.

![Modal and Browserless are available to connect without feature flags](./connections@2x.png)

MCP Events subscriptions are also built in:

```json
{
  "jsonrpc": "2.0",
  "id": 1,
  "method": "events/list",
  "params": {}
}
```

Send this request to the authenticated `/mcp` endpoint. Subscription ownership,
callback verification and delivery permissions still apply.

The retired Browserless, Modal and MCP Events flags no longer affect availability.
Agent changes always require a reason; the warning-only opt-out is removed.
People and ordinary API callers keep their existing rules. Observers and evals
retain their adoption defaults and organization opt-in.

Sprites and its tools are removed. Before upgrading, close existing Sprites resources
in the provider account and move agents to another sandbox provider. Existing Sprites
credentials remain protected in storage.
