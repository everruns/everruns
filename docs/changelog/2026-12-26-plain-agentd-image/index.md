---
title: "The data plane image starts plain agentd"
description: "ghcr.io/everruns/agentd now starts the agentd binary itself; only the edge still runs from the server binary inside the image, by its own entrypoint."
date: 2026-12-26
kind: breaking
significance: minor
products: [platform]
surfaces: [operations]
links:
  docs: [/agentd/production/]
---

Shard nodes, executors and the file service in the `ghcr.io/everruns/agentd`
image now run the `agentd` binary directly, the same one a standalone install
runs. Everything a node needs has moved into it over the past weeks, so the
server binary in the image now has one job: the edge, which routes Platform API
calls (see [running agentd in production](/agentd/production/)).

The Compose file and the Helm chart already start the edge the new way. If you
run the edge from this image yourself, give it the server's entrypoint:

```yaml
edge:
  image: ghcr.io/everruns/agentd:latest
  entrypoint: ["/app/everruns-server", "agentd"]
  command: ["edge", "--listen", "0.0.0.0:7100", "--control-plane", "http://server:9000"]
```
