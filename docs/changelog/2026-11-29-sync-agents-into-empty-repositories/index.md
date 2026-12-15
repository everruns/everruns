---
title: Sync with GitHub can start from an Agent you built in Everruns
description: Two-way sync now accepts an empty repository or a new folder and commits the Agent there on the first sync, then keeps both sides in step.
date: 2026-11-29
kind: improvement
significance: minor
products: [platform, cloud]
release: "0.54.0"
surfaces: [api, cli]
links:
  docs: [/how-to/define-agents-as-files/]
---

[Sync with GitHub](/how-to/define-agents-as-files/) used to need the Agent's files in the repository first, so an
Agent built in Everruns could not move into a fresh repository without copying
files by hand. Now pick an empty repository or a folder that does not exist yet
and choose two-way sync: the first sync commits the Agent's manifest,
instructions and assets, then follows the branch as usual.

```bash
everruns agents source preview --agent-id agent_01h9 \
  --repository acme/agents --branch main --path agents/support
```

The preview reports `initial: true`. Connecting with `--mode two_way` writes the
Agent. Sync never writes into a folder that already holds files.
