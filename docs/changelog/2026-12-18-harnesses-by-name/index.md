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
{
  "agent_id": "agent_...",
  "harness": "coding"
}
```

- **`harness` replaces `harness_id`** on agents, sessions, agent previews and eval targets. Old names like `generic` still resolve.
- **No org default harness.** A session uses the harness it names, then its agent's, then Base.
- **Custom harnesses fold into their agents.** On upgrade, each custom harness's prompt, capabilities and files move onto its agents ([how to customize an agent's runtime](/how-to/customize-a-harness/)), and the harness is archived.
- **Harnesses are read-only.** Harness editing and the Harnesses pages are gone. To share capabilities across agents, use a [plugin](/capabilities/plugins/).

The Data Knowledge capability is retired too. Agents that list it keep running.
