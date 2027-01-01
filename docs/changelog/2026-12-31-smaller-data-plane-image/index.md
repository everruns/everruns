---
title: "The agentd image no longer ships the whole server"
description: "The platform edge is its own small binary again, so the data plane image drops the 160 MB server download it carried for that one role."
date: 2026-12-31
kind: improvement
significance: minor
products: [platform]
surfaces: [operations]
links:
  docs: [/advanced/physical-architecture/, /agentd/production/]
---

The `ghcr.io/everruns/agentd` image runs shard nodes, executors, the file
service and the platform edge (see [Physical architecture](/advanced/physical-architecture/)). Every role but the edge already ran from plain
`agentd`, yet the image still carried the full Everruns server binary (about
160 MB compressed), only so the edge had something to start.

The edge now has its own binary, `everruns-edge`, built with agentd and about
the size of a router. The image carries `agentd` and `everruns-edge`, and pulls
on every node, executor and edge get that much lighter.

Nothing changes in Compose or Helm: they still start the `edge` role, which
hands over to `everruns-edge` beside it. `everruns-edge` is also attached to each
GitHub release for deployments that run binaries directly
([agentd in production](/agentd/production/)):

```sh
AGENTD_DATA_PLANE=dp-1 everruns-edge \
  --agentd http://shard:7000 --listen 0.0.0.0:7100 \
  --control-plane http://server:9000 --api-prefix /api
```

`everruns-server agentd edge` keeps working too, and all-in-one runs the same
edge inside its one process.
