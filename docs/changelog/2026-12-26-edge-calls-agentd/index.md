---
title: "The edge reaches agentd like any other client"
description: "The edge now sends session calls to one agentd address over its public API, so an edge you run yourself needs AGENTD_EDGE_AGENTD."
date: 2026-12-26
kind: breaking
significance: minor
products: [platform]
surfaces: [cli]
links:
  docs: [/sre/environment-variables/]
---

The edge used to carry a copy of agentd's routing: it read the fleet's
topology and called each shard itself. Now it calls one agentd address over
the same public session API any client uses, with the caller's own namespace
token. agentd checks the token and the session's namespace on every call,
and the edge no longer needs to know which shard holds what.

The Compose file and the Helm chart set the new address for you. If you run
the edge yourself, point it at a node or at a Service over the ready nodes
([environment variables](/sre/environment-variables/)):

```bash
AGENTD_EDGE_AGENTD=http://shard:7000 everruns-server agentd edge \
  --listen 0.0.0.0:7100 --control-plane http://server:9000 --api-prefix /api
```

`AGENTD_TOPOLOGY` is now needed only when the edge also serves sandbox files
(`--store`).
