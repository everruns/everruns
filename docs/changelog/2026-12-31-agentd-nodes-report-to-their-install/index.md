---
title: "agentd nodes report only to their own install"
description: "A node with AGENTD_CONTROL_PLANE now needs AGENTD_INSTALL=true, and the Everruns server no longer serves the old /dp/v1 feed, Health and allowance routes."
date: 2026-12-31
kind: breaking
significance: minor
products: [platform]
surfaces: [api]
links:
  docs: [/sre/environment-variables/, /agentd/operations/]
---

The last piece of agentd's private protocol is gone. A node now delivers its
feed, Health and spend questions only to the install it runs under, and the
Everruns server reads them from agentd's public `/v1/stream`. The server's
`/dp/v1` routes are removed.

Compose, Helm, the all-in-one image and `agentd serve` already run nodes this
way, so they need no change. A node started by hand with a control plane now
also needs `--install`, or it refuses to start:

```diff
  AGENTD_CONTROL_PLANE=http://server:9000/api \
+ AGENTD_INSTALL=true \
  agentd node --shard 0 --data /data --listen 0.0.0.0:7000
```

The node's internal routes moved from `/dp/v1/...` to `/install/v1/...`. Sealed
secrets keep opening unchanged. See [Environment Variables](/sre/environment-variables/)
and [Data plane (agentd)](/agentd/operations/).
