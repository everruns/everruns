---
title: An Agent's team now sits in a team/ folder
description: Agent folders, ZIP exports and GitHub sync keep bundled team agents in a visible team/ folder next to the lead agent's manifest.
date: 2026-11-30
kind: breaking
significance: minor
products: [platform, cloud, framework]
release: "0.54.0"
surfaces: [api, cli]
links:
  docs: [/how-to/define-agents-as-files/]
---

An Agent that hands work to others used to keep them in a hidden `.agents/agents/` folder, which
GitHub folds away and most people never noticed. [Agent folders](/how-to/define-agents-as-files/)
now keep the team in plain sight:

```text
factory/
├── agent.toml
├── instructions.md
└── team/
    ├── implement/
    │   ├── agent.toml
    │   └── instructions.md
    └── triage.md
```

Import, ZIP export and Sync with GitHub all read and write `team/`. Move an existing
`.agents/agents/` folder to `team/` before the next import or sync.
