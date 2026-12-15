---
title: agentd runs every Everruns agent, and yours
description: Data plane v1 is gone. Every install runs its agents on agentd, which also runs standalone as the session backend behind your own application.
date: 2026-12-15
kind: feature
significance: major
products: [platform, framework]
surfaces: [api, cli, operations]
links:
  docs: [/agentd/, /agentd/quickstart/, /agentd/operations/]
release: "0.55.0"
---

Every Everruns agent now runs on [agentd](/agentd/). Data plane v1 and its
workers are deleted: Helm, Compose, `everruns serve` and the managed demo all
run sessions on agentd, and an upgrade moves organizations still on v1 by
itself ([moving from v1](/agentd/operations/#moving-from-data-plane-v1)).

agentd keeps sessions in Raft shards that ship history to S3 every 10 seconds,
and runs turns on stateless executors, so a crash costs a retry, not a session.

It also runs without Everruns, as the backend of your own app. Push agents and
keys, label sessions your way, and read every session from one
`GET /v1/stream`:

```bash
agentd serve --dev --data ./agentd-data
agentd push ./agents --url http://localhost:7700
```

The same binary scales to a multi-shard cluster ([quickstart](/agentd/quickstart/)).
