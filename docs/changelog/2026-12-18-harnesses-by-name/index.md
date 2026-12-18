---
title: Pick a harness by name, and nothing else
description: Agents, sessions, previews and evals take a harness name; custom harnesses fold into their agents, and the org default harness is gone.
date: 2026-12-18
kind: improvement
significance: minor
products: [platform, cloud]
surfaces: [ui, api, cli]
links:
  docs: [/features/harnesses/, /how-to/customize-a-harness/]
---

A [harness](/features/harnesses/) is one of four presets, so the API now asks for exactly that: a name.

```bash
everruns agents create --name triage --system-prompt 'Triage incoming issues' --harness worker
```

```json
{ "agent_id": "agent_...", "harness": "coding" }
```

- **`harness` replaces `harness_id`** on agents, sessions, agent previews and eval targets. Old names such as `generic` still resolve to their preset.
- **No org default harness.** A session uses the harness it names, then its agent's, then Base. The two harness pickers are gone from organization settings.
- **Custom harnesses fold into their agents.** When the server upgrades, each custom harness's prompt, capabilities, starter files, MCP servers and network access are written onto the agents that used it, the agents move to the preset underneath, and the harness is archived. Agents keep doing what they did.
- **Harnesses are read-only.** `everruns harnesses list` and `get` show the presets; create, copy, edit, delete and the harness examples are gone, along with the Harnesses pages in the console. To share capabilities across agents, use a [plugin](/capabilities/plugins/).

The Data Knowledge capability is retired too. Agents that still list it keep running; it just adds nothing.
