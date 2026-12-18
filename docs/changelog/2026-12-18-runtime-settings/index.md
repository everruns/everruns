---
title: Loop settings move to Advanced · Runtime
description: Compaction, tool search, repair and the other loop behaviour leave the capability picker and get their own switches on the agent page.
date: 2026-12-18
kind: improvement
significance: minor
products: [platform, cloud]
surfaces: [ui, api]
links:
  docs: [/features/capabilities/#system-capabilities]
---

The capability picker now lists only what you add on purpose: tools, integrations, policies. The 35 capabilities that are really loop behaviour (compaction, prompt caching, tool search, tool-call repair, budgets, timestamps, the skills loader) come from the harness and live in a collapsed **Advanced · Runtime** section on the agent page, as [system capabilities](/features/capabilities/#system-capabilities).

Each one can get its own settings or be switched off for one agent, for example compaction on a short-lived triage bot. Tool-call repair and error disclosure stay locked on, and model-specific ones follow the model. In the API the same switch is the capability's config:

```json
{
  "ref": "compaction",
  "config": {
    "enabled": false
  }
}
```
