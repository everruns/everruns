---
title: "The data plane image starts plain agentd"
description: "Shard nodes, executors and the file service in ghcr.io/everruns/agentd now run the agentd binary itself, the same one a standalone install runs."
date: 2026-12-26
kind: improvement
significance: minor
products: [platform]
surfaces: [operations]
links:
  docs: [/agentd/production/]
---

The `ghcr.io/everruns/agentd` image now starts the `agentd` binary directly for
shard nodes, executors and the file service. It is the same binary a
standalone install runs, now that everything a node needs has moved into it
(see [running agentd in production](/agentd/production/)). Before, those roles
ran inside the Everruns server binary, which carried product code a node never
used.

Nothing changes in how you start a role. `agentd edge` hands over to the
Everruns server beside it, since the edge routes Platform API calls, so Compose
files and Helm values that name roles keep working with older and newer images.

```yaml
edge:
  image: ghcr.io/everruns/agentd:latest
  command: ["edge", "--listen", "0.0.0.0:7100", "--control-plane", "http://server:9000"]
```
